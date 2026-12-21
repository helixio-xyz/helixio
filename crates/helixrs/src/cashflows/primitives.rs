//! A dated payment, and the error a cashflow that cannot be produced reports.

use jiff::civil::Date;

use crate::core::scalar::Scalar;
use crate::curves::discount::CurveError;
use crate::marketdata::MarketDataError;

/// A cashflow that cannot be produced or valued.
///
/// Two sources, kept apart: a curve that could not answer a query, and market
/// data that was never supplied. A missing historical reset is the second, and
/// conflating it with the first would make it look like an extrapolation
/// problem.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum CashflowError {
    /// A curve could not answer a query.
    Curve(CurveError),
    /// A market-data lookup could not be answered.
    MarketData(MarketDataError),
    /// A leg accruing one contract rate over its period holds a coupon that
    /// carries no such rate — a floating coupon on a fixed zero leg.
    MissingContractRate,
    /// An unfixed floating coupon must project, and the curves it was priced
    /// against hold none for its index. Named so a leg on two indices says
    /// which one it lacked.
    NoCurveForIndex {
        /// The index the coupon names.
        index: String,
    },
    /// A stub electing ISDA 2006 §8.3 Linear Interpolation reads two tenors'
    /// curves, and it was valued through one. Refused rather than blending one
    /// curve with itself.
    InterpolatedStubOnOneCurve {
        /// The Designated Maturities next shorter and next longer than the
        /// stub. Boxed: the error rides every query's `Result`, which is kept
        /// narrow.
        tenors: Box<(String, String)>,
    },
    /// A coupon still to fix with an option on its rate — a cap, a floor, a
    /// digital — is worth its optionlets, and the source it was valued through
    /// holds no cap vols for its currency.
    PayoffWithoutCapVols {
        /// The coupon's currency.
        currency: crate::statics::money::Currency,
    },
    /// A year-on-year inflation coupon still to fix with an option on its
    /// rate is worth its YoY optionlets, and the source it was valued through
    /// holds no YoY vols for its price index.
    PayoffWithoutYoyVols {
        /// The price index the coupon names.
        index: String,
    },
    /// A CPI notional still to fix with an option on its growth is worth its
    /// zero-coupon optionlets, and the source it was valued through holds no
    /// zero-coupon CPI vols for its price index.
    PayoffWithoutCpiVols {
        /// The price index the notional names.
        index: String,
    },
    /// A coupon's option could not be valued: a lognormal surface met a
    /// non-positive forward or strike.
    PayoffNotLognormal,
    /// A CPI coupon reads a price index, and the source it was valued
    /// through holds neither a print nor a curve for it.
    NoIndexForCoupon {
        /// The price index the coupon names.
        index: String,
    },
    /// A coupon's option on its rate is not a payoff — built around its
    /// checked constructor with a floor above its cap, say.
    MalformedPayoff(crate::cashflows::coupons::PayoffError),
    /// A CMS coupon still to fix is worth its replication off the swaption
    /// smile, and the source it was valued through holds no swaption vols
    /// for its currency — a curve source is not a vol source.
    CmsWithoutSwaptionVols {
        /// The coupon's currency.
        currency: crate::statics::money::Currency,
    },
    /// A CMS coupon's valuation was refused for a reason the pricing view
    /// named: an unregistered swap index, a lognormal smile on a
    /// non-positive forward.
    CmsRefused {
        /// What the view said.
        detail: String,
    },
}

impl std::fmt::Display for CashflowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CashflowError::Curve(e) => write!(f, "{e}"),
            CashflowError::MarketData(e) => write!(f, "{e}"),
            CashflowError::MissingContractRate => write!(
                f,
                "a leg accruing one rate over its period holds a coupon with no \
                 contract rate; only a coupon whose rate is written into the \
                 trade can accrue this way"
            ),
            CashflowError::NoCurveForIndex { index } => write!(
                f,
                "an unfixed floating coupon on {index} needs a forward curve to \
                 project, and none was given for that index"
            ),
            CashflowError::InterpolatedStubOnOneCurve { tenors } => write!(
                f,
                "an interpolated stub reads both {} and {}, each off its own \
                 curve, and was valued through a single forward curve",
                tenors.0, tenors.1
            ),
            CashflowError::PayoffWithoutCapVols { currency } => write!(
                f,
                "a coupon still to fix with an option on its rate is valued with \
                 its optionlets, and no {currency} cap vol surface was given"
            ),
            CashflowError::PayoffWithoutYoyVols { index } => write!(
                f,
                "a year-on-year coupon on {index} still to fix with an option on its \
                 rate is valued with its optionlets, and no {index} YoY inflation vol \
                 surface was given"
            ),
            CashflowError::PayoffWithoutCpiVols { index } => write!(
                f,
                "a CPI notional on {index} still to fix with an option on its growth \
                 is valued with zero-coupon optionlets, and no {index} CPI inflation \
                 vol surface was given"
            ),
            CashflowError::MalformedPayoff(e) => write!(f, "{e}"),
            CashflowError::NoIndexForCoupon { index } => write!(
                f,
                "a CPI coupon on {index} reads the index level, and neither a \
                 print nor an inflation curve for {index} was given"
            ),
            CashflowError::PayoffNotLognormal => write!(
                f,
                "a coupon's option met a non-positive forward or strike under a \
                 lognormal cap vol surface"
            ),
            CashflowError::CmsWithoutSwaptionVols { currency } => write!(
                f,
                "a CMS coupon still to fix is replicated off the {currency} swaption \
                 vols, and none were given"
            ),
            CashflowError::CmsRefused { detail } => write!(f, "a CMS coupon: {detail}"),
        }
    }
}

impl std::error::Error for CashflowError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            CashflowError::Curve(e) => Some(e),
            CashflowError::MarketData(e) => Some(e),
            _ => None,
        }
    }
}

impl From<CurveError> for CashflowError {
    fn from(e: CurveError) -> Self {
        CashflowError::Curve(e)
    }
}

impl From<MarketDataError> for CashflowError {
    fn from(e: MarketDataError) -> Self {
        CashflowError::MarketData(e)
    }
}

/// A single dated payment, in one pricing mode.
///
/// The amount is the mode's scalar because it is *computed* — a floating
/// coupon's amount comes off a forward curve, so it carries that curve's
/// sensitivities. Nothing here is stored contract data: the passive terms a
/// coupon holds are on the coupon, and this is what projecting one produces.
#[derive(Clone, Debug, PartialEq)]
pub struct Cashflow<R: Scalar> {
    /// The payment date.
    pub date: Date,
    /// The payment amount.
    pub amount: R,
}

impl<R: Scalar> Cashflow<R> {
    /// A payment of `amount` on `date`.
    pub fn new(date: Date, amount: R) -> Self {
        Self { date, amount }
    }
}

#[cfg(test)]
mod tests {
    /// The results that travel the discount-factor query path fit in three
    /// words. `CurveError` and `MarketDataError` keep their heap-carrying
    /// variants behind a `Box` or a `Box<str>` so that a `Result<f64, _>` is
    /// 24 bytes rather than the 48 it would be with `UnknownIndex` holding a
    /// `String` and a `Vec` inline — width every `?` on the hot path would
    /// pay to move.
    #[test]
    fn query_path_results_are_narrow() {
        use std::mem::size_of;
        assert!(size_of::<Result<f64, crate::curves::discount::CurveError>>() <= 24);
        assert!(size_of::<Result<f64, crate::marketdata::MarketDataError>>() <= 24);
        assert!(size_of::<Result<f64, super::CashflowError>>() <= 32);
    }
}
