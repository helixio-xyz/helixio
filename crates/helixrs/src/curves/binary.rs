//! A curve read over a base and market data of its own: the FX-implied curve.

use jiff::civil::Date;

use super::discount::{
    CurveError, Seedable, YieldCurve, locate_segment, require_finite, year_fraction,
};
use super::family::{Curve, CurveView};
use crate::core::scalar::Scalar;

/// A foreign discount curve implied by FX forwards over a base funding curve.
///
/// Covered interest parity implies a `quote`-currency discount curve from a
/// `base`-currency funding curve, an FX spot and a strip of forward outrights.
/// For a pair quoted as *quote units per 1 base*, anchored at the FX spot
/// settlement date `t₀`:
///
/// ```text
/// DF(t) = DF(t₀) · (spot / F(t)) · DF_base(t)/DF_base(t₀)
/// ```
///
/// where `t₀` is the spot's settlement date, `F` interpolates the forward strip
/// with a leading `(t₀, spot)` node, so `F(t₀) = spot`, and `DF(t₀)` is what
/// log-linear interpolation from the base's reference date to the first
/// pillar puts there — the stub a ladder of FX swap calibration instruments solves to. Where the
/// spot settles on the reference date the stub vanishes. Three properties
/// follow: the curve is 1 at the reference date by construction; it reprices
/// the strip exactly at each pillar; and because the base is read live rather
/// than snapshotted, it inherits the funding curve's shape between pillars and
/// the base's pillar sensitivities flow through the division.
///
/// **The spot is the free parameter, the outrights are not.** That is the whole
/// asymmetry: a reverse sweep yields the base's pillar risk *and* the FX delta
/// `∂DF/∂spot` on its own axis, while the outrights are market constants that
/// pin the shape.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FxImplied {
    base: Box<Curve>,
    /// FX spot, quote per 1 base — the single free parameter.
    spot: f64,
    /// Strip year fractions from `reference_date`, ascending, with a leading
    /// entry for the spot node at its settlement. One longer than `forwards`.
    taus: Vec<f64>,
    /// Forward outrights at the non-spot pillars. Market constants, not
    /// parameters.
    forwards: Vec<f64>,
    /// The base's reference date, where the curve is 1.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference_date: Date,
    /// The spot's settlement date `t₀`, and the first pillar past it, where
    /// the strip has one: the two dates the stub is pinned between.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    spot_date: Date,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    first_pillar: Option<Date>,
    /// The pair the spot and outrights are quoted in, when stated: what an FX
    /// scenario holding outrights matches the curve by.
    pair: Option<crate::marketdata::fx::CurrencyPair>,
}

impl FxImplied {
    /// A curve implied over `base` by `spot` and the `forwards` outrights, all
    /// quoted as quote per 1 base, the spot settling on `spot_date` and the
    /// curve anchored at `base`'s reference date.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if `spot` is not strictly positive, if the
    /// spot settles before `base`'s reference date, if a forward date does
    /// not strictly increase from the spot date, or if a forward outright is
    /// not strictly positive; [`CurveError::NonFinite`] for a spot or an
    /// outright that is not finite.
    pub fn new(
        base: Curve,
        spot: f64,
        spot_date: Date,
        forwards: &[(Date, f64)],
    ) -> Result<Self, CurveError> {
        require_finite(spot, "FX spot", None)?;
        if spot <= 0.0 {
            return Err(CurveError::Malformed(
                "an FX spot must be strictly positive",
            ));
        }
        let mut prev = spot_date;
        for (d, f) in forwards {
            if *d <= prev {
                return Err(CurveError::Malformed(
                    "forward dates must strictly increase from the spot date",
                ));
            }
            require_finite(*f, "forward outright", Some(*d))?;
            if *f <= 0.0 {
                return Err(CurveError::Malformed(
                    "a forward outright must be strictly positive",
                ));
            }
            prev = *d;
        }
        let reference_date = base.view::<f64>().reference_date();
        if spot_date < reference_date {
            return Err(CurveError::Malformed(
                "an FX spot cannot settle before the base curve's reference date",
            ));
        }
        let mut taus = Vec::with_capacity(forwards.len() + 1);
        taus.push(year_fraction(reference_date, spot_date).unwrap_or(0.0));
        for (d, _) in forwards {
            taus.push(year_fraction(reference_date, *d).unwrap_or(0.0));
        }
        Ok(Self {
            base: Box::new(base),
            spot,
            taus,
            forwards: forwards.iter().map(|(_, f)| *f).collect(),
            reference_date,
            spot_date,
            first_pillar: forwards.first().map(|(d, _)| *d),
            pair: None,
        })
    }

