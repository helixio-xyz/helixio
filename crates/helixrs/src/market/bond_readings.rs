//! The bond readings a desk takes over an instrument and a market, spelled
//! and ordered as the Python `bonds` module spells them.
//!
//! Each verb here does three things, so the binding does none of them itself:
//! it takes the product its reading is about out of the [`AnyInstrument`],
//! refusing any other product with the typed error naming the verb; it lifts,
//! views and resolves the market through the same seam a valuation walks; and
//! it calls the view-level body — the `_with` form a caller holding a
//! resolved view uses directly. A Rust reader therefore writes
//! `callable_oas(&instrument, &market, 98.5)` where a Python reader writes
//! `bonds.callable_oas(instrument, market, 98.5)`.

use jiff::civil::Date;

use crate::instruments::bond_derivatives::BondOptionDiagnostics;
use crate::instruments::bonds::{
    CallYieldError, CouponDiscounting, FixedRateBond, YieldSolveError, forward_price_on_curves,
};
use crate::instruments::pik::Capitalisation;
use crate::instruments::{AnyInstrument, NotTheProduct};
use crate::market::context::{CollateralSpec, PricingError, RiskFactors};
use crate::market::frame::{Column, Records};
use crate::market::pricers::{
    LatticeMoments, callable_oas_with, clean_price_at_oas_with, fair_margin_with,
    money_market_clean_price_at_oas_with, money_market_oas_with, note_z_spread_with, z_spread_with,
};
use crate::market::store::MarketContext;
use crate::statics::calc_methods::{NoSingleBasis, YieldQuoteConvention};
use crate::statics::daycounts::DayCountFraction;
use crate::statics::securities::PriceBasis;

/// Why a bond reading — a spread, a margin, a yield, a price at a spread —
/// could not be taken.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum BondReadingError {
    /// The instrument is not the product the reading is about: a caller's
    /// input, naming the verb, the product it takes and the one given.
    Product(NotTheProduct),
    /// The market refused, or a solve did not bracket.
    Pricing(PricingError),
    /// The convention names no single compounding basis.
    Basis(NoSingleBasis),
    /// A redemption scenario's price could not be bracketed.
    Yield(YieldSolveError),
    /// The exercise entry has no curve-free yield, or lies in the past.
    CallYield(CallYieldError),
    /// The callable has no exercise entry on the date named.
    NoExerciseOn {
        /// The date asked for.
        date: Date,
    },
}

impl std::fmt::Display for BondReadingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BondReadingError::Product(e) => write!(f, "{e}"),
            BondReadingError::Pricing(e) => write!(f, "{e}"),
            BondReadingError::Basis(e) => write!(f, "{e}"),
            BondReadingError::Yield(e) => write!(f, "{e}"),
            BondReadingError::CallYield(e) => write!(f, "{e}"),
            BondReadingError::NoExerciseOn { date } => {
                write!(f, "the bond has no exercise date on {date}")
            }
        }
    }
}

impl std::error::Error for BondReadingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            BondReadingError::Product(e) => Some(e),
            BondReadingError::Pricing(e) => Some(e),
            BondReadingError::Basis(e) => Some(e),
            BondReadingError::Yield(e) => Some(e),
            BondReadingError::CallYield(e) => Some(e),
            BondReadingError::NoExerciseOn { .. } => None,
        }
    }
}

impl From<NotTheProduct> for BondReadingError {
    fn from(e: NotTheProduct) -> Self {
        BondReadingError::Product(e)
    }
}

impl From<PricingError> for BondReadingError {
    fn from(e: PricingError) -> Self {
        BondReadingError::Pricing(e)
    }
}

impl From<NoSingleBasis> for BondReadingError {
    fn from(e: NoSingleBasis) -> Self {
        BondReadingError::Basis(e)
    }
}

impl From<YieldSolveError> for BondReadingError {
    fn from(e: YieldSolveError) -> Self {
        BondReadingError::Yield(e)
    }
}

