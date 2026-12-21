//! Instrument diagnostics and valuation reports.

use super::MarketContext;
use super::identifiers::CurveIdRef;
use super::state::Term;
use crate::curves::family::Curve;
use crate::instruments::AnyInstrument;
use crate::instruments::rates::RateFuture;
use crate::instruments::repo::{CouponTreatment, Repo, RepoRate};
use crate::market::context::{Priceable, PricingError, PricingRiskFactors, PricingView};
use crate::market::frame::{Column, Records};
use crate::marketdata::fx::CurrencyPair;
use crate::statics::money::Currency;

/// What a product's valuation resolved to on a market, one variant per
/// product that states it: the inputs and parts its value is built from.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Diagnostics {
    /// A bond option under the yield-vol engine.
    BondOption(crate::instruments::bond_derivatives::BondOptionDiagnostics),
    /// An option on a bond future.
    BondFutureOption(crate::instruments::bond_derivatives::BondFutureOptionDiagnostics),
    /// An FX option.
    FxOption(crate::instruments::fx::FxOptionDiagnostics),
    /// A single-name credit default swap.
    Cds(crate::instruments::credit::CdsDiagnostics),
    /// A credit-linked swap.
    CreditLinkedSwap(crate::instruments::credit_linked::CreditLinkedSwapDiagnostics),
}

impl MarketContext {
    // Only a dated, consistent market with directly held curves qualifies.
    // Fall back to full resolution for composed curves and missing declarations
    // so diagnostics retain the complete list of required keys.
    fn direct_curve(&self, key: CurveIdRef<'_>) -> Option<&Curve> {
        match self.state.terms.position_ref(key)? {
            (_, Term::Rate(curve)) => Some(curve),
            _ => None,
        }
    }

    fn direct_date(
        &self,
        discount: &crate::market::context::CollateralSpec,
    ) -> Option<jiff::civil::Date> {
        if !self.misdated.is_empty() {
            return None;
        }
        self.direct_curve(CurveIdRef::Discount(discount))?;
        self.as_of
    }

    fn fixed_repo_value(&self, repo: &Repo) -> Option<Result<f64, PricingError>> {
        let (RepoRate::Fixed(rate), [key]) = (&repo.terms.rate, repo.repo_keys.as_slice()) else {
            return None;
        };
        if repo.valuation != crate::instruments::repo::RepoValuation::NetCash
            || repo.include_security_leg
            || repo.coupons != CouponTreatment::Classic
            || !repo.interest_dates.is_empty()
            || repo.collateral_discount.is_some()
        {
            return None;
        }
        let date = self.direct_date(&repo.discount)?;
        let curve = self.direct_curve(CurveIdRef::Repo(key))?;
        Some(match curve {
            Curve::Piecewise(c) => repo.fixed_cash_leg(date, &c.view(), *rate),
            Curve::Flat(c) => repo.fixed_cash_leg(date, &c.view(), *rate),
            _ => repo.fixed_cash_leg(date, &curve.view(), *rate),
        })
    }

    fn direct_future_rate(&self, future: &RateFuture) -> Option<Result<f64, PricingError>> {
        let date = self.direct_date(&future.collateral)?;
        let projection = self.direct_curve(CurveIdRef::Projection(&future.index))?;
        let model = if future.hull_white_convexity {
            match self.resolve_hull_white(future.currency, |label| self.try_pinned_input(label)) {
                Ok(params) => Some(params),
                Err(e) => return Some(Err(e)),
            }
        } else {
            None
        };
        Some(future.passive_rate(
            &projection.view(),
            &self.fixings().view(),
            date,
            model.as_ref(),
        ))
    }
}

impl AnyInstrument {
    /// Return the diagnostic values together with the settings used by a CDS.
    ///
    /// # Errors
    /// Propagates pricing and product errors from the diagnostics request.
    pub fn diagnostics_with_config(
        &self,
        market: &MarketContext,
    ) -> Result<
        (Diagnostics, Option<crate::IsdaCdsConfig>),
        crate::market::bond_readings::BondReadingError,
    > {
        Ok((self.diagnostics(market)?, self.cds_config()))
    }

