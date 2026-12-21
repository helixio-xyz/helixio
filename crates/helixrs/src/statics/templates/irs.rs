//! Interest-rate swap templates — the `irs` group covers every single-currency
//! rate swap, both OIS (fixed vs compounded RFR) and vanilla IBOR (fixed vs term
//! float). Builders resolve their index **by code** through the index registry.

use super::{
    MeetingOisTemplate, OisTemplate, SwapTemplate, TenorBasisLeg, TenorBasisTemplate, ZcsTemplate,
};
use crate::statics::calendars::center;
use crate::statics::conventions::AccrualCompounding;
use crate::statics::conventions::{
    BusinessDayConvention, DateGenerationRule, Frequency, RollConvention,
};
use crate::statics::daycounts::DayCountFraction;
use crate::statics::indices::{AnyIndex, IborIndex, OvernightIndex, registry as index_registry};
use crate::statics::meetings::CentralBank;
use crate::statics::time::period::{Period, PeriodUnit};

/// Resolves an overnight index by code, panicking on a wiring error (caught by the
/// registry round-trip test).
fn overnight_index(code: &str) -> OvernightIndex {
    match index_registry::lookup(code) {
        Some(AnyIndex::Overnight(i)) => i,
        _ => panic!("template references unknown overnight index code: {code}"),
    }
}

/// Resolves a term (IBOR) index by code, panicking on a wiring error (caught by
/// the registry round-trip test).
pub(super) fn ibor_index(code: &str) -> IborIndex {
    match index_registry::lookup(code) {
        Some(AnyIndex::Ibor(i)) => i,
        _ => panic!("template references unknown term index code: {code}"),
    }
}

/// Resolves any rate index (overnight RFR or term IBOR) by code and returns its name —
/// the forward-curve key. Used by the tenor-basis builder, whose legs may project an
/// RFR or an IBOR index.
fn any_index_name(code: &str) -> String {
    match index_registry::lookup(code) {
        Some(AnyIndex::Overnight(i)) => i.name,
        Some(AnyIndex::Ibor(i)) => i.name,
        _ => panic!("template references unknown rate index code: {code}"),
    }
}

/// Builder for a single-currency tenor-basis template. `name` doubles as the registry
/// code. Each leg resolves its index name from the index registry.
#[allow(clippy::too_many_arguments)]
fn tenor_basis(
    name: &str,
    spread_index_code: &str,
    spread_frequency: Frequency,
    spread_day_count: DayCountFraction,
    spread_center: &str,
    spread_bdc: BusinessDayConvention,
    spread_roll: RollConvention,
    base_index_code: &str,
    base_frequency: Frequency,
    base_day_count: DayCountFraction,
    base_center: &str,
    base_bdc: BusinessDayConvention,
    base_roll: RollConvention,
) -> TenorBasisTemplate {
    TenorBasisTemplate {
        name: name.to_string(),
        spread: TenorBasisLeg {
            index_name: any_index_name(spread_index_code),
            index_code: spread_index_code.to_string(),
            frequency: spread_frequency,
            day_count: spread_day_count,
            calendar: center(spread_center),
            business_day_convention: spread_bdc,
            roll: spread_roll,
            // Every registered basis template pays on its unadjusted accrual
            // ends; a caller following a market that does otherwise says so
            // per leg with `with_payment_*`.
            payment_convention: None,
            payment_lag: Period::new(0, PeriodUnit::Day),
            payment_calendar: None,
        },
        base: TenorBasisLeg {
            index_name: any_index_name(base_index_code),
            index_code: base_index_code.to_string(),
            frequency: base_frequency,
            day_count: base_day_count,
            calendar: center(base_center),
            business_day_convention: base_bdc,
            roll: base_roll,
            payment_convention: None,
            payment_lag: Period::new(0, PeriodUnit::Day),
            payment_calendar: None,
        },
    }
}

