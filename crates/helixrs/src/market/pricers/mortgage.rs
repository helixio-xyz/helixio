//! Valuation and holder readings for fixed-rate mortgage pass-throughs.
use crate::core::scalar::Scalar;
use crate::curves::discount::YieldCurve;
use crate::instruments::mortgage::MortgagePool;
use crate::market::context::{
    Priceable, PricingError, PricingRiskFactors, PricingView, RiskFactors,
};

impl PricingRiskFactors for MortgagePool {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.collateral))
    }
}

impl<R: Scalar> Priceable<R> for MortgagePool {
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let mut pv = R::additive_identity();
        for f in self.flows.iter().filter(|f| f.pay > view.as_of) {
            pv = pv + view.disc.discount(f.pay)? * (f.interest + f.scheduled + f.prepaid);
        }
        Ok(pv)
    }
    fn par_rate(&self, _: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "MortgagePool",
        })
    }
    fn par_spread(&self, _: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "MortgagePool",
        })
    }
}

use crate::DayCountFraction;
use crate::instruments::mortgage::{MortgageError, Period};
use crate::market::frame::{Column, Records};
use jiff::civil::Date;

fn years(settlement: Date, pay: Date) -> f64 {
    DayCountFraction::Act365Fixed.year_fraction(settlement, pay)
}

impl MortgagePool {
    /// One row per payment period until payoff, including both unadjusted due date
    /// and delayed payment date. Amounts are unsigned currency units.
    #[must_use]
    pub fn mortgage_cashflows(&self) -> Records {
        let numbers =
            |read: fn(&Period) -> f64| Column::Number(self.flows.iter().map(read).collect());
        Records::new(vec![
            ("loan_month", numbers(|f| f64::from(f.age))),
            (
                "due_date",
                Column::Date(self.flows.iter().map(|f| Some(f.due)).collect()),
            ),
            (
                "payment_date",
                Column::Date(self.flows.iter().map(|f| Some(f.pay)).collect()),
            ),
            ("opening_balance", numbers(|f| f.opening)),
            ("cpr", numbers(|f| f.cpr)),
            ("smm", numbers(|f| f.smm)),
            ("interest", numbers(|f| f.interest)),
            ("scheduled_principal", numbers(|f| f.scheduled)),
            ("prepayment", numbers(|f| f.prepaid)),
            ("closing_balance", numbers(|f| f.closing)),
            (
                "cashflow",
                numbers(|f| f.interest + f.scheduled + f.prepaid),
            ),
        ])
    }

    fn unpaid(&self, settlement: Date) -> Result<(&[Period], f64), MortgageError> {
        let remaining = &self.flows[self.flows.partition_point(|f| f.pay <= settlement)..];
        let first = remaining.first().ok_or(MortgageError::NoPrincipalLeft)?;
        Ok((remaining, first.opening))
    }

    /// Principal-weighted time in ACT/365F years to remaining payment dates.
    ///
    /// # Errors
    /// No principal outstanding after settlement.
    pub fn mortgage_wal(&self, settlement: Date) -> Result<f64, MortgageError> {
        let (flows, _) = self.unpaid(settlement)?;
        // Suffix moments relative to the first payment avoid subtracting
        // large calendar ordinals. Rebuild once after deserialization.
        let life = self.life.0.get_or_init(|| {
            let mut result = vec![0.; self.flows.len()];
            let mut moment = 0.;
            for (i, pair) in self.flows.windows(2).enumerate().rev() {
                moment += pair[1].opening * years(pair[0].pay, pair[1].pay);
                result[i] = moment / pair[0].opening;
            }
            result
        });
        Ok(years(settlement, flows[0].pay) + life[self.flows.len() - flows.len()])
    }

