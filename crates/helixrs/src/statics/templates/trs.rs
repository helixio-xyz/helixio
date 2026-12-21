//! Bond total-return-swap templates — the `trs` group.
//!
//! Two funding variants share one builder: [`float_funding`] (a projected index
//! plus the agreed spread) and [`fixed_funding`] (the agreed spread paid as a flat
//! fixed rate). Both default the funding leg to **USD**, quarterly resets, and an
//! Act/360 funding day-count. The reference bond (by id) and the agreed funding
//! spread are supplied at materialisation, not on the template.

use crate::statics::conventions::Frequency;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::templates::{TrsFundingShape, TrsTemplate};

/// Builds a `trs` template with USD funding, quarterly resets, and an Act/360
/// funding day-count. `name` doubles as the registry code.
fn trs_template(name: &str, funding_shape: TrsFundingShape) -> TrsTemplate {
    TrsTemplate {
        name: name.to_string(),
        funding_shape,
        funding_currency: "USD".to_string(),
        // Single-curve funding by default (projects off the USD discount curve);
        // pin a projection index downstream for a distinct funding-forward curve.
        funding_index: None,
        funding_day_count: DayCountFraction::Act360,
        reset_frequency: Frequency::Quarterly,
    }
}

templates! {
    group = "trs",
    variant = Trs,
    ty = TrsTemplate,
    builder = trs_template,
    table = TRS_TEMPLATES,
    {
        float_funding = "TRS-FLOAT-FUNDING" => (TrsFundingShape::Float),
        fixed_funding = "TRS-FIXED-FUNDING" => (TrsFundingShape::Fixed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variants_carry_funding_shape_and_usd_default() {
        let f = float_funding();
        assert_eq!(f.funding_shape, TrsFundingShape::Float);
        assert_eq!(f.funding_currency, "USD");
        assert_eq!(f.reset_frequency, Frequency::Quarterly);
        let x = fixed_funding();
        assert_eq!(x.funding_shape, TrsFundingShape::Fixed);
    }
}
