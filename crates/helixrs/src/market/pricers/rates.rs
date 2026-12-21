//! Fixed and floating legs, rate derivatives and curve pins.

use super::common::{ONE_BP, require_annuity};
use super::fx::today_rate_between;
use crate::cashflows::coupons::Direction;
use crate::cashflows::legs::{CurveByIndex, OneCurve};
use crate::core::scalar::Scalar;
use crate::core::sides::TradeSide;
use crate::curves::discount::YieldCurve;
use crate::instruments::cap_floor::{CapFloorKind, InterestRateCapFloor};
use crate::instruments::rates::{
    CrossCurrencyLeg, CrossCurrencySwap, ForwardRateAgreement, OvernightIndexedSwap, RateFuture,
    TenorBasisSwap, VanillaSwap, ZeroCouponSwap,
};
use crate::instruments::swaptions::expiry_years;
use crate::market::context::{
    CollateralSpec, HullWhiteParameters, Priceable, PricingError, PricingRiskFactors, PricingView,
    RiskFactors,
};
use crate::statics::conventions::AccrualCompounding;

/// The par rate of a fixed-against-floating swap.
///
/// The swap is worth `sign_fixed · K · A + floating`, where `A` is the fixed
/// leg's annuity, so the rate that makes it worthless is
/// `−floating / (sign_fixed · A)`. `bpv` already reports `sign_fixed · A` scaled
/// by a basis point, which is why the annuity is recovered from it rather than
/// recomputed — two ways of summing the same discount factors would eventually
/// disagree.
///
/// # Errors
/// [`PricingError::DegenerateAnnuity`] if no coupon survives the as-of filter —
/// a matured trade has no annuity to solve against, and dividing by the zero
/// would report `Ok(NaN)`.
fn par_rate_of<R: Scalar>(
    fixed: &crate::cashflows::legs::Leg,
    floating_npv: R,
    view: &PricingView<'_, R>,
    product: &'static str,
) -> Result<R, PricingError> {
    // Indexed coupons have a real annuity. Principal exchanges remain
    // payable even at a zero coupon rate.
    if fixed.price_index().is_some()
        || fixed
            .coupons()
            .iter()
            .any(|c| matches!(c, crate::AnyCoupon::Redemption(_)))
    {
        let at = |k| {
            fixed
                .clone()
                .with_fixed_rate(k)
                .npv(&view.disc, view, &view.fixings)
        };
        let principal = at(0.0)?;
        let annuity = at(1.0)? - principal;
        require_annuity(&annuity, "par_rate", product)?;
        return Ok(-(floating_npv + principal) / annuity);
    }
    let signed_annuity = fixed.bpv(&view.disc)? / ONE_BP;
    require_annuity(&signed_annuity, "par_rate", product)?;
    Ok(-floating_npv / signed_annuity)
}
// --- non-deliverable legs ---------------------------------------------------

/// A leg's value in the currency it settles in: its ordinary value off `disc`
/// for a deliverable leg; for a non-deliverable one, each payment still to
/// come converted into the settlement currency by [`conversion`] and
/// discounted on the settlement currency's curve. No quanto adjustment is
/// applied.
pub(crate) fn leg_value<R: Scalar, C: CurveByIndex<R> + ?Sized>(
    leg: &crate::cashflows::legs::Leg,
    curves: &C,
    view: &PricingView<'_, R>,
    currency: crate::statics::money::Currency,
) -> Result<R, PricingError> {
    let as_of = view.disc.reference_date();
    let Some(payments) = leg.non_deliverable_payments(curves, &view.fixings, as_of)? else {
        return Ok(leg.npv(&view.disc, curves, &view.fixings)?);
    };
    let mut total = R::additive_identity();
    for (amount, pays, how) in payments {
        total = total + amount * conversion(leg, view, currency, pays, how)?;
    }
    Ok(total * leg.direction().sign())
}

/// What one unit of a non-deliverable leg's currency paid on `pays` is worth
/// today in the settlement currency, converted as `how` says:
///
/// - at an agreed rate `A`: `DF_S(T) / A`;
/// - at an FX fixing once it is published (the `FxForward` rule):
///   `DF_S(T) / fixing`;
/// - otherwise at the parity forward for the fixing's value date `V`:
///   `DF_S(T) / F(V)` with `F(V) = X · DF_S(V) / DF_ref|S(V)` — which is
///   `DF_ref|S(T) / X` when the value date is the payment date, the form
///   taken then.
///
/// An agreed rate and a printed fixing are both reference units per
/// settlement unit — a fixing on a key quoted the other way round turned
/// first — and divide at this one place.
pub(crate) fn conversion<R: Scalar>(
    leg: &crate::cashflows::legs::Leg,
    view: &PricingView<'_, R>,
    currency: crate::statics::money::Currency,
    pays: jiff::civil::Date,
    how: crate::cashflows::legs::Conversion,
) -> Result<R, PricingError> {
    use crate::cashflows::legs::Conversion;
    let nd = leg
        .non_deliverable()
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: "a conversion of a deliverable leg",
            product: "non-deliverable swap",
        })?;
    let (fixing, value) = match how {
        Conversion::Agreed(rate) => return Ok(view.disc.discount(pays)? / rate),
        Conversion::Fixing { fixing, value } => (fixing, value),
    };
    if let Some(printed) = view.fixings.observe_for_pair(
        &nd.fx_index,
        nd.settlement.code(),
        currency.code(),
        fixing,
        view.as_of,
    )? {
        return Ok(view.disc.discount(pays)? / printed);
    }
    let foreign = view
        .foreign
        .as_ref()
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: "npv without the reference currency's discount curve under the \
                          settlement currency's collateral",
            product: "non-deliverable swap",
        })?;
    let pair = crate::marketdata::fx::CurrencyPair::new(nd.settlement, currency);
    let spot = today_rate_between(view, pair, &view.disc, foreign, "non-deliverable swap")?;
    if value == pays {
        return Ok(foreign.discount(pays)? / spot);
    }
    Ok(
        view.disc.discount(pays)? * foreign.discount(value)?
            / (spot * view.disc.discount(value)?),
    )
}

/// A non-deliverable leg's annuity in the settlement currency: each coupon's
/// `notional · τ` times its conversion, principal exchanges left out — the
/// value one unit of fixed rate adds, signed by the leg's side.
pub(crate) fn converted_annuity<R: Scalar>(
    fixed: &crate::cashflows::legs::Leg,
    nd: &crate::cashflows::legs::NonDeliverable,
    view: &PricingView<'_, R>,
    currency: crate::statics::money::Currency,
) -> Result<R, PricingError> {
    use crate::cashflows::coupons::AnyCoupon;
    let as_of = view.disc.reference_date();
    let mut annuity = R::additive_identity();
    for (c, how) in fixed.coupons().iter().zip(&nd.conversions) {
        let pays = c.payment_date();
        if pays <= as_of || matches!(c, AnyCoupon::Redemption(_)) {
            continue;
        }
        let weight = c.notional() * c.year_fraction();
        annuity = annuity + conversion(fixed, view, currency, pays, *how)? * weight;
    }
    Ok(annuity * fixed.direction().sign())
}

/// The fixed rate that values a non-deliverable swap at zero, given its
/// floating leg's converted value: off the fixed leg's converted annuity for a
/// leg paying per coupon, and in closed form — `(1 + A/N)^(1/τ) − 1` — for one
/// accruing a compounded rate into a single payment, as BRL's does.
fn non_deliverable_par_rate<R: Scalar>(
    fixed: &crate::cashflows::legs::Leg,
    floating_value: R,
    view: &PricingView<'_, R>,
    currency: crate::statics::money::Currency,
    product: &'static str,
) -> Result<R, PricingError> {
    use crate::cashflows::legs::Accumulation;
    let as_of = view.disc.reference_date();
    let nd = fixed
        .non_deliverable()
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: "par_rate of a deliverable fixed leg",
            product,
        })?;
    let sign = fixed.direction().sign();
    match fixed.accumulation() {
        Accumulation::PerCoupon => {
            let annuity = converted_annuity(fixed, nd, view, currency)?;
            require_annuity(&annuity, "par_rate", product)?;
            Ok(-floating_value / annuity)
        }
        Accumulation::AccruedRate {
            pays,
            compounding: AccrualCompounding::Compounded,
        } if fixed.coupons().len() == 1 && pays > as_of => {
            let c = &fixed.coupons()[0];
            let factor = conversion(fixed, view, currency, pays, nd.conversions[0])? * sign;
            require_annuity(&factor, "par_rate", product)?;
            let growth_less_one = -floating_value / factor / c.notional();
            Ok((growth_less_one + 1.0).raise_to(R::from(1.0 / c.year_fraction())) - 1.0)
        }
        _ => Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate on a fixed leg neither paying per coupon nor compounding \
                          one rate into a single payment",
            product,
        }),
    }
}

