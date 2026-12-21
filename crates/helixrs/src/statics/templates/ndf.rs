//! Non-deliverable FX forward templates — the `ndf` group, one per currency
//! with an EMTA Template Terms document for NDFs.
//!
//! **Sources.** Every row is cited to its EMTA template, which ISDA's FX
//! Emerging Markets Documentation page alone now hosts
//! (<https://www.isda.org/book/fx-emerging-markets-documentation/>; EMTA retired
//! its own copies in 2025). The settlement rate options are Annex A to the 1998
//! FX and Currency Option Definitions, as amended 3 December 2024. History cites
//! EMTA's FX market practices (MP numbers).
//!
//! **The shared template skeleton.** Every current template is
//! - USD-settled on New York business days, except `XOF-EUR-NDF`;
//! - fixed on a scheduled valuation date adjusted Preceding, or Following after
//!   an Unscheduled Holiday;
//! - disrupted by Price Source Disruption only, falling back to Valuation
//!   Postponement and then Calculation Agent Determination. The seven SFEMC
//!   Asian templates put an indicative survey rate between those two, with a
//!   3-business-day survey postponement;
//! - capped at 14 calendar days each for the Deferral Period, the Maximum Days
//!   of Postponement and Cumulative Events. The LatAm templates had 30 until
//!   3 December 2021 (MP96).
//!
//! **No document fixes the fixing lag.** Each template writes both the
//! valuation and the settlement date as a "DATE CERTAIN". The 1998 Definitions
//! §1.16(f) default — "two Business Days prior to the Settlement Date" —
//! applies only when a confirmation omits the valuation date. A row's
//! `fixing_lag` is therefore its rate option's own Annex A spot ("for
//! settlement in N Business Days") where that is one or two days, and the 1998
//! default otherwise; each row says which. The spot lag of 2 and the Modified
//! Following + end-of-month tenor roll are FX market convention that no EMTA or
//! ISDA document states (UNVERIFIED).
//!
//! **What is coming.** The 2026 ISDA FX Definitions (published 3 March 2026,
//! implemented 22 November 2027) absorb these templates: their provisions move
//! into Main Book Section 9 and the per-currency terms into an "EM Currency
//! Matrix", applied as it stood on each trade date — which is why each row
//! carries its template's date.
//!
//! The cross-currency NDF templates (a reference currency settled in EUR, GBP
//! or JPY) follow the USD rows in their own table. Not here: the NDO templates
//! (in the `ndo` module), and currencies without a template (PKR, LKR, BDT, TZS,
//! GEL, TRY, RSD).

use std::sync::Arc;

use jiff::civil::Date;

use crate::statics::calendars::{Calendar, center};
use crate::statics::conventions::BusinessDayConvention;
use crate::statics::money::Currency;
use crate::statics::time::period::{Period, PeriodUnit};

/// The terms of one market's non-deliverable forward: what it fixes on, when,
/// on which calendars, and the caps its disruption fallbacks run to.
///
/// The caps and the latest settlement after a moved fixing describe the
/// template's disruption terms. They are reference data: no valuation reads
/// them.
#[derive(Clone)]
pub struct NdfTemplate {
    /// Template name (doubles as registry code), e.g. `KRW-USD-NDF`.
    pub name: String,
    /// The non-deliverable currency the forward references.
    pub reference_ccy: Currency,
    /// The currency the net amount is paid in.
    pub settlement_ccy: Currency,
    /// The Annex A settlement rate option code, e.g. `KRW02`.
    pub rate_option: &'static str,
    /// The indicative survey rate option a SFEMC template falls back to.
    pub survey_rate_option: Option<&'static str>,
    /// The settlement currency's own rate option, which a cross-currency row
    /// crosses the reference rate with. `None` on every row: a USD row needs
    /// none, and the EMTA cross templates leave it blank for the confirmation
    /// to name (their §4.5B endnote points to Market Practice No. 59 and
    /// Annex A).
    pub settlement_rate_option: Option<&'static str>,
    /// Whether the settlement rate is EMTA's Cross Currency Settlement Rate:
    /// the reference currency's rate against USD crossed with the settlement
    /// currency's against USD, both for the valuation date. True on the nine
    /// cross-currency rows; false where one rate prices the pair (every USD
    /// row, and XOF/EUR, which BCEAO fixes against the euro directly).
    pub crosses_usd: bool,
    /// Business days of the valuation calendar between fixing and settlement.
    pub fixing_lag: u32,
    /// Calendar expression the valuation (fixing) date is a business day of.
    pub valuation_centers: &'static str,
    /// Calendar expression the settlement date is a business day of.
    pub settlement_centers: &'static str,
    /// Days from trade date to spot, counted on the joint calendar.
    pub spot_lag: Period,
    /// Convention rolling spot plus a tenor onto a settlement date.
    pub business_day_convention: BusinessDayConvention,
    /// Whether a month-end spot rolls to month-end settlements.
    pub end_of_month: bool,
    /// Maximum Days of Postponement, in calendar days.
    pub max_postponement_days: u32,
    /// Deferral Period for an Unscheduled Holiday, in calendar days.
    pub deferral_days: u32,
    /// Cumulative Events cap, in calendar days.
    pub cumulative_days: u32,
    /// Latest settlement, in business days, after a moved or postponed fixing.
    pub settle_after_moved_fixing: u32,
    /// The effective date of the EMTA template the row follows.
    pub template_date: Date,
}

