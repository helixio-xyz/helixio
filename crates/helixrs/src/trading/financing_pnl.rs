//! Position-level financing attribution between two supplied closes.
use super::{
    AnyInstrument as I, Book, BookPnlError, Column, Currency, CurveId, MarketContext as Market,
    PricingError, Records, RepoValuation, Trade, converted_today, repin,
};
use crate::{BondTotalReturnSwap, FundingValuation, Repo};

struct Steps {
    rolled: Market,
    repo: Market,
    discount: Market,
    projection: Market,
    fx: Market,
}

impl Steps {
    fn new(before: &Market, after: &Market) -> Result<Self, PricingError> {
        let day = after.reference_date();
        let base = if before.reference_date() == day {
            before.clone()
        } else {
            // Hold opening quotes, moving their spot dates with the close.
            before
                .forwards_realised(day)?
                .0
                .with_fx_rates(before.fx().clone().with_settlements(|_| None))
        };
        let rolled = base.with_fixings_added(after.fixings());
        let curves = after.curves();
        let replace = |market: &Market, select: fn(&CurveId) -> bool| {
            curves
                .iter()
                .filter(|(key, _)| select(key))
                .fold(market.clone(), |m, (key, c)| match key {
                    CurveId::Repo(name) => match after.repo_base(name) {
                        Some(base) => m.with_repo_spread(name, c.clone(), base.clone()),
                        None => m.with_repo_curve(name, c.clone()),
                    },
                    _ => repin(m, key, c.clone()),
                })
        };
        let repo = replace(&rolled, |id| matches!(id, CurveId::Repo(_)));
        let discount = replace(&repo, |id| matches!(id, CurveId::Discount(_)));
        let projection = replace(&discount, |id| matches!(id, CurveId::Projection(_)));
        let fx = projection.clone().with_fx_rates(after.fx().clone());
        Ok(Self {
            rolled,
            repo,
            discount,
            projection,
            fx,
        })
    }
}

#[derive(Default)]
struct Legs {
    bond: f64,
    coupon: f64,
    reinvestment: f64,
    funding: f64,
    earned: f64,
    capital: f64,
}

fn usd_factor(i: &I, m: &Market, usd: Currency) -> Result<f64, PricingError> {
    let ccy = i.currency();
    converted_today(
        m,
        1.,
        ccy,
        usd,
        crate::market::store::collateral_currency_of(i, ccy),
    )
}

impl Legs {
    // With a close, read cash leaving the mark. Without one, read PV.
    fn trs(
        t: &Trade,
        swap: &BondTotalReturnSwap,
        m: &Market,
        usd: Currency,
        close: Option<&Market>,
    ) -> Result<Self, PricingError> {
        let day = m.reference_date();
        let factor = usd_factor(&t.instrument, m, usd)?;
        let mut legs = Self::default();
        let mut contract;
        let s = if close.is_some() && swap.funding_valuation == FundingValuation::Accrual {
            contract = swap.clone();
            contract.funding_valuation = FundingValuation::Mtm;
            &contract
        } else {
            swap
        };
        let rows = t.instrument.priced(m, |_, view| {
            crate::market::records::trs_rows(s, view, close, true)
        })?;
        for row in rows {
            let value = if let Some(end) = close {
                let Some(date) = row.payment_date else {
                    continue;
                };
                if date > end.reference_date()
                    || (row.kind == "Upfront" && date == end.reference_date())
                {
                    continue;
                }
                let sign = if row.direction == "pay" { -1. } else { 1. };
                sign * row.amount * t.quantity_at(date) * factor
            } else {
                row.pv * factor
            };
            match row.kind {
                "Coupon" => legs.coupon += value,
                "Reinvestment" => legs.reinvestment += value,
                "Funding" | "FundingAccrued" => {
                    legs.funding += value;
                    // Accrue the same rate the valuation actually used.
                    if close.is_none()
                        && let Some(start) = row.accrual_start
                        && start < day
                    {
                        legs.earned -= s.sign()
                            * row.notional
                            * s.funding_day_count.year_fraction(start, day)
                            * row.rate
                            * factor;
                    }
                }
                "Upfront" | "HaircutReturn" => legs.capital += value,
                _ => legs.bond += value,
            }
        }
        Ok(legs)
    }
}

#[derive(Default)]
struct Carry {
    bond_price: f64,
    accrued_coupon: f64,
    coupon_payment: f64,
    coupon_mark: f64,
    reinvestment: f64,
    funding_accrual: f64,
    funding_revaluation: f64,
    other: f64,
}

