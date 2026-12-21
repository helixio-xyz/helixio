//! Position-level financing balances, separate from curve sensitivities.
use super::{
    AnyInstrument as I, Book, Column, Currency, Date, MarketContext, PricingError, Records,
    RepoValuation, Trade, converted_today,
};
use crate::instruments::{money_market::MoneyMarket, repo::Repo};

use crate::MarginAgreement;
use std::collections::BTreeMap;

/// USD margin at a single call date. Each position is margined separately.
/// Thresholds apply to exposure after contractual IA. Balances are signed
/// position totals (positive received), never multiplied by quantity.
#[derive(Default)]
pub struct FinancingMargin {
    /// Default terms for each financing position. None disables calls.
    pub default: Option<MarginAgreement>,
    /// Replacement terms by unique trade ID. None waives calls for that trade.
    pub overrides: BTreeMap<String, Option<MarginAgreement>>,
    /// Settled variation margin by unique trade ID.
    pub settled: BTreeMap<String, f64>,
    /// Unsettled transfers already agreed, by unique trade ID.
    pub pending: BTreeMap<String, f64>,
}

fn invalid(detail: impl Into<String>) -> PricingError {
    PricingError::MalformedDeclaration {
        product: "financing_risk",
        detail: detail.into(),
    }
}

impl FinancingMargin {
    fn validate(&self, positions: &[Trade]) -> Result<(), PricingError> {
        for terms in self.default.iter().chain(self.overrides.values().flatten()) {
            terms.validate().map_err(invalid)?;
            if terms.independent_amount != 0. || terms.initial_balance != 0. {
                return Err(invalid(
                    "use trade independent amount and variation_margin instead of agreement independent_amount or initial_balance",
                ));
            }
            if terms.call_every != 1 || terms.settlement_lag != 0 || terms.margin_period != 0 {
                return Err(invalid(
                    "financing risk is a single call date; use pending_margin for unsettled transfers and default agreement timing",
                ));
            }
        }
        if self.overrides.is_empty() && self.settled.is_empty() && self.pending.is_empty() {
            return Ok(());
        }
        let mut counts = BTreeMap::new();
        for t in positions {
            *counts.entry(t.id.as_str()).or_insert(0usize) += 1;
        }
        for id in self
            .overrides
            .keys()
            .chain(self.settled.keys())
            .chain(self.pending.keys())
        {
            match counts.get(id.as_str()) {
                Some(1) => (),
                None => return Err(invalid(format!("unknown financing trade ID {id}"))),
                _ => return Err(invalid(format!("ambiguous financing trade ID {id}"))),
            }
        }
        Ok(())
    }

    fn amounts(&self, id: &str, gross: f64) -> Result<[f64; 4], PricingError> {
        let settled = self.settled.get(id).copied().unwrap_or_default();
        let pending = self.pending.get(id).copied().unwrap_or_default();
        let net = gross - settled;
        let committed = settled + pending;
        let mut call = 0.;
        if let Some(terms) = self.overrides.get(id).unwrap_or(&self.default) {
            let change = terms.target(gross) - committed;
            if change.abs() >= terms.minimum_transfer {
                call = change;
            }
        }
        if !net.is_finite() || !committed.is_finite() || !call.is_finite() {
            return Err(invalid(format!("non-finite margin or exposure for {id}")));
        }
        Ok([settled, pending, net, call])
    }
}

#[derive(Default)]
struct Terms {
    value: f64,
    value_currency: Option<Currency>,
    funding: f64,
    interest: f64,
    upfront: f64,
    ia: f64,
    // A balance mark already contains the cash advanced after drawdown.
    balance_from: Option<(Date, f64)>,
}

impl Terms {
    fn cash(amount: f64) -> Self {
        Self {
            value: amount,
            funding: amount,
            interest: amount,
            ..Self::default()
        }
    }