// --- VanillaSwap -------------------------------------------------------------

impl PricingRiskFactors for VanillaSwap {
    /// Discounting and the index's projection; every other tenor an
    /// interpolated stub reads — the first as the second projection, the rest
    /// in the projection basket; the currency's cap vols when the floating
    /// leg carries options on its rates; and the pair of swap indices whose
    /// market correlation a CMS spread coupon on it reads.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let mut base = RiskFactors::discounted_by(&self.collateral).projecting(&self.index);
        if let Some(foreign) = &self.foreign_collateral {
            base = base.also_discounted_by(foreign);
        }
        match self.other_indices().split_first() {
            None => {}
            Some((second, [])) => base = base.also_projecting(second),
            Some((second, rest)) => base = base.also_projecting(second).projecting_basket(rest),
        }
        if let Some(index) = self.fixed.price_index() {
            base = base.indexed_on(index);
        }
        let vols = self.floating.vol_declarations();
        if let Some(currency) = vols.cap {
            base = base.with_cap_vols(currency);
        }
        if let Some(currency) = vols.swaption {
            base = base.with_swaption_vols(currency);
        }
        if let Some((first, second)) = vols.cms_spread_correlation {
            base = base.with_cms_spread_correlation(first, second);
        }
        Ok(base)
    }
}

impl VanillaSwap {
    /// The source the floating leg reads its curves from. A leg with an
    /// interpolated stub reads its tenors, each off its declared curve, and a
    /// leg with options on its rates reads the cap vols, so either is handed the view; any
    /// other leg reads the one projection curve.
    fn floating_curves<'v, R: Scalar>(
        &self,
        view: &'v PricingView<'_, R>,
        fwd: &'v OneCurve<'v, R>,
    ) -> &'v dyn CurveByIndex<R> {
        let vols = self.floating.vol_declarations();
        if !self.other_indices().is_empty() || vols.cap.is_some() || vols.swaption.is_some() {
            view
        } else {
            fwd
        }
    }
}

// A daily margin changes subsequent growth factors. A rounded coupon is
// piecewise constant. Neither is affine in its stated spread.
fn nonlinear(leg: &crate::cashflows::legs::Leg) -> bool {
    leg.coupons().iter().any(|c| match c {
        crate::AnyCoupon::MultiReset(_) => true,
        crate::AnyCoupon::Overnight(o) => {
            o.rounding_precision.is_some()
                || o.spread_compounding == crate::OvernightSpreadCompounding::Daily
        }
        _ => false,
    })
}

/// Reprice absolute, uniform spread quotes. Bisection keeps the solve
/// independent of the AD mode. For continuous quotes, attach the implicit
/// derivative -PV_x/PV_s at the root. A discrete grid has no such slope.
fn solve_margin<R: Scalar>(
    leg: &crate::cashflows::legs::Leg,
    product: &'static str,
    price: impl Fn(f64) -> Result<R, PricingError>,
) -> Result<R, PricingError> {
    let refuse = |detail: &str| PricingError::MalformedDeclaration {
        product,
        detail: detail.into(),
    };
    let discrete = leg
        .coupons()
        .iter()
        .any(|c| matches!(c,crate::AnyCoupon::Overnight(o) if o.rounding_precision.is_some()));
    let mut width = 0.01;
    let (mut lo, mut hi, mut left, mut right) = loop {
        let a = price(-width)?.value();
        let b = price(width)?.value();
        if !a.is_finite() || !b.is_finite() {
            return Err(refuse("non-finite spread residual"));
        }
        if a != b && (a == 0.0 || b == 0.0 || a.signum() != b.signum()) {
            break (-width, width, a, b);
        }
        if width >= 2.0 {
            return Err(refuse("cannot bracket a par spread"));
        }
        width *= 2.0;
    };
    for _ in 0..60 {
        let mid = lo.midpoint(hi);
        let value = price(mid)?.value();
        if !value.is_finite() {
            return Err(refuse("non-finite spread residual"));
        }
        if value == 0.0 {
            lo = mid;
            left = value;
            break;
        }
        if value.signum() == left.signum() {
            lo = mid;
            left = value;
        } else {
            hi = mid;
            right = value;
        }
        if hi - lo < 1e-14 {
            break;
        }
    }
    // For a jump choose the reachable payment with smaller absolute residual.
    let quote = if left.abs() <= right.abs() { lo } else { hi };
    if discrete {
        return Ok(R::from(quote));
    }
    let step = 1e-6;
    let slope = (price(quote + step)?.value() - price(quote - step)?.value()) / (2.0 * step);
    if !slope.is_finite() || slope == 0.0 {
        return Err(refuse("zero or non-finite spread slope"));
    }
    let residual = price(quote)?;
    Ok(R::from(quote) - (residual - R::from(residual.value())) / slope)
}

/// The fixed-float swap valuation, one body for the vanilla and the overnight
/// swap: their legs, index and collateral are the same fields, and only the
/// product name a refusal reports differs.
macro_rules! fixed_float_priceable {
    ($swap:ty, $name:literal) => {
        impl<R: Scalar> Priceable<R> for $swap {
            fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
                let fwd = view.curve_for(&self.index)?;
                let curves = self.floating_curves(view, &fwd);
                let fixed = leg_value(&self.fixed, view, view, self.currency)?;
                let floating = leg_value(&self.floating, curves, view, self.currency)?;
                Ok(fixed + floating)
            }

            fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
                let fwd = view.curve_for(&self.index)?;
                let curves = self.floating_curves(view, &fwd);
                let floating = leg_value(&self.floating, curves, view, self.currency)?;
                if self.fixed.non_deliverable().is_some() {
                    return non_deliverable_par_rate(
                        &self.fixed,
                        floating,
                        view,
                        self.currency,
                        $name,
                    );
                }
                par_rate_of(&self.fixed, floating, view, $name)
            }

            fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
                if self.foreign_collateral.is_some() {
                    return Err(PricingError::UnsupportedForProduct {
                        entry_point: "par_spread of a non-deliverable swap",
                        product: $name,
                    });
                }
                // Reprice daily margins and rounded payments. For an affine
                // leg one walk supplies both the value and the annuity.
                let fwd = view.curve_for(&self.index)?;
                let curves = self.floating_curves(view, &fwd);
                let fixed = self.fixed.npv(&view.disc, view, &view.fixings)?;
                if nonlinear(&self.floating) {
                    return solve_margin(&self.floating, $name, |s| {
                        let leg = self.floating.clone().with_floating_spread(s);
                        Ok(fixed + leg.npv(&view.disc, curves, &view.fixings)?)
                    });
                }
                let (floating, floating_bpv) =
                    self.floating
                        .npv_and_bpv(&view.disc, curves, &view.fixings)?;
                let annuity = floating_bpv / ONE_BP;
                require_annuity(&annuity, "par_spread", $name)?;
                let margin = self
                    .floating
                    .coupons()
                    .iter()
                    .find_map(|c| match c {
                        crate::AnyCoupon::Overnight(o) => Some(o.spread),
                        crate::AnyCoupon::Ibor(c) if self.fixed.price_index().is_some() => {
                            Some(c.spread)
                        }
                        _ => None,
                    })
                    .unwrap_or(0.0);
                Ok(-(fixed + floating) / annuity + margin)
            }
        }
    };
}

fixed_float_priceable!(VanillaSwap, "VanillaSwap");

// --- OvernightIndexedSwap ----------------------------------------------------

impl PricingRiskFactors for OvernightIndexedSwap {
    /// Discounting and the index's projection, and the currency's cap vols
    /// when the floating leg carries options on its rates.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let mut base = RiskFactors::discounted_by(&self.collateral).projecting(&self.index);
        if let Some(foreign) = &self.foreign_collateral {
            base = base.also_discounted_by(foreign);
        }
        Ok(match self.floating.option_currency() {
            Some(currency) => base.with_cap_vols(currency),
            None => base,
        })
    }
}

impl OvernightIndexedSwap {
    /// The source the floating leg reads: the view when its coupons carry
    /// options, which read the cap vols; the one curve otherwise.
    fn floating_curves<'v, R: Scalar>(
        &self,
        view: &'v PricingView<'_, R>,
        fwd: &'v OneCurve<'v, R>,
    ) -> &'v dyn CurveByIndex<R> {
        if self.floating.option_currency().is_some() {
            view
        } else {
            fwd
        }
    }
}