/// Builder for an OIS template. `name` doubles as the registry code.
#[allow(clippy::too_many_arguments)]
pub(crate) fn ois(
    name: &str,
    index_code: &str,
    calendar_center: &str,
    fixed_day_count: DayCountFraction,
    fixed_frequency: Frequency,
    business_day_convention: BusinessDayConvention,
    roll: RollConvention,
    spot_lag_days: i32,
    payment_lag_days: i32,
    end_of_month: bool,
) -> OisTemplate {
    OisTemplate {
        name: name.to_string(),
        fixed_day_count,
        fixed_frequency,
        index: overnight_index(index_code),
        calendar: center(calendar_center),
        business_day_convention,
        roll,
        spot_lag: Period::new(spot_lag_days, PeriodUnit::Day),
        payment_lag: Period::new(payment_lag_days, PeriodUnit::Day),
        payment_calendar: None,
        payment_convention: None,
        // Every registered template leaves both legs alike; a caller naming a
        // second market states it with `with_float_payment_*`.
        float_payment_convention: None,
        float_payment_lag: None,
        float_payment_calendar: None,
        end_of_month,
        date_generation: DateGenerationRule::Backward,
        spread: 0.0,
        spread_compounding: crate::statics::conventions::OvernightSpreadCompounding::Simple,
        rounding_precision: None,
        accumulation: AccrualCompounding::Compounded,
    }
}

/// Averaged-overnight variant: identical to [`ois`] but the floating leg
/// averages its daily prints, `Σ(rᵢ·τᵢ)/Στ`, instead of compounding them.
///
/// This is the Fed Funds convention. The two differ by a few basis points over
/// a quarter at ordinary levels — small, and entirely one-directional, so a leg
/// built on the wrong one is wrong by a bias rather than by noise.
#[allow(clippy::too_many_arguments)]
fn ois_averaged(
    name: &str,
    index_code: &str,
    calendar_center: &str,
    fixed_day_count: DayCountFraction,
    fixed_frequency: Frequency,
    business_day_convention: BusinessDayConvention,
    roll: RollConvention,
    spot_lag_days: i32,
    payment_lag_days: i32,
    end_of_month: bool,
) -> OisTemplate {
    OisTemplate {
        accumulation: AccrualCompounding::Simple,
        ..ois(
            name,
            index_code,
            calendar_center,
            fixed_day_count,
            fixed_frequency,
            business_day_convention,
            roll,
            spot_lag_days,
            payment_lag_days,
            end_of_month,
        )
    }
}

/// Forward-generating OIS variant (e.g. onshore CNY). Identical to [`ois`] but
/// generates the schedule forward from the effective date.
#[allow(clippy::too_many_arguments)]
fn ois_fwd(
    name: &str,
    index_code: &str,
    calendar_center: &str,
    fixed_day_count: DayCountFraction,
    fixed_frequency: Frequency,
    business_day_convention: BusinessDayConvention,
    roll: RollConvention,
    spot_lag_days: i32,
    payment_lag_days: i32,
    end_of_month: bool,
) -> OisTemplate {
    OisTemplate {
        date_generation: DateGenerationRule::Forward,
        ..ois(
            name,
            index_code,
            calendar_center,
            fixed_day_count,
            fixed_frequency,
            business_day_convention,
            roll,
            spot_lag_days,
            payment_lag_days,
            end_of_month,
        )
    }
}

/// Builder for a meeting-date OIS template. `name` doubles as the registry code.
/// The single accrual period is generated at materialisation from the deciding
/// bank's seeded meeting schedule, so no frequency/roll/spot-lag is carried.
fn meeting_ois(
    name: &str,
    index_code: &str,
    calendar_center: &str,
    central_bank: CentralBank,
    fixed_day_count: DayCountFraction,
    business_day_convention: BusinessDayConvention,
    payment_lag_days: i32,
) -> MeetingOisTemplate {
    MeetingOisTemplate {
        name: name.to_string(),
        index: overnight_index(index_code),
        central_bank,
        fixed_day_count,
        calendar: center(calendar_center),
        business_day_convention,
        payment_lag_days,
        node: super::MeetingNode::WindowEnd,
    }
}

