//! Street quote conventions for inflation-linked bonds.
//!
//! A linker is *priced* by scaling its real flows by the index at a plainly
//! lagged date. It is *quoted* by a rule its market publishes, and the two are
//! not the same rule — the same split a nominal bond already has between
//! curve-space and yield-space. Nothing here changes what a linker is worth;
//! it changes what number the market puts on it.
//!
//! Most of that number is arithmetic this crate already has. TIPS, Canadian
//! RRBs and UK gilts at the three-month lag all quote a **real yield on the
//! real flows**, and [`InflationLinkedBond::real`] is exactly that bond — so
//! their quotes are [`dirty_price`](super::dirty_price) on the real twin at a
//! street basis, and no second implementation of the price/yield relationship
//! appears here. What those three markets genuinely need is the two pieces
//! below: a reference-index observation and a rounding chain.
//!
//! Three markets are more than that, and each says so: UK gilts at the
//! eight-month lag leave real space for money space, Brazilian NTN-Bs discount
//! on BUS/252 against a VNA, and Australian capital-indexed bonds carry a
//! quarterly `Kt` recursion.

use crate::core::vocabulary::impl_vocabulary;
use jiff::civil::Date;

use crate::curves::inflation::InflationCurve;
use crate::instruments::bonds::InflationLinkedBond;
use crate::statics::calc_methods::LinkerConvention;

/// How a market reads the index inside the lagged month.
///
/// The pricing path does not use this — see
/// [`InflationLinkedBond::lagged`](super::InflationLinkedBond::lagged), which
/// is the observation a linker's *flows* are scaled by. This is the observation
/// its *quote* is expressed in, and the two may legitimately disagree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MonthObservation {
    /// Flat within the month: `Ref(d) = I(m − lag)`. The UK eight-month-lag
    /// generation, whose reference index is a single published figure per
    /// dividend rather than a daily series.
    Flat,
    /// Daily-interpolated between the lagged month and the next:
    /// `Ref(d) = I(m − lag) + (day − 1)/D · (I(m − lag + 1) − I(m − lag))`,
    /// with `D` the days in `d`'s own month. The TIPS rule, followed by the
    /// RRB and the UK three-month generation.
    DailyInterpolated,
}

impl_vocabulary! {
    MonthObservation, "month observation";
    Flat              => "flat";
    DailyInterpolated => "daily", ["daily_interpolated", "interpolated"];
}

/// One rounding step in a market's published chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RoundingStep {
    /// Truncate to `trunc` places, then round to `round` — the TIPS order,
    /// which is not the same as rounding once and matters in the fifth
    /// decimal.
    TruncThenRound {
        /// Decimal places to truncate to first.
        trunc: i32,
        /// Decimal places to round to after.
        round: i32,
    },
    /// Round to the carried number of decimal places.
    Round(i32),
}

impl RoundingStep {
    /// `x` under this step.
    #[must_use]
    pub fn apply(self, x: f64) -> f64 {
        match self {
            RoundingStep::TruncThenRound { trunc, round } => round_dp(trunc_dp(x, trunc), round),
            RoundingStep::Round(dp) => round_dp(x, dp),
        }
    }
}

/// What a market does to its reference index and to the ratio built from it.
///
/// Carried as data rather than written out per convention: five markets whose
/// chains differ in two integers is where a transcription error hides, and the
/// chain is precisely the part that decides whether the answer matches the
/// screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct RoundingChain {
    /// Applied to the reference index, before the ratio is taken.
    pub reference: Option<RoundingStep>,
    /// Applied to the ratio.
    pub ratio: Option<RoundingStep>,
}

impl RoundingChain {
    /// No rounding at either step — the UK eight-month generation.
    #[must_use]
    pub fn none() -> Self {
        RoundingChain::default()
    }
}

/// Truncate `x` toward zero at `dp` decimal places.
#[must_use]
pub fn trunc_dp(x: f64, dp: i32) -> f64 {
    let scale = 10f64.powi(dp);
    (x * scale).trunc() / scale
}

/// Round `x` to the nearest value at `dp` decimal places.
#[must_use]
pub fn round_dp(x: f64, dp: i32) -> f64 {
    let scale = 10f64.powi(dp);
    (x * scale).round() / scale
}

/// The observation and rounding chain a market's street quote reads by.
///
/// `lag_months` is read because the UK convention names two generations: the
/// three-month lag quotes a daily-interpolated real index like a TIPS, and the
/// eight-month lag reads a flat monthly figure and quotes money. The lag is
/// what tells them apart, as it does on the screen.
#[must_use]
pub fn street_rule(
    convention: LinkerConvention,
    lag_months: u32,
) -> (MonthObservation, RoundingChain) {
    match convention {
        // Truncate to 6 and round to 5, at both steps.
        LinkerConvention::UsTipsReal => (
            MonthObservation::DailyInterpolated,
            RoundingChain {
                reference: Some(RoundingStep::TruncThenRound { trunc: 6, round: 5 }),
                ratio: Some(RoundingStep::TruncThenRound { trunc: 6, round: 5 }),
            },
        ),
        // The TIPS mechanics without the truncation: the ratio rounds to 5.
        LinkerConvention::CanadianRrb => (
            MonthObservation::DailyInterpolated,
            RoundingChain {
                reference: None,
                ratio: Some(RoundingStep::Round(5)),
            },
        ),
        LinkerConvention::UkDmo => {
            if lag_months >= 8 {
                (MonthObservation::Flat, RoundingChain::none())
            } else {
                (
                    MonthObservation::DailyInterpolated,
                    RoundingChain {
                        reference: Some(RoundingStep::Round(5)),
                        ratio: Some(RoundingStep::Round(5)),
                    },
                )
            }
        }
        // Both carry their ratio through their own scaling rather than this
        // chain — see `street_index_ratio`.
        LinkerConvention::AnbimaBus252 | LinkerConvention::AustralianKt => {
            (MonthObservation::DailyInterpolated, RoundingChain::none())
        }
    }
}

