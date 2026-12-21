//! FX-swap pillar templates — the `fx` group.
//!
//! An FX-swap pillar calibrates a foreign currency's discount curve *under a
//! collateral currency* (cross-collateral / post-CSA discounting): the quote (an
//! outright, or forward points over the spot) fills a recipe pillar hole, and the
//! pillar's residual is covered interest parity against the collateral curve and
//! the FX spot. These templates carry only the currencies and the schedule
//! conventions that turn a pillar tenor into a forward-settlement date; the
//! calibration instrument is built by `products::fx_swap_calibration_instrument`.

use std::sync::Arc;

use super::{AnyTemplate, FxSwapTemplate, TemplateEntry};
use crate::statics::calendars::{Calendar, center};
use crate::statics::conventions::BusinessDayConvention;

fn fx_swap(
    name: &str,
    foreign_ccy: &str,
    collateral_ccy: &str,
    calendar: Arc<dyn Calendar>,
) -> FxSwapTemplate {
    FxSwapTemplate {
        name: name.to_string(),
        foreign_ccy: foreign_ccy.to_string(),
        collateral_ccy: collateral_ccy.to_string(),
        calendar,
        business_day_convention: BusinessDayConvention::Following,
    }
}

/// USD cashflows collateralised in EUR — forward settlement on a joint USD+EUR
/// calendar.
pub(crate) fn usd_eur_fxswap() -> FxSwapTemplate {
    fx_swap("usd_eur_fxswap", "USD", "EUR", center("USNY,EUTA"))
}

/// EUR cashflows collateralised in USD — forward settlement on a joint EUR+USD
/// calendar. The mirror of [`usd_eur_fxswap`]: the same EUR/USD FX-swap market,
/// declared for the opposite collateral direction (the common case on a
/// USD-collateral desk, e.g. the `{EUR, USD}` denominator of a triangulated
/// cross discount).
pub(crate) fn eur_usd_fxswap() -> FxSwapTemplate {
    fx_swap("eur_usd_fxswap", "EUR", "USD", center("EUTA,USNY"))
}

/// TRY cashflows collateralised in USD — forward settlement on a joint TRY+USD
/// calendar. The short-end FX-swap pillars of the `{TRY, USD}` cross recipe, which
/// free-mixes them with `TRY-USD-CCS` long-end cross-currency-swap pillars.
pub(crate) fn try_usd_fxswap() -> FxSwapTemplate {
    fx_swap("try_usd_fxswap", "TRY", "USD", center("TRIS,USNY"))
}

/// GBP cashflows collateralised in USD — forward settlement on a joint GBP+USD
/// calendar. Quoted, as every FX-swap template is, in collateral units per
/// foreign unit: USD per GBP, the way the market quotes cable.
pub(crate) fn gbp_usd_fxswap() -> FxSwapTemplate {
    fx_swap("gbp_usd_fxswap", "GBP", "USD", center("GBLO,USNY"))
}

/// JPY cashflows collateralised in USD — forward settlement on a joint JPY+USD
/// calendar. Quoted in USD per JPY, the reciprocal of the market's USD/JPY.
pub(crate) fn jpy_usd_fxswap() -> FxSwapTemplate {
    fx_swap("jpy_usd_fxswap", "JPY", "USD", center("JPTO,USNY"))
}

/// ZAR cashflows collateralised in USD — forward settlement on a joint ZAR+USD
/// calendar. Quoted in USD per ZAR, the reciprocal of the market's USD/ZAR.
pub(crate) fn zar_usd_fxswap() -> FxSwapTemplate {
    fx_swap("zar_usd_fxswap", "ZAR", "USD", center("ZAJO,USNY"))
}

/// The registered FX-swap pillar templates.
pub static FXSWAP: &[TemplateEntry] = &[
    TemplateEntry {
        group: "fx",
        name: "usd_eur_fxswap",
        code: "USD-EUR-FXSWAP",
        make: || AnyTemplate::FxSwap(usd_eur_fxswap()),
    },
    TemplateEntry {
        group: "fx",
        name: "eur_usd_fxswap",
        code: "EUR-USD-FXSWAP",
        make: || AnyTemplate::FxSwap(eur_usd_fxswap()),
    },
    TemplateEntry {
        group: "fx",
        name: "try_usd_fxswap",
        code: "TRY-USD-FXSWAP",
        make: || AnyTemplate::FxSwap(try_usd_fxswap()),
    },
    TemplateEntry {
        group: "fx",
        name: "gbp_usd_fxswap",
        code: "GBP-USD-FXSWAP",
        make: || AnyTemplate::FxSwap(gbp_usd_fxswap()),
    },
    TemplateEntry {
        group: "fx",
        name: "jpy_usd_fxswap",
        code: "JPY-USD-FXSWAP",
        make: || AnyTemplate::FxSwap(jpy_usd_fxswap()),
    },
    TemplateEntry {
        group: "fx",
        name: "zar_usd_fxswap",
        code: "ZAR-USD-FXSWAP",
        make: || AnyTemplate::FxSwap(zar_usd_fxswap()),
    },
];
