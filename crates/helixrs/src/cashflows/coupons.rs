//! Coupon types. Every field here is passive contract data.
//!
//! A coupon is a *term sheet fragment*: dates, a notional, a rate or a gearing
//! and spread, a day count, a currency. None of it is differentiable, and none
//! of it takes a scalar type parameter. The mode appears only when a coupon is
//! projected — [`AnyCoupon::project`] reads a forward curve in mode `R` and
//! produces a [`Cashflow<R>`] — so a book of trades is one type rather than one
//! type per pricing mode.
//!
//! The set is a closed enum for the same reason the curve families are: the
//! projection is generic over the mode, a generic method is not object-safe, and
//! closing the set also retires the boxed-clone plumbing a trait object needs.

use jiff::civil::Date;

use super::primitives::{Cashflow, CashflowError};
use crate::core::scalar::Scalar;
use crate::core::vocabulary::impl_vocabulary;
use crate::curves::discount::{CurveError, YieldCurve};
use crate::marketdata::fixings::FixingsView;
use crate::statics::conventions::AccrualCompounding;
use crate::statics::conventions::OvernightSpreadCompounding;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;

/// Whether a leg's payments are received or paid.
///
/// Applied **once**, at the NPV fold, rather than per coupon — so an active mode
/// records one negation for a leg instead of one for every cashflow in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Direction {
    /// Payments are received (`+1`). The default.
    #[default]
    Receive,
    /// Payments are paid or financed (`−1`).
    Pay,
}

impl Direction {
    /// The side's sign.
    #[must_use]
    pub fn sign(self) -> f64 {
        match self {
            Direction::Receive => 1.0,
            Direction::Pay => -1.0,
        }
    }

    /// The other side. What a product turning a payer into a receiver applies
    /// to each of its legs, so the legs stay the trade's rather than one
    /// orientation being remembered beside them.
    #[must_use]
    pub fn flipped(self) -> Self {
        match self {
            Direction::Receive => Direction::Pay,
            Direction::Pay => Direction::Receive,
        }
    }
}

impl crate::statics::conventions::Side {
    /// The direction of the fixed leg: a payer pays it, a receiver receives it.
    #[must_use]
    pub fn fixed_leg_direction(self) -> Direction {
        match self {
            crate::statics::conventions::Side::Payer => Direction::Pay,
            crate::statics::conventions::Side::Receiver => Direction::Receive,
        }
    }
}

impl crate::core::sides::TradeSide for Direction {
    fn sign(self) -> f64 {
        Direction::sign(self)
    }

    fn reversed(self) -> Self {
        self.flipped()
    }
}

// A caller naming a side in a string — a leg composed from the Python surface —
// parses it here rather than against a list written out where it is read. The
// aliases are the two words a desk uses for the same side.
impl_vocabulary! {
    Direction, "direction";
    Receive => "receive", ["receiver", "long"];
    Pay     => "pay", ["payer", "short"];
}

/// The window an index's own rate spans, and the basis it is quoted on.
///
/// **Not** the coupon's accrual period. A 3M EURIBOR coupon whose adjusted
/// accrual runs 94 days still fixes on the 3M rate: this pins the pair of dates
/// the forward is read between and the year fraction it is divided by, while the
/// coupon's own accrual `tau` drives the amount. Built once, curve-free, when
/// the coupon is constructed.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FixingWindow {
    /// Where the index's rate period starts.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub start: Date,
    /// Where it ends.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub end: Date,
    /// The year fraction the index quotes over, on the index's own day count.
    pub tau: f64,
}

/// One of the two Designated Maturities an interpolated stub reads: the index
/// it names and that index's own window from the stub fixing's value date.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct StubTenor {
    /// The registered term index, the key its curve and fixings are held under.
    pub index: String,
    /// The index's window from the stub fixing's value date.
    pub window: FixingWindow,
}

/// ISDA 2006 §8.3 Linear Interpolation for a stub whose confirmation elects
/// it: the rate is `R_short + weight · (R_long − R_short)`, each rate read
/// from the store where published and otherwise projected over its own
/// window off its own index's curve.
///
/// `weight` is `(D_stub − D_short) / (D_long − D_short)` in days, fixed when
/// the coupon is built, and lies in `[0, 1]`: §8.3 interpolates between the
/// tenors either side of the stub and does not extrapolate.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct InterpolatedStub {
    /// The Designated Maturity next shorter than the stub.
    pub shorter: StubTenor,
    /// The Designated Maturity next longer than the stub.
    pub longer: StubTenor,
    /// The day-count weight on the longer tenor's rate.
    pub weight: f64,
}

impl InterpolatedStub {
    /// The blended index rate, before gearing and spread, for a stub fixing
    /// on `fixing_date`: `R_short + weight · (R_long − R_short)`, each tenor
    /// read from the store where published and otherwise projected over its
    /// own window off its own index's curve.
    ///
    /// # Errors
    /// [`CashflowError::InterpolatedStubOnOneCurve`] where `curves` is one
    /// curve standing in for every index; [`CashflowError::NoCurveForIndex`]
    /// naming a tenor whose curve it does not hold; a missing historical
    /// print or a curve query as for any reset.
    pub(crate) fn index_rate<R: Scalar, C: crate::cashflows::legs::CurveByIndex<R> + ?Sized>(
        &self,
        fixing_date: Option<Date>,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<R, CashflowError> {
        let read = |tenor: &StubTenor| -> Result<R, CashflowError> {
            if let Some(reset) = fixing_date
                && let Some(fixed) = fixings.observe(&tenor.index, reset, as_of)?
            {
                return Ok(fixed);
            }
            if !curves.distinguishes_indices() {
                return Err(self.on_one_curve());
            }
            let curve =
                curves
                    .curve(&tenor.index)
                    .ok_or_else(|| CashflowError::NoCurveForIndex {
                        index: tenor.index.clone(),
                    })?;
            let ratio = curve.discount(tenor.window.start)? / curve.discount(tenor.window.end)?;
            Ok((ratio - 1.0) / tenor.window.tau)
        };
        let short = read(&self.shorter)?;
        let long = read(&self.longer)?;
        Ok(short + (long - short) * self.weight)
    }

    /// The refusal of a one-curve valuation, naming the two tenors.
    pub(crate) fn on_one_curve(&self) -> CashflowError {
        CashflowError::InterpolatedStubOnOneCurve {
            tenors: Box::new((self.shorter.index.clone(), self.longer.index.clone())),
        }
    }
}

/// A fixed-rate coupon: `notional · rate · tau`, paid on the payment date.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FixedRateCoupon {
    /// Accrual start.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_start: Date,
    /// Accrual end.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_end: Date,
    /// Payment date, which a payment lag may move past the accrual end.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub payment_date: Date,
    /// The notional the coupon accrues on. Contract data.
    pub notional: f64,
    /// The fixed rate, as a decimal. Contract data.
    pub fixed_rate: f64,
    /// The accrual day count.
    pub day_count: DayCountFraction,
    /// The accrual year fraction under `day_count`, evaluated once at build.
    /// A schedule-derived passive term: a valuation reads it and never
    /// re-walks the convention.
    pub accrual: f64,
    /// The payment date as a proleptic-Gregorian day number — the form a
    /// curve is queried in, computed once at build.
    pub payment_ordinal: i32,
    /// The coupon's currency.
    pub currency: Currency,
}

/// An IBOR-style coupon: one fixing per period, geared and spread.
///
/// The coupon holds **which index it references and when it resets**, not what
/// the index printed. A published fixing is a market observation with its own
/// risk axis, so freezing one onto the trade would quietly delete that axis: a
/// book of already-reset coupons would report no fixing sensitivity at all,
/// and nothing would say so. Whether a reset is realised is then a question
/// about the valuation date rather than about the coupon.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct IborCoupon {
    /// Accrual start.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_start: Date,
    /// Accrual end.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_end: Date,
    /// Payment date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub payment_date: Date,
    /// The notional the coupon accrues on.
    pub notional: f64,
    /// Multiplicative gearing on the index rate.
    pub gearing: f64,
    /// Additive spread, as a decimal.
    pub spread: f64,
    /// The index this coupon resets against.
    pub index: String,
    /// The reset date. `None` leaves the period always projected.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub fixing_date: Option<Date>,
    /// The accrual day count.
    pub day_count: DayCountFraction,
    /// The accrual year fraction under `day_count`, evaluated once at build.
    pub accrual: f64,
    /// Accrual start, accrual end, and payment as proleptic-Gregorian day
    /// numbers — the form a curve is queried in, computed once at build.
    pub accrual_start_ordinal: i32,
    /// See `accrual_start_ordinal`.
    pub accrual_end_ordinal: i32,
    /// See `accrual_start_ordinal`.
    pub payment_ordinal: i32,
    /// The coupon's currency.
    pub currency: Currency,
    /// The index's own rate window. `None` projects over the accrual period,
    /// which is the only sound reading for a coupon carrying no index tenor.
    pub fixing_window: Option<FixingWindow>,
    /// The two tenors a stub electing ISDA 2006 §8.3 Linear Interpolation
    /// reads, or `None` for a coupon that reads its own index alone.
    pub interpolation: Option<InterpolatedStub>,
    /// An option on the coupon's rate — a cap and floor, or a digital — or
    /// `None` for a plain coupon.
    pub payoff: Option<RatePayoff>,
}

/// An option a floating coupon carries on its rate `gearing · index + spread`
/// — the payoff axis of the coupon layer, over any IBOR observation.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum RatePayoff {
    /// The rate capped and/or floored.
    Collar(Collar),
    /// The rate plus digital options struck on it.
    Digital(Digital),
}

/// Why an option on a coupon's rate is not a payoff.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum PayoffError {
    /// A collar with neither a cap nor a floor.
    EmptyCollar,
    /// A collar whose floor is above its cap: no rate lies within it.
    FloorAboveCap {
        /// The floor.
        floor: f64,
        /// The cap.
        cap: f64,
    },
    /// A digital with neither a call nor a put.
    EmptyDigital,
    /// A call spread that is not a positive width.
    NonPositiveGap(f64),
    /// A strike, cap, floor or cash rate that is not a finite number.
    NonFinite,
    /// A range accrual with neither a lower nor an upper bound.
    EmptyRange,
    /// A range accrual whose lower bound is above its upper.
    InvertedRange {
        /// The lower bound.
        lower: f64,
        /// The upper bound.
        upper: f64,
    },
    /// A payoff on a CPI notional with no base date, or one not before the
    /// observation: its strikes are annualised zero-coupon rates, and there
    /// is no period to annualise them over.
    UnanchoredCpiStrike,
    /// A digital on a CPI notional: a call spread in annualised strike is not
    /// a spread in the index ratio, so only a collar is carried.
    DigitalOnCpiNotional,
}

impl std::fmt::Display for PayoffError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyCollar => write!(f, "a collar needs a cap, a floor, or both"),
            Self::FloorAboveCap { floor, cap } => {
                write!(f, "a collar's floor {floor} is above its cap {cap}")
            }
            Self::EmptyDigital => write!(f, "a digital needs a call, a put, or both"),
            Self::NonPositiveGap(gap) => {
                write!(f, "a digital's replication gap must be positive, not {gap}")
            }
            Self::NonFinite => write!(f, "a payoff's strikes and rates must be finite"),
            Self::EmptyRange => write!(f, "a range accrual needs a lower bound, an upper, or both"),
            Self::InvertedRange { lower, upper } => write!(
                f,
                "a range accrual's lower bound {lower} is above its upper {upper}"
            ),
            Self::UnanchoredCpiStrike => write!(
                f,
                "a payoff on a CPI notional needs a base date before its observation: \
                 its strikes are annualised zero-coupon rates from that date"
            ),
            Self::DigitalOnCpiNotional => {
                write!(f, "a CPI notional carries a collar, not a digital")
            }
        }
    }
}

impl std::error::Error for PayoffError {}

impl RatePayoff {
    /// Whether this is a payoff at all: a collar with a bound and its floor
    /// not above its cap; a digital with a side and a positive gap; every
    /// number finite.
    ///
    /// # Errors
    /// The [`PayoffError`] naming what is wrong.
    pub fn check(&self) -> Result<(), PayoffError> {
        let finite = |v: Option<f64>| v.is_none_or(f64::is_finite);
        match self {
            RatePayoff::Collar(c) => {
                if !(finite(c.cap) && finite(c.floor)) {
                    return Err(PayoffError::NonFinite);
                }
                match (c.cap, c.floor) {
                    (None, None) => Err(PayoffError::EmptyCollar),
                    (Some(cap), Some(floor)) if floor > cap => {
                        Err(PayoffError::FloorAboveCap { floor, cap })
                    }
                    _ => Ok(()),
                }
            }
            RatePayoff::Digital(d) => {
                if d.call.is_none() && d.put.is_none() {
                    return Err(PayoffError::EmptyDigital);
                }
                if !(d.gap.is_finite() && d.gap > 0.0) {
                    return Err(PayoffError::NonPositiveGap(d.gap));
                }
                let side_ok = |s: &Option<DigitalStrike>| {
                    s.as_ref()
                        .is_none_or(|s| s.strike.is_finite() && finite(s.payoff))
                };
                if side_ok(&d.call) && side_ok(&d.put) {
                    Ok(())
                } else {
                    Err(PayoffError::NonFinite)
                }
            }
        }
    }

    /// What a printed reset at `rate` pays: the rate clamped, or the rate and
    /// the digitals it has triggered.
    #[must_use]
    pub fn settle<R: Scalar>(&self, rate: R) -> R {
        match self {
            RatePayoff::Collar(collar) => collar.clamp(rate),
            RatePayoff::Digital(digital) => digital.settle(rate),
        }
    }
}

/// A cap and/or floor on a floating coupon's rate `gearing · index + spread`,
/// as a decimal each.
///
/// A coupon whose reset has printed pays its rate clamped. One still to fix
/// is worth its forward rate less a caplet at the cap plus a floorlet at the
/// floor, each on the index at the strike the collar implies,
/// `(K − spread) / gearing`, times `|gearing|` — read off the currency's cap
/// vol surface at the fixing and the index tenor.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Collar {
    /// The most the rate pays.
    pub cap: Option<f64>,
    /// The least the rate pays.
    pub floor: Option<f64>,
}

impl Collar {
    /// A collar capped at `cap` and floored at `floor`, checked.
    ///
    /// # Errors
    /// [`PayoffError`] for neither bound, a floor above the cap, or a bound
    /// that is not finite.
    pub fn new(cap: Option<f64>, floor: Option<f64>) -> Result<Self, PayoffError> {
        let collar = Self { cap, floor };
        RatePayoff::Collar(collar).check()?;
        Ok(collar)
    }