impl From<CallYieldError> for BondReadingError {
    fn from(e: CallYieldError) -> Self {
        BondReadingError::CallYield(e)
    }
}

/// The option-adjusted spread of a callable bond at `clean_price` against
/// `market`, solved passively. A callable loan is quoted per 100 of its
/// outstanding at the valuation, once drawn and untagged.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a
/// callable bond or loan; otherwise as [`callable_oas_with`].
pub fn callable_oas(
    instrument: &AnyInstrument,
    market: &MarketContext,
    clean_price: f64,
) -> Result<f64, BondReadingError> {
    if let AnyInstrument::CallableMoneyMarket(loan) = instrument {
        return Ok(instrument.priced(market, |_, view| {
            money_market_oas_with(loan, view, clean_price)
        })?);
    }
    let bond = instrument.callable("callable_oas")?;
    Ok(instrument.priced(market, |_, view| callable_oas_with(bond, view, clean_price))?)
}

/// The clean price of a callable bond at `oas` against `market`, or of a
/// callable loan per 100 of its outstanding.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a
/// callable bond or loan; otherwise as [`clean_price_at_oas_with`].
pub fn clean_price_at_oas(
    instrument: &AnyInstrument,
    market: &MarketContext,
    oas: f64,
) -> Result<f64, BondReadingError> {
    if let AnyInstrument::CallableMoneyMarket(loan) = instrument {
        return Ok(instrument.priced(market, |_, view| {
            money_market_clean_price_at_oas_with(loan, view, oas)
        })?);
    }
    let bond = instrument.callable("clean_price_at_oas")?;
    Ok(instrument.priced(market, |_, view| clean_price_at_oas_with(bond, view, oas))?)
}

/// The callable's price and its first two sensitivities to a parallel
/// continuous shift of the discounting at `oas`, from one lattice pass.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a
/// callable bond; otherwise as the callable's own reading.
pub fn effective_risk(
    instrument: &AnyInstrument,
    market: &MarketContext,
    oas: f64,
) -> Result<LatticeMoments, BondReadingError> {
    Ok(instrument
        .callable("effective_risk")?
        .effective_risk(market, oas)?)
}

/// The yield to the exercise entry on `date` at `dirty_price`, under the
/// basis `convention` resolves to on the bond's frequency, re-based on
/// `day_count` where one is given.
///
/// # Errors
/// [`BondReadingError`]: not a callable, no entry on `date`, no single basis,
/// or a make-whole, past or unbracketable scenario.
pub fn yield_to_call(
    instrument: &AnyInstrument,
    dirty_price: f64,
    date: Date,
    settlement: Date,
    convention: YieldQuoteConvention,
    day_count: Option<DayCountFraction>,
) -> Result<f64, BondReadingError> {
    let bond = instrument.callable("yield_to_call")?;
    let entry = bond
        .schedule
        .iter()
        .find(|c| c.date == date)
        .ok_or(BondReadingError::NoExerciseOn { date })?;
    let basis = convention.basis_on(bond.bond.frequency, day_count)?;
    Ok(bond.yield_to_call(dirty_price, entry, settlement, basis)?)
}

/// The lowest yield over the maturity scenario and every exercise after
/// `settlement`, with the date attaining it.
///
/// # Errors
/// [`BondReadingError`]: not a callable, no single basis, or an unbracketable
/// scenario.
pub fn yield_to_worst(
    instrument: &AnyInstrument,
    dirty_price: f64,
    settlement: Date,
    convention: YieldQuoteConvention,
    day_count: Option<DayCountFraction>,
) -> Result<(Date, f64), BondReadingError> {
    let bond = instrument.callable("yield_to_worst")?;
    let basis = convention.basis_on(bond.bond.frequency, day_count)?;
    Ok(bond.yield_to_worst(dirty_price, settlement, basis)?)
}