    /// Dirty price per 100 of principal still payable. The yield is an
    /// annual decimal compounded monthly over ACT/365F to actual pay dates.
    ///
    /// # Errors
    /// Exhausted pool, invalid yield or unrepresentable price.
    pub fn mortgage_price(
        &self,
        settlement: Date,
        annual_yield: f64,
    ) -> Result<f64, MortgageError> {
        let (flows, balance) = self.unpaid(settlement)?;
        if !annual_yield.is_finite() || annual_yield <= -12.0 {
            return Err(MortgageError::Yield);
        }
        let price = quote(flows, balance, settlement, annual_yield);
        if price.is_finite() && price > 0.0 {
            Ok(price)
        } else {
            Err(MortgageError::PriceOutOfRange)
        }
    }

    /// Invert [Self::mortgage_price], allowing negative yields.
    ///
    /// # Errors
    /// Exhausted pool, nonpositive price or no representable root.
    pub fn mortgage_yield(&self, settlement: Date, price: f64) -> Result<f64, MortgageError> {
        let (flows, balance) = self.unpaid(settlement)?;
        solve_yield(price, -12., |y| quote(flows, balance, settlement, y))
    }

    // SIFMA chapter SF, pp. 44–48. Entitlement follows the unadjusted due date.
    fn sifma_flows(&self, settlement: Date) -> Result<(&[Period], f64), MortgageError> {
        if settlement < self.terms.start {
            return Err(MortgageError::SettlementBeforeStart);
        }
        let i = self.flows.partition_point(|f| f.due <= settlement);
        let flows = &self.flows[i..];
        if flows.is_empty() {
            return Err(MortgageError::NoDueDates);
        }
        let start = if i == 0 {
            self.terms.start
        } else {
            self.flows[i - 1].due
        };
        let accrued = 100. * self.terms.pass_through * sf_days(start, settlement) / 360.;
        Ok((flows, accrued))
    }

    /// Clean price per 100 at a semiannual bond-equivalent yield (SIFMA SF).
    ///
    /// # Errors
    /// Invalid settlement, yield or unrepresentable price.
    pub fn mortgage_sifma_price(
        &self,
        settlement: Date,
        bond_equivalent: f64,
    ) -> Result<f64, MortgageError> {
        if !bond_equivalent.is_finite() || bond_equivalent <= -2. {
            return Err(MortgageError::BondEquivalentYield);
        }
        let (flows, accrued) = self.sifma_flows(settlement)?;
        let price = sf_quote(flows, settlement, self.terms.delay_days, bond_equivalent) - accrued;
        if price.is_finite() {
            Ok(price)
        } else {
            Err(MortgageError::PriceOutOfRange)
        }
    }

    /// Semiannual bond-equivalent yield from a SIFMA clean price per 100.
    ///
    /// # Errors
    /// Invalid settlement, price or no unique representable root.
    pub fn mortgage_sifma_yield(&self, settlement: Date, price: f64) -> Result<f64, MortgageError> {
        let (flows, accrued) = self.sifma_flows(settlement)?;
        if self.terms.delay_days == 0 && sf_days(settlement, flows[flows.len() - 1].due) == 0. {
            return Err(MortgageError::DiscountTime);
        }
        solve_yield(price + accrued, -2., |y| {
            sf_quote(flows, settlement, self.terms.delay_days, y)
        })
    }
}

// SF-44 adjusts the last day of February only at the start.
fn sf_days(start: Date, end: Date) -> f64 {
    let d1 = if start.month() == 2 && start.day() == start.days_in_month() {
        30
    } else {
        start.day().min(30)
    };
    let d2 = if d1 == 30 {
        end.day().min(30)
    } else {
        end.day()
    };
    let days = 360 * (i32::from(end.year()) - i32::from(start.year()))
        + 30 * i32::from(end.month() - start.month())
        + i32::from(d2 - d1);
    f64::from(days.max(0))
}

fn sf_quote(flows: &[Period], settlement: Date, delay: u32, y: f64) -> f64 {
    let rate = 2. * (y / 2.).ln_1p() / 360.;
    flows
        .iter()
        .map(|f| {
            (f.interest + f.scheduled + f.prepaid) / flows[0].opening
                * 100.
                * (-rate * (sf_days(settlement, f.due) + f64::from(delay))).exp()
        })
        .sum()
}

