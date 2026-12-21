//! Repo templates — the `repo` group: one per currency's general-collateral
//! market, carrying what a repo drafted there inherits.
//!
//! The money-market basis is the market's (Act/360 for USD and EUR, Act/365F
//! for GBP), the base its GC spread is marked against is the overnight curve's
//! discount key, a floating repo reads that overnight index, and the margin
//! ratio applies to the dirty price — the GMRA default; a trade quoting it
//! clean says so itself.
//!
//! Not a curve pillar: the registry's `quote_family` refuses
//! the group until repo quotes calibrate a spread.

use std::sync::Arc;

use crate::statics::calendars::{Calendar, center};
use crate::statics::conventions::BusinessDayConvention;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::securities::PriceBasis;

/// The conventions of one general-collateral repo market.
#[derive(Clone)]
pub struct RepoTemplate {
    /// Template name (doubles as the registry code).
    pub name: String,
    /// The cash currency.
    pub currency: String,
    /// The money-market accrual basis.
    pub day_count: DayCountFraction,
    /// The calendar a tenor is advanced on.
    pub calendar: Arc<dyn Calendar>,
    /// The business-day convention of that advance.
    pub business_day_convention: BusinessDayConvention,
    /// The overnight index a floating repo compounds, by registry code — and
    /// whose discount curve the GC spread is marked over.
    pub overnight_index: String,
    /// Whether the margin ratio applies to the clean or the dirty price.
    pub margin_basis: PriceBasis,
}

impl std::fmt::Debug for RepoTemplate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RepoTemplate")
            .field("name", &self.name)
            .field("currency", &self.currency)
            .field("day_count", &self.day_count)
            .field("overnight_index", &self.overnight_index)
            .field("margin_basis", &self.margin_basis)
            .finish_non_exhaustive()
    }
}

impl RepoTemplate {
    /// The far date `tenor` after `start`, on the template's calendar and
    /// business-day convention.
    #[must_use]
    pub fn end_after(
        &self,
        start: jiff::civil::Date,
        tenor: crate::statics::time::period::Period,
    ) -> jiff::civil::Date {
        self.calendar
            .advance(start, tenor, self.business_day_convention, false)
    }

    /// A floating rate on this market's overnight index at `spread`.
    #[must_use]
    pub fn floating(&self, spread: f64) -> crate::instruments::repo::RepoRate {
        crate::instruments::repo::RepoRate::Floating {
            index: self.overnight_index.clone(),
            spread,
        }
    }
}

fn repo(
    name: &str,
    currency: &str,
    calendar_center: &str,
    day_count: DayCountFraction,
    overnight_index: &str,
) -> RepoTemplate {
    RepoTemplate {
        name: name.to_string(),
        currency: currency.to_string(),
        day_count,
        calendar: center(calendar_center),
        business_day_convention: BusinessDayConvention::ModifiedFollowing,
        overnight_index: overnight_index.to_string(),
        margin_basis: PriceBasis::Dirty,
    }
}

templates! {
    group = "repo",
    variant = Repo,
    ty = RepoTemplate,
    builder = repo,
    table = REPO,
    {
        usd_gc_repo = "USD-GC-REPO" => ("USD", "USNY.SOFR", DayCountFraction::Act360, "USD-SOFR"),
        eur_gc_repo = "EUR-GC-REPO" => ("EUR", "EUTA", DayCountFraction::Act360, "EUR-ESTR"),
        gbp_gc_repo = "GBP-GC-REPO" => ("GBP", "GBLO", DayCountFraction::Act365Fixed, "GBP-SONIA"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::statics::indices::{AnyIndex, registry as index_registry};

    #[test]
    fn each_template_names_an_overnight_index_in_its_currency_on_its_basis() {
        for t in [usd_gc_repo(), eur_gc_repo(), gbp_gc_repo()] {
            let Some(AnyIndex::Overnight(index)) = index_registry::lookup(&t.overnight_index)
            else {
                panic!(
                    "{}: {} is not an overnight index",
                    t.name, t.overnight_index
                )
            };
            assert_eq!(index.currency, t.currency, "{}", t.name);
            assert_eq!(index.day_count, t.day_count, "{}", t.name);
            assert_eq!(t.margin_basis, PriceBasis::Dirty);
        }
        assert_eq!(gbp_gc_repo().day_count, DayCountFraction::Act365Fixed);
    }
}
