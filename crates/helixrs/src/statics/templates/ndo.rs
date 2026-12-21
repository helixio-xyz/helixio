//! Non-deliverable FX option templates — the `ndo` group: one row per EMTA
//! NDO template, each carrying its own template date and the NDF terms that
//! date its fixing.
//!
//! **Sources.** ISDA's EM documentation page, which hosts EMTA's templates,
//! lists one NDO template beside every NDF template (31 against USD, and
//! XOF/EUR) and five cross-currency NDO templates. An
//! NDO's terms are its NDF's — rate option, valuation and settlement
//! calendars, fixing lag — with European exercise, the Expiration Date the
//! Valuation Date; premium and its payment date are confirmation terms. Only
//! the template date differs, and is the row's own.
//!
//! A row points at its NDF row, save KRW/GBP and RUB/EUR, which have no NDF
//! template and state their terms: KRW02 (survey KRW04) on Seoul days
//! settling on London days, and WMR03 (10:00 a.m. London, no survey) on
//! WMR business days settling on TARGET days, settlement at most one
//! business day after a moved fixing. Their lag of two is the USD row's,
//! inherited: no cross template states one.

use jiff::civil::Date;

use super::AnyTemplate;
use super::ndf::NdfTemplate;

/// Where an NDO row's terms come from.
#[derive(Clone)]
pub enum NdoTerms {
    /// The NDF row of the same market (`"KRW-USD-NDF"`).
    Ndf(&'static str),
    /// Terms stated in the row, for a market with no NDF template.
    Stated(Box<NdfTemplate>),
}

/// One EMTA NDO template.
#[derive(Clone)]
pub struct NdoTemplate {
    /// Template name (doubles as registry code), e.g. `KRW-USD-NDO`.
    pub name: String,
    /// The terms that date and settle the option's fixing.
    pub terms: NdoTerms,
    /// The effective (or dated) date of the EMTA NDO template.
    pub template_date: Date,
}

impl NdoTemplate {
    /// The NDF terms the option's fixing follows.
    ///
    /// # Panics
    /// If an `Ndf` row names no registered NDF template — a wiring error the
    /// registry test catches.
    #[must_use]
    pub fn ndf(&self) -> NdfTemplate {
        match &self.terms {
            NdoTerms::Ndf(code) => match super::registry::lookup(code) {
                Some(AnyTemplate::Ndf(t)) => t,
                _ => panic!("an NDO row names an unregistered NDF template: {code}"),
            },
            NdoTerms::Stated(t) => t.as_ref().clone(),
        }
    }
}

fn ndo(name: &str, ndf: &'static str, template_date: (i32, u32, u32)) -> NdoTemplate {
    let (y, m, d) = template_date;
    NdoTemplate {
        name: name.to_string(),
        terms: NdoTerms::Ndf(ndf),
        template_date: crate::dates::from_ymd(y, m, d).expect("a template date"),
    }
}

/// KRW/GBP NDO, eff. 13 Aug 2021, /rSjgE/KRW-GBP-NDO-Template-2021.
///
/// # Panics
/// Never: its currency and date are literals.
#[must_use]
pub fn krw_gbp_ndo() -> NdoTemplate {
    NdoTemplate {
        name: "KRW-GBP-NDO".to_owned(),
        terms: NdoTerms::Stated(Box::new(
            NdfTemplate {
                name: "KRW-GBP-NDO".to_owned(),
                ..super::ndf::krw_eur()
            }
            .settling_in("GBP", "GBLO"),
        )),
        template_date: Date::new(2021, 8, 13).expect("a template date"),
    }
}

/// RUB/EUR NDO, eff. 30 Sep 2024, /NSjgE/RUB-EUR-NDO-Template-Rev-2024.
///
/// # Panics
/// Never: its currency and date are literals.
#[must_use]
pub fn rub_eur_ndo() -> NdoTemplate {
    let usd_row = super::ndf::rub_usd();
    NdoTemplate {
        name: "RUB-EUR-NDO".to_owned(),
        terms: NdoTerms::Stated(Box::new(
            NdfTemplate {
                name: "RUB-EUR-NDO".to_owned(),
                crosses_usd: true,
                rate_option: "WMR03",
                survey_rate_option: None,
                settle_after_moved_fixing: 1,
                ..usd_row
            }
            .settling_in("EUR", "EUTA"),
        )),
        template_date: Date::new(2024, 9, 30).expect("a template date"),
    }
}

// NDO table columns: (the NDF row the option follows, the NDO template's own
// date as ISDA's EM page lists it — "Effective" or "Dated").
templates! {
    group = "ndo",
    variant = Ndo,
    ty = NdoTemplate,
    builder = ndo,
    table = NDO,
    {
        aoa_usd_ndo = "AOA-USD-NDO" => ("AOA-USD-NDF", (2020, 3, 16)),
        ars_usd_ndo = "ARS-USD-NDO" => ("ARS-USD-NDF", (2019, 10, 7)),
        azn_usd_ndo = "AZN-USD-NDO" => ("AZN-USD-NDF", (2025, 1, 2)),
        brl_usd_ndo = "BRL-USD-NDO" => ("BRL-USD-NDF", (2021, 12, 3)),
        clp_usd_ndo = "CLP-USD-NDO" => ("CLP-USD-NDF", (2021, 12, 3)),
        // CNY, KRW and TWD: dated 1 Jul 2008, with the European-style NDO
        // Master Confirmation Agreement of that date.
        cny_usd_ndo = "CNY-USD-NDO" => ("CNY-USD-NDF", (2008, 7, 1)),
        cop_usd_ndo = "COP-USD-NDO" => ("COP-USD-NDF", (2021, 12, 3)),
        crc_usd_ndo = "CRC-USD-NDO" => ("CRC-USD-NDF", (2025, 1, 2)),
        dop_usd_ndo = "DOP-USD-NDO" => ("DOP-USD-NDF", (2025, 1, 2)),
        dzd_usd_ndo = "DZD-USD-NDO" => ("DZD-USD-NDF", (2025, 1, 2)),
        egp_usd_ndo = "EGP-USD-NDO" => ("EGP-USD-NDF", (2018, 1, 1)),
        ghs_usd_ndo = "GHS-USD-NDO" => ("GHS-USD-NDF", (2020, 5, 1)),
        idr_usd_ndo = "IDR-USD-NDO" => ("IDR-USD-NDF", (2014, 3, 28)),
        inr_usd_ndo = "INR-USD-NDO" => ("INR-USD-NDF", (2018, 7, 10)),
        kes_usd_ndo = "KES-USD-NDO" => ("KES-USD-NDF", (2020, 5, 1)),
        krw_usd_ndo = "KRW-USD-NDO" => ("KRW-USD-NDF", (2008, 7, 1)),
        kzt_usd_ndo = "KZT-USD-NDO" => ("KZT-USD-NDF", (2020, 3, 16)),
        mad_usd_ndo = "MAD-USD-NDO" => ("MAD-USD-NDF", (2025, 1, 2)),
        myr_usd_ndo = "MYR-USD-NDO" => ("MYR-USD-NDF", (2016, 7, 18)),
        mzn_usd_ndo = "MZN-USD-NDO" => ("MZN-USD-NDF", (2025, 1, 2)),
        // The listing titles it "NGN NAFEX/USD".
        ngn_usd_ndo = "NGN-USD-NDO" => ("NGN-USD-NDF", (2017, 10, 13)),
        pen_usd_ndo = "PEN-USD-NDO" => ("PEN-USD-NDF", (2021, 12, 3)),
        php_usd_ndo = "PHP-USD-NDO" => ("PHP-USD-NDF", (2018, 4, 1)),
        rub_usd_ndo = "RUB-USD-NDO" => ("RUB-USD-NDF", (2024, 9, 30)),
        twd_usd_ndo = "TWD-USD-NDO" => ("TWD-USD-NDF", (2008, 7, 1)),
        uah_usd_ndo = "UAH-USD-NDO" => ("UAH-USD-NDF", (2018, 11, 21)),
        ugx_usd_ndo = "UGX-USD-NDO" => ("UGX-USD-NDF", (2020, 3, 16)),
        uyu_usd_ndo = "UYU-USD-NDO" => ("UYU-USD-NDF", (2020, 3, 16)),
        uzs_usd_ndo = "UZS-USD-NDO" => ("UZS-USD-NDF", (2023, 6, 30)),
        vnd_usd_ndo = "VND-USD-NDO" => ("VND-USD-NDF", (2025, 1, 2)),
        xof_eur_ndo = "XOF-EUR-NDO" => ("XOF-EUR-NDF", (2025, 1, 2)),
        zmw_usd_ndo = "ZMW-USD-NDO" => ("ZMW-USD-NDF", (2020, 5, 1)),
        // The cross-currency NDO rows, 13 Aug 2021, each following its cross
        // NDF row's terms (the texts' "Dated as of"): INR/EUR /9SjgE,
        // KRW/EUR /HSjgE, KRW/JPY /4SjgE.
        inr_eur_ndo = "INR-EUR-NDO" => ("INR-EUR-NDF", (2021, 8, 13)),
        krw_eur_ndo = "KRW-EUR-NDO" => ("KRW-EUR-NDF", (2021, 8, 13)),
        krw_jpy_ndo = "KRW-JPY-NDO" => ("KRW-JPY-NDF", (2021, 8, 13)),
    }
}

/// The two cross-currency NDO rows that state their terms.
pub static NDO_STATED: &[super::TemplateEntry] = &[
    super::TemplateEntry {
        group: "ndo",
        name: "krw_gbp_ndo",
        code: "KRW-GBP-NDO",
        make: || AnyTemplate::Ndo(krw_gbp_ndo()),
    },
    super::TemplateEntry {
        group: "ndo",
        name: "rub_eur_ndo",
        code: "RUB-EUR-NDO",
        make: || AnyTemplate::Ndo(rub_eur_ndo()),
    },
];
