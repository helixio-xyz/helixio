//! Non-deliverable settlement: the FX fixing a settlement rate option names.
//!
//! FpML names the rate by its EMTA Annex A option (`KRW.KFTC18/KRW02`). The
//! option resolves only where helixio's EMTA template for the pair
//! (`KRW-USD-NDF`) states the same Annex A code, so every accepted option is
//! cited by the template row that carries it; the fixing series is the pair's
//! canonical FX index, the one that template's trades fix on.

use super::document::{El, FpmlError};
use crate::statics::indices::FxIndex;
use crate::statics::money::Currency;
use crate::statics::templates::AnyTemplate;
use crate::statics::templates::registry::lookup;

/// The FX fixing series `option` names for `reference` settled in
/// `settlement`.
pub(crate) fn fixing_source(
    option: El<'_, '_>,
    reference: Currency,
    settlement: Currency,
) -> Result<String, FpmlError> {
    let text = option.text();
    let code = text.rsplit('/').next().unwrap_or(text);
    let refused = || FpmlError::Unsupported {
        element: format!("settlementRateOption={text}"),
        stream: None,
    };
    match lookup(&format!("{}-{}-NDF", reference.code(), settlement.code())) {
        Some(AnyTemplate::Ndf(t)) if t.rate_option == code => {
            Ok(FxIndex::canonical_name(&settlement, &reference))
        }
        _ => Err(refused()),
    }
}

/// The FX fixing series a non-deliverable `reference` settled in
/// `settlement` fixes on, where helixio's EMTA template for the pair exists;
/// `source` names the stated rate source a refusal reports.
///
/// Limitation: a stated rate source page (`Reuters RBIB`) is not matched to the
/// template's Annex A option, only the pair is; the series is the pair's
/// fixing whichever page prints it. Match pages if a book mixes sources for
/// one pair.
pub(crate) fn pair_source(
    reference: Currency,
    settlement: Currency,
    source: &str,
) -> Result<String, FpmlError> {
    match lookup(&format!("{}-{}-NDF", reference.code(), settlement.code())) {
        Some(AnyTemplate::Ndf(_)) => Ok(FxIndex::canonical_name(&settlement, &reference)),
        _ => Err(FpmlError::Unsupported {
            element: format!("fixing on {source} for {reference} settled in {settlement}"),
            stream: None,
        }),
    }
}