/// Builder for a vanilla IBOR swap template. `name` doubles as the registry code.
#[allow(clippy::too_many_arguments)]
pub(crate) fn ibor_swap(
    name: &str,
    index_code: &str,
    calendar_center: &str,
    fixed_day_count: DayCountFraction,
    fixed_frequency: Frequency,
    float_frequency: Frequency,
    business_day_convention: BusinessDayConvention,
    roll: RollConvention,
    spot_lag_days: i32,
    payment_lag_days: i32,
    end_of_month: bool,
) -> SwapTemplate {
    SwapTemplate {
        name: name.to_string(),
        fixed_day_count,
        fixed_frequency,
        float_index: ibor_index(index_code),
        float_frequency,
        calendar: center(calendar_center),
        business_day_convention,
        roll,
        spot_lag: Period::new(spot_lag_days, PeriodUnit::Day),
        payment_lag: Period::new(payment_lag_days, PeriodUnit::Day),
        payment_calendar: None,
        payment_convention: None,
        // Every registered template leaves both legs alike; a caller naming a
        // second market states it with `with_float_payment_*`.
        float_payment_convention: None,
        float_payment_lag: None,
        float_payment_calendar: None,
        end_of_month,
        date_generation: DateGenerationRule::Backward,
        float_reset: None,
        float_par_coupons: false,
        fixed_business_day_convention: None,
    }
}

/// Builder for a zero-coupon-swap template. `name` doubles as the registry code;
/// the floating index is resolved by `index_code`. `float_frequency` is the
/// **compounding** frequency of the floating side — a ZCS pays once, so it does not
/// describe payments.
#[allow(clippy::too_many_arguments)]
fn zcs(
    name: &str,
    index_code: &str,
    calendar_center: &str,
    fixed_day_count: DayCountFraction,
    fixed_compounding: AccrualCompounding,
    float_frequency: Frequency,
    float_day_count: DayCountFraction,
    business_day_convention: BusinessDayConvention,
    roll: RollConvention,
    spot_lag_days: i32,
    end_of_month: bool,
) -> ZcsTemplate {
    ZcsTemplate {
        name: name.to_string(),
        fixed_day_count,
        fixed_compounding,
        float_index: ibor_index(index_code),
        float_frequency,
        float_day_count,
        calendar: center(calendar_center),
        business_day_convention,
        roll,
        spot_lag: Period::new(spot_lag_days, PeriodUnit::Day),
        end_of_month,
        float_par_coupons: false,
    }
}

/// Forward-generating vanilla IBOR variant (e.g. onshore CNY). Identical to
/// [`ibor_swap`] but generates the schedule forward from the effective date.
#[allow(clippy::too_many_arguments)]
fn ibor_swap_fwd(
    name: &str,
    index_code: &str,
    calendar_center: &str,
    fixed_day_count: DayCountFraction,
    fixed_frequency: Frequency,
    float_frequency: Frequency,
    business_day_convention: BusinessDayConvention,
    roll: RollConvention,
    spot_lag_days: i32,
    payment_lag_days: i32,
    end_of_month: bool,
) -> SwapTemplate {
    SwapTemplate {
        date_generation: DateGenerationRule::Forward,
        ..ibor_swap(
            name,
            index_code,
            calendar_center,
            fixed_day_count,
            fixed_frequency,
            float_frequency,
            business_day_convention,
            roll,
            spot_lag_days,
            payment_lag_days,
            end_of_month,
        )
    }
}