fn solve_yield(price: f64, floor: f64, value: impl Fn(f64) -> f64) -> Result<f64, MortgageError> {
    use crate::core::solve::{SolveTolerance, brent_monotone};
    if !price.is_finite() || price <= 0.0 {
        return Err(MortgageError::Price);
    }

    let mut lo = -0.1;
    let mut hi = 0.1;
    for _ in 0..64 {
        if value(lo) < price {
            lo = (2.0 * lo).max(f64::midpoint(lo, floor));
        } else if value(hi) > price {
            hi *= 2.0;
        } else {
            break;
        }
    }
    let root = brent_monotone(
        &value,
        lo,
        hi,
        price,
        SolveTolerance {
            // The solver already scales residuals by the target price.
            residual: 1e-14,
            step: 1e-14,
        },
        120,
    )
    .map_err(|_| MortgageError::YieldNotSolved)?;
    let check = value(root.value);
    if !check.is_finite() || (check - price).abs() > price * 1e-10 {
        return Err(MortgageError::YieldNotFound);
    }
    Ok(root.value)
}

fn quote(flows: &[Period], balance: f64, settlement: Date, y: f64) -> f64 {
    let rate = 12.0 * (y / 12.0).ln_1p();
    flows
        .iter()
        .map(|f| {
            (f.interest + f.scheduled + f.prepaid) / balance
                * 100.0
                * (-rate * years(settlement, f.pay)).exp()
        })
        .sum()
}

/// Monthly recombining normal short-rate model. Volatility is annual absolute
/// rate volatility. Refinance quotes equal the node rate plus the margin.
#[derive(Clone, Copy, Debug, Default)]
pub struct Refinancing {
    /// Annual short-rate volatility, decimal.
    pub volatility: f64,
    /// Annual spread of the refinance quote over the short rate.
    pub margin: f64,
    /// Extra annual CPR per unit of positive WAC minus refinance quote.
    pub response: f64,
}

impl MortgagePool {
    // Arrow-Debreu state prices fit every delayed payment discount factor.
    // A parallel pass carries discounted surviving principal. Scheduled
    // amortization and voluntary repayment are linear in opening balance,
    // so paths recombine even though their outstanding balances differ.
    fn projected_payments(
        &self,
        curve: &impl YieldCurve<f64>,
        model: Refinancing,
    ) -> Result<Vec<(f64, f64)>, MortgageModelError> {
        self.project_shocked(curve, model, |_| 0.)
    }

    fn project_shocked(
        &self,
        curve: &impl YieldCurve<f64>,
        model: Refinancing,
        shift_rate: impl Fn(f64) -> f64,
    ) -> Result<Vec<(f64, f64)>, MortgageModelError> {
        self.project_cohort(curve, model, shift_rate, |_| {})
    }