    /// This curve naming the pair its spot and outrights are quoted in (quote
    /// units per one base), so an FX scenario that holds outrights can find it.
    #[must_use]
    pub fn with_pair(mut self, pair: crate::marketdata::fx::CurrencyPair) -> Self {
        self.pair = Some(pair);
        self
    }

    /// The pair the spot and outrights are quoted in, when stated.
    #[must_use]
    pub fn pair(&self) -> Option<crate::marketdata::fx::CurrencyPair> {
        self.pair
    }

    /// The FX spot — the curve's one free parameter.
    #[must_use]
    pub fn spot(&self) -> f64 {
        self.spot
    }

    /// This curve at another spot with the outrights held: the rates it
    /// implies re-derived by covered interest parity, as the AD FX delta moves
    /// them.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] for a spot that is not finite and positive.
    pub fn with_spot(&self, spot: f64) -> Result<Self, CurveError> {
        require_finite(spot, "FX spot", None)?;
        if spot <= 0.0 {
            return Err(CurveError::Malformed(
                "an FX spot must be strictly positive",
            ));
        }
        Ok(Self {
            spot,
            ..self.clone()
        })
    }

    /// The funding curve the implication is read over.
    #[must_use]
    pub fn base(&self) -> &Curve {
        &self.base
    }

    /// The free parameter — the FX spot, on its own axis.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        std::slice::from_ref(&self.spot)
    }

    /// The forward outrights that pin the shape. Market constants, not
    /// parameters.
    #[must_use]
    pub fn forwards(&self) -> &[f64] {
        &self.forwards
    }

    /// This curve lifted into mode `R`. The base is lifted, not copied.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> FxImpliedView<'_, R> {
        FxImpliedView {
            data: self,
            base: Box::new(self.base.view::<R>()),
            spot: R::from(self.spot),
            anchor: std::sync::OnceLock::new(),
        }
    }

    /// One step of a substituted walk. See
    /// [`take_params`](super::discount::take_params).
    ///
    /// Its own spot comes off the front before the base's, matching the order
    /// `parameter_owners` reports.
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> FxImpliedView<'a, R> {
        let spot = super::discount::take_params(rest, 1)[0];
        FxImpliedView {
            data: self,
            base: Box::new(self.base.view_with_slice(rest)),
            spot,
            anchor: std::sync::OnceLock::new(),
        }
    }

    /// One step of the seeded walk. See
    /// [`take_seed`](super::discount::take_seed).
    ///
    /// This family owns one parameter *and* reads a curve, so it consumes its
    /// own spot off the front before handing what is left to the base — the same
    /// order [`Curve::parameter_owners`](super::family::Curve::parameter_owners)
    /// reports them in.
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> FxImpliedView<'_, R> {
        let spot = match super::discount::take_seed(seed, 1) {
            Some(_) => R::seed(self.spot),
            None => R::from(self.spot),
        };
        FxImpliedView {
            data: self,
            base: Box::new(self.base.view_seeding(seed)),
            spot,
            anchor: std::sync::OnceLock::new(),
        }
    }
}

/// [`FxImplied`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct FxImpliedView<'a, R: Scalar> {
    data: &'a FxImplied,
    base: Box<CurveView<'a, R>>,
    spot: R,
    /// The base's log discount at the anchor, evaluated once per lift on
    /// first use: constant across every query this view answers.
    anchor: std::sync::OnceLock<R>,
}