    fn loan(m: &MoneyMarket) -> Self {
        Self {
            balance_from: m
                .start()
                .tomorrow()
                .ok()
                .map(|day| (day, m.direction.sign() * m.notional())),
            ..Self::cash(m.direction.sign() * m.notional())
        }
    }

    fn repo(r: &Repo) -> Self {
        let cash = r.cash * r.sign();
        let balance_from = if r.include_security_leg {
            None
        } else if r.valuation == RepoValuation::NetCash {
            r.terms.start.tomorrow().ok()
        } else {
            Some(Date::MIN)
        };
        let accrued = if r.terms.margin_basis == crate::statics::securities::PriceBasis::Clean {
            r.collateral.accrued(r.terms.start) * r.face / 100.0
        } else {
            0.0
        };
        Self {
            // Undo contractual sizing before translating collateral at opening FX.
            value: cash * r.terms.margin_ratio / r.fx_rate.unwrap_or(1.0) + r.sign() * accrued,
            value_currency: r.fx_rate.map(|_| r.collateral.currency),
            balance_from: balance_from.map(|day| (day, cash)),
            ..Self::cash(cash)
        }
    }

    fn final_date(i: &I) -> Option<Date> {
        match i {
            I::BondTotalReturnSwap(s) => s.reset_schedule.last().copied(),
            I::EquityTotalReturnSwap(s) => s.reset_schedule.last().copied(),
            I::BondForward(f) => Some(f.settlement_date),
            I::AssetSwap(s) => s.float_schedule.last().copied(),
            I::CrossCurrencyAssetSwap(s) => s.package.float_schedule.last().copied(),
            I::Fee(f) => Some(f.payment_date),
            _ => i.final_payment_date(),
        }
    }

    fn of(i: &I, opening: &MarketContext) -> Result<Self, PricingError> {
        Ok(match i {
            I::BondTotalReturnSwap(s) => Self {
                value: s.initial_asset_value(),
                value_currency: Some(s.basket.currency()),
                funding: s.funding_amount(),
                interest: s.funded_notional(),
                upfront: s.upfront_amount(),
                ia: s.collateral_received(),
                balance_from: s.reset_schedule[0]
                    .tomorrow()
                    .ok()
                    .map(|day| (day, s.upfront_amount())),
            },
            I::EquityTotalReturnSwap(s) => Self {
                value: s
                    .quantities
                    .iter()
                    .zip(&s.initial_prices)
                    .map(|(q, p)| q * p)
                    .sum(),
                ..Self::cash(s.funded_notional())
            },
            I::Repo(r) => Self::repo(r),
            I::OpenRepo(r) => Self::repo(&r.repo),
            I::TriPartyRepo(r) => Self {
                value: r.cash_leg.sign() * r.margin(opening)?.collateral_value,
                ..Self::repo(&r.cash_leg)
            },
            I::SecuritiesLoan(s) if s.collateral == crate::LoanCollateral::Cash => {
                Self::repo(&s.loan)
            }
            I::SecuritiesLoan(s) => Self {
                value: Self::repo(&s.loan).value,
                value_currency: Some(s.loan.collateral.currency),
                ..Self::default()
            },
            I::MoneyMarket(m) => Self::loan(m),
            I::CallableMoneyMarket(m) => Self::loan(&m.money_market),
            I::CreditLinkedMoneyMarket(m) => Self::loan(&m.money_market),
            I::BondForward(f) => Self {
                value: f.strike_amount() * crate::core::sides::TradeSide::sign(f.position),
                ..Self::default()
            },
            I::AssetSwap(s) => Self {
                value: s.proceeds(),
                ..Self::cash(s.annuity_notional())
            },
            I::CrossCurrencyAssetSwap(s) => Self {
                value: s.package.proceeds() * s.fx_rate,
                ..Self::cash(s.float_notional())
            },
            I::Fee(_) => Self::default(),
            _ => {
                return Err(PricingError::UnsupportedForProduct {
                    product: i.product_name(),
                    entry_point: "financing_risk",
                });
            }
        })
    }
}