/// The first of the month `lag` months before `date`.
pub(crate) fn lagged_month_start(date: Date, lag: u32) -> Date {
    Date::new(date.year(), date.month(), 1)
        .expect("the first of a month is a valid date")
        .checked_sub(jiff::Span::new().months(lag))
        .expect("a bond's dates stay within the calendar")
}

/// Days in `date`'s own month — the denominator of the daily interpolation.
pub(crate) fn days_in_month(date: Date) -> f64 {
    f64::from(date.days_in_month())
}

/// The level of `index` at `date` where no print is held: the curve's, once
/// the store's own refusal has passed. A print the index published but the
/// store lacks is refused by name, not read off the curve.
fn curve_level_unheld<C: InflationCurve<f64> + ?Sized>(
    index: &str,
    date: Date,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
) -> Result<f64, crate::curves::discount::CurveError> {
    fixings
        .refuse_unheld(index, date, curve.base_date())
        .map_err(|e| crate::curves::discount::CurveError::MarketData(Box::new(e)))?;
    curve.index_level(date)
}

/// One monthly index point: a published fixing where there is one, the curve
/// otherwise, refused where the index printed a month the store lacks.
fn month_point<C: InflationCurve<f64> + ?Sized>(
    index: &str,
    month_start: Date,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
) -> Result<f64, crate::curves::discount::CurveError> {
    if let Some(published) = fixings.try_fixing(index, month_start) {
        return Ok(published);
    }
    curve_level_unheld(index, month_start, fixings, curve)
}

/// The **street** reference index at `date`.
///
/// Distinct from the pricing observation on purpose. The pricing path reads
/// `I(lagged(t))` and scales the flow by it; this reads the market's own
/// reference series, which for most linkers advances daily inside the month
/// even though the underlying index is published monthly.
///
/// # Errors
/// [`CurveError`](crate::curves::discount::CurveError) from the curve queries.
pub fn reference_index<C: InflationCurve<f64> + ?Sized>(
    bond: &InflationLinkedBond,
    date: Date,
    observation: MonthObservation,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
) -> Result<f64, crate::curves::discount::CurveError> {
    let m0 = lagged_month_start(date, bond.lag_months);
    let i0 = month_point(&bond.index, m0, fixings, curve)?;
    match observation {
        MonthObservation::Flat => Ok(i0),
        MonthObservation::DailyInterpolated => {
            let m1 = lagged_month_start(date, bond.lag_months.saturating_sub(1));
            let i1 = month_point(&bond.index, m1, fixings, curve)?;
            let weight = f64::from(date.day() - 1) / days_in_month(date);
            Ok(i0 + weight * (i1 - i0))
        }
    }
}

/// The **street** index ratio at `date`, by the bond's own market convention.
///
/// The quoted counterpart to
/// [`InflationLinkedBond::index_ratio`](crate::market::pricers), which is what
/// the pricing path scales flows by. The two read different observations and
/// apply different rounding, and neither is an approximation of the other.
///
/// # Errors
/// [`CurveError`](crate::curves::discount::CurveError) from the curve queries.
pub fn street_index_ratio<C: InflationCurve<f64> + ?Sized>(
    bond: &InflationLinkedBond,
    convention: LinkerConvention,
    date: Date,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
) -> Result<f64, crate::curves::discount::CurveError> {
    let (observation, chain) = street_rule(convention, bond.lag_months);
    let reference = reference_index(bond, date, observation, fixings, curve)?;
    let reference = chain.reference.map_or(reference, |s| s.apply(reference));
    let ratio = reference / bond.base_index;
    Ok(chain.ratio.map_or(ratio, |s| s.apply(ratio)))
}

// --- the real-yield markets ---------------------------------------------------
//
// TIPS, Canadian RRBs and UK gilts at the three-month lag all quote a real
// yield on the real flows. That is the crate's own price/yield body applied to
// `bond.real`, so what follows is dispatch and refusal — the arithmetic is
// already written, once, in the parent module.

/// A street quote asked of a market that does not serve it, or that could not
/// be produced.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum LinkerQuoteError {
    /// The bond's convention is outside the family this entry point serves.
    WrongFamily {
        /// The convention the bond carries.
        convention: LinkerConvention,
        /// The family the entry point serves, for the message.
        family: &'static str,
    },
    /// The quote could not be inverted to a yield.
    Solve(super::YieldSolveError),
    /// A curve or index query failed.
    Curve(crate::curves::discount::CurveError),
    /// The real twin pays principal down: the sovereign street conventions
    /// quote a bullet by construction and have no form for an amortiser.
    AmortisingRealTwin,
}

impl std::fmt::Display for LinkerQuoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LinkerQuoteError::WrongFamily { convention, family } => write!(
                f,
                "the {} convention does not quote {family}",
                convention.label()
            ),
            LinkerQuoteError::Solve(e) => write!(f, "{e}"),
            LinkerQuoteError::Curve(e) => write!(f, "{e}"),
            LinkerQuoteError::AmortisingRealTwin => write!(
                f,
                "a street quote is a bullet convention, and this linker's real twin is amortising; \
                 value it with npv"
            ),
        }
    }
}

impl std::error::Error for LinkerQuoteError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Solve(error) => Some(error),
            Self::Curve(error) => Some(error),
            _ => None,
        }
    }
}

impl LinkerQuoteError {
    /// Whether the quote could not be inverted to a yield. Exhaustive.
    #[must_use]
    pub fn is_unsolved(&self) -> bool {
        match self {
            LinkerQuoteError::Solve(_) => true,
            LinkerQuoteError::WrongFamily { .. }
            | LinkerQuoteError::Curve(_)
            | LinkerQuoteError::AmortisingRealTwin => false,
        }
    }
}

impl From<super::YieldSolveError> for LinkerQuoteError {
    fn from(e: super::YieldSolveError) -> Self {
        LinkerQuoteError::Solve(e)
    }
}

impl From<crate::curves::discount::CurveError> for LinkerQuoteError {
    fn from(e: crate::curves::discount::CurveError) -> Self {
        LinkerQuoteError::Curve(e)
    }
}