impl<R: Scalar> FxImpliedView<'_, R> {
    /// This mode's FX spot.
    #[must_use]
    pub fn spot(&self) -> &R {
        &self.spot
    }

    /// The strip ordinate at node `i`. Node 0 is the spot — the one active
    /// ordinate — and the rest are the passive outrights, converted on demand so
    /// that a query costs two conversions rather than a strip-length lift.
    fn ordinate(&self, i: usize) -> R {
        if i == 0 {
            self.spot
        } else {
            R::from(self.data.forwards[i - 1])
        }
    }

    /// The interpolated forward outright `F(τ)`: linear between strip nodes,
    /// flat beyond the last.
    fn forward_at(&self, tau: f64) -> R {
        let taus = &self.data.taus;
        let last = taus.len() - 1;
        if tau >= taus[last] {
            return self.ordinate(last);
        }
        let hi = locate_segment(taus, tau, 0);
        if hi == 0 {
            // At or before the spot node, where `F` is the spot itself.
            return self.spot;
        }
        let (t0, t1) = (taus[hi - 1], taus[hi]);
        let (y0, y1) = (self.ordinate(hi - 1), self.ordinate(hi));
        if (t1 - t0).abs() < f64::EPSILON {
            return y1;
        }
        let w = (tau - t0) / (t1 - t0);
        y0 + (y1 - y0) * w
    }
}

impl<R: Scalar> YieldCurve<R> for FxImpliedView<'_, R> {
    fn reference_date(&self) -> Date {
        self.data.reference_date
    }
    fn discount(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.log_discount(date)?.exponential())
    }
    fn log_discount(&self, date: Date) -> Result<R, CurveError> {
        let tau = year_fraction(self.data.reference_date, date)?;
        let settle = self.data.taus[0];
        // Read live, so the base's pillar adjoints flow through the
        // subtraction; the anchor term is one number per lift, evaluated on
        // first use, and at the anchor itself the two cancel exactly.
        let anchor = if let Some(a) = self.anchor.get() {
            *a
        } else {
            let a = self.base.log_discount(self.data.spot_date)?;
            *self.anchor.get_or_init(|| a)
        };
        // The curve past the settlement, relative to its value there.
        let from_settle = |t: f64, at: Date| -> Result<R, CurveError> {
            Ok((self.spot / self.forward_at(t)).ln() + (self.base.log_discount(at)? - anchor))
        };
        if settle <= 0.0 {
            return from_settle(tau, date);
        }
        // The stub: log-linear from the reference date to the first pillar,
        // which fixes the value at settlement, as a ladder's solve does.
        let Some(first) = self.data.first_pillar else {
            // No pillar to pin the stub: the base's own shape carries it.
            return Ok(if tau <= settle {
                self.base.log_discount(date)?
            } else {
                anchor + from_settle(tau, date)?
            });
        };
        let first_tau = self.data.taus[1];
        let at_first = from_settle(first_tau, first)? / (1.0 - settle / first_tau);
        if tau <= settle {
            return Ok(at_first * (tau / first_tau));
        }
        Ok(at_first * (settle / first_tau) + from_settle(tau, date)?)
    }
}

#[cfg(test)]
mod tests {
    use super::FxImplied;
    use crate::curves::discount::CurveError;
    use crate::curves::discount::PiecewiseDiscount;
    use crate::curves::family::Curve;
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }
    fn base() -> Curve {
        Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(d(2026, 1, 1), &[(d(2031, 1, 1), 0.84)])
                .expect("well formed"),
        )
    }

    #[test]
    fn a_nan_fx_spot_is_rejected_at_construction() {
        let err = FxImplied::new(base(), f64::NAN, d(2026, 1, 3), &[])
            .expect_err("NaN must not construct");
        assert!(matches!(err, CurveError::NonFinite { at: None, .. }));
    }

    #[test]
    fn a_nan_forward_outright_is_rejected_at_construction() {
        let err = FxImplied::new(base(), 1.08, d(2026, 1, 3), &[(d(2026, 7, 1), f64::NAN)])
            .expect_err("NaN must not construct");
        assert!(matches!(err, CurveError::NonFinite { at: Some(_), .. }));
    }
}