// Accrued interest resets on a coupon date. Add detached coupons back
// before splitting clean price from income, even when transfer is delayed.
fn coupon_income(
    s: &BondTotalReturnSwap,
    before: &Market,
    rolled: &Market,
    usd: Currency,
) -> Result<f64, PricingError> {
    let start = s.reset_schedule[0];
    let end = s.reset_schedule[s.reset_schedule.len() - 1];
    let from = before.reference_date().clamp(start, end);
    let to = rolled.reference_date().clamp(start, end);
    if from == to {
        return Ok(0.);
    }
    let mut income = 0.;
    for c in &s.basket.constituents {
        let bond = &c.bond;
        let a = bond.settlement_date(from);
        let b = bond.settlement_date(to);
        let detached: f64 = bond
            .coupons_and_principal_after(a)
            .filter(|(_, paid, _, _)| *paid <= b)
            .map(|(_, _, coupon, _)| coupon)
            .sum();
        income += c.weight * (bond.accrued(b) - bond.accrued(a) + detached);
    }
    converted_today(
        before,
        income * s.sign() * s.notional / 100.,
        s.basket.currency(),
        usd,
        s.funding_currency(),
    )
}

impl Carry {
    fn trs(
        t: &Trade,
        s: &BondTotalReturnSwap,
        before: &Market,
        after: &Market,
        rolled: &Market,
        usd: Currency,
    ) -> Result<Self, PricingError> {
        let q = t.quantity_at(after.reference_date());
        let a = Legs::trs(t, s, before, usd, None)?;
        let b = if q == 0. {
            Legs::default()
        } else {
            Legs::trs(t, s, rolled, usd, None)?
        };
        let cash = Legs::trs(t, s, before, usd, Some(after))?;
        let accrued_coupon = q * coupon_income(s, before, rolled, usd)?;
        // A period paid before a partial unwind releases opening accrual
        // on the units still held at that payment, including units later closed.
        let paid_units = s
            .reset_schedule
            .iter()
            .skip(1)
            .copied()
            .find(|d| before.reference_date() < *d && *d <= after.reference_date())
            .map_or(q, |d| t.quantity_at(d));
        let funding_accrual = q * b.earned - paid_units * a.earned + cash.funding;
        Ok(Self {
            accrued_coupon,
            bond_price: q * (b.bond - a.bond) + cash.bond - accrued_coupon,
            coupon_payment: cash.coupon,
            coupon_mark: q * (b.coupon - a.coupon),
            reinvestment: q * (b.reinvestment - a.reinvestment) + cash.reinvestment,
            funding_accrual,
            funding_revaluation: q * (b.funding - a.funding) + cash.funding - funding_accrual,
            other: q * (b.capital - a.capital) + cash.capital,
        })
    }

    fn repo(
        t: &Trade,
        r: &Repo,
        before: &Market,
        rolled: &Market,
        usd: Currency,
        cash: f64,
        carry: f64,
    ) -> Result<Self, PricingError> {
        let from = before.reference_date();
        let to = rolled.reference_date();
        let open = matches!(&*t.instrument, I::OpenRepo(_));
        let q = t.quantity_at(to);
        let accrued = |m: &Market| -> Result<f64, PricingError> {
            let day = m.reference_date();
            if day <= r.terms.start || (!open && day >= r.terms.end) {
                return Ok(0.);
            }
            let amount = t.instrument.priced(m, |_, v| {
                if let I::OpenRepo(o) = &*t.instrument {
                    o.dated(day)?.accrued_balance(v)
                } else {
                    r.accrued_balance(v)
                }
            })?;
            Ok((amount - r.cash) * r.sign() * usd_factor(&t.instrument, m, usd)?)
        };
        let principal = t.repo_payments(from, to, |day| {
            let mut p = 0.;
            if r.valuation == RepoValuation::NetCash && from <= r.terms.start && r.terms.start < day
            {
                p -= r.cash;
            }
            if !open && from < r.terms.end && r.terms.end <= day {
                p += r.cash;
            }
            Ok(p * r.sign())
        })? * usd_factor(&t.instrument, before, usd)?;
        let mut coupon_payment = 0.;
        let mut reinvestment = 0.;
        if r.coupons == crate::instruments::repo::CouponTreatment::BuySellBack
            && from < r.terms.end
            && r.terms.end <= to
        {
            let scale = -q * r.sign() * r.face / 100. * usd_factor(&t.instrument, before, usd)?;
            t.instrument.priced(before, |_, v| {
                for coupon in &r.window {
                    coupon_payment += scale * coupon.per_100;
                    reinvestment += scale * coupon.per_100 * (r.coupon_growth(coupon, v)? - 1.);
                }
                Ok(())
            })?;
        }
        let security = |m: &Market| -> Result<f64, PricingError> {
            if !r.include_security_leg || (!open && m.reference_date() >= r.terms.end) {
                return Ok(0.);
            }
            Ok(-q
                * r.sign()
                * t.instrument.priced(m, |_, v| r.security_value(v))?
                * usd_factor(&t.instrument, m, usd)?)
        };
        let bond_price = security(rolled)? - security(before)?;
        let paid_units = r
            .interest_dates
            .iter()
            .copied()
            .find(|d| from < *d && *d <= to)
            .map_or(q, |d| t.quantity_at(d));
        let earned = q * accrued(rolled)? - paid_units * accrued(before)? + cash
            - principal
            - coupon_payment
            - reinvestment;
        Ok(Self {
            bond_price,
            coupon_payment,
            reinvestment,
            funding_accrual: earned,
            funding_revaluation: carry - earned - coupon_payment - reinvestment - bond_price,
            ..Self::default()
        })
    }
}