/// The yield of the redemption-at-par-on-maturity scenario at `dirty_price`.
///
/// # Errors
/// [`BondReadingError`]: not a callable, no single basis, or an unbracketable
/// price.
pub fn yield_to_maturity_scenario(
    instrument: &AnyInstrument,
    dirty_price: f64,
    settlement: Date,
    convention: YieldQuoteConvention,
    day_count: Option<DayCountFraction>,
) -> Result<f64, BondReadingError> {
    let bond = instrument.callable("yield_to_maturity_scenario")?;
    let basis = convention.basis_on(bond.bond.frequency, day_count)?;
    Ok(bond.yield_to_maturity_scenario(dirty_price, settlement, basis)?)
}

/// A floating-rate note's discount margin at `quoted_clean` against `market`.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a
/// floating-rate note; otherwise as the note's own solve.
pub fn frn_discount_margin(
    instrument: &AnyInstrument,
    market: &MarketContext,
    quoted_clean: f64,
) -> Result<f64, BondReadingError> {
    let note = instrument.floating_rate_note("discount_margin")?;
    Ok(instrument.priced(market, |_, view| {
        note.discount_margin_with(view, quoted_clean)
    })?)
}

/// A floating-rate note's simple margin at `quoted_clean` on `settlement`:
/// the closed form, no curve and no solve.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a
/// floating-rate note.
pub fn frn_simple_margin(
    instrument: &AnyInstrument,
    quoted_clean: f64,
    settlement: Date,
) -> Result<f64, BondReadingError> {
    Ok(instrument
        .floating_rate_note("simple_margin")?
        .simple_margin(quoted_clean, settlement))
}

/// A floating-rate note's spread duration against `market`.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a
/// floating-rate note; otherwise as the note's own reading.
pub fn frn_spread_duration(
    instrument: &AnyInstrument,
    market: &MarketContext,
) -> Result<f64, BondReadingError> {
    let note = instrument.floating_rate_note("spread_duration")?;
    Ok(instrument.priced(market, |_, view| note.spread_duration_with(view))?)
}

/// A structured note's dirty price per 100 against `market`.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a
/// structured note; otherwise as the note's valuation.
pub fn note_dirty_price(
    instrument: &AnyInstrument,
    market: &MarketContext,
) -> Result<f64, BondReadingError> {
    let note = instrument.structured_note("note_dirty_price")?;
    Ok(instrument.priced(market, |_, view| note.dirty_price_with(view))?)
}

/// A structured note's z-spread at `dirty_price` against `market`.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a
/// structured note; otherwise as [`note_z_spread_with`].
pub fn note_z_spread(
    instrument: &AnyInstrument,
    market: &MarketContext,
    dirty_price: f64,
) -> Result<f64, BondReadingError> {
    let note = instrument.structured_note("note_z_spread")?;
    Ok(instrument.priced(market, |_, view| {
        note_z_spread_with(note, view, dirty_price)
    })?)
}

/// Named observations for bond TRS payments after `from` through `to`.
///
/// # Errors
/// Refuses other products or a backward interval.
pub fn trs_settlement_fixings(
    instrument: &AnyInstrument,
    from: Date,
    to: Date,
) -> Result<Vec<(String, Date)>, BondReadingError> {
    let swap = instrument.bond_total_return_swap("trs_settlement_fixings")?;
    if to < from {
        return Err(PricingError::MalformedDeclaration {
            product: "BondTotalReturnSwap",
            detail: "settlement end precedes start".to_owned(),
        }
        .into());
    }
    Ok(swap.settlement_fixings(from, to))
}

/// Access a bond TRS for its contractual funding amounts.
///
/// # Errors
/// Returns a product error for any other instrument.
pub fn trs_funding(
    instrument: &AnyInstrument,
) -> Result<&crate::BondTotalReturnSwap, BondReadingError> {
    Ok(instrument.bond_total_return_swap("trs_funding")?)
}