/// The markets whose street quote is a real yield on the real flows.
const REAL_YIELD_FAMILY: &str = "a real yield (TIPS / RRB / UK three-month)";

/// Whether `convention` quotes a real yield, given the bond's lag.
///
/// The UK is in this family at the three-month lag and not at eight, where it
/// quotes money instead — the lag is what tells the two generations apart.
#[must_use]
pub fn quotes_real_yield(convention: LinkerConvention, lag_months: u32) -> bool {
    match convention {
        LinkerConvention::UsTipsReal | LinkerConvention::CanadianRrb => true,
        LinkerConvention::UkDmo => lag_months < 8,
        LinkerConvention::AnbimaBus252 | LinkerConvention::AustralianKt => false,
    }
}

fn require_real_yield(
    convention: LinkerConvention,
    lag_months: u32,
) -> Result<(), LinkerQuoteError> {
    if quotes_real_yield(convention, lag_months) {
        Ok(())
    } else {
        Err(LinkerQuoteError::WrongFamily {
            convention,
            family: REAL_YIELD_FAMILY,
        })
    }
}

/// The street basis a real yield is quoted on: semiannual for every market in
/// this family.
#[must_use]
pub fn real_yield_basis() -> crate::statics::conventions::YieldBasis {
    crate::statics::conventions::YieldBasis::compounded_at(2.0)
}

/// The real **dirty** price per 100 at a street real yield.
///
/// The crate's own [`dirty_price`](super::dirty_price) on the bond's real twin,
/// at the family's semiannual basis. Not a reimplementation of the price/yield
/// relationship — the same one every nominal bond uses, handed different flows.
///
/// # Errors
/// [`LinkerQuoteError::WrongFamily`] for a market outside this family.
fn real_dirty_price_of(
    bond: &InflationLinkedBond,
    convention: LinkerConvention,
    real_yield: f64,
    settlement: Date,
) -> Result<f64, LinkerQuoteError> {
    require_real_yield(convention, bond.lag_months)?;
    Ok(super::dirty_price(
        &bond.real,
        real_yield,
        settlement,
        real_yield_basis(),
    ))
}

/// The real **clean** price per 100: the real dirty price less the real twin's
/// accrued. Accrued is in real terms too, so nothing indexes here.
///
/// # Errors
/// As `real_dirty_price_of`.
fn real_clean_price_of(
    bond: &InflationLinkedBond,
    convention: LinkerConvention,
    real_yield: f64,
    settlement: Date,
) -> Result<f64, LinkerQuoteError> {
    Ok(
        real_dirty_price_of(bond, convention, real_yield, settlement)?
            - bond.real.accrued(settlement),
    )
}

/// The street real yield implied by a real **clean** quote — the inverse of
/// [`real_price_from_real_yield`] at the clean basis.
///
/// # Errors
/// [`LinkerQuoteError::WrongFamily`] for a market outside this family, and
/// [`LinkerQuoteError::Solve`] when no yield reproduces the quote.
pub fn real_yield_from_real_price(
    bond: &InflationLinkedBond,
    convention: LinkerConvention,
    real_clean: f64,
    settlement: Date,
) -> Result<f64, LinkerQuoteError> {
    require_real_yield(convention, bond.lag_months)?;
    let dirty = real_clean + bond.real.accrued(settlement);
    Ok(super::yield_from_dirty_price(
        &bond.real,
        dirty,
        settlement,
        real_yield_basis(),
    )?)
}

/// The real price at `real_yield` on the requested basis — one door for a
/// caller holding a parsed [`PriceBasis`](crate::statics::securities::PriceBasis)
/// rather than a branch over two signatures.
///
/// # Errors
/// [`LinkerQuoteError::WrongFamily`] for a market that does not quote a real
/// yield.
pub fn real_price_from_real_yield(
    bond: &InflationLinkedBond,
    convention: LinkerConvention,
    real_yield: f64,
    settlement: Date,
    basis: crate::statics::securities::PriceBasis,
) -> Result<f64, LinkerQuoteError> {
    match basis {
        crate::statics::securities::PriceBasis::Clean => {
            real_clean_price_of(bond, convention, real_yield, settlement)
        }
        crate::statics::securities::PriceBasis::Dirty => {
            real_dirty_price_of(bond, convention, real_yield, settlement)
        }
    }
}

// --- UK DMO at the eight-month lag: money space -------------------------------
//
// The one place a linker leaves real space. At three months a UK gilt quotes a
// real price like a TIPS; at eight it quotes a **money** price, because the
// reference index for a dividend is a single published figure known well before
// the dividend pays. Dividends whose index is already out are valued off it;
// later ones are projected at an assumed inflation rate, which the DMO fixes at
// 3% and may revise after consulting the market.

/// The DMO's standing inflation assumption for eight-month-lag money/real
/// arithmetic.
pub const DMO_ASSUMED_INFLATION: f64 = 0.03;

/// The DMO money yield implied by a real yield under assumed annual inflation
/// `pi`: `(1 + y/2) = (1 + ρ/2)·(1 + π)^{1/2}`.
///
/// At `pi = 0` this is the identity — the money and real yields coincide when
/// nothing is projected, which is the check the tests hang on.
#[must_use]
pub fn uk_money_yield_from_real_yield(real_yield: f64, assumed_inflation: f64) -> f64 {
    2.0 * ((1.0 + real_yield / 2.0) * (1.0 + assumed_inflation).sqrt() - 1.0)
}

/// The real yield implied by a DMO money yield — the inverse of
/// [`uk_money_yield_from_real_yield`].
#[must_use]
pub fn uk_real_yield_from_money_yield(money_yield: f64, assumed_inflation: f64) -> f64 {
    2.0 * ((1.0 + money_yield / 2.0) / (1.0 + assumed_inflation).sqrt() - 1.0)
}

/// Whole months from `from`'s month to `to`'s month.
fn months_between(from: Date, to: Date) -> i32 {
    // A month is 1..=12, so neither conversion can fail; the explicit form
    // keeps the pedantic cast lints quiet without an allow.
    let month = |d: Date| i32::from(d.month());
    i32::from(to.year() - from.year()) * 12 + month(to) - month(from)
}