    /// `rate` held within the collar: what a printed reset pays.
    #[must_use]
    pub fn clamp<R: Scalar>(&self, rate: R) -> R {
        let floored = match self.floor {
            Some(f) if rate.value() < f => R::from(f),
            _ => rate,
        };
        match self.cap {
            Some(c) if floored.value() > c => R::from(c),
            _ => floored,
        }
    }
}

/// One side of a digital: its strike on the coupon's rate, what it pays, and
/// which side of it the holder is on.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DigitalStrike {
    /// The strike on the rate `gearing · index + spread`.
    pub strike: f64,
    /// A cash-or-nothing digital's fixed rate, or `None` for asset-or-nothing,
    /// which pays the coupon's rate itself.
    pub payoff: Option<f64>,
    /// Long (bought) or short (sold).
    pub long: bool,
}

/// Digital options on a floating coupon's rate.
///
/// A call pays when the rate ends above its strike, a put when it ends below.
/// Still to fix, each is replicated by a call spread `gap` wide, centred on
/// the strike, over the coupon capped (a call) or floored (a put) either side
/// of it: `(C(K − gap/2) − C(K + gap/2)) / gap` for the digital call, the same
/// with floorlets for the put, times the cash rate — or times the strike plus
/// the caplet (floorlet, subtracted) at the strike for asset-or-nothing. The
/// coupon pays its own rate as well unless the option is `naked`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Digital {
    /// The call side, when there is one.
    pub call: Option<DigitalStrike>,
    /// The put side, when there is one.
    pub put: Option<DigitalStrike>,
    /// Whether the coupon pays only the options, not its own rate.
    pub naked: bool,
    /// The call spread's width, on the rate; the default central replication
    /// is `1e-4`.
    pub gap: f64,
}

impl Digital {
    /// The default call spread: centred, one basis point wide.
    pub const DEFAULT_GAP: f64 = 1e-4;

    /// A digital with `call` and `put` sides, checked.
    ///
    /// # Errors
    /// [`PayoffError`] for no side, a gap that is not positive, or a strike
    /// or cash rate that is not finite.
    pub fn new(
        call: Option<DigitalStrike>,
        put: Option<DigitalStrike>,
        naked: bool,
        gap: f64,
    ) -> Result<Self, PayoffError> {
        let digital = Self {
            call,
            put,
            naked,
            gap,
        };
        RatePayoff::Digital(digital).check()?;
        Ok(digital)
    }

    /// What a printed reset at `rate` pays: the rate (unless naked), plus
    /// each digital it ended strictly beyond, signed by its side.
    #[must_use]
    pub fn settle<R: Scalar>(&self, rate: R) -> R {
        let paid = |side: &DigitalStrike| side.payoff.map_or(rate, R::from);
        let signed = |side: &DigitalStrike, value: R| if side.long { value } else { -value };
        let mut total = if self.naked {
            R::additive_identity()
        } else {
            rate
        };
        if let Some(call) = &self.call
            && rate.value() > call.strike
        {
            total = total + signed(call, paid(call));
        }
        if let Some(put) = &self.put
            && rate.value() < put.strike
        {
            total = total + signed(put, paid(put));
        }
        total
    }
}

impl IborCoupon {
    /// Reuse the stored accrual ordinals for coincident fixing boundaries.
    /// An index tenor can roll either boundary independently.
    pub(super) fn projection_window(&self) -> (Date, i32, Date, i32, f64) {
        let window = self.fixing_window.unwrap_or(FixingWindow {
            start: self.accrual_start,
            end: self.accrual_end,
            tau: self.accrual,
        });
        let start = if window.start == self.accrual_start {
            self.accrual_start_ordinal
        } else {
            crate::dates::ordinal(window.start)
        };
        let end = if window.end == self.accrual_end {
            self.accrual_end_ordinal
        } else {
            crate::dates::ordinal(window.end)
        };
        (window.start, start, window.end, end, window.tau)
    }

    /// This coupon with `payoff` on its rate.
    #[must_use]
    pub fn with_payoff(mut self, payoff: RatePayoff) -> Self {
        self.payoff = Some(payoff);
        self
    }

    /// This coupon with its stub reading the index as `rule` says.
    ///
    /// `IndexTenor` reads the index's full Designated Maturity from the accrual
    /// start; `OwnAccrual` projects
    /// over the accrual period itself (the default); `Interpolated` blends the
    /// two named tenors by ISDA 2006 §8.3 linear interpolation.
    ///
    /// # Errors
    /// [`StubInterpolationError`](crate::cashflows::legs::StubInterpolationError) if the interpolated stub's tenors do not
    /// bracket the stub's length.
    pub fn with_stub(
        mut self,
        index: &crate::statics::indices::IborIndex,
        rule: &crate::cashflows::legs::StubRule,
    ) -> Result<Self, crate::cashflows::legs::StubInterpolationError> {
        use crate::cashflows::legs::{index_tenor_window, term_fixing_window};
        match rule {
            crate::cashflows::legs::StubRule::IndexTenor => {
                self.fixing_window = Some(index_tenor_window(index, self.accrual_start));
            }
            crate::cashflows::legs::StubRule::OwnAccrual => {
                self.fixing_window =
                    term_fixing_window(index, self.accrual_start, self.accrual_end);
            }
            crate::cashflows::legs::StubRule::Interpolated { shorter, longer } => {
                self.interpolation = crate::cashflows::legs::interpolated_stub(
                    index,
                    shorter,
                    longer,
                    self.accrual_start,
                    self.accrual_end,
                )?;
            }
        }
        Ok(self)
    }

    /// The rate a coupon carrying an option on its rate is worth.
    ///
    /// A printed reset pays [`RatePayoff::settle`] of its rate. Otherwise the
    /// forward rate `r = g·F + s` — `F` the index forward, or the §8.3 blend
    /// for an interpolated stub — with each option on it an optionlet on the
    /// index at `(K − s)/g`, times `|g|`, a negative gearing swapping calls
    /// for puts; Bachelier or Black-76 by the surface's convention, the vol
    /// read in the mode at the fixing and the index tenor. A collar is
    /// `r − caplet(cap) + floorlet(floor)`; a digital is its call spread
    /// (see [`Digital`]).
    fn optioned_rate<R: Scalar, C: crate::cashflows::legs::CurveByIndex<R> + ?Sized>(
        &self,
        payoff: &RatePayoff,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<R, CashflowError> {
        payoff.check().map_err(CashflowError::MalformedPayoff)?;
        let plain = IborCoupon {
            payoff: None,
            ..self.clone()
        };
        let rate = AnyCoupon::Ibor(plain).rate_with(curves, fixings, as_of)?;
        let reset = self.fixing_date.unwrap_or(self.accrual_start);
        // A reset before today, or one today already published, pays its
        // print settled; `rate_with` has read it from the store.
        if reset < as_of
            || (reset == as_of && fixings.published(&self.index, reset).is_some())
            || self.gearing == 0.0
        {
            return Ok(payoff.settle(rate));
        }
        let expiry = DayCountFraction::Act365Fixed.year_fraction(as_of, reset);
        let terms = OptionTerms {
            gearing: self.gearing,
            spread: self.spread,
            currency: self.currency,
            expiry,
            variance: expiry,
            tenor: index_tenor_years(&self.index).unwrap_or(self.accrual),
        };
        optioned(payoff, rate, &terms, curves)
    }
}

/// What the optionlets on a coupon's rate read: the rate's gearing and
/// spread, the currency whose cap vols price them, the time the vol is read
/// at and the time its variance accrues over, and the surface's tenor column.
struct OptionTerms {
    gearing: f64,
    spread: f64,
    currency: Currency,
    expiry: f64,
    variance: f64,
    tenor: f64,
}

/// A coupon rate `rate = g·F + s` still to fix, with `payoff` on it: each
/// option an optionlet on the index at `(K − s)/g`, times `|g|`, a negative
/// gearing swapping calls for puts; Bachelier or Black-76 by the surface's
/// convention, the vol read in the mode at `terms.expiry` and the tenor, its
/// variance over `terms.variance`. A collar is `r − caplet(cap) +
/// floorlet(floor)`; a digital is its call spread (see [`Digital`]).
fn optioned<R: Scalar, C: crate::cashflows::legs::CurveByIndex<R> + ?Sized>(
    payoff: &RatePayoff,
    rate: R,
    terms: &OptionTerms,
    curves: &C,
) -> Result<R, CashflowError> {
    let vols = curves
        .cap_vol(terms.currency)
        .ok_or(CashflowError::PayoffWithoutCapVols {
            currency: terms.currency,
        })?;
    let forward = (rate - terms.spread) / terms.gearing;
    let optionlet = |index_strike: f64, kind| -> Result<R, CashflowError> {
        let vol = vols
            .vol_at(terms.expiry, terms.tenor, forward, index_strike)
            .map_err(crate::marketdata::MarketDataError::from)?;
        vols.undiscounted(forward, index_strike, vol, terms.variance, kind)
            .map_err(|_| CashflowError::PayoffNotLognormal)
    };
    compose_payoff(payoff, rate, terms.gearing, terms.spread, optionlet)
}

/// `payoff` on a coupon rate `rate = g·X + s` still to fix, whatever `X`
/// observes: the payoff axis of the coupon layer, composed over any
/// observation that prices an optionlet on itself. `optionlet(k, kind)` is
/// the undiscounted option on `X` at `k`, in the coupon's payment terms. Each
/// option on the rate at `K` is one on `X` at `(K − s)/g`, times `|g|`, a
/// negative gearing swapping calls for puts. A collar is `r − caplet(cap) +
/// floorlet(floor)`; a digital is its call spread (see [`Digital`]).
///
/// # Errors
/// The optionlet's own.
pub(crate) fn compose_payoff<R: Scalar, E>(
    payoff: &RatePayoff,
    rate: R,
    gearing: f64,
    spread: f64,
    optionlet: impl Fn(f64, crate::models::analytic::OptionKind) -> Result<R, E>,
) -> Result<R, E> {
    use crate::models::analytic::OptionKind;
    let scale = gearing.abs();
    // The caplet (`call`) or floorlet on the rate at `strike`.
    let option = |strike: f64, call: bool| -> Result<R, E> {
        let kind = if call == (gearing > 0.0) {
            OptionKind::Call
        } else {
            OptionKind::Put
        };
        Ok(optionlet((strike - spread) / gearing, kind)? * scale)
    };
    match payoff {
        RatePayoff::Collar(collar) => {
            let mut worth = rate;
            if let Some(cap) = collar.cap {
                worth = worth - option(cap, true)?;
            }
            if let Some(floor) = collar.floor {
                worth = worth + option(floor, false)?;
            }
            Ok(worth)
        }
        RatePayoff::Digital(digital) => {
            let half = digital.gap / 2.0;
            let signed = |side: &DigitalStrike, value: R| if side.long { value } else { -value };
            let mut worth = if digital.naked {
                R::additive_identity()
            } else {
                rate
            };
            if let Some(call) = &digital.call {
                let k = call.strike;
                let spread = (option(k - half, true)? - option(k + half, true)?) / digital.gap;
                let value = match call.payoff {
                    Some(cash) => spread * cash,
                    None => spread * k + option(k, true)?,
                };
                worth = worth + signed(call, value);
            }
            if let Some(put) = &digital.put {
                let k = put.strike;
                let spread = (option(k + half, false)? - option(k - half, false)?) / digital.gap;
                let value = match put.payoff {
                    Some(cash) => spread * cash,
                    None => spread * k - option(k, false)?,
                };
                worth = worth + signed(put, value);
            }
            Ok(worth)
        }
    }
}

/// The registered tenor of the IBOR index `code`, in years, when the
/// registry holds it.
fn index_tenor_years(code: &str) -> Option<f64> {
    use crate::statics::indices::{AnyIndex, registry};
    match registry::lookup(code)? {
        AnyIndex::Ibor(index) => index.tenor.in_months().map(|m| f64::from(m) / 12.0),
        _ => None,
    }
}

/// One daily observation of an overnight index.
///
/// Built curve-free when the coupon is resolved, so a valuation walks dates
/// rather than a calendar.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Observation {
    /// The day's rate period start.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub start: Date,
    /// Its end.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub end: Date,
    /// The day's year fraction on the index's day count.
    pub tau: f64,
    /// The year fraction the day's rate accrues over in the coupon: `tau` on a
    /// plain strip; the interest day's own fraction under a lookback or a rate
    /// cut-off, where the rate read is another day's.
    pub weight: f64,
}

impl Observation {
    /// A plain day: its rate accrues over its own span.
    #[must_use]
    pub fn plain(start: Date, end: Date, tau: f64) -> Self {
        Self {
            start,
            end,
            tau,
            weight: tau,
        }
    }
}

/// A compounded overnight (RFR) coupon.
///
/// The period rate is `accumulate(rᵢ, τᵢ) / Στ`, geared and spread, where the
/// accumulation is the coupon's own — `∏(1 + rᵢ·τᵢ) − 1` compounded, `Σ rᵢ·τᵢ`
/// averaged. A day that has fixed contributes its realised rate; a day that has
/// not contributes the projected overnight forward, so an in-progress period
/// blends the two, whichever way they combine.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OvernightCoupon {
    /// Whether each observation compounds the margin.
    pub spread_compounding: OvernightSpreadCompounding,
    /// Decimal places in the final payment rate. None preserves full precision.
    pub rounding_precision: Option<u8>,
    /// Accrual start.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_start: Date,
    /// Accrual end.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_end: Date,
    /// Payment date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub payment_date: Date,
    /// The notional the coupon accrues on.
    pub notional: f64,
    /// Multiplicative gearing on the compounded rate.
    pub gearing: f64,
    /// Additive spread, as a decimal.
    pub spread: f64,
    /// The accrual day count.
    pub day_count: DayCountFraction,
    /// The accrual year fraction under `day_count`, evaluated once at build.
    pub accrual: f64,
    /// The payment date as a proleptic-Gregorian day number, computed once
    /// at build. The observation strip carries dates; only the payment is
    /// queried by ordinal.
    pub payment_ordinal: i32,
    /// The coupon's currency.
    pub currency: Currency,
    /// The overnight index this coupon observes.
    pub index: String,
    /// The daily observations, in order.
    pub observations: Vec<Observation>,
    /// `Σ weight` over `observations`, summed once at build — the denominator of
    /// the rate, whichever way the observations combine.
    pub total_tau: f64,
    /// Whether every observation's weight equals its tau — no lookback or
    /// cut-off — decided once at build with `total_tau`.
    pub plain_weights: bool,
    /// Whether each observation ends where the next starts, decided once at
    /// build with `total_tau`.
    pub contiguous: bool,
    /// The first start and last end of a contiguous strip, decided once at
    /// build with `total_tau`, so a coupon still wholly to come is projected
    /// without reading its observations; `None` for a broken or empty strip.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub whole: Option<(Date, Date)>,
    /// How the daily observations combine into one coupon rate.
    ///
    /// [`Compounded`](AccrualCompounding::Compounded) is the SOFR and ESTR
    /// convention, `(Π(1 + rᵢ·τᵢ) − 1)/Στ`;
    /// [`Simple`](AccrualCompounding::Simple) is the Fed Funds and Prime one,
    /// `Σ(rᵢ·τᵢ)/Στ`. They share this coupon's whole machinery — the strip, the
    /// fixings-first rule, the gearing and spread — and differ in nothing else,
    /// which is why this is a field and not a second variant.
    ///
    /// [`Continuous`](AccrualCompounding::Continuous) is **not** admitted: no
    /// market accrues an overnight leg that way, and the number it would
    /// produce reconciles to nothing. See [`OvernightCoupon::new`].
    pub accumulation: AccrualCompounding,
    /// An option on the coupon's compounded rate — a cap and floor, or a
    /// digital — or `None` for a plain coupon.
    pub payoff: Option<RatePayoff>,
    /// The cap on each daily rate before it accumulates, as a decimal.
    pub observation_cap: Option<f64>,
    /// The floor on each daily rate before it accumulates, as a decimal.
    pub observation_floor: Option<f64>,
}