/// A bond total return swap's fair funding margin against `market`.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a
/// bond total return swap; otherwise as [`fair_margin_with`].
pub fn trs_fair_margin(
    instrument: &AnyInstrument,
    market: &MarketContext,
) -> Result<f64, BondReadingError> {
    let swap = instrument.bond_total_return_swap("fair_margin")?;
    Ok(instrument.priced(market, |_, view| fair_margin_with(swap, view))?)
}

// Use the same rolled far date as NPV and cash flow records.
fn repo_at<'a>(
    instrument: &'a AnyInstrument,
    market: &MarketContext,
    entry_point: &'static str,
) -> Result<std::borrow::Cow<'a, crate::Repo>, BondReadingError> {
    if let AnyInstrument::OpenRepo(open) = instrument {
        let date = market.as_of().ok_or(PricingError::Undated)?;
        return Ok(std::borrow::Cow::Owned(open.dated(date)?));
    }
    Ok(std::borrow::Cow::Borrowed(instrument.repo(entry_point)?))
}

/// One row per allocated security, in booking order and funding currency.
/// After repayment the basket is released and the table is empty.
///
/// # Errors
/// Requires a tri-party repo and the market inputs for its margin.
pub fn tri_party_allocation(
    instrument: &AnyInstrument,
    market: &MarketContext,
) -> Result<Records, BondReadingError> {
    let AnyInstrument::TriPartyRepo(tri) = instrument else {
        return Err(NotTheProduct {
            entry_point: "tri_party_allocation",
            wanted: "TriPartyRepo",
            product: instrument.product_name(),
        }
        .into());
    };
    let mut maturity = Vec::new();
    let mut nominal = Vec::new();
    let mut prices = Vec::new();
    let mut haircuts = Vec::new();
    let mut gross = Vec::new();
    let mut eligible = Vec::new();
    tri.margin_with_allocation(market, |held, dirty, worth, net| {
        maturity.push(Some(held.bond.maturity()));
        nominal.push(held.face);
        prices.push(dirty);
        haircuts.push(held.haircut);
        gross.push(worth);
        eligible.push(net);
    })?;
    Ok(Records::new(vec![
        (
            "currency",
            Column::Text(vec![tri.cash_leg.terms.currency.to_string(); nominal.len()]),
        ),
        ("maturity", Column::Date(maturity)),
        ("nominal", Column::Number(nominal)),
        ("dirty_price", Column::Number(prices)),
        ("haircut", Column::Number(haircuts)),
        ("collateral_value", Column::Number(gross)),
        ("eligible_value", Column::Number(eligible)),
    ]))
}

/// A repo's margin position against `market`: exposure, collateral value on
/// the margin basis, what the margin ratio requires, the excess, and the
/// haircut. The collateral is priced off its curves, or at `price` per 100
/// when the desk marks it from a screen.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a repo;
/// otherwise the market's refusal.
pub fn repo_margin(
    instrument: &AnyInstrument,
    market: &MarketContext,
    price: Option<f64>,
) -> Result<crate::instruments::repo::RepoMargin, BondReadingError> {
    if let AnyInstrument::TriPartyRepo(tri) = instrument {
        if price.is_some() {
            return Err(BondReadingError::Pricing(
                PricingError::UnsupportedForProduct {
                    entry_point: "repo_margin at one price on a tri-party basket",
                    product: "TriPartyRepo",
                },
            ));
        }
        return Ok(tri.margin(market)?);
    }
    let repo = match instrument {
        AnyInstrument::SecuritiesLoan(loan) if loan.collateral == crate::LoanCollateral::Cash => {
            std::borrow::Cow::Borrowed(&loan.loan)
        }
        _ => repo_at(instrument, market, "repo_margin")?,
    };
    Ok(match price {
        Some(price) => repo.margin_at(market, price)?,
        None => repo.margin(market)?,
    })
}