    fn project_cohort(
        &self,
        curve: &impl YieldCurve<f64>,
        model: Refinancing,
        shift_rate: impl Fn(f64) -> f64,
        mut observe: impl FnMut(f64),
    ) -> Result<Vec<(f64, f64)>, MortgageModelError> {
        let as_of = curve.reference_date();
        let (flows, balance) = self.unpaid(as_of)?;
        if !model.margin.is_finite()
            || !model.volatility.is_finite()
            || model.volatility < 0.
            || !model.response.is_finite()
            || model.response < 0.
        {
            return Err(MortgageModelError::RefinancingTerms);
        }
        let mut out = Vec::with_capacity(flows.len());
        let mut state = vec![0.; flows.len() + 1];
        let mut outstanding = state.clone();
        state[0] = 1.;
        outstanding[0] = 100.;
        let mut previous_df = 1.;
        let mut previous = 0.;
        let step = self.conventions.months()?;
        let dx = model.volatility * (f64::from(step) / 12.).sqrt();
        for (i, f) in flows.iter().enumerate() {
            let time = years(as_of, f.pay);
            let dt = time - previous;
            previous = time;
            let df = curve
                .discount(f.pay)
                .map_err(|_| MortgageModelError::Discounting)?
                * (-time * shift_rate(time)).exp();
            if !df.is_finite() || df <= 0. {
                return Err(MortgageModelError::DiscountFactor);
            }
            if model.response == 0. {
                observe(previous_df * f.opening / balance * 100.);
                previous_df = df;
                out.push((
                    time,
                    df * (f.interest + f.scheduled + f.prepaid) / balance * 100.,
                ));
                continue;
            }
            let width = if dx == 0. { 0 } else { i };
            observe(outstanding[..=width].iter().sum());
            let width_f =
                f64::from(u32::try_from(width).map_err(|_| MortgageModelError::GridTooWide)?);
            let x = |j: u32| (2. * f64::from(j) - width_f) * dx;
            let raw: f64 = (0_u32..)
                .zip(&state[..=width])
                .map(|(j, q)| q * (-x(j) * dt).exp())
                .sum();
            let shift = (raw / df).ln() / dt;
            let mut cash = 0.;
            let mut left = 0.;
            let mut weight = 0.;
            for (node, j) in (0_u32..).zip(0..=width) {
                let rate = shift + x(node);
                let discount = (-rate * dt).exp();
                let q = state[j] * discount;
                let amount = outstanding[j] * discount;
                let incentive = (self.terms.wac - rate - model.margin).max(0.);
                let uplift = model.response * incentive;
                let survival = if step == 1 {
                    (1. - (f.cpr + uplift).min(1.)).powf(1. / 12.)
                } else {
                    1. - self.assumption.period_speed(f.age, step, uplift)
                };
                let remaining = amount * (1. - f.scheduled / f.opening) * survival;
                cash += amount * (1. + f.interest / f.opening) - remaining;
                if dx == 0. {
                    state[j] = q;
                    outstanding[j] = remaining;
                } else {
                    state[j] = f64::midpoint(q, weight);
                    outstanding[j] = f64::midpoint(remaining, left);
                    weight = q;
                    left = remaining;
                }
            }
            state[width + 1] = weight * 0.5;
            outstanding[width + 1] = left * 0.5;
            if !cash.is_finite() || !shift.is_finite() {
                return Err(MortgageModelError::ProjectionOverflow);
            }
            out.push((time, cash));
        }
        Ok(out)
    }

    /// Dirty price per 100 unpaid principal at a continuous ACT/365F spread.
    /// The spread only discounts cash and never enters refinancing incentives.
    ///
    /// # Errors
    /// Rejects invalid assumptions, a spent pool or unrepresentable values.
    pub fn mortgage_price_at_oas(
        &self,
        curve: &impl YieldCurve<f64>,
        model: Refinancing,
        spread: f64,
    ) -> Result<f64, MortgageModelError> {
        let price = spread_price(&self.projected_payments(curve, model)?, spread);
        if !price.is_finite() || price <= 0. {
            return Err(MortgageModelError::SpreadOrPrice);
        }
        Ok(price)
    }

    /// Continuous ACT/365F option-adjusted spread for a dirty price per 100.
    ///
    /// # Errors
    /// As for pricing, or an invalid target or unbracketed root.
    pub fn mortgage_oas(
        &self,
        curve: &impl YieldCurve<f64>,
        model: Refinancing,
        price: f64,
    ) -> Result<f64, MortgageModelError> {
        solve_spread(&self.projected_payments(curve, model)?, price)
    }
}
fn solve_spread(flows: &[(f64, f64)], price: f64) -> Result<f64, MortgageModelError> {
    use crate::core::solve::{SolveTolerance, brent_monotone};
    if !price.is_finite() || price <= 0. {
        return Err(MortgageModelError::Price);
    }
    let pv = |s| spread_price(flows, s);
    let mut width = 0.05;
    for _ in 0..24 {
        if pv(-width) >= price && pv(width) <= price {
            break;
        }
        width *= 2.;
    }
    let root = brent_monotone(
        pv,
        -width,
        width,
        price,
        SolveTolerance {
            residual: price * 1e-13,
            step: 1e-14,
        },
        120,
    )
    .map_err(|_| MortgageModelError::OasNotSolved)?;
    if (pv(root.value) - price).abs() > price * 1e-10 {
        return Err(MortgageModelError::OasResidual);
    }
    Ok(root.value)
}
fn spread_price(flows: &[(f64, f64)], s: f64) -> f64 {
    flows.iter().map(|&(t, c)| c * (-s * t).exp()).sum()
}

