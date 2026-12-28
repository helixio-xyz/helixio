//! Single-exercise and event-contingent contracts built on existing instruments.
use super::{Product, bonds::FixedRateBond, equity::EquityOption, rates::TenorBasisSwap};
use crate::{
    Currency,
    cashflows::{coupons::AnyCoupon, legs::Leg},
    market::context::{CollateralSpec, PricingError},
    models::analytic::OptionKind,
};
use jiff::civil::Date;

fn invalid(product: &'static str, detail: &str) -> PricingError {
    PricingError::MalformedDeclaration {
        product,
        detail: detail.into(),
    }
}

/// European right to receive the spread leg and pay the base leg (or reverse).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FloatFloatSwaption {
    pub(crate) swap: TenorBasisSwap,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub(crate) expiry: Date,
    pub(crate) normal_vol: f64,
    pub(crate) receive_spread: bool,
}

impl FloatFloatSwaption {
    /// The swap's contractual spread is the strike. Volatility is annual normal basis
    /// volatility in decimal units. Exercise delivers the swap without a premium.
    ///
    /// # Errors
    /// Rejects invalid volatility, spread or exercise after accrual starts.
    pub fn new(
        swap: TenorBasisSwap,
        expiry: Date,
        normal_vol: f64,
        receive_spread: bool,
    ) -> Result<Self, PricingError> {
        if !normal_vol.is_finite()
            || normal_vol < 0.0
            || !swap.spread.is_finite()
            || [&swap.spread_leg, &swap.base_leg].iter().any(|leg| {
                leg.coupons()
                    .iter()
                    .any(|c| !c.notional().is_finite() || c.notional() <= 0.0)
                    || leg
                        .coupons()
                        .first()
                        .and_then(AnyCoupon::accrual_start)
                        .is_none_or(|start| expiry > start)
            })
        {
            return Err(invalid(
                "FloatFloatSwaption",
                "require positive finite notionals, finite spread, finite nonnegative normal_vol and expiry on or before both leg starts",
            ));
        }
        Ok(Self {
            swap,
            expiry,
            normal_vol,
            receive_spread,
        })
    }
}
impl Product for FloatFloatSwaption {
    fn currency(&self) -> Currency {
        self.swap.currency
    }
    fn legs(&self) -> Option<Vec<&Leg>> {
        None
    }
    fn contract_dates(&self) -> Vec<(&'static str, Date)> {
        let mut dates = vec![("expiry", self.expiry)];
        let coupons = self.swap.spread_leg.coupons();
        if let Some(start) = coupons.first().and_then(AnyCoupon::accrual_start) {
            dates.push(("effective", start));
        }
        if let Some(end) = coupons.last().and_then(AnyCoupon::accrual_end) {
            dates.push(("termination", end));
        }
        dates
    }
}

fn validate_note(bond: &FixedRateBond, product: &'static str) -> Result<(), PricingError> {
    if !bond.face.is_finite()
        || bond.face <= 0.0
        || !bond.coupon.is_finite()
        || bond.schedule.len() < 2
    {
        return Err(invalid(
            product,
            "require a positive finite face, a finite coupon and a bond schedule",
        ));
    }
    Ok(())
}

/// Fixed coupons plus a choice of principal or a fixed number of shares at redemption.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ConvertibleBond {
    pub(crate) bond: FixedRateBond,
    pub(crate) conversion: EquityOption,
}
impl ConvertibleBond {
    /// Conversion ratio is shares per 100 face. Coupons are retained on conversion.
    ///
    /// # Errors
    /// Requires a bullet, a named equity and a positive finite conversion ratio.
    pub fn new(
        bond: FixedRateBond,
        equity: &str,
        conversion_ratio: f64,
    ) -> Result<Self, PricingError> {
        validate_note(&bond, "ConvertibleBond")?;
        let bad = || {
            invalid(
                "ConvertibleBond",
                "require a bullet, a named equity and a positive finite conversion_ratio",
            )
        };
        if bond.is_amortising()
            || equity.trim().is_empty()
            || conversion_ratio <= 0.0
            || !conversion_ratio.is_finite()
        {
            return Err(bad());
        }
        let conversion = EquityOption::new(
            equity,
            bond.currency,
            OptionKind::Call,
            100.0 / conversion_ratio,
            bond.payment_date(bond.maturity()),
            bond.face / 100.0 * conversion_ratio,
        )
        .map_err(|_| bad())?;
        Ok(Self { bond, conversion })
    }
}