/// Cash variation margin in funding currency. Positive balances are held by the desk.
#[derive(Clone, Copy, Debug, Default)]
pub struct RepoVariationMargin {
    /// Settled cash held less cash posted.
    pub balance: f64,
    /// Signed transfers agreed but still unsettled.
    pub pending: f64,
    /// Symmetric unsecured allowance.
    pub threshold: f64,
    /// Smallest absolute transfer while live.
    pub minimum_transfer: f64,
}

/// A cash call from the desk's perspective, in funding currency.
#[derive(Clone, Copy, Debug)]
pub struct RepoMarginCall {
    /// Desired signed cash balance after the threshold.
    pub target: f64,
    /// Additional cash to receive (positive) or post (negative).
    pub transfer: f64,
    /// Balance assuming all pending and new transfers settle.
    pub projected_balance: f64,
    /// Signed shortfall after assumed settlement, before threshold relief.
    pub residual: f64,
}

/// Compute a two-way cash margin call. A settled repo returns all cash
/// irrespective of threshold and minimum transfer. No cash is booked here.
///
/// # Errors
/// Invalid balances, terms or quote, or a failed margin reading.
pub fn repo_margin_call(
    instrument: &AnyInstrument,
    market: &MarketContext,
    price: Option<f64>,
    vm: RepoVariationMargin,
) -> Result<RepoMarginCall, BondReadingError> {
    let invalid = |detail: &str| PricingError::MalformedDeclaration {
        product: "Repo",
        detail: detail.to_owned(),
    };
    if !vm.balance.is_finite()
        || !vm.pending.is_finite()
        || !vm.threshold.is_finite()
        || vm.threshold < 0.0
        || !vm.minimum_transfer.is_finite()
        || vm.minimum_transfer < 0.0
        || price.is_some_and(|p| !p.is_finite() || p < 0.0)
    {
        return Err(invalid(
            "finite amounts and nonnegative threshold, minimum transfer and price required",
        )
        .into());
    }
    let date = market.as_of().ok_or(PricingError::Undated)?;
    let (repo, open) = match instrument {
        AnyInstrument::OpenRepo(open) => (&open.repo, true),
        AnyInstrument::TriPartyRepo(tri) => (&tri.cash_leg, false),
        AnyInstrument::SecuritiesLoan(loan) if loan.collateral == crate::LoanCollateral::Cash => {
            (&loan.loan, false)
        }
        _ => (instrument.repo("repo_margin_call")?, false),
    };
    let live = date >= repo.terms.start && (open || date < repo.terms.end);
    let gap = if live {
        -repo.sign() * repo_margin(instrument, market, price)?.excess
    } else {
        0.0
    };
    let target = gap.signum() * (gap.abs() - vm.threshold).max(0.0);
    let committed = vm.balance + vm.pending;
    let delta = target - committed;
    if !gap.is_finite() || !delta.is_finite() {
        return Err(invalid("non-finite margin call").into());
    }
    let transfer = if live && delta.abs() < vm.minimum_transfer {
        0.0
    } else {
        delta
    };
    let projected_balance = if transfer == 0.0 { committed } else { target };
    Ok(RepoMarginCall {
        target,
        transfer,
        projected_balance,
        residual: gap - projected_balance,
    })
}

/// A repo's value with its collateral: the cash leg plus the bond received,
/// less the bond returned at its repo forward, less — classic — the coupons
/// manufactured back.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a repo;
/// otherwise the market's refusal.
pub fn package_value(
    instrument: &AnyInstrument,
    market: &MarketContext,
) -> Result<f64, BondReadingError> {
    Ok(repo_at(instrument, market, "package_value")?.package_value(market)?)
}

/// Fixed decimal rate that zeros a repo's full package on or before opening.
///
/// # Errors
/// For a non-repo or any error from [`crate::Repo::package_par_rate`].
pub fn package_par_rate(
    instrument: &AnyInstrument,
    market: &MarketContext,
) -> Result<f64, BondReadingError> {
    Ok(repo_at(instrument, market, "package_par_rate")?.package_par_rate(market)?)
}