const NAMES: [&str; 20] = [
    "opening_mtm",
    "closing_mtm",
    "contractual_cash",
    "unwind_amount",
    "bond_price",
    "accrued_coupon",
    "coupon_payment",
    "coupon_mark",
    "reinvestment",
    "funding_accrual",
    "funding_revaluation",
    "other_carry",
    "repo_curve",
    "discount_curve",
    "projection_curve",
    "fx",
    "realized_unwind",
    "basis_adjustment",
    "residual",
    "total_pnl",
];

impl Book {
    /// USD financing P&L between two explicit snapshots. Amounts are per booking.
    /// Unwinds are recognized on their effective date, independently of cash settlement.
    ///
    /// # Errors
    /// Rejects reversed dates, missing curves, FX, marks or required observations.
    pub fn financing_pnl(
        &self,
        opening: &Market,
        closing: &Market,
    ) -> Result<Records, BookPnlError> {
        let from = opening.as_of().ok_or(PricingError::Undated)?;
        let to = closing.as_of().ok_or(PricingError::Undated)?;
        if to < from {
            return Err(BookPnlError::Backward {
                start: from,
                end: to,
            });
        }
        let usd = Currency::new("USD").map_err(|e| PricingError::MalformedDeclaration {
            product: "financing_pnl",
            detail: e.to_string(),
        })?;
        let steps = Steps::new(opening, closing)?;
        let mut ids = Vec::new();
        let mut products = Vec::new();
        let mut rows = Vec::new();
        for t in &self.financing_positions().0 {
            if t.quantity_at(from) == 0. {
                continue;
            }
            let cash = if from == to {
                0.
            } else {
                self.alone(t, Some(usd))
                    .cash_paid(opening, to, Some(closing))?
            };
            rows.push(
                steps
                    .attribute(t, opening, closing, usd, cash)
                    .map_err(|e| e.in_trade(&t.id))?,
            );
            ids.push(t.id.clone());
            products.push(t.instrument.product_name().to_owned());
        }
        let mut columns = vec![
            ("currency", Column::Text(vec!["USD".into(); rows.len()])),
            ("trade", Column::Text(ids)),
            ("product", Column::Text(products)),
        ];
        for (k, name) in NAMES.iter().enumerate() {
            columns.push((*name, Column::Number(rows.iter().map(|r| r[k]).collect())));
        }
        Ok(Records::new(columns))
    }
}

impl Steps {
    fn attribute(
        &self,
        t: &Trade,
        before: &Market,
        after: &Market,
        usd: Currency,
        cash: f64,
    ) -> Result<[f64; NAMES.len()], PricingError> {
        let from = before.reference_date();
        let to = after.reference_date();
        let q = t.quantity_at(to);
        let i = &*t.instrument;
        let unit = i.npv_in(before, usd)?;
        let start = t.quantity_at(from) * unit;
        let value = |m: &Market| {
            if q == 0. {
                Ok(0.)
            } else {
                i.npv_in(m, usd).map(|p| p * q)
            }
        };
        let end = value(after)?;
        let rolled = value(&self.rolled)?;
        let repo = value(&self.repo)?;
        let discount = value(&self.discount)?;
        let projection = value(&self.projection)?;
        let fx = value(&self.fx)?;
        let roll = rolled - q * unit + cash;
        let c = match i {
            I::BondTotalReturnSwap(s) if s.issuers.is_empty() => {
                Carry::trs(t, s, before, after, &self.rolled, usd)?
            }
            I::Repo(r) => Carry::repo(t, r, before, &self.rolled, usd, cash, roll)?,
            I::OpenRepo(o) => Carry::repo(t, &o.repo, before, &self.rolled, usd, cash, roll)?,
            I::TriPartyRepo(r) => {
                Carry::repo(t, &r.cash_leg, before, &self.rolled, usd, cash, roll)?
            }
            I::BondForward(_) => Carry {
                bond_price: roll,
                ..Carry::default()
            },
            _ => Carry {
                other: roll,
                ..Carry::default()
            },
        };
        let (amount, basis) = t.unwind_totals(from, to);
        let total = end - start + cash + amount;
        let mut row = [
            start,
            end,
            cash,
            amount,
            c.bond_price,
            c.accrued_coupon,
            c.coupon_payment,
            c.coupon_mark,
            c.reinvestment,
            c.funding_accrual,
            c.funding_revaluation,
            c.other,
            repo - rolled,
            discount - repo,
            projection - discount,
            fx - projection,
            amount - basis,
            basis - (start - q * unit),
            0.,
            total,
        ];
        row[18] = total - row[4..18].iter().sum::<f64>();
        Ok(row)
    }
}