/// Why an overnight coupon could not be built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OvernightCouponError {
    /// `Continuous` was offered as the accumulation. No market accrues an
    /// overnight leg continuously.
    ContinuousAccumulation,
}

impl core::fmt::Display for OvernightCouponError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            OvernightCouponError::ContinuousAccumulation => write!(
                f,
                "an overnight coupon cannot accrue continuously: no market \
                 quotes that accumulation, so the rate would reconcile to nothing"
            ),
        }
    }
}

impl std::error::Error for OvernightCouponError {}

/// The terms of an [`OvernightCoupon`], by name.
///
/// Every field is required; conventions beyond these are set on the built
/// value.
#[derive(Clone, Debug)]
pub struct OvernightCouponTerms {
    /// The start of the accrual period.
    pub accrual_start: Date,
    /// The end of the accrual period.
    pub accrual_end: Date,
    /// The date the coupon pays.
    pub payment_date: Date,
    /// The notional, in `currency`.
    pub notional: f64,
    /// The multiplier on the rate.
    pub gearing: f64,
    /// The spread over the rate, a decimal.
    pub spread: f64,
    /// The day count the period accrues on.
    pub day_count: DayCountFraction,
    /// The currency the coupon pays in.
    pub currency: Currency,
    /// The overnight index observed.
    pub index: String,
    /// The daily observations, in order.
    pub observations: Vec<Observation>,
    /// How the daily rates combine: compounded or averaged.
    pub accumulation: AccrualCompounding,
}

impl OvernightCoupon {
    /// Builds one overnight coupon, deriving the three fields that are a
    /// function of the others — the accrual year fraction, the payment ordinal,
    /// and `Στ` — so no caller can set them inconsistently.
    ///
    /// # Errors
    ///
    /// [`OvernightCouponError::ContinuousAccumulation`] if `accumulation` is
    /// [`AccrualCompounding::Continuous`]. The vocabulary carries three
    /// compoundings and an overnight leg admits two of them; this is the seam
    /// where the third is turned away.
    ///
    /// This is a *checked* constructor, not a gate: the struct's fields are
    /// public, as every cashflow's are, so a literal can still be written
    /// around it. The refusal that runs for every coupon however it was built
    /// is in [`AnyCoupon::rate`], which errors rather than returning a number
    /// no market would recognise.
    pub fn new(terms: OvernightCouponTerms) -> Result<Self, OvernightCouponError> {
        let OvernightCouponTerms {
            accrual_start,
            accrual_end,
            payment_date,
            notional,
            gearing,
            spread,
            day_count,
            currency,
            index,
            observations,
            accumulation,
        } = terms;
        if accumulation == AccrualCompounding::Continuous {
            return Err(OvernightCouponError::ContinuousAccumulation);
        }
        Ok(Self {
            accrual_start,
            accrual_end,
            payment_date,
            notional,
            gearing,
            spread,
            day_count,
            accrual: day_count.year_fraction(accrual_start, accrual_end),
            payment_ordinal: crate::dates::ordinal(payment_date),
            currency,
            index,
            spread_compounding: OvernightSpreadCompounding::Simple,
            rounding_precision: None,
            total_tau: observations.iter().map(|o| o.weight).sum(),
            plain_weights: observations.iter().all(|o| o.weight == o.tau),
            contiguous: observations.windows(2).all(|w| w[0].end == w[1].start),
            whole: whole_run(&observations),
            observations,
            accumulation,
            payoff: None,
            observation_cap: None,
            observation_floor: None,
        })
    }

    /// The times an option on this coupon's rate reads, as of `as_of`:
    /// the vol at the last fixing, and the variance over the first fixing
    /// plus a third of the fixings still ahead, measured on the fixing dates
    /// rather than the accrual dates. A period under way floors its first
    /// fixing at today. `None` for a coupon with no observations.
    #[must_use]
    pub fn option_times(&self, as_of: Date) -> Option<(Date, f64, f64)> {
        let first = self.observations.first()?.start;
        let last = self.observations.last()?.start;
        let t = |d: Date| {
            DayCountFraction::Act365Fixed
                .year_fraction(as_of, d)
                .max(0.0)
        };
        let (start, end) = (t(first), t(last));
        Some((last, end, start + (end - start) / 3.0))
    }

    /// Whether every observation has fixed as of `as_of`: the last is before
    /// today, or today and published.
    fn fully_fixed<R: Scalar>(&self, fixings: &FixingsView<'_, R>, as_of: Date) -> bool {
        self.observations.last().is_none_or(|o| {
            o.start < as_of
                || (o.start == as_of && fixings.published(&self.index, o.start).is_some())
        })
    }

    /// The rate an overnight coupon carrying an option on its rate is worth:
    /// once every observation has fixed, the payoff settled on the realised
    /// rate; before, the options priced off the cap vols over
    /// [`option_times`](Self::option_times).
    fn optioned_rate<R: Scalar, C: crate::cashflows::legs::CurveByIndex<R> + ?Sized>(
        &self,
        payoff: &RatePayoff,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<R, CashflowError> {
        payoff.check().map_err(CashflowError::MalformedPayoff)?;
        let rate = self.rate(curves.curve_of(Some(&self.index)), fixings, as_of)?;
        if self.fully_fixed(fixings, as_of) || self.gearing == 0.0 {
            return Ok(payoff.settle(rate));
        }
        let Some((_, expiry, variance)) = self.option_times(as_of) else {
            return Ok(payoff.settle(rate));
        };
        let terms = OptionTerms {
            gearing: self.gearing,
            spread: self.simple_spread(),
            currency: self.currency,
            expiry,
            variance,
            tenor: DayCountFraction::Act365Fixed
                .year_fraction(self.accrual_start, self.accrual_end),
        };
        optioned(payoff, rate, &terms, curves)
    }
}

impl OvernightCoupon {
    /// The coupon's rate in mode `R`, as of `as_of`: its daily observations
    /// accumulated — realised days from `fixings`, today's if it has printed,
    /// the rest projected off `fwd` — geared and spread.
    ///
    /// The one place the strip becomes a rate, shared by the coupon and by a
    /// future settling on the same strip.
    ///
    /// # Errors
    /// [`CashflowError::MarketData`] for a missing historical fixing;
    /// [`CashflowError::Curve`] for a curve query, or where a day needs a
    /// projection and no forward curve was supplied.
    pub fn rate<R: Scalar>(
        &self,
        fwd: Option<&dyn YieldCurve<R>>,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<R, CashflowError> {
        self.spread_compounding
            .validate(self.accumulation, self.spread, self.rounding_precision)
            .map_err(|e| CashflowError::Curve(CurveError::Malformed(e.message())))?;
        let total_tau = self.total_tau;
        if total_tau <= 0.0 {
            return Ok(R::from(self.spread));
        }
        // The one line the two conventions differ in. Everything before
        // it — the strip, the fixings-first rule, the day count — and
        // everything after it is shared.
        let rate = match self.accumulation {
            AccrualCompounding::Compounded => {
                return Ok(self.rate_of_growth(compounded_growth(self, fwd, fixings, as_of)?));
            }
            AccrualCompounding::Simple => averaged_sum(self, fwd, fixings, as_of)? / total_tau,
            // The constructor refuses it, so no coupon built through it
            // lands here. Matched by name, and answered with an error
            // rather than `unreachable!`, so a new accumulation arriving
            // in the vocabulary fails to compile here instead of
            // panicking at a desk.
            AccrualCompounding::Continuous => {
                return Err(CashflowError::Curve(CurveError::Malformed(
                    "an overnight leg cannot accrue continuously",
                )));
            }
        };
        Ok(rate.affine(self.gearing, self.simple_spread()))
    }

    /// The coupon's rate from its compounded growth, geared and spread.
    #[inline]
    fn rate_of_growth<R: Scalar>(&self, growth: R) -> R {
        ((growth - 1.0) / self.total_tau).affine(self.gearing, self.simple_spread())
    }

    /// The run of days a plain compounded coupon wholly after `as_of` projects
    /// as one discount-factor ratio; `None` for any coupon
    /// [`rate`](Self::rate) has to work out another way, or refuse.
    #[inline]
    pub(crate) fn projected_run(&self, as_of: Date) -> Option<(Date, Date)> {
        let plain = self.contiguous
            && self.payoff.is_none()
            && self.accumulation == AccrualCompounding::Compounded
            && self.total_tau > 0.0
            && telescopes(self)
            && self
                .spread_compounding
                .validate(self.accumulation, self.spread, self.rounding_precision)
                .is_ok();
        self.whole.filter(|(start, _)| plain && *start > as_of)
    }

    /// What a coupon with a [`projected_run`](Self::projected_run) pays, from
    /// the discount factors at the run's two ends: the payment
    /// [`AnyCoupon::project_with`] makes of it, operation for operation.
    #[inline]
    pub(crate) fn projected_amount<R: Scalar>(&self, df_start: R, df_end: R) -> R {
        let growth = R::multiplicative_identity() * (df_start / df_end);
        self.settled(self.rate_of_growth(growth)) * (self.notional * self.accrual)
    }

    pub(crate) fn simple_spread(&self) -> f64 {
        if self.spread_compounding == OvernightSpreadCompounding::Daily {
            0.0
        } else {
            self.spread
        }
    }

    /// Round the payment rate only. Risk uses the smooth rate sensitivity at
    /// the settled value. Reprice shocked markets to measure settlement jumps.
    pub(crate) fn settled<R: Scalar>(&self, rate: R) -> R {
        let Some(p) = self.rounding_precision else {
            return rate;
        };
        let scale = 10.0_f64.powi(i32::from(p));
        let raw = rate.value();
        let rounded = (raw * scale).round() / scale;
        rate - R::from(raw) + rounded
    }
}

/// A CPI coupon: `notional · rate · tau · I(end)/base`, paid on the payment
/// date — a real rate on a notional carried up by a price index.
///
/// `I(end)` is the index observed for the accrual end under the index's own
/// lag and interpolation — the observation a linker's coupon and an inflation
/// swap's ratio make, read through the same seam — a published print first
/// and the inflation curve otherwise. `base_index` is the contract's base
/// level, stated on the term sheet, not observed.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CpiCoupon {
    /// Accrual start.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_start: Date,
    /// Accrual end, and the date the index is observed for.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_end: Date,
    /// Payment date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub payment_date: Date,
    /// The notional before indexation. Contract data.
    pub notional: f64,
    /// The real rate, as a decimal. Contract data.
    pub fixed_rate: f64,
    /// The accrual day count.
    pub day_count: DayCountFraction,
    /// The accrual year fraction under `day_count`, evaluated once at build.
    pub accrual: f64,
    /// The payment date as a proleptic-Gregorian day number.
    pub payment_ordinal: i32,
    /// The coupon's currency.
    pub currency: Currency,
    /// The price index's registry code, the key its curve and prints are
    /// stored under (`US-CPI-U`, `UK-RPI`).
    pub index: String,
    /// The observation lag, in months.
    pub lag_months: u32,
    /// The base index level the ratio is taken against. Contract data.
    pub base_index: f64,
}

/// A CPI coupon leg's indexed notional: `notional · (I(T)/base − 1)` where
/// it pays the growth only, or `notional · I(T)/base`, `I(T)` the index observed for `observation`
/// under the index's lag and interpolation, as a [`CpiCoupon`] observes its
/// accrual end.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CpiRedemption {
    /// The payment date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub payment_date: Date,
    /// The payment date as a proleptic-Gregorian day number.
    pub payment_ordinal: i32,
    /// The notional before indexation. Contract data.
    pub notional: f64,
    /// The currency.
    pub currency: Currency,
    /// The price index's registry code.
    pub index: String,
    /// The observation lag, in months.
    pub lag_months: u32,
    /// The base index level. Contract data.
    pub base_index: f64,
    /// The date the index is observed for — the leg's last accrual end.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub observation: Date,
    /// Whether only the notional's growth is paid.
    pub growth_only: bool,
    /// The date the base level stands for — the start of the indexation,
    /// which a payoff's annualised strikes are measured from. Needed only by
    /// a payoff.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub base_date: Option<Date>,
    /// A collar on the indexed notional, or `None`. Its bounds are annualised
    /// zero-coupon rates `k`: the ratio `I(T)/base` is held within
    /// `[(1+k_floor)^τ, (1+k_cap)^τ]`, `τ = ACT/365F(base_date, observation)`
    /// — a linker's deflation floor is `floor = 0`. Still to fix, each bound
    /// is a zero-coupon optionlet on the ratio off the index's CPI vol surface
    /// (see [`crate::marketdata::inflation_vol::CpiVolSurface`]).
    pub payoff: Option<RatePayoff>,
}

impl CpiRedemption {
    /// This notional with `payoff` on its indexed growth, strikes annualised
    /// from `base_date`.
    #[must_use]
    pub fn with_payoff(mut self, payoff: RatePayoff, base_date: Date) -> Self {
        self.payoff = Some(payoff);
        self.base_date = Some(base_date);
        self
    }