/// The coupon period containing `settlement`, as `(start, end)`.
fn period_containing(schedule: &[Date], settlement: Date) -> Option<(Date, Date)> {
    schedule
        .windows(2)
        .find(|w| w[0] <= settlement && settlement < w[1])
        .map(|w| (w[0], w[1]))
}

/// The latest published monthly index print strictly before `settlement`'s
/// month, scanning back up to eighteen months of fixings and falling back to
/// the curve at the previous month start.
fn uk_latest_rpi<C: InflationCurve<f64> + ?Sized>(
    bond: &InflationLinkedBond,
    settlement: Date,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
) -> Result<(f64, Date), crate::curves::discount::CurveError> {
    for back in 1..=18u32 {
        let m = lagged_month_start(settlement, back);
        if let Some(fix) = fixings.try_fixing(&bond.index, m) {
            return Ok((fix, m));
        }
    }
    let m = lagged_month_start(settlement, 1);
    Ok((curve.index_level(m)?, m))
}

/// The DMO projection anchor `a = (RPI_L/RPI_B)·u^{2k/12}`: the latest
/// published RPI deflated back `k` months to the next dividend's defining
/// month, with `u = (1+π)^{−1/2}`.
fn uk_anchor<C: InflationCurve<f64> + ?Sized>(
    bond: &InflationLinkedBond,
    next_quasi: Date,
    settlement: Date,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
    u: f64,
) -> Result<f64, crate::curves::discount::CurveError> {
    let (rpi_latest, rpi_month) = uk_latest_rpi(bond, settlement, fixings, curve)?;
    let define = lagged_month_start(next_quasi, bond.lag_months);
    let k = f64::from(months_between(define, rpi_month));
    Ok((rpi_latest / bond.base_index) * u.powf(2.0 * k / 12.0))
}

/// The yield-independent inputs to the DMO case formula.
///
/// Snapshotted once so a solve over the real yield is pure arithmetic — the
/// same shape the OAS and discount-margin solves use, and for the same reason:
/// the geometry, the RPI scans and the dividends do not move with the trial
/// yield.
#[derive(Clone, Copy, Debug)]
struct UkDmoSnapshot {
    r_over_s: f64,
    n: usize,
    u: f64,
    u_pow_ros: f64,
    a: f64,
    c: f64,
    d1: f64,
    d2: f64,
    redemption: f64,
}

fn uk_dmo_snapshot<C: InflationCurve<f64> + ?Sized>(
    bond: &InflationLinkedBond,
    settlement: Date,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
    pi: f64,
) -> Result<Option<UkDmoSnapshot>, crate::curves::discount::CurveError> {
    let u = (1.0 + pi).powf(-0.5);
    let schedule = &bond.real.schedule;
    let Some((t0, t1)) = period_containing(schedule, settlement) else {
        return Ok(None);
    };
    let r = f64::from((t1 - settlement).get_days());
    let s = f64::from((t1 - t0).get_days());
    let n = schedule.iter().filter(|d| **d > t1).count();

    let c = bond.real.coupon * 100.0;
    let half = c / 2.0;
    let define = |pay: Date| lagged_month_start(pay, bond.lag_months);
    let a = uk_anchor(bond, t1, settlement, fixings, curve, u)?;

    // A dividend is valued off its published defining-month index where that
    // is out, and projected at π otherwise.
    let dividend = |pay: Date, i: i32| match fixings.try_fixing(&bond.index, define(pay)) {
        Some(fix) => half * fix / bond.base_index,
        None => half * a / u.powi(i),
    };
    let ex = bond.real.forgone_coupon_date(settlement).is_some();
    let d1 = if ex { 0.0 } else { dividend(t1, 0) };
    let (d2, redemption) = if n == 0 {
        let redemption = match fixings.try_fixing(&bond.index, define(t1)) {
            Some(fix) => 100.0 * fix / bond.base_index,
            None => 100.0 * a,
        };
        (0.0, redemption)
    } else {
        let next_next = schedule.iter().copied().find(|d| *d > t1).unwrap_or(t1);
        (dividend(next_next, 1), 0.0)
    };
    let r_over_s = r / s;
    Ok(Some(UkDmoSnapshot {
        r_over_s,
        n,
        u,
        u_pow_ros: u.powf(r_over_s),
        a,
        c,
        d1,
        d2,
        redemption,
    }))
}

/// A whole-period count as a float. A bond has few periods, so the conversion
/// cannot lose anything; written out rather than cast so the pedantic lints
/// stay on.
fn periods_as_f64(n: usize) -> f64 {
    f64::from(u32::try_from(n).expect("a bond has few periods"))
}

/// The DMO case formula at a trial real yield:
///
/// ```text
/// P = [d₁ + d₂(uw) + a·c·w²/(2(1−w))·(1 − w^{n−1})]·(uw)^{r/s}
///     + 100·a·u^{r/s}·w^{r/s+n}
/// ```
///
/// with `w = 1/(1+ρ/2)` and `u = (1+π)^{−1/2}`.
fn uk_money_dirty_from_snapshot(snap: &UkDmoSnapshot, rho: f64) -> f64 {
    let w = 1.0 / (1.0 + rho / 2.0);
    if snap.n == 0 {
        return (snap.d1 + snap.redemption) * (snap.u * w).powf(snap.r_over_s);
    }
    let annuity_tail = if snap.n >= 2 {
        snap.a * snap.c * w.powi(2) / (2.0 * (1.0 - w))
            * (1.0 - w.powi(i32::try_from(snap.n).unwrap_or(i32::MAX) - 1))
    } else {
        0.0
    };
    let coupon_leg =
        (snap.d1 + snap.d2 * (snap.u * w) + annuity_tail) * (snap.u * w).powf(snap.r_over_s);
    let redemption =
        100.0 * snap.a * snap.u_pow_ros * w.powf(snap.r_over_s + periods_as_f64(snap.n));
    coupon_leg + redemption
}