/// Financing positions captured at risk time. USD conversion is deferred until read.
pub struct FinancingRisk(pub(super) Vec<Trade>);

impl Book {
    /// Capture financing trades in booking order, preserving duplicate IDs.
    #[must_use]
    pub fn financing_positions(&self) -> FinancingRisk {
        FinancingRisk(
            self.trades
                .iter()
                .filter(|t| {
                    matches!(
                        t.instrument.as_ref(),
                        I::BondTotalReturnSwap(_)
                            | I::EquityTotalReturnSwap(_)
                            | I::Repo(_)
                            | I::OpenRepo(_)
                            | I::SecuritiesLoan(_)
                            | I::TriPartyRepo(_)
                            | I::MoneyMarket(_)
                            | I::CallableMoneyMarket(_)
                            | I::CreditLinkedMoneyMarket(_)
                            | I::BondForward(_)
                            | I::AssetSwap(_)
                            | I::CrossCurrencyAssetSwap(_)
                            | I::Fee(_)
                    )
                })
                .cloned()
                .collect(),
        )
    }

    /// USD financing amounts and exposure on the book's market.
    /// Without an opening snapshot use current FX and a zero opening mark.
    ///
    /// # Errors
    /// Fails on missing prices, dates or USD conversion rates.
    pub fn financing_risk(
        &self,
        as_of: Option<Date>,
        opening: Option<&MarketContext>,
    ) -> Result<Records, PricingError> {
        self.financing_risk_with_margin(as_of, opening, &FinancingMargin::default())
    }

    /// Report position-level USD exposure and calls under the supplied terms.
    ///
    /// # Errors
    /// Fails for invalid terms, ambiguous IDs or unavailable marks.
    pub fn financing_risk_with_margin(
        &self,
        as_of: Option<Date>,
        opening: Option<&MarketContext>,
        margin: &FinancingMargin,
    ) -> Result<Records, PricingError> {
        let market = self.market_at(self.date_or_market(as_of)?)?;
        self.financing_positions()
            .on_with_margin(&market, opening, margin)
    }
}

// A final reset releases principal. A separately paid coupon may still
// be outstanding, including when bond settlement follows the reset date.
fn remaining_after_reset(
    instrument: &I,
    market: &MarketContext,
    usd: Currency,
) -> Result<f64, PricingError> {
    if let I::BondTotalReturnSwap(s) = instrument {
        let end = s.reset_schedule[s.reset_schedule.len() - 1];
        if s.basket.constituents.iter().any(|c| {
            let last = c.bond.settlement_date(end);
            s.coupon_payment_lag
                .as_ref()
                .map_or(last, |lag| lag.apply(last))
                > market.reference_date()
        }) {
            return instrument.npv_in(market, usd);
        }
    }
    Ok(0.0)
}

pub(super) fn financing_ended(i: &I, day: Date) -> bool {
    Terms::final_date(i).is_some_and(|end| day >= end)
}

impl FinancingRisk {
    /// One row per position, in USD. Reprice on both snapshots when provided.
    ///
    /// # Errors
    /// Fails if either snapshot cannot price or convert a position.
    pub fn on(
        &self,
        market: &MarketContext,
        opening: Option<&MarketContext>,
    ) -> Result<Records, PricingError> {
        self.on_with_margin(market, opening, &FinancingMargin::default())
    }