fixed_float_priceable!(OvernightIndexedSwap, "OvernightIndexedSwap");

// --- InterestRateCapFloor ----------------------------------------------------

impl PricingRiskFactors for InterestRateCapFloor {
    /// Discounts on the strip's collateral, projects its index and reads the
    /// currency's cap vol surface.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.collateral)
            .projecting(&self.index)
            .with_cap_vols(self.currency))
    }
}

/// One caplet of a strip, passively: what a formula prices it on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Caplet {
    /// The coupon's fixing date.
    pub fixing: jiff::civil::Date,
    /// Year fraction from the valuation date to the fixing, floored at zero.
    pub expiry_years: f64,
    /// The coupon's projected rate — or its fixing, once observed.
    pub forward: f64,
    /// `N·τ·DF(pay)`: what one unit of undiscounted payoff is worth.
    pub weight: f64,
    /// Year fraction from the valuation date to the coupon's payment — the
    /// maturity of the cap this caplet is the last of.
    pub maturity_years: f64,
    /// The time the caplet's variance accrues over, which is not always its
    /// expiry: for a term fixing the two are equal, and for a rate compounded
    /// over `[S, E]` it is `S + (E − S)/3`, the accrual period contributing a
    /// third of itself because the part of the rate still unset decays
    /// linearly across it.
    pub variance_years: f64,
}

/// The expiry a caplet is keyed on and the time its variance accrues over.
///
/// A term coupon fixes at the start and both are the year fraction to that
/// fixing. A compounded overnight coupon is not known until its last fixing,
/// so it is keyed there, and its variance accrues over `S + (E − S)/3` on its
/// first and last fixing dates — the standard effective variance of a
/// backward-looking rate (see
/// [`OvernightCoupon::option_times`](crate::cashflows::coupons::OvernightCoupon::option_times)).
/// A period already in progress floors `S` at zero. A term coupon's time is
/// counted on `day_count`, the surface's own.
fn caplet_times(
    coupon: &crate::cashflows::coupons::AnyCoupon,
    as_of: jiff::civil::Date,
    day_count: crate::statics::daycounts::DayCountFraction,
) -> (jiff::civil::Date, f64, f64) {
    use crate::cashflows::coupons::AnyCoupon;
    if let AnyCoupon::Overnight(c) = coupon
        && let Some(times) = c.option_times(as_of)
    {
        return times;
    }
    let fixing = coupon
        .fixing_date()
        .or(coupon.accrual_start())
        .unwrap_or(as_of);
    let t = day_count.year_fraction(as_of, fixing).max(0.0);
    (fixing, t, t)
}

impl InterestRateCapFloor {
    /// The strip's caplets on the derivative-free projection, in payment
    /// order, coupons already paid omitted — the inputs a stripper prices
    /// with the kernel directly.
    ///
    /// # Errors
    /// As [`Priceable::npv`], less the surface: no cap vol is read.
    pub fn caplets(&self, view: &PricingView<'_, f64>) -> Result<Vec<Caplet>, PricingError> {
        self.caplets_on(view, crate::DayCountFraction::Act365Fixed)
    }

    fn caplets_on(
        &self,
        view: &PricingView<'_, f64>,
        basis: crate::DayCountFraction,
    ) -> Result<Vec<Caplet>, PricingError> {
        let fwd = view.projection();
        let mut out = Vec::with_capacity(self.leg.coupons().len());
        for coupon in self.leg.coupons() {
            let tau = coupon.year_fraction();
            if tau <= 0.0 || coupon.payment_date() <= view.as_of {
                continue;
            }
            let forward = coupon.rate(Some(fwd), &view.fixings, view.as_of)?;
            let (fixing, expiry, variance) = caplet_times(coupon, view.as_of, basis);
            let df = view
                .disc
                .discount(coupon.payment_date())
                .map_err(PricingError::Curve)?;
            out.push(Caplet {
                fixing,
                expiry_years: expiry,
                forward,
                weight: df * coupon.notional() * tau,
                maturity_years: expiry_years(view.as_of, coupon.payment_date()),
                variance_years: variance,
            });
        }
        Ok(out)
    }
}

/// One unpaid optionlet. Price and Greeks include notional, accrual and discount.
/// Forward and volatility are decimal rates or relative volatilities.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OptionletGreeks {
    /// Fixing date, or last fixing for overnight compounding.
    pub fixing: jiff::civil::Date,
    /// Rate entering the payoff.
    pub forward: f64,
    /// Discounted coupon accrual times notional.
    pub weight: f64,
    /// Volatility read at the contractual strike.
    pub vol: f64,
    /// Discounted optionlet value.
    pub price: f64,
    /// First derivative with respect to the forward at fixed volatility.
    pub delta: f64,
    /// Second derivative with respect to the forward at fixed volatility.
    pub gamma: f64,
    /// Derivative with respect to the optionlet's volatility.
    pub vega: f64,
}

impl InterestRateCapFloor {
    fn option_kind(&self) -> crate::OptionKind {
        match self.kind {
            CapFloorKind::Cap => crate::OptionKind::Call,
            CapFloorKind::Floor => crate::OptionKind::Put,
        }
    }

    pub(crate) fn projected_optionlets(
        &self,
        view: &PricingView<'_, f64>,
    ) -> Result<Vec<Caplet>, PricingError> {
        let surface = view
            .cap_vol
            .as_ref()
            .ok_or_else(|| cap_error("missing cap volatility surface"))?;
        self.caplets_on(view, surface.day_count())
    }

    pub(crate) fn flat_optionlets(
        &self,
        view: &PricingView<'_, f64>,
        rows: &[Caplet],
        vol: f64,
    ) -> Result<f64, PricingError> {
        let surface = view
            .cap_vol
            .as_ref()
            .ok_or_else(|| cap_error("missing cap volatility surface"))?;
        rows.iter().try_fold(0., |sum, row| {
            let value = surface
                .undiscounted(
                    row.forward,
                    self.strike,
                    vol,
                    row.variance_years,
                    self.option_kind(),
                )
                .map_err(|_| cap_error("invalid displaced cap forward or strike"))?;
            Ok(sum + row.weight * value)
        })
    }

    /// Price all unpaid coupons at one flat volatility in the cap surface's
    /// convention. Historical fixings have no remaining variance.
    ///
    /// # Errors
    /// As for regular pricing, or for an invalid volatility.
    pub fn npv_at_vol(&self, view: &PricingView<'_, f64>, vol: f64) -> Result<f64, PricingError> {
        if !vol.is_finite() || vol < 0. {
            return Err(cap_error("invalid flat cap volatility"));
        }
        self.flat_optionlets(view, &self.projected_optionlets(view)?, vol)
    }

    /// Price, frozen-volatility forward delta and gamma, and local vega in
    /// payment order. Paid coupons are omitted. A known fixing has zero risk.
    ///
    /// # Errors
    /// As for regular pricing.
    pub fn optionlet_greeks(
        &self,
        view: &PricingView<'_, f64>,
    ) -> Result<Vec<OptionletGreeks>, PricingError> {
        use crate::qad::SecondOrderForward;
        let surface = view
            .cap_vol
            .as_ref()
            .ok_or_else(|| cap_error("missing cap volatility surface"))?;
        let normal = surface.convention() == crate::VolConvention::Normal;
        let shift = surface.displacement();
        let kind = self.option_kind();
        let payoff = |x: SecondOrderForward<f64>, s: SecondOrderForward<f64>, t| {
            if normal {
                Ok(crate::bachelier(x, self.strike, s, t, kind))
            } else {
                crate::black76(x + shift, self.strike + shift, s, t, kind)
                    .map_err(|_| cap_error("invalid displaced cap forward or strike"))
            }
        };
        self.projected_optionlets(view)?
            .into_iter()
            .map(|row| {
                let Caplet {
                    fixing,
                    forward,
                    weight,
                    expiry_years,
                    variance_years: t,
                    ..
                } = row;
                let vol = surface
                    .vol_at(expiry_years, self.tenor_years, forward, self.strike)
                    .map_err(|e| PricingError::MarketData(e.into()))?;
                let fwd = payoff(
                    SecondOrderForward::with_derivatives(forward, f64::from(t > 0.), 0.),
                    SecondOrderForward::constant(vol),
                    t,
                )?;
                let sigma = payoff(
                    SecondOrderForward::constant(forward),
                    SecondOrderForward::with_derivatives(vol, 1., 0.),
                    t,
                )?;
                Ok(OptionletGreeks {
                    fixing,
                    forward,
                    weight,
                    vol,
                    price: weight * fwd.value(),
                    delta: weight * fwd.first_derivative(),
                    gamma: weight * fwd.second_derivative(),
                    vega: weight * sigma.first_derivative(),
                })
            })
            .collect()
    }
}