// OIS table columns: (index, calendar, fixed day-count, fixed frequency, BDC,
// roll, spot lag, payment lag, EOM). Each row's spot lag, payment lag and
// end-of-month rule are cited beside it to the source they were taken from,
// checked on 2026-10-06; a field no primary source confirms says UNVERIFIED.
// Example convention files shipped with other software are not the
// authority: they disagree with these sources for CHF, CAD, NOK, SEK and ZAR.
templates! {
    group = "irs",
    variant = Ois,
    ty = OisTemplate,
    builder = ois,
    table = IRS_OIS,
    {
        // USD SOFR: T+2, pays 2bd, annual, ACT/360, modified following (ARRC,
        // "An Updated User's Guide to SOFR", February 2021: standard SOFR OIS
        // "use a payment delay to settle 2 days after the end of the interest
        // period"). No end-of-month rule in the source.
        usd_sofr      = "USD-SOFR-OIS"     => ("USD-SOFR",     "USNY.SOFR", DayCountFraction::Act360,      Frequency::Annual,     BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 2, false),
        // EUR €STR: T+2, pays 1bd, annual, ACT/360, modified following (LCH
        // SwapClear "Product Eligibility EUR", October 2019: EUR-EuroSTR-COMPOUND,
        // payment lag 1 day, floating ACT/360; ECB working group on euro
        // risk-free rates, report of 19 February 2020: "no change in
        // settlement standards was required", T+1 settlement stays for €STR
        // derivatives; the clearing house's 1-day payment lag is the one taken).
        // No end-of-month rule in any source.
        eur_estr      = "EUR-ESTR-OIS"     => ("EUR-ESTR",     "EUTA", DayCountFraction::Act360,      Frequency::Annual,     BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 1, false),
        // GBP SONIA: T+0, no payment lag.
        gbp_sonia     = "GBP-SONIA-OIS"    => ("GBP-SONIA",    "GBLO", DayCountFraction::Act365Fixed, Frequency::Annual,     BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 0, 0, false),
        // USD EFFR: T+2, pays 2bd.
        usd_fed_funds = "USD-EFFR-OIS"     => ("USD-EFFR",     "USNY", DayCountFraction::Act360,      Frequency::Annual,     BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 2, true),
        // JPY TONA: T+2, pays 2bd, annual, ACT/365F, modified following (JSCC,
        // "Matters prescribed as requirements for eligible IRS transactions",
        // amended 5 October 2026: OIS payment date offset 2D, floating
        // ACT/365.FIXED, JPTO; Tokyo Tanshi TONA swap conventions: annual,
        // payment lag +2 business days, Act/365 fixed, Tokyo modified
        // following).
        // End-of-month rule UNVERIFIED — no source states one.
        jpy_tona      = "JPY-TONA-OIS"     => ("JPY-TONA",     "JPTO", DayCountFraction::Act365Fixed, Frequency::Annual,     BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 2, true),
        // CHF SARON uses T+2 spot, a two-business-day payment lag and
        // annual ACT/360 coupons with modified following and no EOM roll.
        chf_saron     = "CHF-SARON-OIS"    => ("CHF-SARON",    "CHZU", DayCountFraction::Act360,      Frequency::Annual,     BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 2, false),
        // CAD CORRA: T+0, pays 1bd, semi-annual (Bank of Canada CARR: "t+1 in CAD").
        cad_corra     = "CAD-CORRA-OIS"    => ("CAD-CORRA",    "CATO", DayCountFraction::Act365Fixed, Frequency::SemiAnnual, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 0, 1, false),
        // AUD AONIA: T+1, pays 2bd, annual, ACT/365F, modified following
        // (AFMA Interest Rate Derivative Conventions, June 2025: the start
        // date for domestic swaps is the next business day after dealing;
        // settlements on AUD OIS are paid two business days following
        // maturity; OIS over 12 months pay annually in arrears; all rates
        // actual/365 fixed; settlement and maturity dates modified following).
        aud_aonia     = "AUD-AONIA-OIS"    => ("AUD-AONIA",    "AUSY", DayCountFraction::Act365Fixed, Frequency::Annual,     BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 1, 2, true),
        // NZD NZIONA: T+2, pays 2bd. Rolls on
        // the New Zealand Business Day: Auckland and Wellington business days
        // through 2025, neither anniversary
        // day from 2026 (NZFMA business-day guidance; unverified until the
        // association's own notice is on file).
        nzd_nziona    = "NZD-NZIONA-OIS"   => ("NZD-NZIONA",   "NZBD", DayCountFraction::Act365Fixed, Frequency::Annual,     BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 2, false),
        // TRY TLREF: UNVERIFIED in every field — no primary OIS specification found.
        try_tlref     = "TRY-TLREF-OIS"    => ("TRY-TLREF",    "TRIS", DayCountFraction::Act365Fixed, Frequency::Quarterly,  BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 1, 0, true),
        // ZAR ZARONIA: T+0, pays 1bd, backward end-of-month (SARB "Market conventions
        // for ZARONIA-based derivatives", working draft January 2023 — a draft).
        zar_zaronia   = "ZAR-ZARONIA-OIS"  => ("ZAR-ZARONIA",  "ZAJO", DayCountFraction::Act365Fixed, Frequency::Annual,     BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 0, 1, true),
        // ILS SHIR: pays 2bd (LCH SHIR conversion notice, June 2024); annual (Bank of
        // Israel Telbor Committee, Feb 2023). Spot lag UNVERIFIED.
        ils_shir      = "ILS-SHIR-OIS"     => ("ILS-SHIR",     "ILTA", DayCountFraction::Act365Fixed, Frequency::Annual,     BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 2, true),
        // INR MIBOR: T+1, semi-annual beyond 1Y (FIMMDA/RBI; CCIL). Payment lag UNVERIFIED.
        inr_overnight = "INR-MIBOR-OIS"    => ("INR-MIBOR",    "INMU", DayCountFraction::Act365Fixed, Frequency::SemiAnnual, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 1, 0, false),
        // NOK NOWA: T+2, pays 2bd (Norges Bank ARR
        // guide, December 2021: "2-days delayed payment").
        nok_nowa      = "NOK-NOWA-OIS"     => ("NOK-NOWA",     "NOOS", DayCountFraction::Act365Fixed, Frequency::Annual,     BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 2, false),
        // SEK SWESTR: T+2, pays 1bd (Nasdaq Clearing
        // SWESTR OIS product guide).
        sek_swestr    = "SEK-SWESTR-OIS"   => ("SEK-SWESTR",   "SEST", DayCountFraction::Act360,      Frequency::Annual,     BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 1, false),
        // MXN F-TIIE: T+2, 28-day roll, ACT/360, following, Mexico City (CME
        // "F-TIIE OIS Market Standard Attributes", 2024; LatAm SEF 40.2(a)
        // certification of the MXN/F-TIIE OIS, CFTC filing of 30 January 2024,
        // product defaults T+2, Monthly (28D), Actual/360, Following, MXMC,
        // index MXN-TIIE ON-OIS Compound). Pays 2bd (CME "Conversion Pricing
        // for Cleared MXN 28D TIIE Swaps", 2024: F-TIIE OIS payment lag 2D on
        // the floating leg).
        mxn_f_tiie    = "MXN-F-TIIE-OIS"   => ("MXN-F-TIIE",   "MXMC", DayCountFraction::Act360,      Frequency::Days(28),   BusinessDayConvention::Following,         RollConvention::Unadjusted, 2, 2, false),
        // HKD HONIA: T+0, pays 2bd, quarterly from 12M (TMA-recommended convention
        // templates, July 2024). Spot is T+0 for trades before 11:15 HKT and T+1
        // after; the template takes the morning standard.
        hkd_honia     = "HKD-HONIA-OIS"    => ("HKD-HONIA",    "HKHK", DayCountFraction::Act365Fixed, Frequency::Quarterly,  BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 0, 2, false),
        // SGD SORA: pays 2bd, semi-annual from 1Y (SC-STS SORA OIS confirmation
        // template, Feb 2020; ABS SORA Market Compendium, Nov 2021; LCH, Mar 2023).
        // Spot lag UNVERIFIED — no primary source states it; T+2 is the market's.
        sgd_sora      = "SGD-SORA-OIS"     => ("SGD-SORA",     "SGSI", DayCountFraction::Act365Fixed, Frequency::SemiAnnual, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 2, false),
        // DKK DESTR: T+2, pays 2bd, annual (Eurex OTC Clear OTC21.0). Danmarks Nationalbank's
        // contact groups back moving the lag to 1bd in line with €STR (minutes,
        // Mar 2025); no clearing house had made the move when this was cited.
        dkk_destr     = "DKK-DESTR-OIS"    => ("DKK-DESTR",    "DKCO", DayCountFraction::Act360,      Frequency::Annual,     BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 2, false),
        // THB THOR: T+2, pays 2bd, quarterly from 1Y (Bank of Thailand, Recommended
        // Interbank Derivative Conventions referencing THOR, Sep 2020). Onshore and
        // Bangkok-only; LCH's non-deliverable form (THBA+USNY, USD-settled) is not
        // this template.
        thb_thor      = "THB-THOR-OIS"     => ("THB-THOR",     "THBA", DayCountFraction::Act365Fixed, Frequency::Quarterly,  BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 2, false),
        // KRW KOFR: T+1, pays 2bd, quarterly, "EOM is applicable (1M and higher)"
        // (KRX OTC CCP, Clearing Eligible Transactions, KOFR OIS column).
        krw_kofr      = "KRW-KOFR-OIS"     => ("KRW-KOFR",     "KRSE", DayCountFraction::Act365Fixed, Frequency::Quarterly,  BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 1, 2, true),
        // POLSTR uses ACT/365F. Annual payments, T+2 spot and the
        // one-business-day payment lag remain unverified.
        pln_polstr    = "PLN-POLSTR-OIS"   => ("PLN-POLSTR",   "PLWA", DayCountFraction::Act365Fixed, Frequency::Annual,     BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 1, false),
    }
}