/// The sovereign street kernels quote a bullet; an amortising real twin is
/// refused by name rather than read as one.
fn require_bullet(bond: &InflationLinkedBond) -> Result<(), LinkerQuoteError> {
    if bond.real.is_amortising() {
        Err(LinkerQuoteError::AmortisingRealTwin)
    } else {
        Ok(())
    }
}

fn require_uk(convention: LinkerConvention) -> Result<(), LinkerQuoteError> {
    if convention == LinkerConvention::UkDmo {
        Ok(())
    } else {
        Err(LinkerQuoteError::WrongFamily {
            convention,
            family: "a UK DMO money quote",
        })
    }
}

/// The **money** accrued per 100 at `settlement`.
///
/// Three-month-lag gilts scale the real accrued by the settlement index ratio;
/// eight-month-lag gilts scale by the current dividend's known — or
/// `assumed_inflation`-projected — money ratio, because that is the index the
/// dividend will actually pay at.
///
/// # Errors
/// [`LinkerQuoteError::WrongFamily`] outside the UK convention; curve errors
/// otherwise.
pub fn uk_money_accrued<C: InflationCurve<f64> + ?Sized>(
    bond: &InflationLinkedBond,
    convention: LinkerConvention,
    settlement: Date,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
    assumed_inflation: Option<f64>,
) -> Result<f64, LinkerQuoteError> {
    require_uk(convention)?;
    require_bullet(bond)?;
    let real_accrued = bond.real.accrued(settlement);
    if bond.lag_months < 8 {
        let ratio = street_index_ratio(bond, convention, settlement, fixings, curve)
            .map_err(LinkerQuoteError::Curve)?;
        return Ok(real_accrued * ratio);
    }
    let pi = assumed_inflation.unwrap_or(DMO_ASSUMED_INFLATION);
    let u = (1.0 + pi).powf(-0.5);
    let schedule = &bond.real.schedule;
    let ratio = match period_containing(schedule, settlement) {
        Some((_, t1)) => {
            let define = lagged_month_start(t1, bond.lag_months);
            match fixings.try_fixing(&bond.index, define) {
                Some(fix) => fix / bond.base_index,
                None => uk_anchor(bond, t1, settlement, fixings, curve, u)
                    .map_err(LinkerQuoteError::Curve)?,
            }
        }
        None => 1.0,
    };
    Ok(real_accrued * ratio)
}

/// The **money** dirty price per 100 at a semiannual real yield.
///
/// Three-month-lag gilts price the real flows and scale by the settlement index
/// ratio; eight-month-lag gilts use the DMO case formula.
///
/// # Errors
/// [`LinkerQuoteError::WrongFamily`] outside the UK convention; curve errors
/// otherwise.
pub fn uk_money_dirty_price_from_real_yield<C: InflationCurve<f64> + ?Sized>(
    bond: &InflationLinkedBond,
    convention: LinkerConvention,
    real_yield: f64,
    settlement: Date,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
    assumed_inflation: Option<f64>,
) -> Result<f64, LinkerQuoteError> {
    require_uk(convention)?;
    require_bullet(bond)?;
    if bond.lag_months < 8 {
        let real_dirty = real_dirty_price_of(bond, convention, real_yield, settlement)?;
        let ratio = street_index_ratio(bond, convention, settlement, fixings, curve)
            .map_err(LinkerQuoteError::Curve)?;
        return Ok(real_dirty * ratio);
    }
    let pi = assumed_inflation.unwrap_or(DMO_ASSUMED_INFLATION);
    let snap =
        uk_dmo_snapshot(bond, settlement, fixings, curve, pi).map_err(LinkerQuoteError::Curve)?;
    Ok(snap.map_or(0.0, |s| uk_money_dirty_from_snapshot(&s, real_yield)))
}

/// The semiannual real yield implied by a **money** dirty price — the inverse
/// of [`uk_money_dirty_price_from_real_yield`], by bisection over the case formula.
///
/// The snapshot is taken once; each iteration is pure arithmetic in the trial
/// yield, as the OAS and discount-margin solves are.
///
/// # Errors
/// [`LinkerQuoteError::WrongFamily`] outside the UK convention;
/// [`LinkerQuoteError::Solve`] when no yield reproduces the price.
pub fn uk_real_yield_from_money_dirty_price<C: InflationCurve<f64> + ?Sized>(
    bond: &InflationLinkedBond,
    convention: LinkerConvention,
    money_dirty: f64,
    settlement: Date,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
    assumed_inflation: Option<f64>,
) -> Result<f64, LinkerQuoteError> {
    require_uk(convention)?;
    require_bullet(bond)?;
    if bond.lag_months < 8 {
        let ratio = street_index_ratio(bond, convention, settlement, fixings, curve)
            .map_err(LinkerQuoteError::Curve)?;
        return real_yield_from_real_price(
            bond,
            convention,
            money_dirty / ratio - bond.real.accrued(settlement),
            settlement,
        );
    }
    let pi = assumed_inflation.unwrap_or(DMO_ASSUMED_INFLATION);
    let snap = uk_dmo_snapshot(bond, settlement, fixings, curve, pi)
        .map_err(LinkerQuoteError::Curve)?
        .ok_or(LinkerQuoteError::Solve(
            super::YieldSolveError::Unbracketed { lo: -0.5, hi: 2.0 },
        ))?;
    let price_at = |rho: f64| uk_money_dirty_from_snapshot(&snap, rho);
    let (lo, hi) = (-0.5_f64, 2.0_f64);
    match crate::core::solve::bisect_monotone(
        price_at,
        lo,
        hi,
        money_dirty,
        crate::core::solve::SolveTolerance::default(),
        200,
    ) {
        Ok(solved) => Ok(solved.value),
        Err(crate::core::solve::SolveFailure::Unbracketed { .. }) => Err(LinkerQuoteError::Solve(
            super::YieldSolveError::Unbracketed { lo, hi },
        )),
        Err(crate::core::solve::SolveFailure::Unconverged {
            residual,
            iterations,
        }) => Err(LinkerQuoteError::Solve(
            super::YieldSolveError::Unconverged {
                residual,
                iterations,
            },
        )),
    }
}