fn cap_error(entry_point: &'static str) -> PricingError {
    PricingError::UnsupportedForProduct {
        entry_point,
        product: "InterestRateCapFloor",
    }
}

impl<R: Scalar> Priceable<R> for InterestRateCapFloor {
    /// `Σ N·τᵢ·DF(payᵢ)·Black-or-Bachelier(Fᵢ, K, σ(Tᵢ, tenor, K), Tᵢ)` over the
    /// strip's coupons, with `Fᵢ` each coupon's own projected rate (a fixing
    /// already observed reads the store), `Tᵢ` the year fraction to its
    /// fixing — or, for a coupon compounding an overnight index, the accrual
    /// end it is keyed on and the effective variance `S + (E − S)/3` it accrues
    /// over — the formula chosen by the surface's convention and `σ` read at
    /// the cap's own strike **in the mode** so vega per node flows — a surface
    /// quoted at the money answers every strike alike. A coupon fixed on or before the
    /// valuation date takes `T = 0`, and both kernels return intrinsic at
    /// zero variance.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let surface = view
            .cap_vol
            .as_ref()
            .ok_or(PricingError::UnsupportedForProduct {
                entry_point: "npv without a resolved cap vol surface",
                product: "InterestRateCapFloor",
            })?;
        let kind = self.option_kind();
        let fwd = view.projection();
        let mut total = R::additive_identity();
        for coupon in self.leg.coupons() {
            let tau = coupon.year_fraction();
            if tau <= 0.0 || coupon.payment_date() <= view.as_of {
                continue;
            }
            let forward = coupon.rate(Some(fwd), &view.fixings, view.as_of)?;
            let (_, expiry, t) = caplet_times(coupon, view.as_of, surface.day_count());
            let vol = surface
                .vol_at(expiry, self.tenor_years, forward, self.strike)
                .map_err(|e| {
                    PricingError::MarketData(crate::marketdata::MarketDataError::from(e))
                })?;
            let undiscounted = surface
                .undiscounted(forward, self.strike, vol, t, kind)
                .map_err(|_| PricingError::UnsupportedForProduct {
                    entry_point: "a non-positive forward or strike under a lognormal surface",
                    product: "InterestRateCapFloor",
                })?;
            let df = view
                .disc
                .discount(coupon.payment_date())
                .map_err(PricingError::Curve)?;
            total = total + undiscounted * df * (coupon.notional() * tau);
        }
        Ok(total)
    }

    /// The strip's at-the-money rate `Σ N·τ·DF·F / Σ N·τ·DF` — the strike at
    /// which a cap and a floor are worth the same.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let fwd = view.projection();
        let (mut weighted, mut annuity) = (R::additive_identity(), R::additive_identity());
        for coupon in self.leg.coupons() {
            let tau = coupon.year_fraction();
            if tau <= 0.0 || coupon.payment_date() <= view.as_of {
                continue;
            }
            let forward = coupon.rate(Some(fwd), &view.fixings, view.as_of)?;
            let df = view
                .disc
                .discount(coupon.payment_date())
                .map_err(PricingError::Curve)?;
            let weight = df * (coupon.notional() * tau);
            weighted = weighted + forward * weight;
            annuity = annuity + weight;
        }
        if annuity.value() == 0.0 {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "par_rate of a strip with nothing left to accrue",
                product: "InterestRateCapFloor",
            });
        }
        Ok(weighted / annuity)
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "InterestRateCapFloor",
        })
    }
}

// --- CurvePin --------------------------------------------------------------

impl PricingRiskFactors for crate::instruments::curve_pin::CurvePin {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(self.collateral_spec()))
    }
}

impl crate::instruments::curve_pin::CurvePin {
    /// The cash collateral the reading is taken from. Owned here because the
    /// declaration borrows it, and the instrument stores the currency.
    fn collateral_spec(&self) -> &'static CollateralSpec {
        // A currency's cash collateral is a small enum value; the seam
        // borrows it for the declaration's lifetime, so it is leaked once per
        // distinct currency rather than rebuilt per call.
        static SPECS: std::sync::OnceLock<std::sync::Mutex<Vec<&'static CollateralSpec>>> =
            std::sync::OnceLock::new();
        let specs = SPECS.get_or_init(|| std::sync::Mutex::new(Vec::new()));
        let mut held = specs.lock().expect("no poisoned lock: nothing here panics");
        if let Some(spec) = held
            .iter()
            .find(|s| matches!(s, CollateralSpec::Currency(c) if *c == self.currency))
        {
            return spec;
        }
        let spec: &'static CollateralSpec =
            Box::leak(Box::new(CollateralSpec::Currency(self.currency)));
        held.push(spec);
        spec
    }
}

impl<R: Scalar> Priceable<R> for crate::instruments::curve_pin::CurvePin {
    /// The reading itself: the discount factor to the date, or the
    /// continuously compounded zero rate to it — so a priced calibration instrument with money
    /// per quote of one pins the curve to the quote.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        use crate::instruments::curve_pin::CurveReading;
        let df = view.disc.discount(self.date)?;
        Ok(match self.reading {
            CurveReading::DiscountFactor => df,
            CurveReading::ZeroRate => {
                let tau = crate::curves::discount::year_fraction(view.as_of, self.date)?;
                if tau <= 0.0 {
                    R::additive_identity()
                } else {
                    -df.ln() / tau
                }
            }
        })
    }

    /// The same reading: a curve pin has no rate apart from what it reads.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.npv(view)
    }
}

// --- ForwardRateAgreement ----------------------------------------------------

impl PricingRiskFactors for ForwardRateAgreement {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.collateral).projecting(&self.index))
    }
}

/// The FRA's contract rate: the published fixing once the fixing date has
/// passed, or once it has printed on the fixing date itself, else the simple
/// forward over the accrual on the projection curve.
///
/// A fixing dated the valuation day is read if the store holds it and
/// projected if not — [`FixingsView::observe`](crate::marketdata::fixings::FixingsView::observe),
/// the rule every coupon applies.
pub(crate) fn fra_rate<R: Scalar>(
    fra: &ForwardRateAgreement,
    view: &PricingView<'_, R>,
) -> Result<R, PricingError> {
    if let Some(published) = view
        .fixings
        .observe(&fra.index, fra.fixing_date, view.as_of)?
    {
        return Ok(published);
    }
    let tau = fra.year_fraction();
    if tau <= 0.0 {
        return Ok(R::additive_identity());
    }
    let fwd = view.projection();
    let ratio = fwd.discount(fra.accrual_start)? / fwd.discount(fra.accrual_end)?;
    Ok((ratio - 1.0) / tau)
}

/// The FRA's settlement amount, paid on the accrual start: the accrual
/// difference discounted by the contract rate itself,
/// `side · N · τ · (r − K) / (1 + τ·r)`. The factor is the contract, not an
/// approximation — paying the undiscounted difference at the accrual end is a
/// different instrument, and one no market quotes.
///
/// # Errors
/// Whatever the projection curve or the fixing store reports.
pub fn fra_settlement<R: Scalar>(
    fra: &ForwardRateAgreement,
    view: &PricingView<'_, R>,
) -> Result<R, PricingError> {
    let tau = fra.year_fraction();
    if tau <= 0.0 {
        return Ok(R::additive_identity());
    }
    let rate = fra_rate(fra, view)?;
    let numerator = (rate - fra.struck_rate) * tau;
    let discount = rate.affine(tau, 1.0);
    Ok(numerator / discount * (fra.side.sign() * fra.notional))
}

impl<R: Scalar> Priceable<R> for ForwardRateAgreement {
    /// The settlement discounted from the accrual start; a contract whose
    /// settlement date has passed has cash-settled and is worth nothing.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        if self.accrual_start < view.as_of {
            return Ok(R::additive_identity());
        }
        Ok(fra_settlement(self, view)? * view.disc.discount(self.accrual_start)?)
    }

    /// The fair rate: the contract rate, at which the settlement is zero.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        fra_rate(self, view)
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "ForwardRateAgreement",
        })
    }
}

// --- RateFuture --------------------------------------------------------------