// Linear hats partition unity, with constant extrapolation at either end.
fn key_weight(keys: &[f64], i: usize, t: f64) -> f64 {
    if t < keys[i] && i > 0 {
        ((t - keys[i - 1]) / (keys[i] - keys[i - 1])).max(0.)
    } else if t > keys[i] && i + 1 < keys.len() {
        ((keys[i + 1] - t) / (keys[i + 1] - keys[i])).max(0.)
    } else {
        1.
    }
}

impl MortgagePool {
    /// Refit the tree and reproject payments at fixed OAS under symmetric
    /// continuous zero-rate shocks and a separate refinance margin shock.
    /// The first row is parallel, followed by linear key hats in ACT/365F
    /// years and the margin row. Duration is minus the normalized first
    /// derivative and convexity the normalized second derivative.
    ///
    /// # Errors
    /// Requires finite positive bump and strictly increasing positive keys,
    /// and valid positive prices under all scenarios.
    pub fn mortgage_oas_risk(
        &self,
        curve: &impl YieldCurve<f64>,
        model: Refinancing,
        spread: f64,
        keys: &[f64],
        bump: f64,
    ) -> Result<Records, MortgageModelError> {
        if !bump.is_finite()
            || bump <= 0.
            || keys.iter().any(|t| !t.is_finite() || *t <= 0.)
            || keys.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(MortgageModelError::BumpOrKeyYears);
        }
        let base = self.mortgage_price_at_oas(curve, model, spread)?;
        let mut factors = vec!["parallel".to_owned()];
        factors.extend(keys.iter().map(|key| format!("{key}y")));
        factors.push("refinance_margin".to_owned());
        let mut up = Vec::new();
        let mut down = Vec::new();
        let mut duration = Vec::new();
        let mut convexity = Vec::new();
        for row in 0..factors.len() {
            let reprice = |shock: f64| {
                if row > keys.len() {
                    return self.mortgage_price_at_oas(
                        curve,
                        Refinancing {
                            margin: model.margin + shock,
                            ..model
                        },
                        spread,
                    );
                }
                let flows = self.project_shocked(curve, model, |t| {
                    if row == 0 {
                        shock
                    } else {
                        shock * key_weight(keys, row - 1, t)
                    }
                })?;
                Ok(spread_price(&flows, spread))
            };
            let hi = reprice(bump)?;
            let lo = reprice(-bump)?;
            let d = (lo - hi) / (2. * base * bump);
            let c = ((lo - base) + (hi - base)) / (base * bump * bump);
            if hi <= 0. || lo <= 0. || ![lo, hi, d, c].iter().all(|x| x.is_finite()) {
                return Err(MortgageModelError::ShockedPrice);
            }
            up.push(hi);
            down.push(lo);
            duration.push(d);
            convexity.push(c);
        }
        Ok(Records::new(vec![
            ("price", Column::Number(vec![base; factors.len()])),
            ("factor", Column::Text(factors)),
            ("price_down", Column::Number(down)),
            ("price_up", Column::Number(up)),
            ("duration", Column::Number(duration)),
            ("convexity", Column::Number(convexity)),
        ]))
    }
}

