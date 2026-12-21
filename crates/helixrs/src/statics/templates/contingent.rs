//! Illustrative conventions for single-exercise and first-event contracts.
use super::{TenorBasisTemplate, irs};
use crate::{DayCountFraction, Frequency};

/// Coupon conventions for a contingent fixed-rate note.
#[derive(Clone)]
pub struct ContingentBondTemplate {
    /// Currency code.
    pub currency: &'static str,
    /// Coupon period.
    pub frequency: Frequency,
    /// Coupon accrual basis.
    pub day_count: DayCountFraction,
}
fn usd(_: &str, frequency: Frequency, day_count: DayCountFraction) -> ContingentBondTemplate {
    ContingentBondTemplate {
        currency: "USD",
        frequency,
        day_count,
    }
}
fn basis(_: &str) -> TenorBasisTemplate {
    irs::eur_euribor_6m_3m_basis()
}

templates! {
    group = "float_float_swaption",
    variant = FloatFloatSwaption,
    ty = TenorBasisTemplate,
    builder = basis,
    table = FLOAT_FLOAT,
    {
        eur_euribor_6m_3m_swaption = "EUR-EURIBOR-6M-3M-SWAPTION" => (),
    }
}

templates! {
    group = "convertible_bond",
    variant = ConvertibleBond,
    ty = ContingentBondTemplate,
    builder = usd,
    table = CONVERTIBLE,
    {
        usd_convertible = "USD-CONVERTIBLE" => (Frequency::SemiAnnual, DayCountFraction::Thirty360),
    }
}

templates! {
    group = "catastrophe_bond",
    variant = CatastropheBond,
    ty = ContingentBondTemplate,
    builder = usd,
    table = CATASTROPHE,
    {
        usd_catastrophe = "USD-CATASTROPHE" => (Frequency::Quarterly, DayCountFraction::Act360),
    }
}