impl PricingRiskFactors for RateFuture {
    /// Declares its collateral like every product, though the payoff does
    /// not read it: the seam wants a discount key, and a book wants the
    /// currency.
    /// With Hull–White convexity, the currency's Hull–White parameters too,
    /// on a term or an overnight contract alike.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let base = RiskFactors::discounted_by(&self.collateral).projecting(&self.index);
        if !self.hull_white_convexity {
            return Ok(base);
        }
        Ok(base.under_hull_white(self.currency))
    }
}

/// The contract's futures rate plus the convexity adjustment: for a contract
/// on an overnight index, its reference period's overnight rate — realised
/// days from the fixings, today's if it has printed, the rest projected,
/// compounded or averaged as the contract settles; for a contract on a term
/// rate, the simple forward over the accrual on the projection curve.
fn futures_rate<R: Scalar>(
    future: &RateFuture,
    view: &PricingView<'_, R>,
) -> Result<R, PricingError> {
    Ok(future_rates(
        future,
        view.projection(),
        &view.fixings,
        view.as_of,
        view.hull_white.as_ref(),
    )?
    .0)
}

impl RateFuture {
    pub(crate) fn passive_rate(
        &self,
        fwd: &impl YieldCurve<f64>,
        fixings: &crate::marketdata::fixings::FixingsView<'_, f64>,
        as_of: jiff::civil::Date,
        model: Option<&HullWhiteParameters<f64>>,
    ) -> Result<f64, PricingError> {
        Ok(future_rates(self, fwd, fixings, as_of, model)?.0)
    }

    pub(crate) fn value_at_rate<R: Scalar>(&self, rate: R) -> R {
        let scale = self.position.sign() * self.contracts * self.price_point_value();
        (-rate * 100.0 + 100.0 - self.traded_price) * scale
    }
}

// Return the quoted rate and its unadjusted forward from one projection.
// Borrow the model so a dated sigma strip never needs cloning.
fn future_rates<R: Scalar>(
    future: &RateFuture,
    fwd: &impl YieldCurve<R>,
    fixings: &crate::marketdata::fixings::FixingsView<'_, R>,
    as_of: jiff::civil::Date,
    model: Option<&HullWhiteParameters<R>>,
) -> Result<(R, R), PricingError> {
    let parameters = || {
        model.ok_or(PricingError::UnsupportedForProduct {
            entry_point: "npv without Hull-White parameters",
            product: "RateFuture",
        })
    };
    if let Some(strip) = &future.overnight {
        let rate = strip.rate(Some(fwd), fixings, as_of)?;
        let adjusted = if future.hull_white_convexity {
            overnight_hull_white_rate(strip, rate, fwd, fixings, as_of, parameters()?)?
        } else {
            rate + future.convexity_adjustment
        };
        return Ok((adjusted, rate));
    }
    let tau = future
        .day_count
        .year_fraction(future.accrual_start, future.accrual_end);
    if tau <= 0.0 {
        return Ok((R::additive_identity(), R::additive_identity()));
    }
    let start = future.accrual_start.max(fwd.reference_date());
    let ratio = fwd.discount(start)? / fwd.discount(future.accrual_end)?;
    let rate = (ratio - 1.0) / tau;
    let adjusted = if future.hull_white_convexity {
        let years = |d| crate::DayCountFraction::Act365Fixed.year_fraction(as_of, d);
        let exponent = parameters()?.convexity_exponent(years(start), years(future.accrual_end));
        (ratio * exponent.exponential() - 1.0) / tau
    } else {
        rate + future.convexity_adjustment
    };
    Ok((adjusted, rate))
}

/// An overnight contract's futures rate under Hull–White, from its strip
/// rate `rate` (realised days read, the rest projected, no convexity).
///
/// **Compounded**: `1 + τF_fut = (1 + τF_strip)·e^Λ`, `Λ` the compounded
/// exponent from the first day whose print is not held to the accrual end —
/// Mercurio's in-arrears expectation, the realised growth a known factor.
///
/// **Averaged**: each print still to fix is a simple rate over its own
/// window, whose expectation is the term contract's `E[1/P(t, t′)] = P(0,
/// t)/P(0, t′)·e^{Λ_term}`; its convexity is added at the weight the strip
/// gives it.
///
/// Model time is ACT/365F from the valuation date, as for a term contract.
fn overnight_hull_white_rate<R: Scalar>(
    strip: &crate::cashflows::coupons::AnyCoupon,
    rate: R,
    fwd: &impl YieldCurve<R>,
    fixings: &crate::marketdata::fixings::FixingsView<'_, R>,
    as_of: jiff::civil::Date,
    params: &HullWhiteParameters<R>,
) -> Result<R, PricingError> {
    use crate::cashflows::coupons::AnyCoupon;
    use crate::statics::conventions::AccrualCompounding;
    let years = |d| crate::DayCountFraction::Act365Fixed.year_fraction(as_of, d);
    let unprinted = |index: &str, date| -> Result<bool, PricingError> {
        Ok(fixings
            .observe(index, date, as_of)
            .map_err(PricingError::MarketData)?
            .is_none())
    };
    match strip {
        AnyCoupon::Overnight(c) if c.accumulation == AccrualCompounding::Compounded => {
            let mut first = None;
            for obs in &c.observations {
                if unprinted(&c.index, obs.start)? {
                    first = Some(obs.start);
                    break;
                }
            }
            let (Some(start), true) = (first, c.total_tau > 0.0) else {
                return Ok(rate);
            };
            let exponent = params.compounded_convexity_exponent(years(start), years(c.accrual_end));
            let growth = (rate - c.simple_spread()) / c.gearing * c.total_tau + 1.0;
            Ok(
                ((growth * exponent.exponential() - 1.0) / c.total_tau) * c.gearing
                    + c.simple_spread(),
            )
        }
        AnyCoupon::MultiReset(c) => {
            if c.accrual <= 0.0 {
                return Ok(rate);
            }
            let mut added = R::additive_identity();
            for reset in &c.resets {
                let w = reset.window;
                if w.tau <= 0.0 || !unprinted(&c.index, reset.fixing_date)? {
                    continue;
                }
                let exponent = params.convexity_exponent(years(w.start), years(w.end));
                let ratio = fwd.discount(w.start)? / fwd.discount(w.end)?;
                added = added + ratio * (exponent.exponential() - 1.0) * (reset.tau / w.tau);
            }
            Ok(rate + added * (c.gearing / c.accrual))
        }
        _ => Err(PricingError::UnsupportedForProduct {
            entry_point: "a Hull-White convexity on this overnight strip",
            product: "RateFuture",
        }),
    }
}

/// The model price, `100 − 100 · futures rate`, in price points.
///
/// # Errors
/// Whatever the projection curve reports.
pub fn futures_price<R: Scalar>(
    future: &RateFuture,
    view: &PricingView<'_, R>,
) -> Result<R, PricingError> {
    Ok(-futures_rate(future, view)? * 100.0 + 100.0)
}

/// The contract's convexity adjustment, as a rate: its futures rate less the
/// forward rate of the same contract with no adjustment — the Hull–White
/// model's where the contract is priced under it, the stated spread
/// otherwise, a term or an overnight contract alike. In the mode.
///
/// # Errors
/// As [`futures_price`].
pub fn futures_convexity<R: Scalar>(
    future: &RateFuture,
    view: &PricingView<'_, R>,
) -> Result<R, PricingError> {
    let (adjusted, forward) = future_rates(
        future,
        view.projection(),
        &view.fixings,
        view.as_of,
        view.hull_white.as_ref(),
    )?;
    Ok(adjusted - forward)
}

impl<R: Scalar> Priceable<R> for RateFuture {
    /// `side · contracts · price-point value · (model − traded)`, in
    /// immediate money: a margined position has no deferred cashflow to
    /// discount, so the declared discount curve is deliberately unread.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Ok(self.value_at_rate(futures_rate(self, view)?))
    }

    /// The futures rate.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        futures_rate(self, view)
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "RateFuture",
        })
    }
}

// --- ZeroCouponSwap ----------------------------------------------------------

impl PricingRiskFactors for ZeroCouponSwap {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.collateral).projecting(&self.index))
    }
}