    /// What this product's valuation resolved to on `market`, for the
    /// products that state it: a bond option (yield-vol engine), a bond
    /// future option, an FX option, a CDS and a credit-linked swap.
    ///
    /// # Errors
    /// [`BondReadingError::Product`](crate::market::bond_readings::BondReadingError::Product)
    /// naming `diagnostics` for any other product; otherwise
    /// [`BondReadingError::Pricing`](crate::market::bond_readings::BondReadingError::Pricing)
    /// with whatever the valuation refuses, a bond option on the Hull-White
    /// engine among them, which has no such decomposition.
    pub fn diagnostics(
        &self,
        market: &MarketContext,
    ) -> Result<Diagnostics, crate::market::bond_readings::BondReadingError> {
        let cds = match self {
            AnyInstrument::Cds(c) => Some((c, crate::IsdaCdsConfig::default())),
            AnyInstrument::ConfiguredCds(c) => Some((&c.trade, c.config)),
            _ => None,
        };
        if let Some((trade, config)) = cds {
            return Ok(Diagnostics::Cds(
                self.priced(market, |_, v| trade.diagnostics_with(v, config))?,
            ));
        }
        let diagnostics = match self {
            AnyInstrument::BondOption(o) => self
                .priced(market, |_, v| o.npv_with_diagnostics(v))
                .map(|(_, d)| Diagnostics::BondOption(d)),
            AnyInstrument::BondFutureOption(o) => self
                .priced(market, |_, v| o.npv_with_diagnostics(v))
                .map(|(_, d)| Diagnostics::BondFutureOption(d)),
            AnyInstrument::FxOption(o) => self
                .priced(market, |_, v| o.diagnostics(v))
                .map(Diagnostics::FxOption),
            AnyInstrument::CreditLinkedSwap(s) => self
                .priced(market, |_, v| s.diagnostics(v))
                .map(Diagnostics::CreditLinkedSwap),
            _ => {
                return Err(crate::instruments::NotTheProduct {
                    entry_point: "diagnostics",
                    wanted: "BondOption, BondFutureOption, FxOption, CreditDefaultSwap or CreditLinkedSwap",
                    product: self.product_name(),
                }
                .into());
            }
        };
        Ok(diagnostics?)
    }
}

