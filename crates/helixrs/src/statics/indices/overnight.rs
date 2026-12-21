//! Overnight (RFR) index definitions and their kind table.

use super::OvernightIndex;
use crate::statics::calendars::center;
use crate::statics::conventions::BusinessDayConvention;
use crate::statics::daycounts::DayCountFraction;

/// Builds an overnight index, resolving its fixing calendar from a
/// business-center code (single or comma-joined, per the lookup DSL).
/// The business-day convention is modified-following and the end-of-month rule is
/// off for every standard overnight (RFR) index.
pub(crate) fn rfr(
    name: &str,
    currency: &str,
    day_count: DayCountFraction,
    fixing_center: &str,
    publication_lag_days: u16,
) -> OvernightIndex {
    OvernightIndex {
        name: name.to_string(),
        currency: currency.to_string(),
        day_count,
        fixing_calendar: center(fixing_center),
        publication_lag_days,
        business_day_convention: BusinessDayConvention::ModifiedFollowing,
        end_of_month: false,
    }
}

index_group! {
    table = OVERNIGHT,
    kind = Overnight,
    ty = OvernightIndex,
    {
        usd_sofr   = "USD-SOFR"     => rfr("SOFR",    "USD", DayCountFraction::Act360,      "USNY.SOFR", 1),
        gbp_sonia  = "GBP-SONIA"    => rfr("SONIA",   "GBP", DayCountFraction::Act365Fixed, "GBLO",    0),
        eur_estr   = "EUR-ESTR"     => rfr("ESTR",    "EUR", DayCountFraction::Act360,      "EUTA",    1),
        // EONIA, historical: ceased 3 January 2022, kept so trades, fixings and
        // reference data that name it resolve under their own code (0 fixing
        // days, TARGET, ACT/360). Published the same evening
        // before October 2019, hence lag 0.
        eur_eonia  = "EUR-EONIA"    => rfr("EONIA",   "EUR", DayCountFraction::Act360,      "EUTA",    0),
        usd_effr   = "USD-EFFR"     => rfr("EFFR",    "USD", DayCountFraction::Act360,      "USNY",    1),
        jpy_tona   = "JPY-TONA"     => rfr("TONA",    "JPY", DayCountFraction::Act365Fixed, "JPTO",    1),
        chf_saron  = "CHF-SARON"    => rfr("SARON",   "CHF", DayCountFraction::Act360,      "CHZU",    0),
        cad_corra  = "CAD-CORRA"    => rfr("CORRA",   "CAD", DayCountFraction::Act365Fixed, "CATO",    1),
        aud_aonia  = "AUD-AONIA"    => rfr("AONIA",   "AUD", DayCountFraction::Act365Fixed, "AUSY",    0),
        nzd_nziona = "NZD-NZIONA"   => rfr("NZIONA",  "NZD", DayCountFraction::Act365Fixed, "NZBD",    0),
        try_tlref  = "TRY-TLREF"    => rfr("TLREF",   "TRY", DayCountFraction::Act365Fixed, "TRIS",    0),
        zar_zaronia = "ZAR-ZARONIA" => rfr("ZARONIA", "ZAR", DayCountFraction::Act365Fixed, "ZAJO",    0),
        ils_shir   = "ILS-SHIR"     => rfr("SHIR",    "ILS", DayCountFraction::Act365Fixed, "ILTA",    0),
        inr_mibor  = "INR-MIBOR"    => rfr("MIBOR",   "INR", DayCountFraction::Act365Fixed, "INMU",    0),
        cny_shifon = "CNY-SHIFON"   => rfr("SHIFON",  "CNY", DayCountFraction::Act360,      "CNSH.IB", 0),
        nok_nowa   = "NOK-NOWA"     => rfr("NOWA",    "NOK", DayCountFraction::Act365Fixed, "NOOS",    1),
        sek_swestr = "SEK-SWESTR"   => rfr("SWESTR",  "SEK", DayCountFraction::Act360,      "SEST",    1),
        // TIIE de Fondeo (Banxico's overnight funding rate); the 28-day swap
        // convention lives on the template, not the index.
        mxn_f_tiie = "MXN-F-TIIE"   => rfr("F-TIIE",  "MXN", DayCountFraction::Act360,      "MXMC",    1),
        // HONIA: TMA publishes around 17:00 HKT the same Hong Kong business day.
        hkd_honia  = "HKD-HONIA"    => rfr("HONIA",   "HKD", DayCountFraction::Act365Fixed, "HKHK",    0),
        // SORA: MAS publishes by 09:00 the next Singapore business day.
        sgd_sora   = "SGD-SORA"     => rfr("SORA",    "SGD", DayCountFraction::Act365Fixed, "SGSI",    1),
        // DESTR: Danmarks Nationalbank publishes at 10:00 CET the next banking day.
        dkk_destr  = "DKK-DESTR"    => rfr("DESTR",   "DKK", DayCountFraction::Act360,      "DKCO",    1),
        // THOR: Bank of Thailand publishes at 16:30 the same Bangkok business day.
        thb_thor   = "THB-THOR"     => rfr("THOR",    "THB", DayCountFraction::Act365Fixed, "THBA",    0),
        // KOFR: KSD publishes by 11:00 the next Seoul business day.
        krw_kofr   = "KRW-KOFR"     => rfr("KOFR",    "KRW", DayCountFraction::Act365Fixed, "KRSE",    1),
        // POLSTR (Polish Short Term Rate, GPW Benchmark), the WIBOR successor.
        // The one-business-day publication lag is unverified.
        pln_polstr = "PLN-POLSTR"   => rfr("POLSTR",  "PLN", DayCountFraction::Act365Fixed, "PLWA",    1),
        // CLP ICP (Índice Cámara Promedio; 2006 name CLP-TNA): ABIF posts the
        // index for a reset date by about 8:00 p.m. Santiago the business day
        // before it (EMTA-ISDA MP4, 2009; CME Rulebook 90105), so the rate for a
        // day is known on that day — lag 0. ACT/360.
        clp_icp    = "CLP-ICP"      => rfr("ICP",     "CLP", DayCountFraction::Act360,      "CLSA",    0),
        // COP IBR overnight (COP-IBR-OIS Compound): ACT/360.
        // Publication lag 0 is UNVERIFIED — no primary source
        // states the publication time.
        cop_ibr    = "COP-IBR"      => rfr("IBR",     "COP", DayCountFraction::Act360,      "COBO",    0),
        // BRL CDI (DI-over): the Câmara/CETIP average published by 12:00 the next
        // Brazil business day (CME Rulebook 90102.E.2), so lag 1. BUS/252: a
        // printed day accrues (1 + r)^(1/252), not 1 + r·τ (EMTA-ISDA MP1).
        brl_cdi    = "BRL-CDI"      => rfr("CDI",     "BRL", DayCountFraction::Bus252,      "BRBD",    1),
    }
}