    /// What the notional pays per unit of notional — the ratio `I(T)/base`,
    /// less one where only the growth is paid — with its collar, as of
    /// `as_of`: settled on a published observation, otherwise the rate less a
    /// zero-coupon call at the cap plus a put at the floor, through
    /// the coupon layer's payoff composition.
    ///
    /// # Errors
    /// [`CashflowError::NoIndexForCoupon`] where `curves` holds no inflation
    /// for the index; [`CashflowError::MalformedPayoff`] for a digital or an
    /// unanchored strike; [`CashflowError::PayoffWithoutCpiVols`] where an
    /// option still to fix meets no CPI vols; the curve's own errors.
    pub fn rate_with<R: Scalar, C: crate::cashflows::legs::CurveByIndex<R> + ?Sized>(
        &self,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<R, CashflowError> {
        let level = curves
            .index_level(&self.index, self.lag_months, self.observation)?
            .ok_or_else(|| CashflowError::NoIndexForCoupon {
                index: self.index.clone(),
            })?;
        let ratio = level / self.base_index;
        let less = if self.growth_only { 1.0 } else { 0.0 };
        let rate = ratio - less;
        let Some(payoff) = &self.payoff else {
            return Ok(rate);
        };
        payoff.check().map_err(CashflowError::MalformedPayoff)?;
        let RatePayoff::Collar(collar) = payoff else {
            return Err(CashflowError::MalformedPayoff(
                PayoffError::DigitalOnCpiNotional,
            ));
        };
        let tau = self
            .base_date
            .map(|b| DayCountFraction::Act365Fixed.year_fraction(b, self.observation))
            .filter(|t| *t > 0.0)
            .ok_or(CashflowError::MalformedPayoff(
                PayoffError::UnanchoredCpiStrike,
            ))?;
        // Each annualised bound as a bound on the notional's own rate.
        let on_rate = |k: f64| (1.0 + k).powf(tau) - less;
        let mapped = RatePayoff::Collar(Collar {
            cap: collar.cap.map(on_rate),
            floor: collar.floor.map(on_rate),
        });
        let time = crate::marketdata::inflation_vol::optionlet_time(
            as_of,
            self.observation,
            self.lag_months,
        );
        if time <= 0.0
            || observation_published(&self.index, self.observation, self.lag_months, fixings)
        {
            return Ok(mapped.settle(rate));
        }
        let vols =
            curves
                .cpi_vol(&self.index)
                .ok_or_else(|| CashflowError::PayoffWithoutCpiVols {
                    index: self.index.clone(),
                })?;
        compose_payoff(&mapped, rate, 1.0, -less, |ratio_strike, kind| {
            crate::marketdata::inflation_vol::zero_coupon_optionlet(
                vols,
                ratio,
                ratio_strike,
                ratio_strike.powf(1.0 / tau) - 1.0,
                time,
                kind,
            )
            .map_err(|_| CashflowError::PayoffNotLognormal)
        })
    }
}

/// Whether every month the observation of `index` for `date` at `lag_months`
/// reads is published — the observed level is then known, and an option on
/// it is its intrinsic value.
pub(crate) fn observation_published<R: Scalar>(
    index: &str,
    date: Date,
    lag_months: u32,
    fixings: &FixingsView<'_, R>,
) -> bool {
    use crate::statics::indices::registry;
    let (m0, blend) = registry::price_months(index, date, lag_months, None).unwrap_or_else(|| {
        (
            crate::curves::inflation::lagged_observation(date, lag_months),
            None,
        )
    });
    // The following month enters only with a weight: on the first of a month
    // the observation is the lagged month's print alone.
    let m1 = blend.and_then(|(m, weight)| (weight != 0.0).then_some(m));
    fixings.try_fixing(index, m0).is_some()
        && m1.is_none_or(|m| fixings.try_fixing(index, m).is_some())
}

/// A year-on-year inflation coupon: `notional · τ · (g · (I(end)/I(start) − 1)
/// + s)`, each level the price index observed under the index's lag and
/// interpolation, paid on `payment_date`. A `payoff` caps, floors or digitises the rate as on an IBOR
/// coupon, each option a year-on-year optionlet off the index's YoY vol
/// surface (see [`crate::marketdata::inflation_vol`]).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct YoyInflationCoupon {
    /// Accrual start, and the date the opening level is observed for.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_start: Date,
    /// Accrual end, and the date the closing level is observed for.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_end: Date,
    /// Payment date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub payment_date: Date,
    /// The notional. Contract data.
    pub notional: f64,
    /// Multiplicative gearing on the year-on-year rate.
    pub gearing: f64,
    /// Additive spread, as a decimal.
    pub spread: f64,
    /// The accrual day count.
    pub day_count: DayCountFraction,
    /// The accrual year fraction under `day_count`, evaluated once at build.
    pub accrual: f64,
    /// The payment date as a proleptic-Gregorian day number.
    pub payment_ordinal: i32,
    /// The coupon's currency.
    pub currency: Currency,
    /// The price index's registry code.
    pub index: String,
    /// The observation lag, in months.
    pub lag_months: u32,
    /// An option on the coupon's rate, or `None` for a plain coupon.
    pub payoff: Option<RatePayoff>,
}

impl YoyInflationCoupon {
    /// A plain coupon on `index` over `[accrual_start, accrual_end]`, paid on
    /// `payment_date`, observing at `lag_months`, ungeared and unspread.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        accrual_start: Date,
        accrual_end: Date,
        payment_date: Date,
        notional: f64,
        currency: Currency,
        index: impl Into<String>,
        lag_months: u32,
        day_count: DayCountFraction,
    ) -> Self {
        Self {
            accrual_start,
            accrual_end,
            payment_date,
            notional,
            gearing: 1.0,
            spread: 0.0,
            day_count,
            accrual: day_count.year_fraction(accrual_start, accrual_end),
            payment_ordinal: crate::dates::ordinal(payment_date),
            currency,
            index: index.into(),
            lag_months,
            payoff: None,
        }
    }

    /// This coupon paying `gearing · YoY + spread`.
    #[must_use]
    pub fn geared(mut self, gearing: f64, spread: f64) -> Self {
        self.gearing = gearing;
        self.spread = spread;
        self
    }

    /// This coupon with `payoff` on its rate.
    #[must_use]
    pub fn with_payoff(mut self, payoff: RatePayoff) -> Self {
        self.payoff = Some(payoff);
        self
    }

    /// The year-on-year forward `I(end)/I(start) − 1`, each level read as
    /// every indexed product reads it: a print first, the curve otherwise.
    ///
    /// # Errors
    /// [`CashflowError::NoIndexForCoupon`] where `curves` holds no inflation
    /// for the index; the curve's own errors.
    pub fn forward<R: Scalar, C: crate::cashflows::legs::CurveByIndex<R> + ?Sized>(
        &self,
        curves: &C,
    ) -> Result<R, CashflowError> {
        let level = |date: Date| -> Result<R, CashflowError> {
            curves
                .index_level(&self.index, self.lag_months, date)?
                .ok_or_else(|| CashflowError::NoIndexForCoupon {
                    index: self.index.clone(),
                })
        };
        Ok(level(self.accrual_end)? / level(self.accrual_start)? - 1.0)
    }

    /// Whether every month the closing observation reads is published — the
    /// coupon's rate is then known, and its option is its intrinsic value.
    fn closing_published<R: Scalar>(&self, fixings: &FixingsView<'_, R>) -> bool {
        observation_published(&self.index, self.accrual_end, self.lag_months, fixings)
    }

    /// The undiscounted year-on-year optionlet on `forward` at the index
    /// strike `strike`: Bachelier on a normal surface, Black-76 on
    /// `F + d, K + d` on a lognormal one displaced by `d`; the vol read at the
    /// optionlet time `ACT/365F(first of the month of (as_of − lag), end − lag)`
    /// and `strike`, the variance accruing over that time. A time not after
    /// the vol's base date is the intrinsic value.
    ///
    /// # Errors
    /// [`CashflowError::PayoffWithoutYoyVols`] where `curves` holds no YoY
    /// vols for the index; [`CashflowError::PayoffNotLognormal`] where a
    /// lognormal surface meets a non-positive displaced forward or strike.
    pub fn optionlet<R: Scalar, C: crate::cashflows::legs::CurveByIndex<R> + ?Sized>(
        &self,
        forward: R,
        strike: f64,
        kind: crate::models::analytic::OptionKind,
        curves: &C,
        as_of: Date,
    ) -> Result<R, CashflowError> {
        use crate::marketdata::rate_vol::VolConvention;
        use crate::models::analytic::{bachelier, black76};
        let vols =
            curves
                .yoy_vol(&self.index)
                .ok_or_else(|| CashflowError::PayoffWithoutYoyVols {
                    index: self.index.clone(),
                })?;
        let time = crate::marketdata::inflation_vol::optionlet_time(
            as_of,
            self.accrual_end,
            self.lag_months,
        );
        if time <= 0.0 {
            return Ok(((forward - strike) * kind.sign()).max(&R::additive_identity()));
        }
        let vol = vols.vol(time, strike);
        match vols.convention() {
            VolConvention::Normal => Ok(bachelier(forward, strike, vol, time, kind)),
            VolConvention::Lognormal => {
                let d = vols.displacement();
                black76(forward + d, strike + d, vol, time, kind)
                    .map_err(|_| CashflowError::PayoffNotLognormal)
            }
        }
    }

    /// One undiscounted year-on-year option on this coupon's own forward at
    /// `strike`, as of `as_of` — what a YoY caplet or floorlet on the period
    /// pays per unit of `N·τ`: the intrinsic value once the closing
    /// observation is published or the optionlet time has run out, the
    /// [`optionlet`](Self::optionlet) otherwise.
    ///
    /// # Errors
    /// As [`forward`](Self::forward) and [`optionlet`](Self::optionlet).
    pub fn option_rate<R: Scalar, C: crate::cashflows::legs::CurveByIndex<R> + ?Sized>(
        &self,
        strike: f64,
        kind: crate::models::analytic::OptionKind,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<R, CashflowError> {
        let forward = self.forward(curves)?;
        if self.closing_published(fixings) {
            return Ok(((forward - strike) * kind.sign()).max(&R::additive_identity()));
        }
        self.optionlet(forward, strike, kind, curves, as_of)
    }

    /// The coupon rate `g·F + s` with its payoff, as of `as_of`: a settled
    /// payoff on a known rate, otherwise the coupon layer's payoff composed
    /// over [`optionlet`](Self::optionlet).
    ///
    /// # Errors
    /// As [`forward`](Self::forward) and [`optionlet`](Self::optionlet); a
    /// malformed payoff.
    pub fn rate_with<R: Scalar, C: crate::cashflows::legs::CurveByIndex<R> + ?Sized>(
        &self,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<R, CashflowError> {
        let forward = self.forward(curves)?;
        let rate = forward * self.gearing + self.spread;
        let Some(payoff) = &self.payoff else {
            return Ok(rate);
        };
        payoff.check().map_err(CashflowError::MalformedPayoff)?;
        let time = crate::marketdata::inflation_vol::optionlet_time(
            as_of,
            self.accrual_end,
            self.lag_months,
        );
        if time <= 0.0 || self.gearing == 0.0 || self.closing_published(fixings) {
            return Ok(payoff.settle(rate));
        }
        compose_payoff(payoff, rate, self.gearing, self.spread, |k, kind| {
            self.optionlet(forward, k, kind, curves, as_of)
        })
    }
}

/// A CMS coupon: `notional · τ · (g · CMS + s)`, the CMS rate the swap
/// index `template` at `tenor` fixes on `fixing_date` — in advance, by the
/// index's fixing lag — convexity-adjusted by linear TSR at
/// `mean_reversion` and paid on `payment_date`.
/// A `payoff` caps, floors or digitises the rate as on an IBOR coupon.
///
/// It holds the swap index by its codes, resolved when priced: the index is
/// a market-layer type. Its rate needs the discount curve and the swaption
/// smile as well as a projection, so only a source that answers
/// [`CurveByIndex::cms_rate`](crate::cashflows::legs::CurveByIndex::cms_rate)
/// can project it; a print under `fixing_key` settles it anywhere.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CmsCoupon {
    /// Accrual start.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_start: Date,
    /// Accrual end.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_end: Date,
    /// The payment date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub payment_date: Date,
    /// The payment date as a proleptic-Gregorian day number.
    pub payment_ordinal: i32,
    /// The CMS rate's fixing date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub fixing_date: Date,
    /// The notional.
    pub notional: f64,
    /// Multiplier on the CMS rate.
    pub gearing: f64,
    /// Added to the geared rate, as a decimal.
    pub spread: f64,
    /// The accrual day count.
    pub day_count: DayCountFraction,
    /// The accrual year fraction.
    pub accrual: f64,
    /// The coupon's currency.
    pub currency: Currency,
    /// The fixed-versus-IBOR swap template the index is quoted on.
    pub template: String,
    /// The swap tenor.
    pub tenor: crate::statics::time::period::Period,
    /// The projection key of the swap's floating index — the curve the CMS
    /// rate's forward reads.
    pub projection: String,
    /// The key the swap index's prints are stored under.
    pub fixing_key: String,
    /// The mean reversion the linear TSR slope is taken at.
    pub mean_reversion: f64,
    /// An option on the rate `g · CMS + s`, or `None` for a plain coupon.
    pub payoff: Option<RatePayoff>,
    /// A second swap index whose rate is subtracted, making the observation
    /// a spread of two, or `None`.
    pub spread_against: Option<Box<CmsSpreadLeg>>,
    /// The index swap the rate observes on `fixing_date`, built with the
    /// coupon, or `None` where the template could not build it — the rate is
    /// then refused when priced, naming why.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub underlying: Option<std::sync::Arc<CmsUnderlying>>,
}

/// The two legs of the swap a CMS rate observes: what its forward, its
/// annuity and its convexity adjustment are read from.
#[derive(Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CmsUnderlying {
    /// The index swap's fixed leg, at a zero rate on a unit notional.
    pub fixed: crate::cashflows::legs::Leg,
    /// The index swap's floating leg.
    pub floating: crate::cashflows::legs::Leg,
}

#[cfg(feature = "serde")]
crate::persist::undated!(CmsUnderlying);

impl std::fmt::Debug for CmsUnderlying {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CmsUnderlying")
            .field("fixed_coupons", &self.fixed.coupons().len())
            .field("floating_coupons", &self.floating.coupons().len())
            .finish()
    }
}

/// The swap index a CMS spread coupon subtracts, and the correlation that
/// joins its rate to the first's.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CmsSpreadLeg {
    /// The fixed-versus-IBOR swap template the index is quoted on.
    pub template: String,
    /// The swap tenor.
    pub tenor: crate::statics::time::period::Period,
    /// The projection key of the swap's floating index.
    pub projection: String,
    /// The key the index's prints are stored under.
    pub fixing_key: String,
    /// Where the correlation between the two rates comes from.
    pub correlation: CmsSpreadCorrelation,
    /// This index's swap on the coupon's fixing date, as
    /// [`CmsCoupon::underlying`] holds the first index's.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub underlying: Option<std::sync::Arc<CmsUnderlying>>,
}

