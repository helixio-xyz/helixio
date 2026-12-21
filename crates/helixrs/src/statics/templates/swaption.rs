//! Swaption templates — the `swaption` group.
//!
//! A swaption template carries **conventions only**: which swap the option is
//! written on, and whether it is a payer or a receiver. Its underlying conventions
//! are *composed* from the `irs` group rather than restated, so calendars, day
//! counts and frequencies keep one definition per market.
//!
//! **There is no expiry here.** A swaption is quoted `"1y5y"` — one year into a
//! five-year swap — and that spelling is a [`ForwardTenor`](crate::ForwardTenor),
//! parsed once as `<forward-start><tenor>` for every builder that takes it. The
//! forward start *is* the option expiry and the underlying's effective date, so an
//! expiry field would be a second copy of one quantity, and would make this
//! registry combinatorial (markets × expiries).
//!
//! Both underlying families are represented: the OIS markets (the post-LIBOR
//! reality — SOFR, ESTR, SONIA) and the surviving IBOR markets.

use super::{AnyTemplate, SwaptionTemplate, SwaptionUnderlyingTemplate, TemplateEntry};
use crate::statics::conventions::Side;

/// A payer swaption on an OIS underlying, named for the registry code.
fn ois_payer(name: &str, underlying: super::OisTemplate) -> SwaptionTemplate {
    SwaptionTemplate {
        name: name.to_string(),
        underlying: SwaptionUnderlyingTemplate::Ois(underlying),
        kind: Side::Payer,
    }
}

/// A payer swaption on a vanilla IBOR underlying.
fn ibor_payer(name: &str, underlying: super::SwapTemplate) -> SwaptionTemplate {
    SwaptionTemplate {
        name: name.to_string(),
        underlying: SwaptionUnderlyingTemplate::Vanilla(underlying),
        kind: Side::Payer,
    }
}

/// USD SOFR swaption — an option on the USD OIS market.
pub fn usd_sofr() -> SwaptionTemplate {
    ois_payer("usd_sofr_swaption", super::irs::usd_sofr())
}

/// EUR €STR swaption.
pub fn eur_estr() -> SwaptionTemplate {
    ois_payer("eur_estr_swaption", super::irs::eur_estr())
}

/// GBP SONIA swaption.
pub(crate) fn gbp_sonia() -> SwaptionTemplate {
    ois_payer("gbp_sonia_swaption", super::irs::gbp_sonia())
}

/// EUR EURIBOR-6M swaption — the surviving IBOR swaption market.
pub(crate) fn eur_euribor_6m() -> SwaptionTemplate {
    ibor_payer("eur_euribor_6m_swaption", super::irs::eur_euribor_6m())
}

/// The registered swaption templates.
pub static SWAPTIONS: &[TemplateEntry] = &[
    TemplateEntry {
        group: "swaption",
        name: "usd_sofr",
        code: "USD-SOFR-SWAPTION",
        make: || AnyTemplate::Swaption(usd_sofr()),
    },
    TemplateEntry {
        group: "swaption",
        name: "eur_estr",
        code: "EUR-ESTR-SWAPTION",
        make: || AnyTemplate::Swaption(eur_estr()),
    },
    TemplateEntry {
        group: "swaption",
        name: "gbp_sonia",
        code: "GBP-SONIA-SWAPTION",
        make: || AnyTemplate::Swaption(gbp_sonia()),
    },
    TemplateEntry {
        group: "swaption",
        name: "eur_euribor_6m",
        code: "EUR-EURIBOR-6M-SWAPTION",
        make: || AnyTemplate::Swaption(eur_euribor_6m()),
    },
];