impl MortgagePool {
    /// Two cohorts with independent surviving balances. The fast cohort
    /// uses the model response. The slow cohort has a lower response.
    /// Return per-period PV per 100 and slow share of discounted opening balance.
    /// Supply exactly one of continuous OAS and dirty price per 100.
    ///
    /// # Errors
    /// Rejects invalid cohort weights, response, model or price inputs.
    pub fn mortgage_burnout(
        &self,
        curve: &impl YieldCurve<f64>,
        model: Refinancing,
        slow_share: f64,
        slow_response: f64,
        spread: Option<f64>,
        price: Option<f64>,
    ) -> Result<Records, MortgageModelError> {
        if !(0.0..=1.0).contains(&slow_share) || !(0.0..=model.response).contains(&slow_response) {
            return Err(MortgageModelError::BurnoutTerms);
        }
        let cohort = |response| {
            let mut balances = Vec::new();
            let flows = self.project_cohort(
                curve,
                Refinancing { response, ..model },
                |_| 0.,
                |b| balances.push(b),
            )?;
            Ok::<_, MortgageModelError>((balances, flows))
        };
        let (slow, mut flows) = cohort(slow_response)?;
        let (fast, other) = cohort(model.response)?;
        let mix = |a, b| slow_share * a + (1. - slow_share) * b;
        let mut weights = Vec::new();
        for (i, (_, cash)) in flows.iter_mut().enumerate() {
            *cash = mix(*cash, other[i].1);
            let opening = mix(slow[i], fast[i]);
            if opening <= 0. {
                flows.truncate(i);
                break;
            }
            weights.push(slow_share * slow[i] / opening);
        }
        let oas = match (spread, price) {
            (Some(s), None) if s.is_finite() => s,
            (None, Some(p)) => solve_spread(&flows, p)?,
            _ => return Err(MortgageModelError::SpreadXorPrice),
        };
        let value = spread_price(&flows, oas);
        if !value.is_finite() || value <= 0. {
            return Err(MortgageModelError::BurnoutPrice);
        }
        let (remaining, _) = self.unpaid(curve.reference_date())?;
        Ok(Records::new(vec![
            (
                "payment_date",
                Column::Date(
                    remaining
                        .iter()
                        .take(flows.len())
                        .map(|f| Some(f.pay))
                        .collect(),
                ),
            ),
            ("slow_share", Column::Number(weights)),
            (
                "payment_pv",
                Column::Number(flows.iter().map(|(t, c)| c * (-oas * t).exp()).collect()),
            ),
            ("price", Column::Number(vec![value; flows.len()])),
            ("oas", Column::Number(vec![oas; flows.len()])),
        ]))
    }
}

crate::error::refusals! {
    /// Why a mortgage option-adjusted reading was refused.
    pub enum MortgageModelError {
        Discounting => "cannot discount mortgage payment",
        BurnoutPrice => "invalid burnout price",
        DiscountFactor => "invalid mortgage discount factor",
        ShockedPrice => "invalid shocked price or mortgage sensitivity",
        SpreadOrPrice => "invalid spread or mortgage price",
        GridTooWide => "mortgage grid too wide",
        OasNotSolved => "mortgage OAS could not be solved",
        OasResidual => "mortgage OAS residual exceeds tolerance",
        ProjectionOverflow => "mortgage projection overflow",
        BumpOrKeyYears => "require a positive finite bump and increasing positive finite key years",
        RefinancingTerms => "require finite margin and nonnegative finite volatility and CPR response",
        Price => "require positive finite mortgage price",
        BurnoutTerms => "require slow share in [0,1] and slow response between zero and fast response",
        SpreadXorPrice => "supply exactly one finite spread or price",
        NoPrincipalLeft => "mortgage has no principal left at settlement",
    }
}

impl From<MortgageError> for MortgageModelError {
    /// The one pool refusal an option-adjusted reading can meet: a pool with
    /// nothing left to pay.
    fn from(_: MortgageError) -> Self {
        Self::NoPrincipalLeft
    }
}