// --- ANBIMA: NTN-B and NTN-C -------------------------------------------------
//
// Brazil quotes a linker as a *cotação* — a percentage of the VNA — discounted
// on BUS/252, and the published truncation chain is part of the quote rather
// than a display nicety. Each parcel rounds to ten places, the quotation
// truncates to four, and the unit price truncates to six. Skip a step and the
// number disagrees with the screen in the place the screen quotes to.

/// One discounted parcel of an ANBIMA quotation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnbimaParcel {
    /// The payment date.
    pub date: Date,
    /// Business days from settlement (inclusive) to payment (exclusive).
    pub du: i64,
    /// The discounted flow, rounded to ten decimals.
    pub pv: f64,
}

/// An ANBIMA quotation: its parcels, the quotation, and the unit price.
#[derive(Clone, Debug, PartialEq)]
pub struct AnbimaQuote {
    /// The discounted parcels, in payment order.
    pub parcels: Vec<AnbimaParcel>,
    /// The quotation (*cotação*, per cent of VNA), truncated to four decimals.
    pub cotacao: f64,
    /// The unit price `VNA · cotação/100`, truncated to six decimals.
    pub price: f64,
}

fn require_anbima(convention: LinkerConvention) -> Result<(), LinkerQuoteError> {
    if convention == LinkerConvention::AnbimaBus252 {
        Ok(())
    } else {
        Err(LinkerQuoteError::WrongFamily {
            convention,
            family: "an ANBIMA BUS/252 quote",
        })
    }
}

/// The official VNA at `date`: `1000 · I(date)/I_base`, truncated to six
/// decimals.
///
/// Index resolution is a published fixing at the exact date first and the curve
/// otherwise, so a curve carrying the ANBIMA pro-rata projection reproduces the
/// projected VNA rather than a smoothed one.
///
/// # Errors
/// [`LinkerQuoteError::WrongFamily`] outside the ANBIMA convention; curve
/// errors otherwise.
pub fn anbima_nominal_value<C: InflationCurve<f64> + ?Sized>(
    bond: &InflationLinkedBond,
    convention: LinkerConvention,
    date: Date,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
) -> Result<f64, LinkerQuoteError> {
    require_anbima(convention)?;
    require_bullet(bond)?;
    let level = match fixings.try_fixing(&bond.index, date) {
        Some(fix) => fix,
        None => curve_level_unheld(&bond.index, date, fixings, curve)
            .map_err(LinkerQuoteError::Curve)?,
    };
    Ok(trunc_dp(1000.0 * level / bond.base_index, 6))
}

/// The yield-independent ANBIMA flow snapshot: per remaining flow its date,
/// business-day count, amount, and truncated exponent.
///
/// Taken once so a solve over the yield is pure arithmetic — the ex-div
/// selection, the business-day counts and the exponent truncation do not move
/// with the trial yield.
fn anbima_snapshot(
    bond: &InflationLinkedBond,
    settlement: Date,
    calendar: &dyn crate::statics::calendars::Calendar,
) -> Vec<(Date, i64, f64, f64)> {
    // The semiannual coupon ANBIMA quotes: the geometric half of the annual
    // rate, rounded to six places, per 100.
    let coupon = round_dp(((1.0 + bond.real.coupon).sqrt() - 1.0) * 100.0, 6);
    let maturity = bond.real.maturity();
    let forgone = bond.real.forgone_coupon_date(settlement);
    bond.real
        .schedule
        .iter()
        .copied()
        .skip(1)
        .filter(|d| *d > settlement && Some(*d) != forgone.filter(|f| *f != maturity))
        .map(|date| {
            let flow = if date == maturity {
                100.0 + coupon
            } else {
                coupon
            };
            let du = calendar.business_days_between(settlement, date);
            let exponent = trunc_dp(crate::core::convert::days_to_f64(du) / 252.0, 14);
            (date, du, flow, exponent)
        })
        .collect()
}

/// The unit price over a snapshot, applying the same truncation chain
/// [`anbima_price_from_real_yield`] does without materialising parcels.
fn anbima_price_from_snapshot(snapshot: &[(Date, i64, f64, f64)], tir: f64, vna: f64) -> f64 {
    let mut sum = 0.0;
    for &(_, _, flow, exponent) in snapshot {
        sum += round_dp(flow / (1.0 + tir).powf(exponent), 10);
    }
    trunc_dp(vna * trunc_dp(sum, 4) / 100.0, 6)
}

/// The ANBIMA quotation at a real yield (`tir`, per annum as a decimal).
///
/// Each flow is discounted by `(1+tir)^{du/252}` with the exponent truncated to
/// fourteen places, each parcel rounded to ten, the quotation truncated to
/// four, and the price truncated to six. `du` counts business days on
/// `calendar` from settlement inclusive to payment exclusive.
///
/// # Errors
/// [`LinkerQuoteError::WrongFamily`] outside the ANBIMA convention.
pub fn anbima_price_from_real_yield(
    bond: &InflationLinkedBond,
    convention: LinkerConvention,
    tir: f64,
    settlement: Date,
    vna: f64,
    calendar: &dyn crate::statics::calendars::Calendar,
) -> Result<AnbimaQuote, LinkerQuoteError> {
    require_anbima(convention)?;
    require_bullet(bond)?;
    let snapshot = anbima_snapshot(bond, settlement, calendar);
    let mut parcels = Vec::with_capacity(snapshot.len());
    let mut sum = 0.0;
    for &(date, du, flow, exponent) in &snapshot {
        let pv = round_dp(flow / (1.0 + tir).powf(exponent), 10);
        sum += pv;
        parcels.push(AnbimaParcel { date, du, pv });
    }
    let cotacao = trunc_dp(sum, 4);
    Ok(AnbimaQuote {
        parcels,
        cotacao,
        price: trunc_dp(vna * cotacao / 100.0, 6),
    })
}