/// Where a CMS spread coupon's rate-to-rate correlation comes from.
///
/// A contract correlation is a term of the trade and has no risk row; a
/// market correlation is the market's mark for the coupon's pair of swap
/// indices, pinned by
/// [`MarketContext::with_cms_spread_correlation`](crate::market::store::MarketContext::with_cms_spread_correlation),
/// and carries one on the correlation axis. A desk marks one correlation per
/// pair, calibrated to quoted spread options, so the market variant needs no
/// key of its own: the pair is the key.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CmsSpreadCorrelation {
    /// A correlation in `[-1, 1]` stated on the trade.
    Contract(f64),
    /// The market's correlation for the coupon's two swap indices.
    Market,
}

impl From<f64> for CmsSpreadCorrelation {
    fn from(correlation: f64) -> Self {
        CmsSpreadCorrelation::Contract(correlation)
    }
}

/// A spelling that names no CMS spread correlation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CmsSpreadCorrelationParseError(pub String);

impl std::fmt::Display for CmsSpreadCorrelationParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:?} names no CMS spread correlation: give a number (the contract's) or \
             \"Market\" (the market's mark for the pair of swap indices)",
            self.0
        )
    }
}

impl std::error::Error for CmsSpreadCorrelationParseError {}

/// A window an IBOR coupon's rate spans that the index itself states, as
/// opposed to an explicit pair of dates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FixingWindowRule {
    /// From the value date of the accrual start to the value date of the
    /// accrual end.
    ValueDates,
    /// From the value date of the accrual start over the index's own tenor.
    IndexTenor,
}

impl_vocabulary! {
    FixingWindowRule, "fixing window";
    ValueDates => "value_dates";
    IndexTenor => "index_tenor";
}

/// `"Market"` in any case, or a number read as a contract correlation.
impl std::str::FromStr for CmsSpreadCorrelation {
    type Err = CmsSpreadCorrelationParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if crate::core::vocabulary::eq_normalized(s, "Market") {
            return Ok(CmsSpreadCorrelation::Market);
        }
        s.trim()
            .parse::<f64>()
            .map(CmsSpreadCorrelation::Contract)
            .map_err(|_| CmsSpreadCorrelationParseError(s.to_owned()))
    }
}

impl CmsCoupon {
    /// What the coupon pays when its fixing is published — the rate geared,
    /// spread and settled through its payoff — or `None` while it is still
    /// to fix. A fixing before today must be published: see
    /// [`FixingsView::observe`].
    ///
    /// # Errors
    /// A missing historical print; a malformed payoff.
    pub fn settled<R: Scalar>(
        &self,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<Option<R>, CashflowError> {
        if let Some(payoff) = &self.payoff {
            payoff.check().map_err(CashflowError::MalformedPayoff)?;
        }
        let Some(first) = fixings.observe(&self.fixing_key, self.fixing_date, as_of)? else {
            return Ok(None);
        };
        // A spread fixes when both its rates are printed.
        let fixed = match &self.spread_against {
            None => first,
            Some(minus) => match fixings.observe(&minus.fixing_key, self.fixing_date, as_of)? {
                Some(second) => first - second,
                None => return Ok(None),
            },
        };
        let rate = fixed * self.gearing + self.spread;
        Ok(Some(self.payoff.map_or(rate, |payoff| payoff.settle(rate))))
    }
}

/// One fixing a range accrual observes, and how many calendar days read it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RangeObservation {
    /// The fixing date: the latest business day on or before each day it
    /// covers.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub fixing_date: Date,
    /// The index's own rate window from the fixing's value date.
    pub window: FixingWindow,
    /// The calendar days of the accrual period that observe this fixing.
    pub days: u32,
}

/// A range accrual: `notional · rate · tau · (days in range) / (days)`, each
/// calendar day of the accrual period in range when the index's fixing it
/// observes lies in `[lower, upper]` (a missing bound is open).
///
/// **By digital replication.** A day still to fix is in range with the
/// probability `P(R > lower) − P(R > upper)`, each a digital call on the index
/// replicated by a call spread `gap` wide, centred on its strike, off the
/// currency's cap vol surface at the fixing's expiry and the index tenor —
/// the replication [`Digital`] uses. A fixed day reads its print.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RangeAccrualCoupon {
    /// Accrual start.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_start: Date,
    /// Accrual end.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_end: Date,
    /// Payment date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub payment_date: Date,
    /// The notional. Contract data.
    pub notional: f64,
    /// The rate paid for a day in range, as a decimal. Contract data.
    pub fixed_rate: f64,
    /// The accrual day count.
    pub day_count: DayCountFraction,
    /// The accrual year fraction under `day_count`, evaluated once at build.
    pub accrual: f64,
    /// The payment date as a proleptic-Gregorian day number.
    pub payment_ordinal: i32,
    /// The coupon's currency.
    pub currency: Currency,
    /// The observed index's registry code.
    pub index: String,
    /// The index's tenor, in years: the cap vol surface's tenor column.
    pub index_tenor: f64,
    /// The range's lower bound on the index, if any.
    pub lower: Option<f64>,
    /// The range's upper bound on the index, if any.
    pub upper: Option<f64>,
    /// The distinct fixings observed, in date order.
    pub observations: Vec<RangeObservation>,
    /// The call spread's width, on the rate.
    pub gap: f64,
}

impl RangeAccrualCoupon {
    /// A range accrual on the registered term `index` over
    /// `[accrual_start, accrual_end)`, every calendar day observing the fixing
    /// of the latest business day on or before it on the index's calendar.
    ///
    /// # Errors
    /// [`PayoffError::EmptyRange`] with no bound; [`PayoffError::NonFinite`]
    /// for a bound that is not finite; [`PayoffError::InvertedRange`] for a
    /// lower bound above the upper; [`PayoffError::NonPositiveGap`] for a gap
    /// that is not positive.
    ///
    /// # Panics
    /// If the accrual period runs to the last representable date.
    #[allow(clippy::too_many_arguments)]
    pub fn on_index(
        index: &crate::statics::indices::IborIndex,
        accrual_start: Date,
        accrual_end: Date,
        payment_date: Date,
        notional: f64,
        fixed_rate: f64,
        day_count: DayCountFraction,
        currency: Currency,
        lower: Option<f64>,
        upper: Option<f64>,
        gap: f64,
    ) -> Result<Self, PayoffError> {
        if lower.is_none() && upper.is_none() {
            return Err(PayoffError::EmptyRange);
        }
        for bound in lower.iter().chain(upper.iter()) {
            if !bound.is_finite() {
                return Err(PayoffError::NonFinite);
            }
        }
        if let (Some(l), Some(u)) = (lower, upper)
            && l > u
        {
            return Err(PayoffError::InvertedRange { lower: l, upper: u });
        }
        if !(gap.is_finite() && gap > 0.0) {
            return Err(PayoffError::NonPositiveGap(gap));
        }
        let mut observations: Vec<RangeObservation> = Vec::new();
        let mut day = accrual_start;
        while day < accrual_end {
            let fixing_date = index.fixing_calendar.previous_business_day(day);
            match observations.last_mut() {
                Some(last) if last.fixing_date == fixing_date => last.days += 1,
                _ => {
                    let value = index
                        .fixing_calendar
                        .add_business_days(fixing_date, i64::from(index.fixing_lag_days));
                    let end = index.maturity_date(value);
                    observations.push(RangeObservation {
                        fixing_date,
                        window: FixingWindow {
                            start: value,
                            end,
                            tau: index.day_count.year_fraction(value, end),
                        },
                        days: 1,
                    });
                }
            }
            day = day.tomorrow().expect("a date after the accrual start");
        }
        Ok(Self {
            accrual_start,
            accrual_end,
            payment_date,
            notional,
            fixed_rate,
            day_count,
            accrual: day_count.year_fraction(accrual_start, accrual_end),
            payment_ordinal: crate::dates::ordinal(payment_date),
            currency,
            index: index.code(),
            index_tenor: f64::from(index.tenor.in_months().unwrap_or(0)) / 12.0,
            lower,
            upper,
            observations,
            gap,
        })
    }

    /// The rate paid over the period: the fixed rate times the fraction of
    /// days in range, expected where a day is still to fix.
    fn rate_with<R: Scalar, C: crate::cashflows::legs::CurveByIndex<R> + ?Sized>(
        &self,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<R, CashflowError> {
        use crate::models::analytic::OptionKind;
        let in_range = |rate: f64| {
            self.lower.is_none_or(|l| rate >= l) && self.upper.is_none_or(|u| rate <= u)
        };
        let mut days_in = R::additive_identity();
        let mut total: u32 = 0;
        for obs in &self.observations {
            total += obs.days;
            let weight = f64::from(obs.days);
            if let Some(printed) = fixings.observe(&self.index, obs.fixing_date, as_of)? {
                if in_range(printed.value()) {
                    days_in = days_in + weight;
                }
                continue;
            }
            let curve =
                curves
                    .curve(&self.index)
                    .ok_or_else(|| CashflowError::NoCurveForIndex {
                        index: self.index.clone(),
                    })?;
            let vols =
                curves
                    .cap_vol(self.currency)
                    .ok_or(CashflowError::PayoffWithoutCapVols {
                        currency: self.currency,
                    })?;
            let w = obs.window;
            let forward = (curve.discount(w.start)? / curve.discount(w.end)? - 1.0) / w.tau;
            let expiry = DayCountFraction::Act365Fixed
                .year_fraction(as_of, obs.fixing_date)
                .max(0.0);
            let call = |strike: f64| -> Result<R, CashflowError> {
                let vol = vols
                    .vol_at(expiry, self.index_tenor, forward, strike)
                    .map_err(crate::marketdata::MarketDataError::from)?;
                vols.undiscounted(forward, strike, vol, expiry, OptionKind::Call)
                    .map_err(|_| CashflowError::PayoffNotLognormal)
            };
            let half = self.gap / 2.0;
            let above = |strike: f64| -> Result<R, CashflowError> {
                Ok((call(strike - half)? - call(strike + half)?) / self.gap)
            };
            let mut probability = match self.lower {
                Some(l) => above(l)?,
                None => R::from(1.0),
            };
            if let Some(u) = self.upper {
                probability = probability - above(u)?;
            }
            days_in = days_in + probability * weight;
        }
        if total == 0 {
            return Ok(R::additive_identity());
        }
        Ok(days_in * (self.fixed_rate / f64::from(total)))
    }
}

/// A dated payment of a known amount — a redemption, a fee, a notional exchange.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Redemption {
    /// The payment date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub payment_date: Date,
    /// The payment date as a proleptic-Gregorian day number.
    pub payment_ordinal: i32,
    /// The amount paid. Contract data.
    pub amount: f64,
    /// The currency.
    pub currency: Currency,
}

/// How a multi-reset coupon combines its resets into one payment — the ISDA
/// 2006 compounding methods (§6.3, Supplement 16) and day-weighted averaging.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ResetCompounding {
    /// Compounds rate and spread: `∏(1 + (rᵢ + s)τᵢ) − 1`.
    Straight,
    /// The spread accrues on the notional's interest and not on interest on
    /// interest: `Cᵢ = (rᵢ + s)τᵢ + (Σⱼ<ᵢ Cⱼ)·rᵢτᵢ`, summed.
    Flat,
    /// Compounds the rate alone and adds the spread as simple interest:
    /// `∏(1 + rᵢτᵢ) − 1 + s·τ`.
    SpreadExclusive,
    /// Averages the resets, day-weighted, and adds the spread:
    /// `Σ rᵢτᵢ + s·τ`.
    Averaged,
}

impl_vocabulary! {
    ResetCompounding, "reset compounding";
    Straight        => "straight";
    Flat            => "flat";
    SpreadExclusive => "spread_exclusive";
    Averaged        => "averaged", ["average"];
}

/// One reset of a [`MultiResetCoupon`]: its sub-period, its fixing date, and
/// the index window it projects over.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Reset {
    /// Sub-period accrual start.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_start: Date,
    /// Sub-period accrual end.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_end: Date,
    /// The sub-period's year fraction on the coupon's day count.
    pub tau: f64,
    /// The date the index fixes for this sub-period.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub fixing_date: Date,
    /// The index's own rate window for this reset.
    pub window: FixingWindow,
}

/// A floating coupon that resets several times and pays once: each reset's
/// term rate, geared, combined over the accrual under a [`ResetCompounding`]
/// method — the CAD, HKD or 3M-in-6M leg that pays less often than it fixes.
///
/// Each reset follows the one fixing rule
/// ([`FixingsView::observe`]) and otherwise projects the simple forward over
/// its own index window, as an [`IborCoupon`] does.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MultiResetCoupon {
    /// Accrual start.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_start: Date,
    /// Accrual end.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_end: Date,
    /// Payment date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub payment_date: Date,
    /// The payment date as a proleptic-Gregorian day number.
    pub payment_ordinal: i32,
    /// The notional the coupon accrues on.
    pub notional: f64,
    /// Multiplicative gearing on each reset's rate.
    pub gearing: f64,
    /// Additive spread, as a decimal; how it enters is the method's.
    pub spread: f64,
    /// The index the resets fix on.
    pub index: String,
    /// The accrual day count.
    pub day_count: DayCountFraction,
    /// `Σ τᵢ` over the resets — the accrual the coupon's rate is quoted over.
    pub accrual: f64,
    /// The coupon's currency.
    pub currency: Currency,
    /// The resets, in order, tiling the accrual.
    pub resets: Vec<Reset>,
    /// How the resets combine.
    pub method: ResetCompounding,
    /// The ISDA 2006 §8.3 blend the final reset reads, where the coupon was
    /// built under [`StubRule::Interpolated`](crate::cashflows::legs::StubRule)
    /// and its final sub-period is one the index's own window does not fit;
    /// `None` where every reset reads its own window.
    pub stub: Option<InterpolatedStub>,
}

