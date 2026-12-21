//! Term (IBOR-style) index definitions and their kind table.

use super::IborIndex;
use crate::statics::calendars::center;
use crate::statics::conventions::BusinessDayConvention;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::time::period::{Period, PeriodUnit};

/// Builds a term index, resolving its fixing calendar from a business-center
/// code (single or comma-joined, per the lookup DSL). The
/// business-day convention is modified-following for every standard term index;
/// the end-of-month rule varies (true for the standard month/year IBOR tenors).
pub(crate) fn ibor(
    name: &str,
    currency: &str,
    tenor: Period,
    day_count: DayCountFraction,
    fixing_center: &str,
    fixing_lag_days: u16,
    end_of_month: bool,
) -> IborIndex {
    IborIndex {
        name: name.to_string(),
        currency: currency.to_string(),
        tenor,
        day_count,
        fixing_calendar: center(fixing_center),
        fixing_lag_days,
        business_day_convention: BusinessDayConvention::ModifiedFollowing,
        end_of_month,
    }
}

index_group! {
    table = TERM,
    kind = Ibor,
    ty = IborIndex,
    {
        // EURIBOR rolls end-of-month for its month/year tenors.
        //
        // Row order is load-bearing within a name family: a bare index *name*
        // (`"EURIBOR"`, the forward-curve key) resolves through `lookup_by_name`,
        // which keeps the **first** row carrying that name. The 3M is the
        // benchmark tenor and must stay first — demoting it silently re-tenors
        // every bare-name consumer, and the symptom is a plausible-looking
        // non-zero basis rather than an error. `registry::tests` pins this.
        eur_euribor_3m = "EUR-EURIBOR-3M"
            => ibor("EURIBOR", "EUR", Period::new(3, PeriodUnit::Month), DayCountFraction::Act360,      "EUTA",         2, true),
        eur_euribor_1m = "EUR-EURIBOR-1M"
            => ibor("EURIBOR", "EUR", Period::new(1, PeriodUnit::Month), DayCountFraction::Act360,      "EUTA",         2, true),
        eur_euribor_6m = "EUR-EURIBOR-6M"
            => ibor("EURIBOR", "EUR", Period::new(6, PeriodUnit::Month), DayCountFraction::Act360,      "EUTA",         2, true),
        // TLREF is a compounded overnight benchmark; this 6M row is the
        // *carrier* index for Turkish government FRN statics (calculation
        // method 1018), whose assumed-rate analytics take rates explicitly
        // and never project off the index. UNVERIFIED in every field.
        try_tlref_6m = "TRY-TLREF-6M"
            => ibor("TLREF",   "TRY", Period::new(6, PeriodUnit::Month), DayCountFraction::ActActIcma, "TRIS",         0, false),
        // The remaining term indices use the end-of-month=false default; their
        // conventional end-of-month rule is unverified.
        // CME Term SOFR, published and fixed on US government-securities
        // business days. Named SOFR-TERM so the bare name SOFR stays the
        // overnight index.
        usd_sofr_term_3m = "USD-SOFR-TERM-3M"
            => ibor("SOFR-TERM", "USD", Period::new(3, PeriodUnit::Month), DayCountFraction::Act360,    "USNY.GOVBOND", 2, false),
        jpy_tibor_6m = "JPY-TIBOR-6M"
            => ibor("TIBOR",   "JPY", Period::new(6, PeriodUnit::Month), DayCountFraction::Act365Fixed, "JPTO",         2, false),
        cny_shibor_3m = "CNY-SHIBOR-3M"
            => ibor("SHIBOR",  "CNY", Period::new(3, PeriodUnit::Month), DayCountFraction::Act360,      "CNSH.IB",      1, false),
        cnh_hibor_3m = "CNH-HIBOR-3M"
            => ibor("HIBOR",   "CNH", Period::new(3, PeriodUnit::Month), DayCountFraction::Act360,      "CNSH.IB,HKHK", 2, false),
        zar_jibar_3m = "ZAR-JIBAR-3M"
            => ibor("JIBAR",   "ZAR", Period::new(3, PeriodUnit::Month), DayCountFraction::Act365Fixed, "ZAJO",         0, false),
        aud_bbsw_6m = "AUD-BBSW-6M"
            => ibor("BBSW",    "AUD", Period::new(6, PeriodUnit::Month), DayCountFraction::Act365Fixed, "AUSY",         1, false),
        sar_saibor_3m = "SAR-SAIBOR-3M"
            => ibor("SAIBOR",  "SAR", Period::new(3, PeriodUnit::Month), DayCountFraction::Act360,      "SARI",         2, false),
        czk_pribor_3m = "CZK-PRIBOR-3M"
            => ibor("PRIBOR",  "CZK", Period::new(3, PeriodUnit::Month), DayCountFraction::Act360,      "CZPR",         2, false),
        // CZK swaps from 2Y use 6M PRIBOR. Keep 3M first so bare PRIBOR
        // resolves to the CZK/EUR basis index. The 6M day count and fixing
        // lag follow the 3M row and remain unverified.
        czk_pribor_6m = "CZK-PRIBOR-6M"
            => ibor("PRIBOR",  "CZK", Period::new(6, PeriodUnit::Month), DayCountFraction::Act360,      "CZPR",         2, false),
        // HUF swaps use 6M BUBOR. ACT/360 and the two-day fixing lag
        // remain unverified.
        huf_bubor_6m = "HUF-BUBOR-6M"
            => ibor("BUBOR",   "HUF", Period::new(6, PeriodUnit::Month), DayCountFraction::Act360,      "HUBU",         2, false),
        // Keep 3M first for bare WIBOR lookups if more tenors are added.
        // ACT/365F and the two-day fixing lag remain unverified.
        pln_wibor_3m = "PLN-WIBOR-3M"
            => ibor("WIBOR",   "PLN", Period::new(3, PeriodUnit::Month), DayCountFraction::Act365Fixed, "PLWA",         2, false),
        dkk_cibor_3m = "DKK-CIBOR-3M"
            => ibor("CIBOR",   "DKK", Period::new(3, PeriodUnit::Month), DayCountFraction::Act360,      "DKCO",         2, false),
        hkd_hibor_3m = "HKD-HIBOR-3M"
            => ibor("HIBOR",   "HKD", Period::new(3, PeriodUnit::Month), DayCountFraction::Act365Fixed, "HKHK",         0, false),
        sek_stibor_3m = "SEK-STIBOR-3M"
            => ibor("STIBOR",  "SEK", Period::new(3, PeriodUnit::Month), DayCountFraction::Act360,      "SEST",         2, false),
        // KRW CD 91-day (KOFIA/KSDA; 2021 FRO "KRW-CD"): fixes 1 Seoul business
        // day before reset, ACT/365F (CME
        // Rulebook 901). The 3M tenor is the market's spelling of 91 days.
        krw_cd_3m = "KRW-CD-3M"
            => ibor("CD",      "KRW", Period::new(3, PeriodUnit::Month), DayCountFraction::Act365Fixed, "KRSE",         1, false),
        // CNY 7-day fixing repo, FR007 (2021 FRO "CNY-CNREPOFIX"): fixes 1
        // Beijing business day before reset, ACT/365F. Beijing is read as the
        // national interbank calendar.
        cny_fr007_1w = "CNY-FR007-1W"
            => ibor("FR007",   "CNY", Period::new(1, PeriodUnit::Week),  DayCountFraction::Act365Fixed, "CNSH.IB",      1, false),
        // TWD TAIBOR 3M (2021 FRO "TWD-TAIBOR"): fixes 2 Taipei business days
        // before reset, ACT/365F.
        twd_taibor_3m = "TWD-TAIBOR-3M"
            => ibor("TAIBOR",  "TWD", Period::new(3, PeriodUnit::Month), DayCountFraction::Act365Fixed, "TWTA",         2, false),
        // MYR KLIBOR 3M (2021 FRO "MYR-KLIBOR"; LCH self-certification, Feb
        // 2025, names the index only). Day count and fixing lag UNVERIFIED —
        // ACT/365F and a same-day fixing are the usual reading.
        myr_klibor_3m = "MYR-KLIBOR-3M"
            => ibor("KLIBOR",  "MYR", Period::new(3, PeriodUnit::Month), DayCountFraction::Act365Fixed, "MYKL",         0, false),
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::Date;

    use crate::statics::indices::{AnyIndex, registry};

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("a date")
    }

    fn ibor(code: &str) -> crate::statics::indices::IborIndex {
        match registry::lookup(code) {
            Some(AnyIndex::Ibor(index)) => index,
            _ => panic!("{code} is a registered term index"),
        }
    }

    /// Fixes two government-securities days ahead, so
    /// Good Friday 14 April 2028, a Fed business day, does not count.
    #[test]
    fn term_sofr_fixes_on_the_government_securities_calendar() {
        let term = ibor("USD-SOFR-TERM-3M");
        assert_eq!(term.fixing_date(d(2028, 4, 17)), d(2028, 4, 12));
        assert_eq!(term.value_date(d(2028, 4, 17)), d(2028, 4, 17));
        assert!(matches!(
            registry::lookup("USD-SOFR"),
            Some(AnyIndex::Overnight(_))
        ));
    }
}