impl NdfTemplate {
    /// The calendar the valuation date is a business day of.
    #[must_use]
    pub fn valuation_calendar(&self) -> Arc<dyn Calendar> {
        center(self.valuation_centers)
    }

    /// The calendar the settlement date is a business day of.
    #[must_use]
    pub fn settlement_calendar(&self) -> Arc<dyn Calendar> {
        center(self.settlement_centers)
    }

    /// The union of the valuation and settlement calendars, which spot and the
    /// tenor roll are counted on.
    #[must_use]
    pub fn joint_calendar(&self) -> Arc<dyn Calendar> {
        let mut codes: Vec<&str> = Vec::new();
        for code in self
            .valuation_centers
            .split(',')
            .chain(self.settlement_centers.split(','))
        {
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
        center(&codes.join(","))
    }

    /// The fixing date for a settlement on `settlement`: adjusted Preceding
    /// onto the valuation calendar, then stepped back the fixing lag in its
    /// business days.
    #[must_use]
    pub fn fixing_date(&self, settlement: Date) -> Date {
        let valuation = self.valuation_calendar();
        let anchored = valuation.adjust(settlement, BusinessDayConvention::Preceding);
        valuation.add_business_days(anchored, -i64::from(self.fixing_lag))
    }

    /// The spot date of a trade on `trade_date`: the spot lag in business days
    /// of the joint calendar.
    #[must_use]
    pub fn spot_date(&self, trade_date: Date) -> Date {
        self.joint_calendar()
            .add_business_days(trade_date, i64::from(self.spot_lag.multiplier))
    }

    /// The settlement date of a `tenor` forward traded on `trade_date`: spot
    /// advanced the tenor, rolled by the template's convention and
    /// end-of-month rule on the joint calendar.
    #[must_use]
    pub fn settlement_date(&self, trade_date: Date, tenor: Period) -> Date {
        self.joint_calendar().advance(
            self.spot_date(trade_date),
            tenor,
            self.business_day_convention,
            self.end_of_month,
        )
    }

    /// This template with its spot lag overridden, in business days.
    #[must_use]
    pub fn with_spot_lag(mut self, days: i32) -> Self {
        self.spot_lag = Period::new(days, PeriodUnit::Day);
        self
    }

    /// This row settling in `settlement` on `settlement_centers`, the
    /// reference terms kept — the stated terms of a cross-currency NDO with
    /// no NDF row of its own.
    ///
    /// # Panics
    /// If `settlement` is no ISO currency — the rows pass literals.
    #[must_use]
    pub fn settling_in(mut self, settlement: &str, settlement_centers: &'static str) -> Self {
        self.settlement_ccy = settlement.parse().expect("an ISO currency");
        self.settlement_centers = settlement_centers;
        self
    }

    /// This template with its fixing lag overridden, in business days.
    #[must_use]
    pub fn with_fixing_lag(mut self, days: u32) -> Self {
        self.fixing_lag = days;
        self
    }
}

/// Builds one row. Every template shares the spot lag, the tenor roll and the
/// 14/14/14 caps; the row states the rest.
#[allow(clippy::too_many_arguments)]
fn ndf(
    name: &str,
    reference: &str,
    settlement: &str,
    rate_option: &'static str,
    survey_rate_option: Option<&'static str>,
    fixing_lag: u32,
    valuation_centers: &'static str,
    settlement_centers: &'static str,
    settle_after_moved_fixing: u32,
    template_date: (i32, u32, u32),
) -> NdfTemplate {
    let (y, m, d) = template_date;
    NdfTemplate {
        name: name.to_string(),
        reference_ccy: reference.parse().expect("an ISO currency"),
        settlement_ccy: settlement.parse().expect("an ISO currency"),
        rate_option,
        survey_rate_option,
        settlement_rate_option: None,
        crosses_usd: false,
        fixing_lag,
        valuation_centers,
        settlement_centers,
        spot_lag: Period::new(2, PeriodUnit::Day),
        business_day_convention: BusinessDayConvention::ModifiedFollowing,
        end_of_month: true,
        max_postponement_days: 14,
        deferral_days: 14,
        cumulative_days: 14,
        settle_after_moved_fixing,
        template_date: crate::dates::from_ymd(y, m, d).expect("a template date"),
    }
}

// NDF table columns: (reference, settlement, rate option, survey option, fixing
// lag, valuation calendar, settlement calendar, latest settlement after a moved
// fixing, template date). "FL:" names the fixing lag's source. Templates are at
// https://www.isda.org/a/<id>/<file>.pdf; rate options are Annex A (3 Dec 2024).
templates! {
    group = "ndf",
    variant = Ndf,
    ty = NdfTemplate,
    builder = ndf,
    table = NDF,
    {
        // ── Latin America ──────────────────────────────────────────────────
        // ARS: EMTA ARS/USD NDF, eff. 7 Oct 2019 (MP87), /aejgE/ARS-NDF-Template-2019.
        // ARS MAE (ARS05): MAE (now A3 Mercados) "PPN" volume-weighted average,
        // ARS per USD, by ~3:00 p.m. Buenos Aires. Since 3 Jun 2024 a T+1 rate
        // (MP100; Annex A of 3 Dec 2024), but the template keeps two-day
        // settlement on purpose. BCRA's Communication "A" 3500 is neither the
        // fixing nor a fallback; its new method of 2 Jan 2026 (Com. "A" 8359)
        // does not touch ARS05. The 2019 template dropped Exchange Rate
        // Divergence and cut 30-day caps to 14. Fallbacks: VP → CA.
        // FL: 1998 §1.16(f) default — UNVERIFIED as market practice.
        ars_usd = "ARS-USD-NDF" => ("ARS", "USD", "ARS05", None, 2, "ARBA,USNY", "USNY", 2, (2019, 10, 7)),
        // BRL: EMTA BRL/USD NDF, eff. 3 Dec 2021 (MP96), /3ejgE/BRL-NDF-Template-Rev-2021.
        // BRL PTAX (BRL09): Banco Central do Brasil PTAX offered rate, BRL per
        // USD, mean of four 2-minute dealer polls (10:00-13:10), by ~1:15 p.m.
        // São Paulo. Valuation cities are "Rio de Janeiro, Brasília or São Paulo
        // and New York", but a scheduled valuation date that is not a New York
        // business day at trade date is "not adjusted", so a BRL fixing can fall
        // on a New York holiday: the row fixes on Brazilian days alone. MP96
        // removed Exchange Rate Divergence and cut 30-day caps to 14. MP70/MP73
        // cover year-end PTAX gaps (members-only). Fallbacks: VP → CA.
        // FL: Annex A "two Business Days"; ICE cleared terms T−2 (SECONDARY).
        brl_usd = "BRL-USD-NDF" => ("BRL", "USD", "BRL09", None, 2, "BRBD", "USNY", 2, (2021, 12, 3)),
        // CLP: EMTA CLP/USD NDF, eff. 3 Dec 2021 (MP96), /5ejgE/CLP-NDF-Template-Rev-2021.
        // CLP DÓLAR OBS (CLP10): Banco Central de Chile Dólar Observado, CLP per
        // USD, volume-weighted spot to 16:00, reported "by not later than 10:30
        // a.m. Santiago on the first Business Day following" the valuation date —
        // the fixing is published the morning after. MP96 cut 30-day caps to 14;
        // the CLP11 survey fallback was dropped in 2018. Fallbacks: VP → CA.
        // FL: ICE cleared terms T−2 (SECONDARY). Annex A calls CLP10 a T+1 rate;
        // a 1-day lag is impractical when the rate prints the next morning.
        clp_usd = "CLP-USD-NDF" => ("CLP", "USD", "CLP10", None, 2, "CLSA,USNY", "USNY", 2, (2021, 12, 3)),
        // COP: EMTA COP/USD NDF, eff. 3 Dec 2021 (MP96), /yejgE/COP-NDF-Template-Rev-2021.
        // COP TRM (COP02): Superintendencia Financiera TRM, COP per USD, a
        // same-day rate, by ~5:00 p.m. Bogotá and no later than 10:30 a.m. on the
        // next business day — the fixing may be published the morning after.
        // MP96 cut 30-day caps to 14; COP03 survey dropped. Fallbacks: VP → CA.
        // FL: 1998 §1.16(f) default — UNVERIFIED as market practice.
        cop_usd = "COP-USD-NDF" => ("COP", "USD", "COP02", None, 2, "COBO,USNY", "USNY", 2, (2021, 12, 3)),
        // CRC: EMTA CRC/USD NDF, eff. 2 Jan 2025, new (MP102), /JejgE/CRC-NDF-Template-2025.
        // CRC MONEX (CRC01): Banco Central de Costa Rica MONEX weighted average,
        // CRC per USD, ~5:00 p.m. San José. Values on San José days only — the
        // 2025 frontier templates drop New York. Fallbacks: VP → CA.
        // FL: Annex A "two Business Days".
        crc_usd = "CRC-USD-NDF" => ("CRC", "USD", "CRC01", None, 2, "CRSJ", "USNY", 2, (2025, 1, 2)),
        // DOP: EMTA DOP/USD NDF, eff. 2 Jan 2025, new (MP102), /LejgE/DOP-NDF-Template-2025.
        // DOP OFFICIAL (DOP01): mean of Banco Central de la República Dominicana
        // compra and venta, DOP per USD, ~6:00 p.m. Santo Domingo. Values on
        // Santo Domingo days only. Fallbacks: VP → CA.
        // FL: Annex A "two Business Days".
        dop_usd = "DOP-USD-NDF" => ("DOP", "USD", "DOP01", None, 2, "DOSD", "USNY", 2, (2025, 1, 2)),
        // PEN: EMTA PEN/USD NDF, eff. 3 Dec 2021 (MP96), /9ejgE/PEN-NDF-Template-Rev-2021.
        // PEN INTERBANK AVE (PEN05): BCRP average interbank rate, PEN per USD, 4
        // dp, a same-day rate, ~2:00 p.m. Lima. The template notes onshore
        // practice may settle faster. MP96 cut 30-day caps to 14; PEN04 survey
        // dropped. Fallbacks: VP → CA.
        // FL: 1998 §1.16(f) default — UNVERIFIED as market practice.
        pen_usd = "PEN-USD-NDF" => ("PEN", "USD", "PEN05", None, 2, "PELI,USNY", "USNY", 2, (2021, 12, 3)),
        // UYU: EMTA UYU/USD NDF, eff. 16 Mar 2020 (MP89, the first UYU template),
        // /jejgE/UYU-NDF-Template. UYU OFFICIAL (UYU01): BCU "U$S Prom. Fdo.",
        // the BEVSA weighted average, UYU per USD, ~4:15 p.m. Montevideo.
        // Fallbacks: VP → CA. FL: Annex A "two Business Days".
        uyu_usd = "UYU-USD-NDF" => ("UYU", "USD", "UYU01", None, 2, "UYMO,USNY", "USNY", 2, (2020, 3, 16)),
        // ── Asia ────────────────────────────────────────────────────────────
        // CNY: SFEMC & EMTA CNY/USD NDF, 17 May 2006, /xejgE/CNY-Template-Rev-2006.
        // CNY SAEC (CNY01): the PBoC central parity reported by CFETS, CNY per
        // USD, ~9:15 a.m. Beijing. The template names Beijing; the row uses the
        // national interbank calendar (CNSH.IB), there being no separate Beijing
        // table. Weekend make-up working days are not modelled (EMTA MP47 and its
        // Jan 2020 guidance note, members-only). Fallbacks: VP → SFEMC CNY
        // survey (CNY02) → survey postponement → CA.
        // FL: Annex A "two Business Days"; ANZ NDF guide T−2 (SECONDARY).
        cny_usd = "CNY-USD-NDF" => ("CNY", "USD", "CNY01", Some("CNY02"), 2, "CNSH.IB", "USNY", 2, (2006, 5, 17)),
        // IDR: SFEMC & EMTA IDR/USD NDF, eff. 28 Mar 2014, /qejgE/IDR-NDF-Template-Rev-2014.
        // IDR JISDOR (IDR04): Bank Indonesia JISDOR, interbank volume-weighted
        // average, IDR per USD. Publication moved from ~10:00 a.m. on 5 Apr 2021
        // (MP95 gives 4:15 p.m. Jakarta); Bank Indonesia's own page now says
        // 3:15 p.m. (09:00-15:00 window) — UNRESOLVED which time governs. The
        // 2004 template also valued on Singapore days; the 2014 one does not.
        // Fallbacks: VP → SFEMC IDR survey (IDR02) → survey postponement → CA.
        // FL: Annex A "two Business Days".
        idr_usd = "IDR-USD-NDF" => ("IDR", "USD", "IDR04", Some("IDR02"), 2, "IDJA", "USNY", 2, (2014, 3, 28)),
        // INR: SFEMC & EMTA INR/USD NDF, eff. 10 Jul 2018 (MP83), /hejgE/INR-Template-Rev-2018.
        // INR FBIL (INR01): Financial Benchmarks India reference rate, INR per
        // USD. The template says ~1:30 p.m. Mumbai; FBIL has published at 1:00
        // p.m. since 6 Jan 2025 (HKEX circular FIC/001/25, SECONDARY) — the time
        // is "approximately", so the definition still holds. Fallbacks: VP →
        // SFEMC INR survey (INR02) → survey postponement → CA.
        // FL: Annex A "two Business Days"; ANZ NDF guide T−2 (SECONDARY).
        inr_usd = "INR-USD-NDF" => ("INR", "USD", "INR01", Some("INR02"), 2, "INMU", "USNY", 2, (2018, 7, 10)),
        // KRW: SFEMC & EMTA KRW/USD NDF, 17 May 2006, /sejgE/KRW-Template-Rev-2006.
        // KRW KFTC18 (KRW02): Seoul Money Brokerage market average rate, KRW per
        // USD, ~4:00 p.m. Seoul. WATCH: Korea's FX market went to 24 hours on
        // 6 Jul 2026, and the average is reported to move from a 09:00-15:30
        // volume-weighted to a time-weighted basis after a grace period
        // (SECONDARY; no EMTA/ISDA notice found). Fallbacks: VP → SFEMC KRW
        // survey (KRW04) → survey postponement → CA.
        // FL: Annex A "two Business Days"; FXC 2003 note "two Business Days from
        // the Valuation Date". ANZ's 2002 T−1 is superseded.
        krw_usd = "KRW-USD-NDF" => ("KRW", "USD", "KRW02", Some("KRW04"), 2, "KRSE", "USNY", 2, (2006, 5, 17)),
        // KZT: EMTA KZT/USD NDF, eff. 16 Mar 2020 (MP90), /1ejgE/KZT-NDF-Template-Rev-2020.
        // KZT KASE (KZT01): Kazakhstan Stock Exchange T+1 (TOM) weighted
        // average, KZT per USD, ~5:00 p.m. Almaty (12:00 UTC since Kazakhstan
        // moved to UTC+5 on 1 Mar 2024). MP91/93/94 (2020) and a Jan 2022
        // guidance note covered restricted trading. Settles no later than one
        // business day after a moved fixing. Fallbacks: VP → CA (no survey).
        // FL: Annex A "one Business Day". Almaty holidays are lunar estimates in
        // part (see tools/gen-calendars).
        kzt_usd = "KZT-USD-NDF" => ("KZT", "USD", "KZT01", None, 1, "KZAL", "USNY", 1, (2020, 3, 16)),
        // MYR: SFEMC & EMTA MYR/USD NDF, eff. 18 Jul 2016 (MP78), /QejgE/MYR-NDF-Template-Rev-2016.
        // MYR KL REF (MYR04): Bank Negara Malaysia KL USD/MYR Reference Rate,
        // 08:00-15:00 volume-weighted, ~3:30 p.m. Kuala Lumpur; replaced MYR
        // PPKM (MYR03) in 2016. Fallbacks: VP → SFEMC MYR survey (MYR02) →
        // survey postponement → CA. FL: Annex A "two Business Days". Kuala
        // Lumpur holidays are lunar estimates in part.
        myr_usd = "MYR-USD-NDF" => ("MYR", "USD", "MYR04", Some("MYR02"), 2, "MYKL", "USNY", 2, (2016, 7, 18)),
        // PHP: SFEMC & EMTA PHP/USD NDF, eff. 1 Apr 2018, /rejgE/PHP-Template-Rev-April-2018.
        // PHP BAPPESO (PHP06): Bankers Association of the Philippines AM
        // weighted average, a T+1 rate, ~11:30 a.m. Manila (renamed from
        // PDSPESO in 2018, same rate). ISDA market-closure guidance, Mar 2020.
        // Fallbacks: VP → SFEMC PHP survey (PHP05) → survey postponement → CA.
        // FL: Annex A "one Business Day"; ANZ NDF guide "set one day prior"
        // (SECONDARY). Manila holidays are lunar estimates in part.
        php_usd = "PHP-USD-NDF" => ("PHP", "USD", "PHP06", Some("PHP05"), 1, "PHMA", "USNY", 2, (2018, 4, 1)),
        // TWD: SFEMC & EMTA TWD/USD NDF, 17 May 2006, /NejgE/TWD-Template-Rev-2006.
        // TWD TAIFX1 (TWD03): Taipei Forex spot at 11:00 a.m. Taipei, or the
        // first rate in the next 15-minute intervals to noon. No change found
        // since 2006. Fallbacks: VP → SFEMC TWD survey (TWD04) → survey
        // postponement → CA. FL: Annex A "two Business Days"; ANZ T−2.
        twd_usd = "TWD-USD-NDF" => ("TWD", "USD", "TWD03", Some("TWD04"), 2, "TWTA", "USNY", 2, (2006, 5, 17)),
        // VND: EMTA VND/USD NDF, eff. 2 Jan 2025 (MP102), /BejgE/VND-NDF-Template-2025.
        // VND FX (VND02), ~11:00 a.m. Hanoi. The 2025 template
        // replaced VND ABS (VND01, ~11:30 a.m. Singapore), dropped Singapore as a
        // valuation city and dropped the VND03 survey fallback (prior template
        // 14 Jul 2008). Fallbacks: VP → CA. FL: Annex A "two Business Days".
        vnd_usd = "VND-USD-NDF" => ("VND", "USD", "VND02", None, 2, "VNHA", "USNY", 2, (2025, 1, 2)),
        // ── Europe, Middle East and Africa ─────────────────────────────────
        // AOA: EMTA AOA/USD NDF, eff. 16 Mar 2020 (MP88), /5KjgE/AOA-NDF-Template.
        // AOA OFFICIAL (AOA1): Banco Nacional de Angola rate, AOA per USD, ~5:00
        // p.m. Luanda. Annex A dropped the "selling (Venda)" wording between Mar
        // 2020 and Dec 2024 (date UNVERIFIED). Fallbacks: VP → CA.
        // FL: Annex A "two Business Days".
        aoa_usd = "AOA-USD-NDF" => ("AOA", "USD", "AOA1", None, 2, "AOLU", "USNY", 2, (2020, 3, 16)),
        // AZN: EMTA AZN/USD NDF, eff. 2 Jan 2025 (MP102), /2ejgE/AZN-NDF-Template-2025.
        // AZN CBAZ (AZN01): Central Bank of Azerbaijan weighted-average rate, a
        // same-day rate, ~9:00 a.m. Baku. A moved fixing settles "no later than
        // the date on which the Spot Rate is determined" — zero days, possibly a
        // drafting slip (UNVERIFIED). Fallbacks: VP → CA.
        // FL: 1998 §1.16(f) default — UNVERIFIED as market practice (the rate's
        // same-day spot would suggest 0). Baku holidays are lunar estimates in part.
        azn_usd = "AZN-USD-NDF" => ("AZN", "USD", "AZN01", None, 2, "AZBA", "USNY", 0, (2025, 1, 2)),
        // DZD: EMTA DZD/USD NDF, eff. 2 Jan 2025 (MP102), /XejgE/DZD-NDF-Template-2025.
        // DZD BDA (DZD01): mean of Banque d'Algérie achat and vente, ~9:30 a.m.
        // Algiers. No weekday restriction (unlike EGP); Algiers' weekend is
        // Friday/Saturday. Fallbacks: VP → CA. FL: Annex A "two Business Days".
        // Algiers holidays are lunar estimates in part.
        dzd_usd = "DZD-USD-NDF" => ("DZD", "USD", "DZD01", None, 2, "DZAL", "USNY", 2, (2025, 1, 2)),
        // EGP: EMTA EGP/USD NDF, eff. 1 Jan 2018, /oejgE/EGP-NDF-Template-2018.
        // EGP FEMF (EGP01): Central Bank of Egypt Central Chamber weighted
        // average at 12:00 noon Cairo (nearest-to-noon rule; MP67 updated the
        // definition in 2013). Valuation: "Cairo; provided however, that only
        // Mondays, Tuesdays, Wednesdays and Thursdays shall be considered" —
        // hence EGCA.NDF, which also closes Sunday. Whether the noon series
        // survived the March 2024 float is UNVERIFIED. Fallbacks: VP → CA.
        // FL: Annex A "two Business Days". Cairo holidays are lunar estimates in part.
        egp_usd = "EGP-USD-NDF" => ("EGP", "USD", "EGP01", None, 2, "EGCA.NDF", "USNY", 2, (2018, 1, 1)),
        // GHS: EMTA GHS/USD NDF Rev, eff. 1 May 2020 (MP92), /7ejgE/GHS-NDF-Template-Rev-2020.
        // GHS WMR (GHS04), ~12:00 noon Accra; replaced GHS03 in 2020. Fallbacks: VP → CA.
        // FL: Annex A (Dec 2024) "two Business Days". Accra holidays are lunar
        // estimates in part.
        ghs_usd = "GHS-USD-NDF" => ("GHS", "USD", "GHS04", None, 2, "GHAC", "USNY", 2, (2020, 5, 1)),
        // KES: EMTA KES/USD NDF Rev, eff. 1 May 2020 (MP92), /lejgE/KES-NDF-Template-Rev-2020.
        // KES WMR (KES03), ~11:00 a.m. Nairobi;
        // replaced KES01 in 2020 (the CBK rate KES02 remains in Annex A, unused).
        // Fallbacks: VP → CA. FL: Annex A (Dec 2024) "two Business Days".
        // Nairobi holidays are lunar estimates in part.
        kes_usd = "KES-USD-NDF" => ("KES", "USD", "KES03", None, 2, "KENA", "USNY", 2, (2020, 5, 1)),
        // MAD: EMTA MAD/USD NDF, eff. 2 Jan 2025 (MP102), /OejgE/MAD-NDF-Template-2025.
        // MAD OFFICIAL (MAD01): Bank Al-Maghrib "Transfer exchange rate" market
        // average, ~4:30 p.m. Rabat (10:00 a.m. in the Mar 2020 Annex A).
        // Fallbacks: VP → CA. FL: Annex A "two Business Days". Rabat holidays
        // are lunar estimates in part.
        mad_usd = "MAD-USD-NDF" => ("MAD", "USD", "MAD01", None, 2, "MARA", "USNY", 2, (2025, 1, 2)),
        // MZN: EMTA MZN/USD NDF, eff. 2 Jan 2025 (MP102), /bejgE/MZN-NDF-Template-2025.
        // MZN CB (MZN01): mean of Banco de Moçambique compra and venda, ~4:30
        // p.m. Maputo; new in the Dec 2024 Annex A. Fallbacks: VP → CA.
        // FL: Annex A (Dec 2024) "two Business Days".
        mzn_usd = "MZN-USD-NDF" => ("MZN", "USD", "MZN01", None, 2, "MZMA", "USNY", 2, (2025, 1, 2)),
        // NGN: EMTA NGN NAFEX/USD NDF, eff. 13 Oct 2017, /mejgE/NGN-NAFEX-NDF-Template-2017.
        // NGN NAFEX (NGN03): FMDQ Nigerian Autonomous FX rate, ~1:00 p.m. Lagos
        // (Annex A said "arithmetical average … 12:00 noon" until a 2020-2024
        // amendment). The only standard NGN terms since FMDQ ceased NiFEX on 31
        // Dec 2018 (MP79, updated 10 Dec 2018). FMDQ revised the NAFEX method on
        // 29 Jan 2024 (MN-44); CBN's NFEM rate is not referenced. Fallbacks: VP →
        // CA. FL: Annex A "two Business Days". Lagos holidays are lunar estimates
        // in part.
        ngn_usd = "NGN-USD-NDF" => ("NGN", "USD", "NGN03", None, 2, "NGLA", "USNY", 2, (2017, 10, 13)),
        // RUB: EMTA RUB/USD NDF Rev, eff. 30 Sep 2024 (MP101), /4ejgE/RUB-NDF-Template-Rev-2024.
        // WMR MID (WMR03) at the Specified Time 10:00 a.m. London (MP98
        // spells it "WMRR03"). Valuation on "each WMR Business Day" — GBLO.WMR,
        // no Moscow calendar. History: RUB MOEX (RUB05) primary in 2018; WMR03
        // primary with RUB05 fallback from 6 Jun 2022 (MP98); MOEX fallback and
        // Moscow days dropped from 30 Sep 2024 (MP101) after MOEX suspended
        // USD/RUB in June 2024. Settles no later than one business day after a
        // moved fixing. Not cleared at LCH. Fallbacks: VP → CA.
        // FL: 1998 §1.16(f) default — UNVERIFIED as market practice.
        rub_usd = "RUB-USD-NDF" => ("RUB", "USD", "WMR03", None, 2, "GBLO.WMR", "USNY", 1, (2024, 9, 30)),
        // UAH: EMTA UAH/USD NDF Rev, eff. 21 Nov 2018, /YejgE/UAH-NDF-Template-Rev-2018.
        // UAH NBU (UAH04): National Bank of Ukraine official rate, a same-day
        // rate, ~3:30 p.m. Kyiv. A moved fixing settles no later than the day
        // the rate is set. Since Feb 2022: martial-law rate, a peg from 21 Jul
        // 2022, managed flexibility from 3 Oct 2023; MP97 (22 Mar 2022) on
        // settling the backlog. Fallbacks: VP → CA.
        // FL: 1998 §1.16(f) default — UNVERIFIED as market practice (the rate's
        // same-day spot would suggest 0).
        uah_usd = "UAH-USD-NDF" => ("UAH", "USD", "UAH04", None, 2, "UAKI", "USNY", 0, (2018, 11, 21)),
        // UGX: EMTA UGX/USD NDF, eff. 16 Mar 2020 (MP88), /fejgE/UGX-NDF-Template.
        // UGX MID (UGX01): mean of Bank of Uganda buying and selling, ~12:00
        // noon Kampala. Fallbacks: VP → CA. FL: Annex A "two Business Days".
        // Kampala holidays are lunar estimates in part.
        ugx_usd = "UGX-USD-NDF" => ("UGX", "USD", "UGX01", None, 2, "UGKA", "USNY", 2, (2020, 3, 16)),
        // UZS: EMTA UZS/USD NDF Rev, 30 Jun 2023 (first template 13 Feb 2023,
        // MP99), /pejgE/UZS-NDF-Template-Rev-June-30-2023. UZS OFFICIAL (UZS01):
        // Central Bank of Uzbekistan rate, ~4:00 p.m. Tashkent, a T+1 rate; the
        // rate calculation date is the publication day, though CBU dates it the
        // next day. Settles no later than one business day after a moved fixing.
        // Fallbacks: VP → CA. FL: Annex A "one Business Day". Tashkent holidays
        // are lunar estimates in part.
        uzs_usd = "UZS-USD-NDF" => ("UZS", "USD", "UZS01", None, 1, "UZTA", "USNY", 1, (2023, 6, 30)),
        // XOF: EMTA XOF/EUR NDF, eff. 2 Jan 2025 (MP102), /RejgE/XOF-NDF-Template-2025.
        // XOF BCEAO (XOF01): mean of BCEAO vente and achat, XOF per EUR, ~10:00
        // a.m. Dakar. Settles in euro on a "Euro Settlement Date" (TARGET), the
        // only template not settled in USD. Fallbacks: VP → CA.
        // FL: Annex A (Dec 2024) "two Business Days". Dakar holidays are lunar
        // estimates in part.
        xof_eur = "XOF-EUR-NDF" => ("XOF", "EUR", "XOF01", None, 2, "SNDA", "EUTA", 2, (2025, 1, 2)),
        // ZMW: EMTA ZMW/USD NDF Rev, eff. 1 May 2020 (MP92), /dejgE/ZMW-NDF-Template-Rev-2020.
        // ZMW WMR (ZMW02), ~11:00 a.m. Lusaka; replaced ZMW01 in 2020. Fallbacks: VP → CA.
        // FL: Annex A (Dec 2024) "two Business Days".
        zmw_usd = "ZMW-USD-NDF" => ("ZMW", "USD", "ZMW02", None, 2, "ZMLU", "USNY", 2, (2020, 5, 1)),
    }
}

/// A cross-currency row: the reference currency's USD row's terms, settled in
/// `settlement` on `settlement_centers`, its rate the cross of the reference
/// and settlement currencies' rates against USD.
#[allow(clippy::too_many_arguments)]
fn cross_ndf(
    name: &str,
    reference: &str,
    settlement: &str,
    rate_option: &'static str,
    survey_rate_option: Option<&'static str>,
    fixing_lag: u32,
    valuation_centers: &'static str,
    settlement_centers: &'static str,
    settle_after_moved_fixing: u32,
    template_date: (i32, u32, u32),
) -> NdfTemplate {
    NdfTemplate {
        crosses_usd: true,
        ..ndf(
            name,
            reference,
            settlement,
            rate_option,
            survey_rate_option,
            fixing_lag,
            valuation_centers,
            settlement_centers,
            settle_after_moved_fixing,
            template_date,
        )
    }
}

// Cross-currency NDF rows, read 2026-10-07.
// Shared by all nine templates, read in their texts:
// - The Settlement Rate is the "Cross Currency Settlement Rate", from the
//   Reference Currency Spot Rate and the Settlement Currency Spot Rate, each
//   for the Valuation Date. The settlement currency's rate option and its
//   Specified Time are BLANK: confirmation terms (endnote to MP59, Annex A).
// - Price Source Disruption on the reference rate is the only event; caps are
//   14/14/14 calendar days; settlement at most two business days after a
//   moved fixing.
// - Valuation centres are the USD row's; only the settlement centre changes.
// - No template states the fixing lag ("[DATE CERTAIN]" dates): each row's 2 is
//   INHERITED from its USD row's Annex A basis.
templates! {
    group = "ndf",
    variant = Ndf,
    ty = NdfTemplate,
    builder = cross_ndf,
    table = NDF_CROSS,
    {
        // BRL/EUR NDF, eff. 3 Dec 2021, /lSjgE/BRL-EUR-NDF-Template-Rev-2021.
        // BRL09 on Rio/Brasília/São Paulo; a scheduled date that is not a New
        // York business day is not adjusted, so Brazil days alone, as BRL/USD.
        // Euro Settlement Dates. Fallbacks: VP → CA.
        brl_eur = "BRL-EUR-NDF" => ("BRL", "EUR", "BRL09", None, 2, "BRBD", "EUTA", 2, (2021, 12, 3)),
        // CLP/EUR NDF, eff. 3 Dec 2021, /sSjgE/CLP-EUR-NDF-Template-Rev-2021.
        // CLP10 on Santiago and New York. Fallbacks: VP → CA.
        clp_eur = "CLP-EUR-NDF" => ("CLP", "EUR", "CLP10", None, 2, "CLSA,USNY", "EUTA", 2, (2021, 12, 3)),
        // CNY/EUR NDF, dated 31 May 2011, /wSjgE/CNY-EUR-NDF-Template-2011.
        // CNY01 on Beijing days, mapped as CNY/USD to the interbank calendar.
        // Fallbacks: VP → SFEMC CNY survey (CNY02) → survey postponement → CA.
        cny_eur = "CNY-EUR-NDF" => ("CNY", "EUR", "CNY01", Some("CNY02"), 2, "CNSH.IB", "EUTA", 2, (2011, 5, 31)),
        // COP/EUR NDF, eff. 3 Dec 2021, /1SjgE/COP-EUR-NDF-Template-Rev-2021.
        // COP02 on Bogotá and New York. Fallbacks: VP → CA.
        cop_eur = "COP-EUR-NDF" => ("COP", "EUR", "COP02", None, 2, "COBO,USNY", "EUTA", 2, (2021, 12, 3)),
        // INR/EUR NDF, 10 Jul 2018, /8SjgE/INR_EUR_NDF-Template-2018 (the text
        // says "Effective", the listing "Dated"). INR01 on Mumbai days.
        // Fallbacks: VP → SFEMC INR survey (INR02) → survey postponement → CA.
        inr_eur = "INR-EUR-NDF" => ("INR", "EUR", "INR01", Some("INR02"), 2, "INMU", "EUTA", 2, (2018, 7, 10)),
        // INR/GBP NDF, 10 Jul 2018, /OSjgE/INR_GBP_NDF-Template-2018. As INR/EUR,
        // settling on London days.
        inr_gbp = "INR-GBP-NDF" => ("INR", "GBP", "INR01", Some("INR02"), 2, "INMU", "GBLO", 2, (2018, 7, 10)),
        // KRW/EUR NDF, 13 Aug 2021, /QSjgE/KRW-EUR-NDF-Template-2021 (the text
        // says "Dated as of", the listing "Effective"). KRW02 (~4:00 p.m. Seoul)
        // on Seoul days. Fallbacks: VP → SFEMC KRW survey (KRW04) → survey
        // postponement → CA.
        krw_eur = "KRW-EUR-NDF" => ("KRW", "EUR", "KRW02", Some("KRW04"), 2, "KRSE", "EUTA", 2, (2021, 8, 13)),
        // KRW/JPY NDF, dated 31 May 2011, /bSjgE/KRW-JPY-NDF-Template. KRW02
        // (the 2011 text gives ~3:30 p.m. Seoul) on Seoul days, settling on
        // Tokyo days. Fallbacks as KRW/EUR.
        krw_jpy = "KRW-JPY-NDF" => ("KRW", "JPY", "KRW02", Some("KRW04"), 2, "KRSE", "JPTO", 2, (2011, 5, 31)),
        // TWD/EUR NDF, 13 Aug 2021, /mSjgE/TWD-EUR-NDF-Template-2021. TWD03 on
        // Taipei days. Fallbacks: VP → SFEMC TWD survey (TWD04) → survey
        // postponement → CA.
        twd_eur = "TWD-EUR-NDF" => ("TWD", "EUR", "TWD03", Some("TWD04"), 2, "TWTA", "EUTA", 2, (2021, 8, 13)),
    }
}