/// The real yield implied by an ANBIMA unit price, by bisection over the exact
/// truncation chain.
///
/// The chain makes the price a **step function** of the yield, so the solve
/// lands on the step containing the quote rather than on a point where the
/// residual vanishes. That is the market's own arithmetic and not a defect: a
/// quotation truncated to four places cannot distinguish yields finer than its
/// last step.
///
/// # Errors
/// [`LinkerQuoteError::WrongFamily`] outside the ANBIMA convention;
/// [`LinkerQuoteError::Solve`] when no yield reproduces the price.
pub fn anbima_real_yield_from_price(
    bond: &InflationLinkedBond,
    convention: LinkerConvention,
    price: f64,
    settlement: Date,
    vna: f64,
    calendar: &dyn crate::statics::calendars::Calendar,
) -> Result<f64, LinkerQuoteError> {
    require_anbima(convention)?;
    require_bullet(bond)?;
    let snapshot = anbima_snapshot(bond, settlement, calendar);
    let price_at = |tir: f64| anbima_price_from_snapshot(&snapshot, tir, vna);
    let (lo, hi) = (-0.5_f64, 2.0_f64);
    match crate::core::solve::bisect_monotone(
        price_at,
        lo,
        hi,
        price,
        crate::core::solve::SolveTolerance::default(),
        200,
    ) {
        Ok(solved) => Ok(solved.value),
        Err(crate::core::solve::SolveFailure::Unbracketed { .. }) => Err(LinkerQuoteError::Solve(
            super::YieldSolveError::Unbracketed { lo, hi },
        )),
        Err(crate::core::solve::SolveFailure::Unconverged {
            residual,
            iterations,
        }) => Err(LinkerQuoteError::Solve(
            super::YieldSolveError::Unconverged {
                residual,
                iterations,
            },
        )),
    }
}

// --- Australian capital-indexed bonds ----------------------------------------
//
// Treasury Indexed Bonds pay quarterly and carry a published indexation factor
// `Kt`, advanced each quarter by the two-quarter CPI movement `p` and rounded
// to two places at every step. The rounding is cumulative, so a `Kt` rebuilt
// from a ratio and one rebuilt by stepping the published chain need not agree
// exactly — which is why both forms are here and each says what it is.

fn require_australian(convention: LinkerConvention) -> Result<(), LinkerQuoteError> {
    if convention == LinkerConvention::AustralianKt {
        Ok(())
    } else {
        Err(LinkerQuoteError::WrongFamily {
            convention,
            family: "an Australian Kt quote",
        })
    }
}

/// The AOFM `p` for the payment at `next_coupon`: half the percentage CPI
/// movement over the two quarters ending two quarters before that payment's
/// quarter, `p = round₂(50·(CPIₜ/CPIₜ₋₂ − 1))`.
///
/// The quarterly CPI series is keyed at the first day of each quarter-end
/// month, published fixings first.
///
/// # Errors
/// Curve errors from the CPI lookups.
///
/// # Panics
/// If the quarter-end date arithmetic overflows the calendar, which no bond's
/// dates do.
pub fn australian_coupon_factor<C: InflationCurve<f64> + ?Sized>(
    bond: &InflationLinkedBond,
    next_coupon: Date,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
) -> Result<f64, crate::curves::discount::CurveError> {
    let qe_month = ((next_coupon.month() + 2) / 3) * 3;
    let qe = Date::new(next_coupon.year(), qe_month, 1)
        .expect("a quarter-end month is always a valid month");
    let back = |months: u32| {
        qe.checked_sub(jiff::Span::new().months(months))
            .expect("a bond's dates stay within the calendar")
    };
    let cpi_t = month_point(&bond.index, back(6), fixings, curve)?;
    let cpi_t2 = month_point(&bond.index, back(12), fixings, curve)?;
    Ok(round_dp(50.0 * (cpi_t / cpi_t2 - 1.0), 2))
}

/// The `Kt` at `date` in **ratio form**: `round₂(100 · I(lagged(date))/I_base)`.
///
/// A stand-in for the published factor, equal to the per-step chain
/// `Kt = round₂(Kt₋₁ · (1 + p/100))` when no step rounds.
///
/// # Errors
/// [`LinkerQuoteError::WrongFamily`] outside the Australian convention; curve
/// errors otherwise.
pub fn australian_indexation_factor<C: InflationCurve<f64> + ?Sized>(
    bond: &InflationLinkedBond,
    convention: LinkerConvention,
    date: Date,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
) -> Result<f64, LinkerQuoteError> {
    require_australian(convention)?;
    require_bullet(bond)?;
    let observation = bond.lagged(date);
    let level = match fixings.try_fixing(&bond.index, observation) {
        Some(fix) => fix,
        None => curve_level_unheld(&bond.index, observation, fixings, curve)
            .map_err(LinkerQuoteError::Curve)?,
    };
    Ok(round_dp(100.0 * level / bond.base_index, 2))
}

/// The yield-independent AOFM inputs.
#[derive(Clone, Copy, Debug)]
struct AustralianSnapshot {
    f_over_d: f64,
    n: i32,
    g: f64,
    ex: bool,
    capital: f64,
}

fn australian_snapshot<C: InflationCurve<f64> + ?Sized>(
    bond: &InflationLinkedBond,
    settlement: Date,
    kt: f64,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
) -> Result<Option<AustralianSnapshot>, crate::curves::discount::CurveError> {
    let schedule = &bond.real.schedule;
    let Some((t0, t1)) = period_containing(schedule, settlement) else {
        return Ok(None);
    };
    let f = f64::from((t1 - settlement).get_days());
    let d = f64::from((t1 - t0).get_days());
    let n = i32::try_from(schedule.iter().filter(|x| **x > t1).count()).unwrap_or(i32::MAX);
    let g = bond.real.coupon * 100.0 / 4.0;
    let ex = bond.real.forgone_coupon_date(settlement).is_some();
    let p = australian_coupon_factor(bond, t1, fixings, curve)?;
    Ok(Some(AustralianSnapshot {
        f_over_d: f / d,
        n,
        g,
        ex,
        capital: kt * (1.0 + p / 100.0).powf(-f / d),
    }))
}