/// A surviving fixed-rate note whose remaining payments are written down once
/// at the first qualifying event between issue and redemption.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CatastropheBond {
    pub(crate) bond: FixedRateBond,
    pub(crate) collateral: CollateralSpec,
    pub(crate) intensity: f64,
    pub(crate) loss_fraction: f64,
}
impl CatastropheBond {
    /// Constant Poisson intensity per ACT/365F year and fractional first-event loss.
    ///
    /// # Errors
    /// Rejects negative or nonfinite intensity and loss outside `[0, 1]`.
    pub fn new(
        bond: FixedRateBond,
        intensity: f64,
        loss_fraction: f64,
    ) -> Result<Self, PricingError> {
        validate_note(&bond, "CatastropheBond")?;
        if !intensity.is_finite() || intensity < 0.0 || !(0.0..=1.0).contains(&loss_fraction) {
            return Err(invalid(
                "CatastropheBond",
                "require finite nonnegative intensity and loss_fraction in [0, 1]",
            ));
        }
        Ok(Self {
            collateral: CollateralSpec::Currency(bond.currency),
            bond,
            intensity,
            loss_fraction,
        })
    }
}
macro_rules! bond_product {
    ($ty:ty $(, $nodes:expr)?) => {
        impl Product for $ty {
            fn currency(&self) -> Currency {
                self.bond.currency
            }
            fn legs(&self) -> Option<Vec<&Leg>> {
                None
            }
            fn contract_dates(&self) -> Vec<(&'static str, Date)> {
                vec![
                    ("issue", self.bond.schedule[0]),
                    ("maturity", self.bond.maturity()),
                ]
            }
            $(
                fn model_nodes(&self, _as_of: Date) -> usize {
                    $nodes(self)
                }
            )?
        }
    };
}
bond_product!(ConvertibleBond);
bond_product!(CatastropheBond);

/// A cash exercise at a dirty price per 100 face, before any same-day coupon.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ConvertibleRight {
    /// Scheduled exercise date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub date: Date,
    /// Exercise cash per 100, excluding any retained coupon.
    pub price: f64,
    /// True for an issuer call, false for a holder put.
    pub call: bool,
}

/// Fixed coupon bullet with American conversion from a stated date and cash rights.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LatticeConvertible {
    pub(crate) bond: FixedRateBond,
    pub(crate) conversion: EquityOption,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub(crate) from: Date,
    pub(crate) rights: Vec<ConvertibleRight>,
    pub(crate) spread: f64,
    pub(crate) spreads: Vec<(f64, f64)>,
    pub(crate) trigger: f64,
    pub(crate) protection: f64,
    pub(crate) dividend: f64,
    pub(crate) steps: u32,
}
impl ConvertibleBond {
    /// Switch to a binomial lattice. Credit spread and continuous dividend yield
    /// are annual decimals. Conversion opens on the first grid point on or after `from`.
    ///
    /// # Errors
    /// Rejects nonfinite inputs, negative spread, invalid dates, duplicate rights
    /// and grids outside 2 to 2048 steps.
    pub fn lattice(
        self,
        from: Date,
        spread: f64,
        dividend: f64,
        steps: u32,
        mut rights: Vec<ConvertibleRight>,
    ) -> Result<LatticeConvertible, PricingError> {
        let first = self.bond.schedule[0];
        let last = self.conversion.expiry;
        rights.sort_by_key(|x| x.date);
        if !spread.is_finite()
            || spread < 0.
            || !dividend.is_finite()
            || !(2..=2048).contains(&steps)
            || from < first
            || from > last
            || rights
                .iter()
                .any(|x| x.date < first || x.date >= last || !x.price.is_finite() || x.price <= 0.)
            || rights.windows(2).any(|x| x[0].date == x[1].date)
        {
            return Err(invalid(
                "LatticeConvertible",
                "invalid conversion window, spread, dividend yield, grid or exercise schedule",
            ));
        }
        Ok(LatticeConvertible {
            bond: self.bond,
            conversion: self.conversion,
            from,
            spread,
            spreads: Vec::new(),
            trigger: 0.,
            protection: 0.,
            dividend,
            steps,
            rights,
        })
    }
}
impl LatticeConvertible {
    /// Book annual forward credit spreads through ACT/365F end years from valuation,
    /// a common minimum share price for calls and a dividend protection fraction.
    /// The last spread extends flat. An empty schedule uses the flat credit spread.
    ///
    /// # Errors
    /// Rejects competing nonzero flat and stepped spreads or invalid terms.
    pub fn with_convertible_terms(
        mut self,
        spreads: Vec<(f64, f64)>,
        trigger: f64,
        protection: f64,
    ) -> Result<Self, PricingError> {
        if self.spread != 0. && !spreads.is_empty() {
            return Err(invalid(
                "LatticeConvertible",
                "choose a flat credit_spread or a forward spread schedule",
            ));
        }
        Self::validate_terms(&spreads, trigger, protection)?;
        self.spreads = spreads;
        self.trigger = trigger;
        self.protection = protection;
        Ok(self)
    }

    pub(crate) fn validate_terms(
        spreads: &[(f64, f64)],
        trigger: f64,
        protection: f64,
    ) -> Result<(), PricingError> {
        if !trigger.is_finite()
            || trigger < 0.
            || !(0.0..=1.0).contains(&protection)
            || spreads
                .iter()
                .any(|(end, s)| !end.is_finite() || *end <= 0. || !s.is_finite() || *s < 0.)
            || spreads.windows(2).any(|x| x[0].0 >= x[1].0)
        {
            return Err(invalid(
                "LatticeConvertible",
                "require increasing positive end years, nonnegative spreads and trigger, finite inputs and protection in [0,1]",
            ));
        }
        Ok(())
    }
}
// A recombining tree: one node more at every step.
bond_product!(LatticeConvertible, |c: &LatticeConvertible| {
    (c.steps as usize).pow(2) / 2
});