/// A payment-in-kind bond's capitalisations as a table: `date`, `rate`,
/// `year_fraction`, `face_before`, `face_after` and `amount`, one row per
/// capitalisation in order.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a
/// payment-in-kind bond.
pub fn pik_capitalisations(instrument: &AnyInstrument) -> Result<Records, BondReadingError> {
    let rows = instrument
        .payment_in_kind("capitalisations")?
        .capitalisations();
    Ok(Records::new(vec![
        (
            "date",
            Column::Date(rows.iter().map(|c| Some(c.date)).collect()),
        ),
        (
            "rate",
            Column::Number(rows.iter().map(|c| c.rate).collect()),
        ),
        (
            "year_fraction",
            Column::Number(rows.iter().map(|c| c.year_fraction).collect()),
        ),
        (
            "face_before",
            Column::Number(rows.iter().map(|c| c.face_before).collect()),
        ),
        (
            "face_after",
            Column::Number(rows.iter().map(|c| c.face_after).collect()),
        ),
        (
            "amount",
            Column::Number(rows.iter().map(Capitalisation::amount).collect()),
        ),
    ]))
}

/// A payment-in-kind bond's face on `date`: the par face grown by every
/// capitalisation on or before it.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a
/// payment-in-kind bond.
pub fn pik_accreted_face(instrument: &AnyInstrument, date: Date) -> Result<f64, BondReadingError> {
    Ok(instrument
        .payment_in_kind("accreted_face")?
        .current_face(date))
}

/// The date a payment-in-kind bond traded on `trade_date` settles on: its
/// settlement lag walked from it, never before issue.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a
/// payment-in-kind bond.
pub fn settlement_date(
    instrument: &AnyInstrument,
    trade_date: Date,
) -> Result<Date, BondReadingError> {
    Ok(instrument
        .payment_in_kind("settlement_date")?
        .settlement_date(trade_date))
}

/// A payment-in-kind bond's redemption per 100 of par face.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a
/// payment-in-kind bond.
pub fn pik_accreted_redemption(instrument: &AnyInstrument) -> Result<f64, BondReadingError> {
    Ok(instrument
        .payment_in_kind("accreted_redemption")?
        .redemption_per_100())
}

/// A bond option's pricing diagnostics against `market`, under the yield-vol
/// engine.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a
/// bond option, or one priced on the Hull-White engine, which has no such
/// decomposition; otherwise as the option's valuation.
pub fn bond_option_diagnostics(
    instrument: &AnyInstrument,
    market: &MarketContext,
) -> Result<BondOptionDiagnostics, BondReadingError> {
    let option = instrument.bond_option("bond_option_diagnostics")?;
    let (_value, diagnostics) =
        instrument.priced(market, |_, view| option.npv_with_diagnostics(view))?;
    Ok(diagnostics)
}

/// The quantities an option on a bond future is priced from, per 100 — the
/// quoted futures price, the vol and its convention, the time, the discount
/// factor, the European value, the early-exercise premium and the critical
/// futures price where Barone-Adesi–Whaley applies.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a bond future
/// option; [`BondReadingError::Pricing`] from the market or the model.
pub fn bond_future_option_diagnostics(
    instrument: &AnyInstrument,
    market: &MarketContext,
) -> Result<crate::instruments::bond_derivatives::BondFutureOptionDiagnostics, BondReadingError> {
    let option = instrument.bond_future_option("bond_future_option_diagnostics")?;
    let (_value, diagnostics) =
        instrument.priced(market, |_, view| option.npv_with_diagnostics(view))?;
    Ok(diagnostics)
}

/// The quotes a zero is traded on, and the price behind them. Every yield is
/// a decimal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ZeroCouponQuotes {
    /// The price per unit of face.
    pub unit_price: f64,
    /// The bank-discount yield the zero was booked at.
    pub discount_yield: f64,
    /// The simple money-market yield on the zero's own day count.
    pub money_market_yield: f64,
    /// The semi-annually compounded bond-equivalent yield.
    pub bond_equivalent_yield: f64,
    /// The yield the zero's own market prints, under the convention its
    /// registered calculation method carries.
    pub quoted_yield: f64,
}