/// The AOFM price formula at a trial quarterly-compounded real yield:
///
/// ```text
/// P = v^{f/d} · [g(1 + aₙ) + 100·vⁿ] · Kt·(1 + p/100)^{−f/d} / 100
/// ```
///
/// with `i = y/4`, `v = 1/(1+i)`, `aₙ = (1−vⁿ)/i`. An ex-interest settlement
/// drops the `1 +`, and the price rounds to three places except in the final
/// ex-interest period, which the published rule leaves unrounded.
fn australian_price_from_snapshot(snap: &AustralianSnapshot, real_yield: f64) -> f64 {
    let i = real_yield / 4.0;
    let v = 1.0 / (1.0 + i);
    let a_n = if i == 0.0 {
        f64::from(snap.n)
    } else {
        (1.0 - v.powi(snap.n)) / i
    };
    let coupon_term = if snap.ex {
        snap.g * a_n
    } else {
        snap.g * (1.0 + a_n)
    };
    let bracket = coupon_term + 100.0 * v.powi(snap.n);
    let price = v.powf(snap.f_over_d) * bracket * snap.capital / 100.0;
    if snap.ex && snap.n == 0 {
        price
    } else {
        round_dp(price, 3)
    }
}

/// The AOFM price per 100 face at a quarterly-compounded real yield.
///
/// `kt` is the **published** indexation factor at the next interest date;
/// [`australian_indexation_factor`] is the curve-based stand-in where none is published.
///
/// # Errors
/// [`LinkerQuoteError::WrongFamily`] outside the Australian convention; curve
/// errors otherwise.
pub fn australian_price_from_real_yield<C: InflationCurve<f64> + ?Sized>(
    bond: &InflationLinkedBond,
    convention: LinkerConvention,
    real_yield: f64,
    settlement: Date,
    kt: f64,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
) -> Result<f64, LinkerQuoteError> {
    require_australian(convention)?;
    require_bullet(bond)?;
    let snap = australian_snapshot(bond, settlement, kt, fixings, curve)
        .map_err(LinkerQuoteError::Curve)?;
    Ok(snap.map_or(0.0, |s| australian_price_from_snapshot(&s, real_yield)))
}

/// The quarterly-compounded real yield implied by an AOFM price.
///
/// As with the ANBIMA quote, the published rounding makes the price a step
/// function of the yield, so the solve lands on the step containing the quote.
///
/// # Errors
/// [`LinkerQuoteError::WrongFamily`] outside the Australian convention;
/// [`LinkerQuoteError::Solve`] when no yield reproduces the price.
pub fn australian_real_yield_from_price<C: InflationCurve<f64> + ?Sized>(
    bond: &InflationLinkedBond,
    convention: LinkerConvention,
    price: f64,
    settlement: Date,
    kt: f64,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
) -> Result<f64, LinkerQuoteError> {
    require_australian(convention)?;
    require_bullet(bond)?;
    let snap = australian_snapshot(bond, settlement, kt, fixings, curve)
        .map_err(LinkerQuoteError::Curve)?
        .ok_or(LinkerQuoteError::Solve(
            super::YieldSolveError::Unbracketed { lo: -0.5, hi: 2.0 },
        ))?;
    let price_at = |y: f64| australian_price_from_snapshot(&snap, y);
    let (lo, hi) = (-0.5_f64, 2.0_f64);
    match crate::core::solve::bisect_monotone(
        price_at,
        lo,
        hi,
        price,
        crate::core::solve::SolveTolerance::default(),
        200,
    ) {
        Ok(solved) => Ok(solved.value),
        Err(crate::core::solve::SolveFailure::Unbracketed { .. }) => Err(LinkerQuoteError::Solve(
            super::YieldSolveError::Unbracketed { lo, hi },
        )),
        Err(crate::core::solve::SolveFailure::Unconverged {
            residual,
            iterations,
        }) => Err(LinkerQuoteError::Solve(
            super::YieldSolveError::Unconverged {
                residual,
                iterations,
            },
        )),
    }
}

// --- the settlement invoice ---------------------------------------------------

/// What a linker actually settles at, per 100 nominal face.
///
/// A quoted real clean price is not what changes hands: the indexation scales
/// it, and the accrued with it. This is the arithmetic between the screen and
/// the cash.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinkerInvoice {
    /// The settlement index ratio applied, with the market's rounding already
    /// in it.
    pub index_ratio: f64,
    /// The indexed clean price: the real clean quote times the ratio.
    pub clean: f64,
    /// The indexed accrued — negative when settlement is ex-dividend, as the
    /// real accrued is.
    pub accrued: f64,
    /// What settles: clean plus accrued.
    pub dirty: f64,
}

/// The settlement invoice for a real-yield-quoting linker at a real clean
/// quote.
///
/// Eight-month-lag gilts are refused rather than served: they quote in money
/// terms already, so scaling a "real clean" by a ratio would index a number
/// that is not real. Their invoice is
/// [`uk_money_dirty_price_from_real_yield`] with [`uk_money_accrued`].
///
/// # Errors
/// [`LinkerQuoteError::WrongFamily`] outside the real-yield family, including
/// for the eight-month UK generation; curve errors otherwise.
pub fn invoice<C: InflationCurve<f64> + ?Sized>(
    bond: &InflationLinkedBond,
    convention: LinkerConvention,
    real_clean: f64,
    settlement: Date,
    fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
    curve: &C,
) -> Result<LinkerInvoice, LinkerQuoteError> {
    require_real_yield(convention, bond.lag_months)?;
    let index_ratio = street_index_ratio(bond, convention, settlement, fixings, curve)
        .map_err(LinkerQuoteError::Curve)?;
    let clean = real_clean * index_ratio;
    let accrued = bond.real.accrued(settlement) * index_ratio;
    Ok(LinkerInvoice {
        index_ratio,
        clean,
        accrued,
        dirty: clean + accrued,
    })
}