impl ZeroCouponSwap {
    /// The floating side's terminal amount, `N · (∏(1 + r_i·τ_i) − 1)` over
    /// the periods' index-window rates — published fixings where a reset
    /// has passed, projected forwards otherwise — with `τ_i` each period's
    /// accrual. No telescoping: the index windows do not tile the accruals,
    /// so the product is not a discount-factor ratio.
    ///
    /// # Errors
    /// Whatever the projection curve or the fixing store reports.
    pub fn floating_amount<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Ok(self.floating.accumulated_amount(
            &view.curve_for(&self.index)?,
            &view.fixings,
            view.as_of,
        )?)
    }

    /// The fixed side's terminal amount at `rate`: `N · (growth − 1)` under
    /// the swap's compounding over its whole life.
    ///
    /// At the swap's **own** rate this is the fixed leg's accumulated amount,
    /// and it is that leg that computes it. A different `rate` is the par
    /// solve asking what the side would be worth struck elsewhere, which
    /// rebuilds the one coupon that carries it rather than recomputing the
    /// growth here.
    ///
    /// # Panics
    /// If the fixed leg is not the one fixed coupon this type builds, which no
    /// constructor here produces.
    #[must_use]
    pub fn fixed_amount(&self, rate: f64) -> f64 {
        let leg = if rate == self.fixed_rate() {
            std::borrow::Cow::Borrowed(&self.fixed)
        } else {
            std::borrow::Cow::Owned(self.clone().with_fixed_rate(rate).fixed)
        };
        leg.accrued_amount()
            .expect("a zero-coupon swap's fixed leg carries one fixed coupon")
    }
}

impl<R: Scalar> Priceable<R> for ZeroCouponSwap {
    /// `side · (float − fixed) · DF(maturity)`; nothing once the payment
    /// date has passed.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        if self.maturity <= view.as_of {
            return Ok(R::additive_identity());
        }
        let float = self.floating_amount(view)?;
        let fixed = self.fixed_amount(self.fixed_rate());
        Ok((float - fixed) * view.disc.discount(self.maturity)? * self.side.sign())
    }

    /// The par zero rate: the single rate whose terminal accrual matches the
    /// floating side, inverted closed-form from the growth the fixed side
    /// would need, `1 + float / N` — both sides pay on the same date, so the
    /// discount factor cancels.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let tau = self.fixed_year_fraction();
        if tau <= 0.0 || self.notional == 0.0 {
            return Err(PricingError::DegenerateAnnuity {
                entry_point: "par_rate",
                product: "ZeroCouponSwap",
            });
        }
        let growth = self.floating_amount(view)? / self.notional + 1.0;
        Ok(match self.fixed_compounding() {
            AccrualCompounding::Simple => (growth - 1.0) / tau,
            AccrualCompounding::Compounded => (growth.ln() / tau).exponential() - 1.0,
            AccrualCompounding::Continuous => growth.ln() / tau,
        })
    }

    /// Unsupported: a margin inside a compounding side enters as
    /// `∏(1 + (f_i + s)·τ_i)` — there is no annuity to divide by, and the
    /// breakeven is a root, not a ratio. A linearised spread would be a
    /// plausible number with no contract behind it.
    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "ZeroCouponSwap",
        })
    }
}

impl crate::Leg {
    pub(crate) fn break_even_shift(
        &self,
        view: &PricingView<'_, f64>,
        other: f64,
    ) -> Result<f64, PricingError> {
        solve_margin(self, "TenorBasisSwap", |shift| {
            let mut coupons = self.coupons().to_vec();
            for coupon in &mut coupons {
                match coupon {
                    crate::AnyCoupon::Cms(c) => c.spread += shift,
                    crate::AnyCoupon::Ibor(c) => c.spread += shift,
                    crate::AnyCoupon::Overnight(c) => c.spread += shift,
                    _ => {}
                }
            }
            Ok(Self::new(coupons, self.direction()).npv(&view.disc, view, &view.fixings)? + other)
        })
    }
}

// --- TenorBasisSwap ----------------------------------------------------------

impl PricingRiskFactors for TenorBasisSwap {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let mut factors = RiskFactors::discounted_by(&self.collateral)
            .projecting(&self.spread_index)
            .also_projecting(&self.base_index);
        for leg in [&self.spread_leg, &self.base_leg] {
            let vols = leg.vol_declarations();
            if let Some(ccy) = vols.cap {
                factors = factors.with_cap_vols(ccy);
            }
            if let Some(ccy) = vols.swaption {
                factors = factors.with_swaption_vols(ccy);
            }
            if let Some((a, b)) = vols.cms_spread_correlation {
                factors = factors.with_cms_spread_correlation(a, b);
            }
        }
        Ok(factors)
    }
}

impl<R: Scalar> Priceable<R> for TenorBasisSwap {
    /// The spread leg received on its index's curve, the base leg paid on
    /// its own, both discounted on the collateral curve.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        // Each leg's coupons name their own index, and the view answers each
        // by the declaration; nothing here says which slot is which.
        let spread = self.spread_leg.npv(&view.disc, view, &view.fixings)?;
        let base = self.base_leg.npv(&view.disc, view, &view.fixings)?;
        Ok(spread + base)
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "TenorBasisSwap",
        })
    }

    /// The fair basis. Use `s − npv(s) / annuity` for an affine leg and
    /// reprice the leg for daily margins or rounded payments.
    fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        if nonlinear(&self.spread_leg) {
            let base = self.base_leg.npv(&view.disc, view, &view.fixings)?;
            return solve_margin(&self.spread_leg, "TenorBasisSwap", |s| {
                let leg = self.spread_leg.clone().with_floating_spread(s);
                Ok(base + leg.npv(&view.disc, view, &view.fixings)?)
            });
        }
        let value = self.npv(view)?;
        let annuity = self.spread_leg.bpv(&view.disc)? / ONE_BP;
        require_annuity(&annuity, "par_spread", "TenorBasisSwap")?;
        Ok(-value / annuity + self.spread)
    }
}

// --- CrossCurrencySwap -------------------------------------------------------

impl PricingRiskFactors for CrossCurrencySwap {
    /// The pay leg's curves are the view's primary pair, the receive leg's
    /// the second discount and second projection; the spot comes from the
    /// FX store.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        // A non-deliverable swap discounts every payment in its settlement
        // currency, and reads its reference currency's curve only for the
        // conversions' forwards: the settlement leg's key is the primary.
        let (primary, second) = match self.non_deliverable_side() {
            Some(Direction::Pay) => (&self.recv.collateral, &self.pay.collateral),
            Some(Direction::Receive) | None => (&self.pay.collateral, &self.recv.collateral),
        };
        let mut factors = RiskFactors::discounted_by(primary).also_discounted_by(second);
        // A fixed leg projects nothing: it declares no index, so a fixed-float
        // swap reads one projection and a fixed-fixed one none.
        match (&self.pay.index, &self.recv.index) {
            (Some(pay), Some(recv)) => factors = factors.projecting(pay).also_projecting(recv),
            (Some(one), None) | (None, Some(one)) => factors = factors.projecting(one),
            (None, None) => {}
        }
        Ok(factors)
    }
}

/// The curves one side of a cross-currency swap prices on.
pub(crate) struct SideCurves<'v, 'a, R: Scalar> {
    pub(crate) disc: &'v crate::market::context::ResolvedCurve<'a, R>,
    pub(crate) fwd: &'v crate::market::context::ResolvedCurve<'a, R>,
}

impl CrossCurrencySwap {
    /// Refuses an agreed rate that is not positive and finite, or that reads
    /// as the market's inverted: more than ten times away from the spot in
    /// its own orientation while its reciprocal is within ten times. Both
    /// conditions, so a seasoned trade in a pair that has moved a long way
    /// still values.
    pub(crate) fn check_agreed_rate<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<(), PricingError> {
        let other_side = match self.spread_leg {
            Direction::Pay => Direction::Receive,
            Direction::Receive => Direction::Pay,
        };
        let (quoted, other) = (
            self.leg(self.spread_leg).currency,
            self.leg(other_side).currency,
        );
        // `fx_spot` is receive units per pay unit; the agreed rate is other
        // per quoted.
        let agreed = match self.spread_leg {
            Direction::Receive => 1.0 / self.fx_spot,
            Direction::Pay => self.fx_spot,
        };
        let expected = crate::qad::Real::value(
            &view
                .fx
                .rate(crate::marketdata::fx::CurrencyPair::new(quoted, other))?,
        );
        let off = |rate: f64| {
            let ratio = rate / expected;
            !(0.1..=10.0).contains(&ratio)
        };
        let positive = agreed.is_finite() && agreed > 0.0;
        if !positive || (off(agreed) && !off(1.0 / agreed)) {
            return Err(PricingError::AgreedRate {
                agreed,
                expected,
                quoted,
                other,
            });
        }
        Ok(())
    }