templates! {
    group = "irs",
    variant = MeetingOis,
    ty = MeetingOisTemplate,
    builder = meeting_ois,
    table = IRS_MEETING_OIS,
    {
        // The payment lag follows the currency's OIS template: USD-SOFR-OIS
        // pays T+2, EUR-ESTR-OIS T+1, GBP-SONIA-OIS on the day.
        usd_fomc_meeting_ois = "USD-SOFR-MeetingOIS"  => ("USD-SOFR",  "USNY.SOFR", CentralBank::Fed, DayCountFraction::Act360,      BusinessDayConvention::ModifiedFollowing, 2),
        eur_ecb_meeting_ois  = "EUR-ESTR-MeetingOIS"  => ("EUR-ESTR",  "EUTA", CentralBank::Ecb, DayCountFraction::Act360,      BusinessDayConvention::ModifiedFollowing, 1),
        gbp_boe_meeting_ois  = "GBP-SONIA-MeetingOIS" => ("GBP-SONIA", "GBLO", CentralBank::Boe, DayCountFraction::Act365Fixed, BusinessDayConvention::ModifiedFollowing, 0),
    }
}

templates! {
    group = "irs",
    variant = Vanilla,
    ty = SwapTemplate,
    builder = ibor_swap,
    table = IRS_IBOR,
    {
        eur_euribor_3m = "EUR-EURIBOR-3M-IRS"
            => ("EUR-EURIBOR-3M", "EUTA", DayCountFraction::Thirty360, Frequency::Annual, Frequency::Quarterly, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 0, false),
        eur_euribor_6m = "EUR-EURIBOR-6M-IRS"
            => ("EUR-EURIBOR-6M", "EUTA", DayCountFraction::Thirty360, Frequency::Annual, Frequency::SemiAnnual, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 0, false),
        usd_sofr_term_3m = "USD-SOFR-TERM-3M-IRS"
            => ("USD-SOFR-TERM-3M", "USNY", DayCountFraction::Thirty360, Frequency::SemiAnnual, Frequency::Quarterly, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 0, false),
        jpy_tibor_6m = "JPY-TIBOR-6M-IRS"
            => ("JPY-TIBOR-6M", "JPTO", DayCountFraction::Act365Fixed, Frequency::SemiAnnual, Frequency::SemiAnnual, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 0, true),
        zar_jibar_3m = "ZAR-JIBAR-3M-IRS"
            => ("ZAR-JIBAR-3M", "ZAJO", DayCountFraction::Act365Fixed, Frequency::Quarterly, Frequency::Quarterly, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 0, 0, false),
        aud_bbsw_6m = "AUD-BBSW-6M-IRS"
            => ("AUD-BBSW-6M", "AUSY", DayCountFraction::Act365Fixed, Frequency::SemiAnnual, Frequency::SemiAnnual, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 1, 0, true),
        // Central European swaps use annual fixed payments. T+2 spot and
        // payment at the floating index tenor remain unverified.
        pln_wibor_3m = "PLN-WIBOR-3M-IRS"
            => ("PLN-WIBOR-3M", "PLWA", DayCountFraction::Act365Fixed, Frequency::Annual, Frequency::Quarterly, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 0, false),
        // HUF uses ACT/360 from 2Y. The 1Y ACT/365 convention is unverified.
        huf_bubor_6m = "HUF-BUBOR-6M-IRS"
            => ("HUF-BUBOR-6M", "HUBU", DayCountFraction::Act360, Frequency::Annual, Frequency::SemiAnnual, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 0, false),
        // CZK uses 6M PRIBOR from 2Y. The 1Y swap floats on 3M.
        czk_pribor_6m = "CZK-PRIBOR-6M-IRS"
            => ("CZK-PRIBOR-6M", "CZPR", DayCountFraction::Act360, Frequency::Annual, Frequency::SemiAnnual, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 0, false),
        sar_saibor_3m = "SAR-SAIBOR-3M-IRS"
            => ("SAR-SAIBOR-3M", "SARI", DayCountFraction::Act360, Frequency::Annual, Frequency::Quarterly, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 0, true),
        cnh_hibor_3m = "CNH-HIBOR-3M-IRS"
            => ("CNH-HIBOR-3M", "CNSH.IB,HKHK", DayCountFraction::Act360, Frequency::Quarterly, Frequency::Quarterly, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 0, true),
        // HKD's vanilla swap: quarterly ACT/365F fixed against quarterly 3M
        // HIBOR, which fixes and values same-day on HKHK. Reset and payment
        // frequencies agree — the HKD market has no sub-period compounding
        // convention to template.
        hkd_hibor_3m = "HKD-HIBOR-3M-IRS"
            => ("HKD-HIBOR-3M", "HKHK", DayCountFraction::Act365Fixed, Frequency::Quarterly, Frequency::Quarterly, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 0, 0, false),
        // SEK's vanilla swap: annual 30/360 fixed against quarterly 3M STIBOR
        // (TeraExchange SEF filed contract specification for SEK STIBOR
        // fixed-for-floating swaps, CFTC 2014; FpML 5.12 vanilla-swap
        // confirmation `ird-ex01a`).
        sek_stibor_3m = "SEK-STIBOR-3M-IRS"
            => ("SEK-STIBOR-3M", "SEST", DayCountFraction::Thirty360, Frequency::Annual, Frequency::Quarterly, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 0, false),
    }
}