/// A zero's quotes: price, discount yield, money-market yield,
/// bond-equivalent yield and the yield its market quotes.
///
/// # Errors
/// [`BondReadingError::Product`] for an instrument that is not a
/// zero.
pub fn zero_coupon_quotes(
    instrument: &AnyInstrument,
) -> Result<ZeroCouponQuotes, BondReadingError> {
    let zero = instrument.zero_coupon_bond("zero_coupon_quotes")?;
    Ok(ZeroCouponQuotes {
        unit_price: zero.price(),
        discount_yield: zero.discount_yield,
        money_market_yield: zero.money_market_yield(),
        bond_equivalent_yield: zero.bond_equivalent_yield(),
        quoted_yield: zero.quoted_yield(),
    })
}

/// The curves a fixed-rate bond reads for a spread measure: its currency's
/// discount, overlaid by the security spread under `security_spread` where
/// one is named, or financed on the repo curve under `repo_key`.
fn resolved_bond_view<T>(
    bond: &FixedRateBond,
    market: &MarketContext,
    security_spread: Option<&str>,
    repo_key: Option<&str>,
    read: impl FnOnce(&crate::market::context::PricingView<'_, f64>) -> Result<T, PricingError>,
) -> Result<T, PricingError> {
    let collateral = CollateralSpec::Currency(bond.currency);
    let mut factors = RiskFactors::discounted_by(&collateral);
    if let Some(key) = security_spread {
        factors = factors.spread_by(key);
    }
    if let Some(key) = repo_key {
        factors = factors.financed_on(key);
    }
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let resolved = view.resolve(&factors)?;
    read(&resolved)
}

/// A fixed-rate bond's z-spread at `price` (clean or dirty by `basis`) over
/// its currency's discount curve on `market`, overlaid by the security spread
/// under `security_spread` where one is named.
///
/// # Errors
/// [`BondReadingError::Pricing`] where the market lacks the curve, or the price cannot be
/// bracketed.
pub fn z_spread(
    bond: &FixedRateBond,
    market: &MarketContext,
    price: f64,
    basis: PriceBasis,
    security_spread: Option<&str>,
) -> Result<f64, BondReadingError> {
    Ok(resolved_bond_view(
        bond,
        market,
        security_spread,
        None,
        |view| z_spread_with(bond, view, price, basis),
    )?)
}

/// A fixed-rate bond's forward price on `forward_date` against `market`,
/// clean or dirty by `basis`, carried on the repo curve under `repo_key` or
/// on the discount curve itself.
///
/// # Errors
/// [`BondReadingError::Pricing`] where the market lacks the curve or the date lies off it.
pub fn forward_price(
    bond: &FixedRateBond,
    market: &MarketContext,
    forward_date: Date,
    basis: PriceBasis,
    repo_key: Option<&str>,
) -> Result<f64, BondReadingError> {
    forward_price_with_coupon_discounting(
        bond,
        market,
        forward_date,
        basis,
        repo_key,
        CouponDiscounting::Repo,
    )
}

/// Like [`forward_price`], choosing repo or CSA for interim coupon income.
///
/// # Errors
/// Returns [`BondReadingError`] if the required curves cannot be resolved or queried.
pub fn forward_price_with_coupon_discounting(
    bond: &FixedRateBond,
    market: &MarketContext,
    forward_date: Date,
    basis: PriceBasis,
    repo_key: Option<&str>,
    coupon_discounting: CouponDiscounting,
) -> Result<f64, BondReadingError> {
    Ok(resolved_bond_view(bond, market, None, repo_key, |view| {
        let carry = view.repo.as_ref().unwrap_or(&view.disc);
        Ok(forward_price_on_curves(
            bond,
            forward_date,
            &view.disc,
            carry,
            basis,
            coupon_discounting,
        )?)
    })?)
}