impl MultiResetCoupon {
    /// A coupon over `[accrual_start, accrual_end)` resetting every
    /// `reset_tenor` on `index`: sub-periods advanced from the start on the
    /// index's calendar and convention and capped at the end, each fixing on
    /// the index's own lag and projecting over the index's own window.
    ///
    /// A final sub-period the index's window does not fit — the reset tenor
    /// does not divide the period — reads the index as `stub` says: its full
    /// Designated Maturity ([`StubRule::IndexTenor`]),
    /// its own sub-period ([`StubRule::OwnAccrual`]), or the ISDA 2006 §8.3
    /// blend of two tenors ([`StubRule::Interpolated`], see
    /// `interpolated_stub`).
    ///
    /// # Errors
    /// [`StubInterpolationError`] where an interpolated final sub-period's
    /// tenors are out of order or do not bracket it.
    ///
    /// [`StubRule::IndexTenor`]: crate::cashflows::legs::StubRule::IndexTenor
    /// [`StubRule::OwnAccrual`]: crate::cashflows::legs::StubRule::OwnAccrual
    /// [`StubRule::Interpolated`]: crate::cashflows::legs::StubRule::Interpolated
    /// [`StubInterpolationError`]: crate::cashflows::legs::StubInterpolationError
    #[allow(clippy::too_many_arguments)]
    pub fn on_index(
        index: &crate::statics::indices::IborIndex,
        accrual_start: Date,
        accrual_end: Date,
        payment_date: Date,
        notional: f64,
        day_count: DayCountFraction,
        currency: Currency,
        reset_tenor: crate::statics::time::period::Period,
        gearing: f64,
        spread: f64,
        method: ResetCompounding,
        stub: &crate::cashflows::legs::StubRule,
    ) -> Result<Self, crate::cashflows::legs::StubInterpolationError> {
        use crate::cashflows::legs::{StubRule, index_tenor_window, term_fixing_window};
        let mut resets = Vec::new();
        let mut interpolation = None;
        let mut start = accrual_start;
        while start < accrual_end {
            let advanced = index.fixing_calendar.advance(
                start,
                reset_tenor,
                index.business_day_convention,
                index.end_of_month,
            );
            // Capped at the period end; a tenor that fails to advance ends
            // the period rather than looping.
            let end = if advanced <= start || advanced > accrual_end {
                accrual_end
            } else {
                advanced
            };
            let mut window = index_tenor_window(index, start);
            if term_fixing_window(index, start, end).is_none() {
                match stub {
                    StubRule::IndexTenor => {}
                    StubRule::OwnAccrual => {
                        window = FixingWindow {
                            start,
                            end,
                            tau: index.day_count.year_fraction(start, end),
                        };
                    }
                    // The blend is the final reset's alone (`rate_with` and
                    // `fixings_needed` read it there); an earlier sub-period
                    // the window does not fit reads the index's own window.
                    StubRule::Interpolated { .. } if end != accrual_end => {}
                    StubRule::Interpolated { shorter, longer } => {
                        interpolation = crate::cashflows::legs::interpolated_stub(
                            index, shorter, longer, start, end,
                        )?;
                    }
                }
            }
            resets.push(Reset {
                accrual_start: start,
                accrual_end: end,
                tau: day_count.year_fraction(start, end),
                fixing_date: index.fixing_date(start),
                window,
            });
            start = end;
        }
        Ok(Self {
            accrual_start,
            accrual_end,
            payment_date,
            payment_ordinal: crate::dates::ordinal(payment_date),
            notional,
            gearing,
            spread,
            index: index.code(),
            day_count,
            accrual: resets.iter().map(|r| r.tau).sum(),
            currency,
            resets,
            method,
            stub: interpolation,
        })
    }