// --- Averaged-overnight templates (accumulation = Simple) ---
//
// The standard USD Fed Funds OIS averages its daily prints rather than
// compounding them; every other row above compounds. Kept as its own table
// because the accumulation is the only column that differs, and a table whose
// rows disagree about one column reads better as two tables than as one with a
// mostly-constant field.

templates! {
    group = "irs",
    variant = Ois,
    ty = OisTemplate,
    builder = ois_averaged,
    table = IRS_OIS_AVERAGED,
    {
        // Same conventions as `usd_fed_funds` above, its pays-2bd lag included;
        // the accumulation is what
        // separates them, which is exactly why both codes exist.
        usd_effr_averaged = "USD-EFFR-AVERAGED-OIS" => ("USD-EFFR", "USNY", DayCountFraction::Act360, Frequency::Annual, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, 2, true),
    }
}

// --- Forward-generating onshore CNY templates (date_generation = Forward) ---

templates! {
    group = "irs",
    variant = Ois,
    ty = OisTemplate,
    builder = ois_fwd,
    table = IRS_OIS_FWD,
    {
        // SHIFON is a bullet OIS: a single payment at maturity (`Frequency::Once`).
        cny_shifon = "CNY-SHIFON-OIS" => ("CNY-SHIFON", "CNSH.IB", DayCountFraction::Act365Fixed, Frequency::Once, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 0, 0, false),
    }
}