    fn unsupported(entry_point: &'static str) -> PricingError {
        PricingError::UnsupportedForProduct {
            entry_point,
            product: "CrossCurrencySwap",
        }
    }

    /// The pay side's and the receive side's curves off the view.
    pub(crate) fn sides<'v, 'a, R: Scalar>(
        &self,
        view: &'v PricingView<'a, R>,
        entry_point: &'static str,
    ) -> Result<(SideCurves<'v, 'a, R>, SideCurves<'v, 'a, R>), PricingError> {
        let recv_disc = view
            .foreign
            .as_ref()
            .ok_or_else(|| Self::unsupported(entry_point))?;
        // Each side's projection by the index its leg names, not by slot; a
        // fixed leg names none and its coupons read no curve, so its discount
        // stands in the slot.
        let pay_fwd = match &self.pay.index {
            Some(index) => view.projection_of(index)?,
            None => &view.disc,
        };
        let recv_fwd = match &self.recv.index {
            Some(index) => view.projection_of(index)?,
            None => recv_disc,
        };
        Ok((
            SideCurves {
                disc: &view.disc,
                fwd: pay_fwd,
            },
            SideCurves {
                disc: recv_disc,
                fwd: recv_fwd,
            },
        ))
    }

    /// Pay units per one receive unit, off the FX store.
    pub(crate) fn fx_recv_to_pay<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        let pair = crate::marketdata::fx::CurrencyPair::new(self.recv.currency, self.pay.currency);
        let (pay, recv) = self.sides(view, "fx_recv_to_pay")?;
        today_rate_between(view, pair, recv.disc, pay.disc, "CrossCurrencySwap")
    }

    /// A resetting leg's notionals at its boundaries, for every boundary but
    /// the last. The first is struck off the deal's rate: `N_base · fx_spot`
    /// once the swap has started, and before that the deal's rate carried to
    /// the start, `N_base · fx_spot · DF_base(t_0)/DF_var(t_0)`, as every
    /// later one is carried to its own reset. Each later one is
    /// `N_base · S · DF_base(t_i)/DF_var(t_i)` — covered interest parity off
    /// the market's spot `S` and the two discount curves. `None` when no leg
    /// resets.
    ///
    /// # Errors
    /// Whatever the discount curves or the spot report, the product error if
    /// the view lacks the receive side's curves, or
    /// [`PricingError::SeasonedReset`] for a reset after the first that is on
    /// or before the valuation date: its rate is a fixing the swap names none for.
    pub fn reset_notionals<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<Option<Vec<R>>, PricingError> {
        let Some(side) = self.resetting_leg else {
            return Ok(None);
        };
        let (pay, recv) = self.sides(view, "reset_notionals")?;
        // Variable units per base unit: the deal's rate, and the market's.
        let to_pay = self.fx_recv_to_pay(view)?;
        let (variable, var_disc, base_disc, base_notional, deal, spot) = match side {
            Direction::Receive => (
                &self.recv,
                recv.disc,
                pay.disc,
                self.pay.notional,
                self.fx_spot,
                R::multiplicative_identity() / to_pay,
            ),
            Direction::Pay => (
                &self.pay,
                pay.disc,
                recv.disc,
                self.recv.notional,
                1.0 / self.fx_spot,
                to_pay,
            ),
        };
        let boundaries = leg_boundaries(variable);
        let mut notionals = Vec::with_capacity(boundaries.len().saturating_sub(1));
        for (i, t) in boundaries
            .iter()
            .take(boundaries.len().saturating_sub(1))
            .enumerate()
        {
            // The first notional is the deal's rate as exchanged once the swap
            // has started. Ahead of the start it is the market's forward to
            // the start date, as every later reset is the forward to its own:
            // the quote settles on its spot date and `spot` is today's rate,
            // so the forward carries that settlement; carrying the deal's rate
            // instead would count the quote's settlement days twice.
            if i == 0 && *t <= view.as_of {
                notionals.push(R::from(base_notional * deal));
                continue;
            }
            if *t <= view.as_of {
                // A past reset fixed at a rate this swap names no fixing for.
                return Err(PricingError::SeasonedReset {
                    product: "CrossCurrencySwap",
                    reset: *t,
                });
            }
            let forward = base_disc.discount(*t)? / var_disc.discount(*t)? * spot;
            notionals.push(forward * base_notional);
        }
        Ok(Some(notionals))
    }

    /// One side's value in its own currency, receive-oriented: coupons plus
    /// principal, constant or resetting.
    fn side_value<R: Scalar>(
        &self,
        side: Direction,
        curves: &SideCurves<'_, '_, R>,
        resets: Option<&[R]>,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        let leg = self.leg(side);
        let as_of = curves.disc.reference_date();
        let boundaries = leg_boundaries(leg);
        let (Some(first), Some(last)) = (boundaries.first(), boundaries.last()) else {
            return Ok(R::additive_identity());
        };
        match resets.filter(|_| self.resetting_leg == Some(side)) {
            None => {
                // The coupons, then the principal the leg exchanges, summed
                // onto them in that order. A flow paid on
                // the valuation date is settled, a coupon or an exchange; the
                // initial exchange alone still counts then — a swap valued on
                // its effective date owes it, as the resetting schedule below
                // also counts it.
                let coupons =
                    leg.coupons
                        .coupons_npv(curves.disc, &OneCurve(curves.fwd), &view.fixings)?;
                let mut principal = R::additive_identity();
                // The initial exchange is the one on the first boundary, not
                // the first listed: a leg with no initial exchange lists its
                // final one first.
                for (date, amount) in leg.coupons.exchanges() {
                    if date > as_of || (date == *first && date == as_of) {
                        principal = principal + curves.disc.discount(date)? * amount;
                    }
                }
                Ok(coupons + principal)
            }
            Some(notionals) => {
                // Coupon i accrues on the notional set at boundary i.
                let mut value = R::additive_identity();
                for (coupon, notional) in accrual_coupons(leg).zip(notionals) {
                    if coupon.payment_date() <= as_of {
                        continue;
                    }
                    let rate =
                        coupon.payment_rate(coupon.rate(Some(curves.fwd), &view.fixings, as_of)?);
                    let df = curves.disc.discount(coupon.payment_date())?;
                    value = value + rate * *notional * coupon.year_fraction() * df;
                }
                // The initial notional out, the step at each reset, the final
                // notional back — every flow after the valuation, and the
                // initial one on it.
                let n = notionals.len();
                if *first >= as_of {
                    value = value - notionals[0] * curves.disc.discount(*first)?;
                }
                for i in 1..n {
                    let t = boundaries[i];
                    if t > as_of {
                        value =
                            value + (notionals[i - 1] - notionals[i]) * curves.disc.discount(t)?;
                    }
                }
                if *last > as_of {
                    value = value + notionals[n - 1] * curves.disc.discount(*last)?;
                }
                Ok(value)
            }
        }
    }

    /// The change in pay-currency value per unit of the quoted leg's quote —
    /// its spread where it floats, its fixed rate where it is fixed: that
    /// leg's annuity — reset-weighted when it resets — converted to the pay
    /// currency and signed by the side.
    fn quoted_leg_marginal<R: Scalar>(
        &self,
        resets: Option<&[R]>,
        fx: R,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        let (pay, recv) = self.sides(view, "par_spread")?;
        let (leg, curves) = match self.spread_leg {
            Direction::Receive => (&self.recv, &recv),
            Direction::Pay => (&self.pay, &pay),
        };
        let annuity = match resets.filter(|_| self.resetting_leg == Some(self.spread_leg)) {
            None => leg.coupons.bpv(curves.disc)? / ONE_BP,
            Some(notionals) => {
                let as_of = curves.disc.reference_date();
                let mut annuity = R::additive_identity();
                for (coupon, notional) in accrual_coupons(leg).zip(notionals) {
                    if coupon.payment_date() <= as_of {
                        continue;
                    }
                    annuity = annuity
                        + *notional
                            * coupon.year_fraction()
                            * curves.disc.discount(coupon.payment_date())?;
                }
                annuity
            }
        };
        Ok(match self.spread_leg {
            Direction::Receive => annuity * fx,
            Direction::Pay => -annuity,
        })
    }
}

/// Principal exchanges have no accrual period and must never consume
/// a reset notional. Use the same ordering for dates, coupons and annuity.
fn accrual_coupons(leg: &CrossCurrencyLeg) -> impl Iterator<Item = &crate::AnyCoupon> {
    leg.coupons
        .coupons()
        .iter()
        .filter(|c| !matches!(c, crate::AnyCoupon::Redemption(_)))
}