    /// The coupon's effective rate in mode `R`: the combined amount per unit
    /// notional, over the accrual, so that `amount = N·rate·τ` as for every
    /// other coupon.
    ///
    /// # Errors
    /// [`CashflowError::MarketData`] for a missing historical fixing;
    /// [`CashflowError::Curve`] for a curve query, or where a reset needs a
    /// projection and no forward curve was supplied;
    /// [`CashflowError::InterpolatedStubOnOneCurve`] for a coupon whose final
    /// reset blends two tenors, which one curve cannot price.
    pub fn rate<R: Scalar>(
        &self,
        fwd: Option<&dyn YieldCurve<R>>,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<R, CashflowError> {
        if let Some(stub) = &self.stub {
            return Err(stub.on_one_curve());
        }
        self.combine(|_, reset| self.reset_rate(reset, fwd, fixings, as_of))
    }

    /// The coupon's rate with each index it reads priced off its own curve:
    /// every reset off the coupon's index, and an interpolated final reset
    /// the ISDA 2006 §8.3 blend of its two tenors, each off its own.
    ///
    /// # Errors
    /// As [`rate`](Self::rate), and [`CashflowError::NoCurveForIndex`] naming
    /// an index whose curve `curves` does not hold.
    pub fn rate_with<R: Scalar, C: crate::cashflows::legs::CurveByIndex<R> + ?Sized>(
        &self,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<R, CashflowError> {
        self.combine(|i, reset| self.index_rate_with(i, reset, curves, fixings, as_of))
    }

    /// Each reset's index rate, in order, before gearing and spread: the
    /// rates [`rate_with`](Self::rate_with) compounds, read off the same
    /// curves and fixings, so a report of the parts cannot drift from the
    /// whole.
    ///
    /// # Errors
    /// As [`rate_with`](Self::rate_with).
    pub fn reset_rates_with<R: Scalar, C: crate::cashflows::legs::CurveByIndex<R> + ?Sized>(
        &self,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<Vec<R>, CashflowError> {
        self.resets
            .iter()
            .enumerate()
            .map(|(i, reset)| self.index_rate_with(i, reset, curves, fixings, as_of))
            .collect()
    }

    /// Reset `i`'s index rate: the interpolated blend for a final stub reset,
    /// otherwise the coupon's index off its own curve.
    fn index_rate_with<R: Scalar, C: crate::cashflows::legs::CurveByIndex<R> + ?Sized>(
        &self,
        i: usize,
        reset: &Reset,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<R, CashflowError> {
        match &self.stub {
            Some(stub) if i + 1 == self.resets.len() => {
                stub.index_rate(Some(reset.fixing_date), curves, fixings, as_of)
            }
            _ => self.reset_rate(reset, curves.curve_of(Some(&self.index)), fixings, as_of),
        }
    }

    /// The resets' index rates, geared, combined under the coupon's method
    /// into its effective rate: the one place the ISDA formulas are written.
    fn combine<R: Scalar>(
        &self,
        mut index_rate: impl FnMut(usize, &Reset) -> Result<R, CashflowError>,
    ) -> Result<R, CashflowError> {
        if self.accrual <= 0.0 {
            return Ok(R::from(self.spread));
        }
        let s = self.spread;
        let mut product = R::multiplicative_identity();
        let mut accrued = R::additive_identity();
        let mut sum = R::additive_identity();
        for (i, reset) in self.resets.iter().enumerate() {
            let rate = index_rate(i, reset)? * self.gearing;
            let tau = reset.tau;
            match self.method {
                ResetCompounding::Straight => product = product * ((rate + s) * tau + 1.0),
                ResetCompounding::SpreadExclusive => product = product * (rate * tau + 1.0),
                ResetCompounding::Flat => {
                    let amount = (rate + s) * tau + accrued * rate * tau;
                    accrued = accrued + amount;
                }
                ResetCompounding::Averaged => sum = sum + rate * tau,
            }
        }
        let total = match self.method {
            ResetCompounding::Straight => product - 1.0,
            ResetCompounding::SpreadExclusive => product - 1.0 + s * self.accrual,
            ResetCompounding::Flat => accrued,
            ResetCompounding::Averaged => sum + s * self.accrual,
        };
        Ok(total / self.accrual)
    }

    /// One reset's index rate: observed where the fixing rule says so, else
    /// the simple forward over its window.
    fn reset_rate<R: Scalar>(
        &self,
        reset: &Reset,
        fwd: Option<&dyn YieldCurve<R>>,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<R, CashflowError> {
        if let Some(fixed) = fixings.observe(&self.index, reset.fixing_date, as_of)? {
            return Ok(fixed);
        }
        let curve = fwd.ok_or(CashflowError::Curve(CurveError::Malformed(
            "an unfixed reset needs a forward curve to project",
        )))?;
        let w = reset.window;
        if w.tau <= 0.0 {
            return Ok(R::additive_identity());
        }
        Ok((curve.discount(w.start)? / curve.discount(w.end)? - 1.0) / w.tau)
    }
}

/// The closed coupon set.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum AnyCoupon {
    /// See [`FixedRateCoupon`].
    Fixed(FixedRateCoupon),
    /// See [`IborCoupon`].
    Ibor(IborCoupon),
    /// See [`OvernightCoupon`].
    Overnight(OvernightCoupon),
    /// See [`Redemption`].
    Redemption(Redemption),
    /// See [`MultiResetCoupon`].
    MultiReset(MultiResetCoupon),
    /// See [`CpiCoupon`].
    Cpi(CpiCoupon),
    /// See [`RangeAccrualCoupon`].
    RangeAccrual(RangeAccrualCoupon),
    /// See [`CpiRedemption`].
    CpiRedemption(CpiRedemption),
    /// See [`CmsCoupon`].
    Cms(CmsCoupon),
    /// See [`YoyInflationCoupon`].
    YoyInflation(YoyInflationCoupon),
}

impl AnyCoupon {
    /// The variant's name — the word a cashflow table's `kind` column carries.
    ///
    /// Here rather than in the binding, which spelled the same four words out
    /// again. A word that names a variant is the *core's* vocabulary, and a
    /// second copy of it is a second place to forget when a shape is added —
    /// which is exactly what `#[non_exhaustive]` stops the compiler from
    /// catching across the crate boundary.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            AnyCoupon::Fixed(_) => "Fixed",
            AnyCoupon::Ibor(_) => "Ibor",
            AnyCoupon::Overnight(_) => "Overnight",
            AnyCoupon::Redemption(_) => "Redemption",
            AnyCoupon::MultiReset(_) => "MultiReset",
            AnyCoupon::Cpi(_) => "Cpi",
            AnyCoupon::RangeAccrual(_) => "RangeAccrual",
            AnyCoupon::CpiRedemption(_) => "CpiRedemption",
            AnyCoupon::YoyInflation(_) => "YoyInflation",
            AnyCoupon::Cms(c) if c.spread_against.is_some() => "CmsSpread",
            AnyCoupon::Cms(_) => "Cms",
        }
    }
}

impl AnyCoupon {
    /// The date this coupon pays on.
    #[must_use]
    pub fn payment_date(&self) -> Date {
        match self {
            AnyCoupon::Fixed(c) => c.payment_date,
            AnyCoupon::Ibor(c) => c.payment_date,
            AnyCoupon::Overnight(c) => c.payment_date,
            AnyCoupon::Redemption(c) => c.payment_date,
            AnyCoupon::MultiReset(c) => c.payment_date,
            AnyCoupon::Cpi(c) => c.payment_date,
            AnyCoupon::RangeAccrual(c) => c.payment_date,
            AnyCoupon::CpiRedemption(c) => c.payment_date,
            AnyCoupon::Cms(c) => c.payment_date,
            AnyCoupon::YoyInflation(c) => c.payment_date,
        }
    }

    /// The payment date as a proleptic-Gregorian day number, stored at build
    /// — what the leg walk hands a curve.
    #[must_use]
    pub fn payment_ordinal(&self) -> i32 {
        match self {
            AnyCoupon::Fixed(c) => c.payment_ordinal,
            AnyCoupon::Ibor(c) => c.payment_ordinal,
            AnyCoupon::Overnight(c) => c.payment_ordinal,
            AnyCoupon::Redemption(c) => c.payment_ordinal,
            AnyCoupon::MultiReset(c) => c.payment_ordinal,
            AnyCoupon::Cpi(c) => c.payment_ordinal,
            AnyCoupon::RangeAccrual(c) => c.payment_ordinal,
            AnyCoupon::CpiRedemption(c) => c.payment_ordinal,
            AnyCoupon::Cms(c) => c.payment_ordinal,
            AnyCoupon::YoyInflation(c) => c.payment_ordinal,
        }
    }

    /// The currency this coupon pays in.
    #[must_use]
    pub fn currency(&self) -> Currency {
        match self {
            AnyCoupon::Fixed(c) => c.currency,
            AnyCoupon::Ibor(c) => c.currency,
            AnyCoupon::Overnight(c) => c.currency,
            AnyCoupon::Redemption(c) => c.currency,
            AnyCoupon::MultiReset(c) => c.currency,
            AnyCoupon::Cpi(c) => c.currency,
            AnyCoupon::RangeAccrual(c) => c.currency,
            AnyCoupon::CpiRedemption(c) => c.currency,
            AnyCoupon::Cms(c) => c.currency,
            AnyCoupon::YoyInflation(c) => c.currency,
        }
    }

    /// The notional this coupon accrues on. A redemption accrues on nothing.
    #[must_use]
    pub fn notional(&self) -> f64 {
        match self {
            AnyCoupon::Fixed(c) => c.notional,
            AnyCoupon::Ibor(c) => c.notional,
            AnyCoupon::Overnight(c) => c.notional,
            AnyCoupon::Redemption(_) => 0.0,
            AnyCoupon::MultiReset(c) => c.notional,
            AnyCoupon::Cpi(c) => c.notional,
            AnyCoupon::RangeAccrual(c) => c.notional,
            AnyCoupon::CpiRedemption(c) => c.notional,
            AnyCoupon::Cms(c) => c.notional,
            AnyCoupon::YoyInflation(c) => c.notional,
        }
    }

    /// The amount this flow pays, where the contract alone fixes it.
    ///
    /// `Some` for a redemption — its stated amount — and for a fixed coupon,
    /// whose notional, rate and year fraction are all contract data. `None`
    /// for a coupon whose rate must be fixed or projected, because zero would
    /// be indistinguishable from a coupon that genuinely pays nothing; the
    /// reading that projects is `cashflow_records`, which takes a market for
    /// exactly that reason.
    ///
    /// A redemption's amount is not a notional, so
    /// [`notional`](Self::notional) answers `0.0` for one — rightly — and this
    /// is the reading that carries it. It also gives a fixed coupon's amount
    /// by this crate's own formula.
    #[must_use]
    pub fn amount(&self) -> Option<f64> {
        match self {
            AnyCoupon::Redemption(r) => Some(r.amount),
            AnyCoupon::Fixed(c) => Some(c.notional * c.fixed_rate * c.accrual),
            AnyCoupon::Ibor(_)
            | AnyCoupon::Overnight(_)
            | AnyCoupon::MultiReset(_)
            | AnyCoupon::Cpi(_)
            | AnyCoupon::RangeAccrual(_)
            | AnyCoupon::CpiRedemption(_)
            | AnyCoupon::Cms(_)
            | AnyCoupon::YoyInflation(_) => None,
        }
    }

    /// The date accrual begins. A redemption accrues over nothing and has
    /// none.
    #[must_use]
    pub fn accrual_start(&self) -> Option<Date> {
        match self {
            AnyCoupon::Fixed(c) => Some(c.accrual_start),
            AnyCoupon::Ibor(c) => Some(c.accrual_start),
            AnyCoupon::Overnight(c) => Some(c.accrual_start),
            AnyCoupon::MultiReset(c) => Some(c.accrual_start),
            AnyCoupon::Cpi(c) => Some(c.accrual_start),
            AnyCoupon::RangeAccrual(c) => Some(c.accrual_start),
            AnyCoupon::Cms(c) => Some(c.accrual_start),
            AnyCoupon::YoyInflation(c) => Some(c.accrual_start),
            AnyCoupon::Redemption(_) | AnyCoupon::CpiRedemption(_) => None,
        }
    }

    /// The date accrual ends. A redemption accrues over nothing and has none.
    #[must_use]
    pub fn accrual_end(&self) -> Option<Date> {
        match self {
            AnyCoupon::Fixed(c) => Some(c.accrual_end),
            AnyCoupon::Ibor(c) => Some(c.accrual_end),
            AnyCoupon::Overnight(c) => Some(c.accrual_end),
            AnyCoupon::MultiReset(c) => Some(c.accrual_end),
            AnyCoupon::Cpi(c) => Some(c.accrual_end),
            AnyCoupon::RangeAccrual(c) => Some(c.accrual_end),
            AnyCoupon::Cms(c) => Some(c.accrual_end),
            AnyCoupon::YoyInflation(c) => Some(c.accrual_end),
            AnyCoupon::Redemption(_) | AnyCoupon::CpiRedemption(_) => None,
        }
    }

    /// The date this coupon's rate is fixed on, for a coupon whose rate is
    /// fixed on one date.
    ///
    /// A fixed coupon's rate was agreed on the term sheet, not observed; an
    /// overnight coupon observes a **strip** of dates rather than one, so it
    /// reports none here and its observations are the strip; a redemption has
    /// no rate at all.
    #[must_use]
    pub fn fixing_date(&self) -> Option<Date> {
        match self {
            AnyCoupon::Ibor(c) => c.fixing_date,
            AnyCoupon::Cms(c) => Some(c.fixing_date),
            AnyCoupon::Fixed(_)
            | AnyCoupon::Overnight(_)
            | AnyCoupon::Redemption(_)
            | AnyCoupon::MultiReset(_)
            | AnyCoupon::Cpi(_)
            | AnyCoupon::RangeAccrual(_)
            | AnyCoupon::CpiRedemption(_)
            | AnyCoupon::YoyInflation(_) => None,
        }
    }

    /// The rate written on the contract, for a coupon that carries one.
    ///
    /// Passive by construction — this is the term sheet's number, not a
    /// projection. A floating coupon has none, because what it will pay is a
    /// market question; nor has a CPI coupon, whose written rate is paid on
    /// an indexed notional and so is not the rate it accrues.
    #[must_use]
    pub fn contract_rate(&self) -> Option<f64> {
        match self {
            AnyCoupon::Fixed(c) => Some(c.fixed_rate),
            AnyCoupon::Ibor(_)
            | AnyCoupon::Overnight(_)
            | AnyCoupon::Redemption(_)
            | AnyCoupon::MultiReset(_)
            | AnyCoupon::Cpi(_)
            | AnyCoupon::RangeAccrual(_)
            | AnyCoupon::CpiRedemption(_)
            | AnyCoupon::Cms(_)
            | AnyCoupon::YoyInflation(_) => None,
        }
    }

    /// The projection key this coupon resets against, or `None` for a coupon
    /// that carries its own rate.
    ///
    /// **The key a market is keyed by.** It is the registry code the index
    /// wrote onto the coupon at build — the same string
    /// [`IborIndex::code`](crate::statics::indices::IborIndex::code) documents
    /// as "the key a market stores the index's projection curve and fixings
    /// under, and the one a coupon names", and the same one
    /// [`AnyCoupon::rate`](Self::rate) already reads this coupon's fixings
    /// under. So a walk holding several curves can ask each coupon which one it
    /// wants rather than being told once for a whole table — which is what
    /// lets a two-index product's legs each project off their own curve.
    ///
    /// A fixed coupon and a redemption name nothing: neither resets. A CPI
    /// coupon names a price index, which is no projection curve's key: see
    /// [`price_index`](Self::price_index).
    #[must_use]
    pub fn index(&self) -> Option<&str> {
        match self {
            AnyCoupon::Ibor(c) => Some(&c.index),
            AnyCoupon::Overnight(c) => Some(&c.index),
            AnyCoupon::MultiReset(c) => Some(&c.index),
            AnyCoupon::RangeAccrual(c) => Some(&c.index),
            // The swap's floating index, the curve the CMS forward reads; its
            // prints are under `fixing_key`, read by the coupon itself.
            AnyCoupon::Cms(c) => Some(&c.projection),
            AnyCoupon::Fixed(_)
            | AnyCoupon::Redemption(_)
            | AnyCoupon::Cpi(_)
            | AnyCoupon::CpiRedemption(_)
            | AnyCoupon::YoyInflation(_) => None,
        }
    }

    /// The price index a CPI coupon is scaled by — the inflation key a leg
    /// holding it declares — or `None` for any other coupon.
    #[must_use]
    pub fn price_index(&self) -> Option<&str> {
        match self {
            AnyCoupon::Cpi(c) => Some(&c.index),
            AnyCoupon::CpiRedemption(c) => Some(&c.index),
            AnyCoupon::YoyInflation(c) => Some(&c.index),
            _ => None,
        }
    }

    /// Every index the coupon reads a rate of: its own, and for a stub
    /// electing ISDA 2006 §8.3 Linear Interpolation — a term coupon's, or a
    /// multi-reset coupon's final reset — the two tenors it blends —
    /// what a leg holding it has to declare a curve for. Each index once, in
    /// the order read.
    #[must_use]
    pub fn indices(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self.index().into_iter().collect();
        if let AnyCoupon::Cms(c) = self
            && let Some(minus) = &c.spread_against
            && !out.contains(&minus.projection.as_str())
        {
            out.push(&minus.projection);
        }
        let stub = match self {
            AnyCoupon::Ibor(c) => c.interpolation.as_ref(),
            AnyCoupon::MultiReset(c) => c.stub.as_ref(),
            _ => None,
        };
        if let Some(stub) = stub {
            for code in [stub.shorter.index.as_str(), stub.longer.index.as_str()] {
                if !out.contains(&code) {
                    out.push(code);
                }
            }
        }
        out
    }

    /// The basis the coupon accrues on, or `None` for one that accrues over
    /// nothing.
    ///
    /// A caller composing a leg out of an instrument's own coupons needs this:
    /// without it the accrual can only be guessed, and a guess that is wrong
    /// prices a different trade.
    #[must_use]
    pub fn day_count(&self) -> Option<DayCountFraction> {
        match self {
            AnyCoupon::Fixed(c) => Some(c.day_count),
            AnyCoupon::Ibor(c) => Some(c.day_count),
            AnyCoupon::Overnight(c) => Some(c.day_count),
            AnyCoupon::MultiReset(c) => Some(c.day_count),
            AnyCoupon::Cpi(c) => Some(c.day_count),
            AnyCoupon::RangeAccrual(c) => Some(c.day_count),
            AnyCoupon::Cms(c) => Some(c.day_count),
            AnyCoupon::YoyInflation(c) => Some(c.day_count),
            AnyCoupon::Redemption(_) | AnyCoupon::CpiRedemption(_) => None,
        }
    }

    /// The accrual year fraction, as stored at build. A redemption accrues
    /// over nothing.
    #[must_use]
    pub fn year_fraction(&self) -> f64 {
        match self {
            AnyCoupon::Fixed(c) => c.accrual,
            AnyCoupon::Ibor(c) => c.accrual,
            AnyCoupon::Overnight(c) => c.accrual,
            AnyCoupon::MultiReset(c) => c.accrual,
            AnyCoupon::Cpi(c) => c.accrual,
            AnyCoupon::RangeAccrual(c) => c.accrual,
            AnyCoupon::Cms(c) => c.accrual,
            AnyCoupon::YoyInflation(c) => c.accrual,
            AnyCoupon::Redemption(_) | AnyCoupon::CpiRedemption(_) => 0.0,
        }
    }

    /// The coupon rate in mode `R`, as of `as_of`.
    ///
    /// A reset dated on or before `as_of` has already happened, so it is read
    /// from `fixings` and **must** be there: a historical reset that was never
    /// published is reported, not quietly projected, because projecting one
    /// prices a number the market never printed. A reset after `as_of` projects
    /// off `fwd`.
    ///
    /// # Errors
    /// [`CashflowError::MarketData`] for a missing historical fixing;
    /// [`CashflowError::Curve`] for a curve query, or where a coupon needs a
    /// projection and no forward curve was supplied.
    pub fn rate<R: Scalar>(
        &self,
        fwd: Option<&dyn YieldCurve<R>>,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<R, CashflowError> {
        match self {
            AnyCoupon::Fixed(c) => Ok(R::from(c.fixed_rate)),
            AnyCoupon::Redemption(_) => Ok(R::additive_identity()),
            AnyCoupon::Ibor(c) => {
                if let Some(payoff) = &c.payoff {
                    payoff.check().map_err(CashflowError::MalformedPayoff)?;
                }
                if let Some(stub) = &c.interpolation {
                    return Err(stub.on_one_curve());
                }
                // A reset before today is history and must be in the store;
                // one dated today is read if published and projected from
                // the curve otherwise — a spot-starting swap fixes today, and
                // the print is not always out when it is priced. See
                // `FixingsView::observe`.
                if let Some(reset) = c.fixing_date
                    && let Some(fixed) = fixings.observe(&c.index, reset, as_of)?
                {
                    let paid = fixed * c.gearing + c.spread;
                    return Ok(c.payoff.map_or(paid, |payoff| payoff.settle(paid)));
                }
                // An option still to fix is worth its optionlets, which a
                // single curve cannot value.
                if c.payoff.is_some() {
                    return Err(CashflowError::PayoffWithoutCapVols {
                        currency: c.currency,
                    });
                }
                let curve = fwd.ok_or(CashflowError::Curve(CurveError::Malformed(
                    "an unfixed floating coupon needs a forward curve to project",
                )))?;
                let (_, start, _, end, tau) = c.projection_window();
                if tau <= 0.0 {
                    return Ok(R::from(c.spread));
                }
                // The simple forward the index quotes: (DF(s)/DF(e) − 1)/tau.
                let ratio = curve.discount_at_ordinal(start)? / curve.discount_at_ordinal(end)?;
                let simple = (ratio - 1.0) / tau;
                Ok(simple * c.gearing + c.spread)
            }
            AnyCoupon::Overnight(c) => {
                if let Some(payoff) = &c.payoff {
                    payoff.check().map_err(CashflowError::MalformedPayoff)?;
                }
                let rate = c.rate(fwd, fixings, as_of)?;
                match &c.payoff {
                    None => Ok(rate),
                    Some(payoff) if c.fully_fixed(fixings, as_of) => Ok(payoff.settle(rate)),
                    // An option still to fix is worth its optionlets, which a
                    // single curve cannot value.
                    Some(_) => Err(CashflowError::PayoffWithoutCapVols {
                        currency: c.currency,
                    }),
                }
            }
            AnyCoupon::MultiReset(c) => c.rate(fwd, fixings, as_of),
            // A forward curve does not carry a price index: the coupon is
            // priced through a source that does, by `rate_with`.
            AnyCoupon::Cpi(c) => Err(CashflowError::NoIndexForCoupon {
                index: c.index.clone(),
            }),
            // Each day still to fix is a pair of digitals, which a single
            // curve cannot value.
            AnyCoupon::RangeAccrual(c) => Err(CashflowError::PayoffWithoutCapVols {
                currency: c.currency,
            }),
            AnyCoupon::CpiRedemption(c) => Err(CashflowError::NoIndexForCoupon {
                index: c.index.clone(),
            }),
            AnyCoupon::YoyInflation(c) => Err(CashflowError::NoIndexForCoupon {
                index: c.index.clone(),
            }),
            // A published print settles it; one still to fix is replicated
            // off the swaption smile, which a single curve does not carry.
            AnyCoupon::Cms(c) => match c.settled(fixings, as_of)? {
                Some(paid) => Ok(paid),
                None => Err(CashflowError::CmsWithoutSwaptionVols {
                    currency: c.currency,
                }),
            },
        }
    }

    /// The coupon's rate with each index it reads priced off its own curve.
    ///
    /// The same as [`rate`](Self::rate) for every coupon but a stub electing
    /// ISDA 2006 §8.3 Linear Interpolation, which reads two Designated
    /// Maturities: each from the store where its print is published and
    /// otherwise projected over its own window off its own index's curve,
    /// blended `R_short + weight · (R_long − R_short)`. Gearing and spread
    /// apply to the blend.
    ///
    /// # Errors
    /// As [`rate`](Self::rate), and [`CashflowError::NoCurveForIndex`] naming
    /// the tenor whose curve `curves` does not hold.
    pub fn rate_with<R: Scalar, C: crate::cashflows::legs::CurveByIndex<R> + ?Sized>(
        &self,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<R, CashflowError> {
        if let AnyCoupon::Overnight(c) = self
            && let Some(payoff) = &c.payoff
        {
            return c.optioned_rate(payoff, curves, fixings, as_of);
        }
        if let AnyCoupon::RangeAccrual(c) = self {
            return c.rate_with(curves, fixings, as_of);
        }
        if let AnyCoupon::MultiReset(c) = self
            && c.stub.is_some()
        {
            return c.rate_with(curves, fixings, as_of);
        }
        if let AnyCoupon::Cms(c) = self {
            if let Some(paid) = c.settled(fixings, as_of)? {
                return Ok(paid);
            }
            return curves.cms_rate(c, as_of).unwrap_or(Err(
                CashflowError::CmsWithoutSwaptionVols {
                    currency: c.currency,
                },
            ));
        }
        if let AnyCoupon::YoyInflation(c) = self {
            return c.rate_with(curves, fixings, as_of);
        }
        if let AnyCoupon::CpiRedemption(c) = self {
            return c.rate_with(curves, fixings, as_of);
        }
        if let AnyCoupon::Cpi(c) = self {
            let level = curves
                .index_level(&c.index, c.lag_months, c.accrual_end)?
                .ok_or_else(|| CashflowError::NoIndexForCoupon {
                    index: c.index.clone(),
                })?;
            return Ok(level / c.base_index * c.fixed_rate);
        }
        let AnyCoupon::Ibor(c) = self else {
            return self.rate(curves.curve_of(self.index()), fixings, as_of);
        };
        if let Some(payoff) = &c.payoff {
            return c.optioned_rate(payoff, curves, fixings, as_of);
        }
        let Some(stub) = &c.interpolation else {
            return self.rate(curves.curve_of(self.index()), fixings, as_of);
        };
        let blended = stub.index_rate(c.fixing_date, curves, fixings, as_of)?;
        Ok(blended * c.gearing + c.spread)
    }

    pub(crate) fn payment_rate<R: Scalar>(&self, rate: R) -> R {
        match self {
            Self::Overnight(c) => c.settled(rate),
            _ => rate,
        }
    }

    /// [`project`](Self::project) with each index priced off its own curve:
    /// see [`rate_with`](Self::rate_with).
    ///
    /// # Errors
    /// As [`rate_with`](Self::rate_with).
    pub fn project_with<R: Scalar, C: crate::cashflows::legs::CurveByIndex<R> + ?Sized>(
        &self,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<Cashflow<R>, CashflowError> {
        let amount = match self {
            AnyCoupon::Redemption(c) => R::from(c.amount),
            // The rate is the index ratio (or its growth), paid on the
            // notional itself rather than over an accrual.
            AnyCoupon::CpiRedemption(c) => {
                self.rate_with::<R, C>(curves, fixings, as_of)? * c.notional
            }
            _ => {
                let accrual = self.notional() * self.year_fraction();
                self.payment_rate(self.rate_with::<R, C>(curves, fixings, as_of)?) * accrual
            }
        };
        Ok(Cashflow::new(self.payment_date(), amount))
    }

    /// This coupon projected into mode `R` as a dated payment, as of `as_of`.
    ///
    /// # Errors
    /// As [`rate`](Self::rate).
    pub fn project<R: Scalar>(
        &self,
        fwd: Option<&dyn YieldCurve<R>>,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<Cashflow<R>, CashflowError> {
        let amount = match self {
            AnyCoupon::Redemption(c) => R::from(c.amount),
            AnyCoupon::CpiRedemption(c) => self.rate::<R>(fwd, fixings, as_of)? * c.notional,
            _ => {
                let accrual = self.notional() * self.year_fraction();
                self.payment_rate(self.rate::<R>(fwd, fixings, as_of)?) * accrual
            }
        };
        Ok(Cashflow::new(self.payment_date(), amount))
    }
}

/// One overnight day under [`FixingsView::observe`]'s rule, a day after
/// `as_of` answered here without the call: `observe` can only project it, and
/// asking it day by day costs a third of a calibration. Both strip walks read
/// through this, so the rule is stated once.
///
/// `cursor` is the walk's place in the fixing store: a strip's realised days
/// sit side by side there, so each is read beside the last instead of searched
/// for.
#[inline]
fn observe_day<R: Scalar>(
    fixings: &FixingsView<'_, R>,
    index: &str,
    day: Date,
    as_of: Date,
    cursor: &mut Option<usize>,
) -> Result<Option<R>, CashflowError> {
    if day > as_of {
        return Ok(None);
    }
    fixings
        .observe_from(index, day, as_of, cursor)
        .map_err(CashflowError::MarketData)
}

/// Whether the coupon's projected days can join telescoping runs: every rate
/// accrues over its own span and no bound reads it. A lookback, a cut-off or a
/// daily cap breaks that, and the coupon then takes the day-by-day walk. Both
/// the per-day check and a pass over the strip cost a plain SOFR ladder over
/// 10% of its calibration, so the weights are judged once at build.
fn telescopes(coupon: &OvernightCoupon) -> bool {
    (coupon.spread_compounding == OvernightSpreadCompounding::Simple || coupon.spread == 0.0)
        && coupon.observation_cap.is_none()
        && coupon.observation_floor.is_none()
        && coupon.plain_weights
}

/// A daily rate bounded by the coupon's observation cap and floor.
///
/// Limitation: a projected day is bounded at its forward, without the option
/// value of the bound; price the daily caplets if a book carries bounds near
/// the money.
fn bounded<R: Scalar>(coupon: &OvernightCoupon, rate: R) -> R {
    let rate = match coupon.observation_cap {
        Some(cap) => rate.min(&R::from(cap)),
        None => rate,
    };
    match coupon.observation_floor {
        Some(floor) => rate.max(&R::from(floor)),
        None => rate,
    }
}

/// The projected rate of one day off `curve`, under the index's day count:
/// `(DF(s)/DF(e))^(1/τ) − 1` on BUS/252, `(DF(s)/DF(e) − 1)/τ` otherwise.
fn projected_day<R: Scalar>(
    coupon: &OvernightCoupon,
    curve: &dyn YieldCurve<R>,
    obs: &Observation,
) -> Result<R, CashflowError> {
    let ratio = curve.discount(obs.start)? / curve.discount(obs.end)?;
    Ok(if coupon.day_count == DayCountFraction::Bus252 {
        ratio.raise_to(R::from(1.0 / obs.tau)) - 1.0
    } else {
        (ratio - 1.0) / obs.tau
    })
}

/// `Σ rᵢ·τᵢ` over the coupon's observation strip — the numerator of an
/// **averaged** overnight rate.
///
/// **This cannot telescope.** The compounded form collapses a run of projected
/// days into one discount-factor ratio, because a product of `DF(dᵢ)/DF(dᵢ₊₁)`
/// cancels at every interior boundary. A sum does not: `rᵢ·τᵢ` is
/// `DF(dᵢ)/DF(dᵢ₊₁) − 1`, and summing those leaves every boundary standing.
/// What the boundaries do share is the factor itself — one day's `DF(end)` is
/// the next day's `DF(start)` — so carrying it across the boundary leaves an
/// averaged coupon paying one curve query per projected day plus one per run,
/// where a compounded one pays two per run.
///
/// That is a real cost the convention carries, not an oversight — and it is why
/// this is written out rather than expressed as a variation on the growth walk.
fn averaged_sum<R: Scalar>(
    coupon: &OvernightCoupon,
    fwd: Option<&dyn YieldCurve<R>>,
    fixings: &FixingsView<'_, R>,
    as_of: Date,
) -> Result<R, CashflowError> {
    if !telescopes(coupon) {
        return averaged_sum_by_day(coupon, fwd, fixings, as_of);
    }
    let mut total = R::additive_identity();
    // The previous projected day's `DF(end)`, carried because it is the next
    // contiguous day's `DF(start)`; the date names the day it belongs to.
    let mut carried: Option<(Date, R)> = None;
    let mut cursor = None;
    for obs in &coupon.observations {
        // A day already past must be in the store, today's is read if it has
        // printed, and one still to come is projected — `FixingsView::observe`,
        // the same rule the compounded walk applies, day by day.
        let realised = observe_day(fixings, &coupon.index, obs.start, as_of, &mut cursor)?;
        if let Some(realised) = realised {
            total = total + realised * obs.tau;
        } else {
            let curve = fwd.ok_or(CashflowError::Curve(CurveError::Malformed(
                "an unfixed overnight coupon needs a forward curve to project",
            )))?;
            // `rᵢ·τᵢ` for a projected day is exactly `DF(start)/DF(end) − 1`,
            // so the day's own year fraction never appears.
            let df_start = match carried {
                Some((date, df)) if date == obs.start => df,
                _ => curve.discount(obs.start)?,
            };
            let df_end = curve.discount(obs.end)?;
            carried = Some((obs.end, df_end));
            total = total + (df_start / df_end - 1.0);
        }
    }
    Ok(total)
}

/// [`averaged_sum`] for a coupon that does not telescope: each day's rate is
/// read on its own, bounded, and accrued over its weight.
#[inline(never)]
fn averaged_sum_by_day<R: Scalar>(
    coupon: &OvernightCoupon,
    fwd: Option<&dyn YieldCurve<R>>,
    fixings: &FixingsView<'_, R>,
    as_of: Date,
) -> Result<R, CashflowError> {
    let mut total = R::additive_identity();
    let mut cursor = None;
    for obs in &coupon.observations {
        let rate = if let Some(realised) =
            observe_day(fixings, &coupon.index, obs.start, as_of, &mut cursor)?
        {
            realised
        } else {
            let curve = fwd.ok_or(CashflowError::Curve(CurveError::Malformed(
                "an unfixed overnight coupon needs a forward curve to project",
            )))?;
            projected_day(coupon, curve, obs)?
        };
        total = total + bounded(coupon, rate) * obs.weight;
    }
    Ok(total)
}

/// One printed day's growth factor. Every overnight index compounds a day
/// simply, `1 + r·τ`, except one accruing on BUS/252: Brazil's CDI, whose rate
/// is an annual rate compounded per business day, `(1 + r)^τ` with `τ = 1/252`
/// (EMTA-ISDA MP1; CME Rulebook 90104). A projected run needs no such rule —
/// it telescopes to the forward curve's discount-factor ratio either way.
fn day_growth<R: Scalar>(day_count: DayCountFraction, rate: R, tau: f64) -> R {
    if day_count == DayCountFraction::Bus252 {
        (rate + 1.0).raise_to(R::from(tau))
    } else {
        rate.affine(tau, 1.0)
    }
}

/// The span a contiguous strip covers, `None` for a broken or empty one.
pub(crate) fn whole_run(observations: &[Observation]) -> Option<(Date, Date)> {
    let (first, last) = (observations.first()?, observations.last()?);
    observations
        .windows(2)
        .all(|w| w[0].end == w[1].start)
        .then_some((first.start, last.end))
}

/// The compounded growth factor `∏(1 + r_d·tau_d)` over the coupon's days.
///
/// A day whose rate has already fixed contributes `1 + r·tau` from the store; a
/// day still to come contributes `DF(start)/DF(end)` off the forward curve. A
/// **run** of consecutive projected days telescopes: the interior discount
/// factors cancel and the run collapses to a single ratio across its whole span.
/// That is not only fewer curve reads — in an active mode it is a handful of
/// recorded statements per run instead of one per day, for a period that can be
/// ninety of them.
///
/// A realised day breaks the run, because a realised factor is a number rather
/// than a ratio, and it is exactly at those breaks that the telescoping has to
/// stop.
fn compounded_growth<R: Scalar>(
    coupon: &OvernightCoupon,
    fwd: Option<&dyn YieldCurve<R>>,
    fixings: &FixingsView<'_, R>,
    as_of: Date,
) -> Result<R, CashflowError> {
    if !telescopes(coupon) {
        return compounded_growth_by_day(coupon, fwd, fixings, as_of);
    }
    let mut growth = R::multiplicative_identity();
    let mut run: Option<(Date, Date)> = None;

    // Closes an open run of projected days into one discount-factor ratio.
    let close = |run: Option<(Date, Date)>, growth: R| -> Result<R, CashflowError> {
        let Some((start, end)) = run else {
            return Ok(growth);
        };
        let Some(curve) = fwd else {
            return Err(CashflowError::Curve(CurveError::Malformed(
                "an unfixed overnight coupon needs a forward curve to project",
            )));
        };
        Ok(growth * (curve.discount(start)? / curve.discount(end)?))
    };

    // A contiguous coupon wholly after `as_of` is one run, first start to last
    // end; skip walking its days to find that out.
    if let Some((start, end)) = coupon.whole
        && coupon.contiguous
        && start > as_of
    {
        return close(Some((start, end)), growth);
    }

    let mut cursor = None;
    for obs in &coupon.observations {
        // Past `as_of` every day is projected, and in a contiguous coupon each
        // one only extends the open run: close it at the last day's end
        // rather than walking there.
        if coupon.contiguous
            && obs.start > as_of
            && let Some(last) = coupon.observations.last()
        {
            let rest = match run {
                Some((start, end)) if end == obs.start => (start, last.end),
                Some(_) => {
                    growth = close(run, growth)?;
                    (obs.start, last.end)
                }
                None => (obs.start, last.end),
            };
            return close(Some(rest), growth);
        }
        // A day already past must be in the store; today's is read if it has
        // printed and otherwise projected with the days after it, joining their
        // run. The store names the day, not just the index — a ninety-day
        // period with one gap says which day is missing — so the error passes
        // through as it is.
        let realised = observe_day(fixings, &coupon.index, obs.start, as_of, &mut cursor)?;

        match realised {
            Some(rate) => {
                growth = close(run.take(), growth)?;
                growth = growth * day_growth(coupon.day_count, rate, obs.tau);
            }
            None => {
                run = match run {
                    // Contiguous with the open run: extend it, and the boundary
                    // discount factor cancels rather than being evaluated.
                    Some((start, end)) if end == obs.start => Some((start, obs.end)),
                    Some(_) => {
                        growth = close(run, growth)?;
                        Some((obs.start, obs.end))
                    }
                    None => Some((obs.start, obs.end)),
                };
            }
        }
    }
    close(run, growth)
}

/// [`compounded_growth`] for a coupon that does not telescope: each day's rate
/// is read on its own, bounded, and compounded over its weight.
#[inline(never)]
fn compounded_growth_by_day<R: Scalar>(
    coupon: &OvernightCoupon,
    fwd: Option<&dyn YieldCurve<R>>,
    fixings: &FixingsView<'_, R>,
    as_of: Date,
) -> Result<R, CashflowError> {
    let mut growth = R::multiplicative_identity();
    let mut cursor = None;
    for obs in &coupon.observations {
        let rate = if let Some(realised) =
            observe_day(fixings, &coupon.index, obs.start, as_of, &mut cursor)?
        {
            realised
        } else {
            let curve = fwd.ok_or(CashflowError::Curve(CurveError::Malformed(
                "an unfixed overnight coupon needs a forward curve to project",
            )))?;
            projected_day(coupon, curve, obs)?
        };
        let factor = day_growth(coupon.day_count, bounded(coupon, rate), obs.weight);
        growth = growth
            * if coupon.spread_compounding == OvernightSpreadCompounding::Daily {
                factor + coupon.spread * obs.weight
            } else {
                factor
            };
    }
    Ok(growth)
}

pub(crate) fn ratchet_bounds(
    previous: f64,
    max_up: f64,
    max_down: f64,
) -> Result<Collar, RatchetError> {
    if max_up < 0. || max_down < 0. {
        return Err(RatchetError::NegativeLimits);
    }
    Collar::new(Some(previous + max_up), Some(previous - max_down))
        .map_err(|_| RatchetError::NonFiniteBounds)
}

/// Apply reset limits to a path of all-in rates, anchoring each reset to the
/// preceding paid rate. Use separately on each simulated or realized path.
///
/// # Errors
/// Nonfinite rates or bounds, or negative limits.
pub fn ratchet_rates(
    previous: f64,
    max_up: f64,
    max_down: f64,
    rates: &[f64],
) -> Result<Vec<f64>, RatchetError> {
    let mut paid = previous;
    ratchet_bounds(paid, max_up, max_down)?;
    rates
        .iter()
        .map(|&raw| {
            if !raw.is_finite() {
                return Err(RatchetError::NonFiniteReset);
            }
            paid = ratchet_bounds(paid, max_up, max_down)?.clamp(raw);
            Ok(paid)
        })
        .collect()
}

crate::error::refusals! {
    /// Why a ratchet could not be applied.
    pub enum RatchetError {
        NonFiniteReset => "nonfinite reset rate",
        NegativeLimits => "ratchet limits must be nonnegative",
        NotAPlainFloatingCoupon => "ratchet requires one plain IBOR or overnight coupon",
        NonFiniteBounds => "ratchet bounds must be finite",
    }
}