templates! {
    group = "irs",
    variant = Vanilla,
    ty = SwapTemplate,
    builder = ibor_swap_fwd,
    table = IRS_IBOR_FWD,
    {
        cny_shibor_3m = "CNY-SHIBOR-3M-IRS"
            => ("CNY-SHIBOR-3M", "CNSH.IB", DayCountFraction::Act365Fixed, Frequency::Quarterly, Frequency::Quarterly, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 1, 0, false),
    }
}

// --- Single-currency tenor-basis templates (TenorBasis projection pillars) ---
//
// The spread leg carries the quoted spread; the base leg is flat. Each leg is keyed by
// its index's registry code (`EUR-EURIBOR-3M`, `EUR-EURIBOR-6M`), so two tenors of
// one index name project onto distinct forward curves.

templates! {
    group = "irs",
    variant = TenorBasis,
    ty = TenorBasisTemplate,
    builder = tenor_basis,
    table = IRS_TENOR_BASIS,
    {
        // EUR ESTR (spread) vs EURIBOR (base): an RFR-vs-IBOR tenor basis whose two
        // indices have distinct names ("ESTR" ≠ "EURIBOR").
        eur_estr_euribor_basis = "EUR-ESTR-EURIBOR-BASIS"
            => ("EUR-ESTR", Frequency::Quarterly, DayCountFraction::Act360, "EUTA", BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted,
                "EUR-EURIBOR-3M", Frequency::Quarterly, DayCountFraction::Act360, "EUTA", BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted),
        // EUR 6M EURIBOR (spread) vs 3M EURIBOR (base): the 3s6s basis with the
        // spread on the 6M leg. The two legs share the index name "EURIBOR" and
        // project onto `EUR-EURIBOR-6M` and `EUR-EURIBOR-3M`.
        eur_euribor_6m_3m_basis = "EUR-EURIBOR-6M-3M-BASIS"
            => ("EUR-EURIBOR-6M", Frequency::SemiAnnual, DayCountFraction::Act360, "EUTA", BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted,
                "EUR-EURIBOR-3M", Frequency::Quarterly, DayCountFraction::Act360, "EUTA", BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted),
        // Quarterly 3M EURIBOR plus the spread against semi-annual 6M
        // EURIBOR flat. The spread is positive when the 6M par rate is higher.
        eur_euribor_3m_6m_basis = "EUR-EURIBOR-3M-6M-BASIS"
            => ("EUR-EURIBOR-3M", Frequency::Quarterly, DayCountFraction::Act360, "EUTA", BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted,
                "EUR-EURIBOR-6M", Frequency::SemiAnnual, DayCountFraction::Act360, "EUTA", BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted),
    }
}