    /// Apply USD margin terms on the valuation date, without settling the call.
    ///
    /// # Errors
    /// Fails for invalid terms, ambiguous IDs or unavailable marks.
    pub fn on_with_margin(
        &self,
        market: &MarketContext,
        opening: Option<&MarketContext>,
        margin: &FinancingMargin,
    ) -> Result<Records, PricingError> {
        margin.validate(&self.0)?;
        let date = market.as_of().ok_or(PricingError::Undated)?;
        if let Some(start) = opening
            && start.as_of().ok_or(PricingError::Undated)? > date
        {
            return Err(PricingError::MalformedDeclaration {
                product: "financing_risk",
                detail: "opening market is later than the valuation date".into(),
            });
        }
        let usd = Currency::new("USD").map_err(|e| PricingError::MalformedDeclaration {
            product: "financing_risk",
            detail: e.to_string(),
        })?;
        let mut ids = Vec::new();
        let mut products = Vec::new();
        let mut amounts = Vec::new();
        for t in &self.0 {
            let units = t.quantity_at(date);
            if units == 0. && t.has_unwinds() {
                continue;
            }
            let i = t.instrument.as_ref();
            let named = |e: PricingError| e.in_trade(&t.id);
            let start = opening.unwrap_or(market);
            let terms = Terms::of(i, start).map_err(named)?;
            let ccy = i.currency();
            let collateral = crate::market::store::collateral_currency_of(i, ccy);
            let quantity = units
                * match i {
                    I::BondTotalReturnSwap(s) => s.sign(),
                    I::EquityTotalReturnSwap(s) if s.pay_total_return => -1.0,
                    I::AssetSwap(s) if s.position == crate::Position::Short => -1.0,
                    I::CrossCurrencyAssetSwap(s)
                        if s.package.position == crate::Position::Short =>
                    {
                        -1.0
                    }
                    _ => 1.0,
                };
            let scale = converted_today(start, quantity, ccy, usd, collateral).map_err(named)?;
            let value_scale = match terms.value_currency {
                Some(currency) if currency != ccy => {
                    converted_today(start, quantity, currency, usd, collateral).map_err(named)?
                }
                _ => scale,
            };
            let funding = terms.funding * scale;
            let ia = terms.ia * scale;
            let cash = funding - ia;
            let mark = |m: &MarketContext| -> Result<f64, PricingError> {
                let day = m.as_of().ok_or(PricingError::Undated)?;
                let pv = i.npv_in(m, usd)? * units;
                Ok(match terms.balance_from {
                    Some((d, principal)) if day >= d => pv - principal * scale,
                    _ => pv,
                })
            };
            let movement = if financing_ended(i, date) {
                remaining_after_reset(i, market, usd).map_err(named)? * units - cash
            } else {
                mark(market).map_err(named)?
                    - opening.map(mark).transpose().map_err(named)?.unwrap_or(0.0)
            };
            let gross = cash + movement;
            let [settled, pending, net, call] = margin.amounts(&t.id, gross)?;
            ids.push(t.id.clone());
            products.push(i.product_name().to_owned());
            amounts.push([
                terms.value * value_scale,
                funding,
                terms.interest * scale,
                terms.upfront * scale,
                ia,
                // A security lender receives cash already counted as borrowing.
                // Report it without subtracting it again as independent amount.
                if matches!(i, I::SecuritiesLoan(s) if s.collateral == crate::LoanCollateral::Cash)
                {
                    -funding
                } else {
                    ia
                },
                cash,
                movement,
                gross,
                settled,
                pending,
                net,
                call,
            ]);
        }
        Ok(report(ids, products, &amounts))
    }
}

fn report(ids: Vec<String>, products: Vec<String>, amounts: &[[f64; 13]]) -> Records {
    let mut columns = vec![
        ("currency", Column::Text(vec!["USD".to_owned(); ids.len()])),
        ("trade", Column::Text(ids)),
        ("product", Column::Text(products)),
    ];
    for (k, name) in [
        "dirty_value",
        "funding_amount",
        "financed_amount",
        "upfront_amount",
        "independent_amount",
        "collateral_received",
        "cash_out",
        "mtm_move",
        "exposure",
        "variation_margin",
        "pending_margin",
        "net_exposure",
        "margin_call",
    ]
    .into_iter()
    .enumerate()
    {
        columns.push((
            name,
            Column::Number(amounts.iter().map(|row| row[k]).collect()),
        ));
    }
    Records::new(columns)
}