impl AnyInstrument {
    /// The **passive** instantiation of the seam a book values through: lift
    /// `market`, view it, resolve this product's declaration, measure.
    /// Also the fallback for single-instrument quotes when their inputs
    /// cannot be borrowed directly from the stored market.
    pub(crate) fn priced<T>(
        &self,
        market: &MarketContext,
        measure: impl FnOnce(&Self, &PricingView<'_, f64>) -> Result<T, PricingError>,
    ) -> Result<T, PricingError> {
        let lifted = market.lift::<f64>();
        let view = market.view(&lifted)?;
        // Read in place, as `MarketView::npv` does: no copy of the view.
        match view.resolve(&self.risk_factors()?) {
            Ok(ref resolved) => measure(self, resolved),
            Err(e) => Err(e),
        }
    }

    /// This instrument's present value against `market`.
    ///
    /// Fixed repos and rate futures can borrow directly held curves. Other
    /// valuations lift and view the market here. A caller holding a
    /// view already prices through [`MarketView::npv`](super::MarketView::npv) or the
    /// [`Priceable`] trait's `npv(&view)`.
    ///
    /// # Errors
    /// [`PricingError`] from the resolution or the pricer.
    pub fn npv(&self, market: &MarketContext) -> Result<f64, PricingError> {
        let direct = match self {
            Self::Repo(repo) => market.fixed_repo_value(repo),
            Self::RateFuture(future) => market
                .direct_future_rate(future)
                .map(|rate| rate.map(|r| future.value_at_rate(r))),
            _ => None,
        };
        direct.unwrap_or_else(|| self.priced(market, Priceable::npv))
    }

    /// This instrument's value against `market` in `currency`: [`npv`](Self::npv),
    /// converted from the currency it is native to at the market's FX rate —
    /// the rate [`leg_npvs`](Self::leg_npvs) converts at, from the same
    /// valuation.
    ///
    /// # Errors
    /// As [`npv`](Self::npv), and the FX error where the market cannot price
    /// the pair.
    pub fn npv_in(&self, market: &MarketContext, currency: Currency) -> Result<f64, PricingError> {
        let native = self.currency();
        let rate = if native == currency {
            1.0
        } else {
            market.fx_rate_today_under(
                CurrencyPair::new(native, currency),
                collateral_currency_of(self, native),
            )?
        };
        self.priced(market, |instrument, view| {
            let value = Priceable::npv(instrument, view)?;
            Ok(value * rate)
        })
    }

    /// The par rate — the fixed rate, coupon or forward that values this
    /// instrument at zero against `market`.
    ///
    /// # Errors
    /// As [`npv`](Self::npv).
    pub fn par_rate(&self, market: &MarketContext) -> Result<f64, PricingError> {
        if let Self::RateFuture(future) = self
            && let Some(rate) = market.direct_future_rate(future)
        {
            return rate;
        }
        self.priced(market, Priceable::par_rate)
    }

    /// One row for a callable swap's fair fixed rate, with the final NPV,
    /// local NPV slope per unit rate, initial solve bracket and iteration count.
    /// The residual limit is 1e-10 times notional.
    ///
    /// # Errors
    /// Refuses other products, missing market inputs and nonregular roots.
    pub fn callable_fair_rate(&self, market: &MarketContext) -> Result<Records, PricingError> {
        let Self::CallableSwap(swap) = self else {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "callable_fair_rate",
                product: self.product_name(),
            });
        };
        self.priced(market, |_, view| {
            let solve = swap.fair_rate(view)?;
            Ok(Records::new(vec![
                ("rate", Column::Number(vec![solve.rate])),
                ("residual", Column::Number(vec![solve.residual])),
                ("slope", Column::Number(vec![solve.slope])),
                ("lower", Column::Number(vec![solve.bracket[0]])),
                ("upper", Column::Number(vec![solve.bracket[1]])),
                (
                    "iterations",
                    Column::Number(vec![f64::from(solve.iterations)]),
                ),
            ]))
        })
    }

    /// The par spread — the margin over the floating side that values this
    /// instrument at zero against `market`, where the product defines one.
    ///
    /// # Errors
    /// As [`npv`](Self::npv).
    pub fn par_spread(&self, market: &MarketContext) -> Result<f64, PricingError> {
        self.priced(market, Priceable::par_spread)
    }

    /// This instrument's cashflow schedule against `market`, as named parallel
    /// columns: one row per coupon, over the legs in the order the product
    /// declares them. It takes a **market**, not a curve, because the projected
    /// rate, the pay-date discount factor and the present value are priced
    /// quantities and which curve fills which role is the market's to resolve.
    ///
    /// Whether a table exists at all is a property of the product, so it is
    /// answered before the market is asked for anything. Otherwise a product
    /// that could never have a table would first report whichever curve this
    /// market happens to lack.
    ///
    /// # Errors
    /// [`PricingError::UnsupportedForProduct`] for a product carrying no leg
    /// or one a table could not describe; otherwise as [`npv`](Self::npv).
    pub fn cashflow_records(&self, market: &MarketContext) -> Result<Records, PricingError> {
        if let Some(refusal) = crate::market::records::refuses_a_cashflow_table(self) {
            return Err(refusal);
        }
        self.priced(market, |product, view| {
            crate::market::records::instrument_cashflow_records(product, view)
        })
    }

    /// A cross-currency swap's value by leg against `market`, pay leg first:
    /// `side`, the leg's `ccy`, `npv_local` in that currency, `npv_ccy` and
    /// `npv` in it, `pnl_ccy` and `npv_pnl` in it — `pnl`, else `npv_ccy`.
    /// Each converts at the market's spot from the same valuation as
    /// [`npv`](Self::npv), resets and exchanges included, so each value
    /// column sums to the swap's value in that currency.
    ///
    /// # Errors
    /// [`PricingError::UnsupportedForProduct`] for any other product;
    /// otherwise as [`npv`](Self::npv).
    pub fn leg_npvs(
        &self,
        market: &MarketContext,
        pnl: Option<Currency>,
    ) -> Result<Records, PricingError> {
        use crate::instruments::Product;
        let AnyInstrument::CrossCurrency(swap) = self else {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "leg_npvs",
                product: self.product_name(),
            });
        };
        let npv_ccy = swap.currency();
        let pnl_ccy = pnl.unwrap_or(npv_ccy);
        self.priced(market, |_, view| {
            let collateral = collateral_currency_of(self, npv_ccy);
            let convert = |value: f64, from: Currency, to: Currency| -> Result<f64, PricingError> {
                if from == to {
                    return Ok(value);
                }
                Ok(value * market.fx_rate_today_under(CurrencyPair::new(from, to), collateral)?)
            };
            let mut columns: [Vec<f64>; 3] = Default::default();
            let (mut sides, mut ccys) = (Vec::new(), Vec::new());
            for (side, ccy, value, in_ccy) in swap.leg_values(view)? {
                sides.push(match side {
                    crate::cashflows::coupons::Direction::Pay => "pay".to_owned(),
                    crate::cashflows::coupons::Direction::Receive => "receive".to_owned(),
                });
                ccys.push(ccy.code().to_owned());
                columns[0].push(convert(value, in_ccy, ccy)?);
                columns[1].push(convert(value, in_ccy, npv_ccy)?);
                columns[2].push(convert(value, in_ccy, pnl_ccy)?);
            }
            let [local, npv, in_pnl] = columns;
            Ok(Records::new(vec![
                ("side", Column::Text(sides)),
                ("ccy", Column::Text(ccys)),
                ("npv_local", Column::Number(local)),
                ("npv_ccy", Column::Text(vec![npv_ccy.code().to_owned(); 2])),
                ("npv", Column::Number(npv)),
                ("pnl_ccy", Column::Text(vec![pnl_ccy.code().to_owned(); 2])),
                ("npv_pnl", Column::Number(in_pnl)),
            ]))
        })
    }
}

/// The currency an instrument's cash collateral is in: the collateral of its
/// declared discount key, or its own currency where the key names none — what
/// a book discounts a translation of its value under.
pub(crate) fn collateral_currency_of(
    instrument: &crate::instruments::AnyInstrument,
    own: Currency,
) -> Currency {
    use crate::market::context::PricingRiskFactors;
    instrument
        .risk_factors()
        .ok()
        .and_then(|factors| factors.discount.collateral_ccy()?.parse().ok())
        .unwrap_or(own)
}