// ZCS table columns: (index, calendar, fixed day-count, fixed compounding, float
// compounding frequency, float day-count, BDC, roll, spot lag, EOM). The float
// frequency is how often the floating side *resets*, not how often either side
// pays — a zero-coupon swap pays once, at maturity.
templates! {
    group = "irs",
    variant = Zcs,
    ty = ZcsTemplate,
    builder = zcs,
    table = IRS_ZCS,
    {
        eur_euribor_3m_zcs = "EUR-EURIBOR-3M-ZCS"
            => ("EUR-EURIBOR-3M", "EUTA", DayCountFraction::Thirty360, AccrualCompounding::Compounded, Frequency::Quarterly, DayCountFraction::Act360, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, false),
        eur_euribor_1m_zcs = "EUR-EURIBOR-1M-ZCS"
            => ("EUR-EURIBOR-1M", "EUTA", DayCountFraction::Thirty360, AccrualCompounding::Compounded, Frequency::Monthly, DayCountFraction::Act360, BusinessDayConvention::ModifiedFollowing, RollConvention::Unadjusted, 2, false),
    }
}

/// The swap a bond's I-spread and asset-swap spread are read against, by the
/// bond's currency: the template whose par rate the I-spread subtracts and
/// whose floating index and tenor the asset swap floats on.
///
/// USD investment-grade credit is quoted against SOFR swaps, EUR against the
/// swap on 6M EURIBOR, which is the curve a EUR "spread to mid-swaps" means.
/// Each entry is a registered `irs` template floating on an index of its own
/// currency; a currency not listed has no default, and a reading on it names
/// a template.
pub const REFERENCE_SWAPS: [(&str, &str); 2] =
    [("USD", "USD-SOFR-OIS"), ("EUR", "EUR-EURIBOR-6M-IRS")];

/// The reference swap template of `currency`, by ISO code in any case, if it
/// has one. See [`REFERENCE_SWAPS`].
#[must_use]
pub fn reference_swap(currency: &str) -> Option<&'static str> {
    REFERENCE_SWAPS
        .iter()
        .find(|(code, _)| code.eq_ignore_ascii_case(currency))
        .map(|(_, template)| *template)
}

#[cfg(test)]
mod reference_swap_tests {
    use super::{REFERENCE_SWAPS, reference_swap};
    use crate::statics::indices::AnyIndex;
    use crate::statics::indices::registry as index_registry;
    use crate::statics::templates::registry;

    #[test]
    fn each_reference_is_a_swap_floating_on_its_own_currency() {
        for (currency, code) in REFERENCE_SWAPS {
            let template = registry::lookup(code).expect("registered");
            let index = crate::products::swap_index_code(&template).expect("a swap");
            let currency_of = match index_registry::lookup(&index) {
                Some(AnyIndex::Overnight(i)) => i.currency,
                Some(AnyIndex::Ibor(i)) => i.currency,
                _ => panic!("{code} floats on neither an overnight nor a term index"),
            };
            assert_eq!(currency_of, currency, "{code}");
        }
    }

    #[test]
    fn the_defaults_are_read_by_currency_in_any_case() {
        assert_eq!(reference_swap("USD"), Some("USD-SOFR-OIS"));
        assert_eq!(reference_swap("eur"), Some("EUR-EURIBOR-6M-IRS"));
        assert_eq!(reference_swap("GBP"), None);
    }
}