/// A leg's accrual boundaries: every coupon's start, then the last end.
pub(crate) fn leg_boundaries(leg: &CrossCurrencyLeg) -> Vec<jiff::civil::Date> {
    use crate::cashflows::coupons::AnyCoupon;
    let coupons: Vec<&AnyCoupon> = accrual_coupons(leg).collect();
    // A redemption accrues over nothing: its payment date stands in.
    let mut dates: Vec<jiff::civil::Date> = coupons
        .iter()
        .map(|c| c.accrual_start().unwrap_or_else(|| c.payment_date()))
        .collect();
    if let Some(last) = coupons.last() {
        dates.push(last.accrual_end().unwrap_or_else(|| last.payment_date()));
    }
    dates
}

impl CrossCurrencySwap {
    /// A non-deliverable swap's value in its settlement currency: the
    /// settlement leg on its own curve, the reference leg converted payment
    /// by payment — both under the leg's rule that a payment due today is
    /// settled — received less paid.
    fn non_deliverable_npv<R: Scalar>(
        &self,
        side: Direction,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        let (reference, settlement) = match side {
            Direction::Receive => (&self.recv, &self.pay),
            Direction::Pay => (&self.pay, &self.recv),
        };
        let converted = leg_value(&reference.coupons, view, view, reference.currency)?;
        let settled = settlement.coupons.npv(&view.disc, view, &view.fixings)?;
        Ok(match side {
            Direction::Receive => converted - settled,
            Direction::Pay => settled - converted,
        })
    }

    /// The fair fixed rate on a non-deliverable swap's quoted leg: the value
    /// is affine in it, so `K − npv / marginal`, the marginal the quoted
    /// leg's annuity — converted payment by payment where it is the
    /// reference leg. A quoted leg compounding its rate into one payment is
    /// not affine in it and is refused by name.
    fn non_deliverable_par_rate<R: Scalar>(
        &self,
        side: Direction,
        rate: f64,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        let quoted = self.leg(self.spread_leg);
        if quoted.coupons.accumulation().pays().is_some() {
            return Err(Self::unsupported(
                "par_rate on a quoted leg compounding its rate into one payment",
            ));
        }
        let value = self.non_deliverable_npv(side, view)?;
        let annuity = match quoted.coupons.non_deliverable() {
            Some(nd) => converted_annuity(&quoted.coupons, nd, view, quoted.currency)?,
            None => quoted.coupons.bpv(&view.disc)? / ONE_BP,
        };
        let marginal = match self.spread_leg {
            Direction::Receive => annuity,
            Direction::Pay => -annuity,
        };
        require_annuity(&marginal, "par_rate", "CrossCurrencySwap")?;
        Ok(-value / marginal + rate)
    }
}

impl CrossCurrencySwap {
    /// A deliverable swap's `recv_side · fx − pay_side`, in the pay currency:
    /// what the par rate and spread divide by a pay-currency marginal.
    fn npv_in_pay<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let (pay, recv) = self.sides(view, "npv")?;
        let resets = self.reset_notionals(view)?;
        let pay_side = self.side_value(Direction::Pay, &pay, resets.as_deref(), view)?;
        let recv_side = self.side_value(Direction::Receive, &recv, resets.as_deref(), view)?;
        Ok(recv_side * self.fx_recv_to_pay(view)? - pay_side)
    }

    /// Each leg's value as the holder sees it, pay leg first: its side, its
    /// currency, the value and the currency the value is in. A deliverable
    /// leg values in its own currency, resets and exchanges included; a
    /// non-deliverable swap's legs both value in the settlement currency. The
    /// two convert into [`npv`](Priceable::npv)'s currency and sum to it.
    ///
    /// # Errors
    /// As [`npv`](Priceable::npv).
    pub fn leg_values<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<
        [(
            Direction,
            crate::statics::money::Currency,
            R,
            crate::statics::money::Currency,
        ); 2],
        PricingError,
    > {
        self.check_agreed_rate(view)?;
        if let Some(side) = self.non_deliverable_side() {
            let (reference, settlement) = match side {
                Direction::Receive => (&self.recv, &self.pay),
                Direction::Pay => (&self.pay, &self.recv),
            };
            let settle = reference
                .coupons
                .non_deliverable()
                .map_or(settlement.currency, |nd| nd.settlement);
            let converted = leg_value(&reference.coupons, view, view, reference.currency)?;
            let settled = settlement.coupons.npv(&view.disc, view, &view.fixings)?;
            let (pay, recv) = match side {
                Direction::Receive => (R::additive_identity() - settled, converted),
                Direction::Pay => (R::additive_identity() - converted, settled),
            };
            return Ok([
                (Direction::Pay, self.pay.currency, pay, settle),
                (Direction::Receive, self.recv.currency, recv, settle),
            ]);
        }
        let (pay, recv) = self.sides(view, "npv")?;
        let resets = self.reset_notionals(view)?;
        let pay_side = self.side_value(Direction::Pay, &pay, resets.as_deref(), view)?;
        let recv_side = self.side_value(Direction::Receive, &recv, resets.as_deref(), view)?;
        Ok([
            (
                Direction::Pay,
                self.pay.currency,
                R::additive_identity() - pay_side,
                self.pay.currency,
            ),
            (
                Direction::Receive,
                self.recv.currency,
                recv_side,
                self.recv.currency,
            ),
        ])
    }
}

impl<R: Scalar> Priceable<R> for CrossCurrencySwap {
    /// In [`currency`](crate::instruments::Product::currency): a deliverable
    /// swap's `recv_side · fx − pay_side` in the pay currency, converted at
    /// spot into the quoted leg's; a non-deliverable swap's in its settlement
    /// currency.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        use crate::instruments::Product;
        self.check_agreed_rate(view)?;
        if let Some(side) = self.non_deliverable_side() {
            return self.non_deliverable_npv(side, view);
        }
        let value = self.npv_in_pay(view)?;
        let into = self.currency();
        if into == self.pay.currency {
            return Ok(value);
        }
        let (pay, recv) = self.sides(view, "npv")?;
        let pair = crate::marketdata::fx::CurrencyPair::new(self.pay.currency, into);
        Ok(value * today_rate_between(view, pair, pay.disc, recv.disc, "CrossCurrencySwap")?)
    }

    /// The fair fixed rate on a fixed quoted leg, `K − npv(K) / marginal`:
    /// the value is exactly affine in the rate, so this is a division.
    /// Refused by name where the quoted leg floats and quotes a spread.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let Some(rate) = self.leg(self.spread_leg).fixed_rate() else {
            return Err(Self::unsupported("par_rate on a floating quoted leg"));
        };
        self.check_agreed_rate(view)?;
        if let Some(side) = self.non_deliverable_side() {
            return self.non_deliverable_par_rate(side, rate, view);
        }
        let value = self.npv_in_pay(view)?;
        let resets = self.reset_notionals(view)?;
        let fx = self.fx_recv_to_pay(view)?;
        let marginal = self.quoted_leg_marginal(resets.as_deref(), fx, view)?;
        require_annuity(&marginal, "par_rate", "CrossCurrencySwap")?;
        Ok(-value / marginal + rate)
    }

    /// The fair basis on the quoted leg. Use the marginal for affine
    /// spreads and reprice nonlinear spreads. A fixed leg quotes a rate.
    fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        if self.leg(self.spread_leg).is_fixed() {
            return Err(Self::unsupported("par_spread on a fixed quoted leg"));
        }
        if self.non_deliverable_side().is_some() {
            return Err(Self::unsupported("par_spread on a non-deliverable swap"));
        }
        self.check_agreed_rate(view)?;
        let leg = &self.leg(self.spread_leg).coupons;
        if nonlinear(leg) {
            return solve_margin(leg, "CrossCurrencySwap", |s| {
                let mut swap = self.clone();
                let quoted = match self.spread_leg {
                    Direction::Pay => &mut swap.pay,
                    Direction::Receive => &mut swap.recv,
                };
                quoted.spread = s;
                quoted.coupons = leg.clone().with_floating_spread(s);
                swap.npv_in_pay(view)
            });
        }
        let value = self.npv_in_pay(view)?;
        let resets = self.reset_notionals(view)?;
        let fx = self.fx_recv_to_pay(view)?;
        let marginal = self.quoted_leg_marginal(resets.as_deref(), fx, view)?;
        require_annuity(&marginal, "par_spread", "CrossCurrencySwap")?;
        Ok(-value / marginal + self.leg(self.spread_leg).spread)
    }
}
