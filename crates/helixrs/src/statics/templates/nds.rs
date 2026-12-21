//! Non-deliverable interest rate swap templates — the `nds` group: a local
//! swap whose every payment converts into USD at an FX fixing two business
//! days before it pays.
//!
//! **Sources.** CME Rulebook chapter 901 (rules 90102–90105), LCH's *Product
//! Specific Contract Terms and Eligibility Criteria Manual* (Jan 2025) and its
//! CFTC self-certifications, and the EMTA-ISDA market practices MP1 (BRL CDI),
//! MP2 (payment-date cities) and MP4 (CLP Cámara).
//!
//! **ISDA.** The 2021 ISDA Interest Rate Derivatives Definitions hold no
//! non-deliverable section: the terms live in ISDA's NDS standard-terms
//! supplement and its fallback matrix (behind ISDA's library licence), carried
//! over from 2006 "with minimal changes". The FX fixing's rate source,
//! calendar and disruption fallbacks are the EMTA NDF template's, so a row
//! names its [`NdfTemplate`](super::ndf::NdfTemplate) rather than restating
//! them — save THB, which has no EMTA NDF template and states its own.
//!
//! **The fixing rule.** Every venue template fixes the FX "2 \[local\] Business
//! Days prior to the Payment Date" on the NDF rate option; a drafted swap's
//! fixing dates are each payment date adjusted Preceding onto the fixing
//! calendar, then stepped back the lag — dates written into the trade, not
//! derived at pricing time.
//!
//! **Unverified fields.** THB's new-trade terms and MYR's terms are marked
//! UNVERIFIED where no primary source states them. No source states the
//! floating index of an IDR or PHP swap, so the registry has no row for one.
//!
//! Not here: non-deliverable cross-currency swaps, which are cross-currency
//! templates (`statics::templates::xccy`, the `*-USD-NDCCS` rows and
//! `USD-BRL-ZERO`) naming their fixing source as an [`FxSource`], on EMTA-ISDA
//! MP8's period-end timeline; KRW KOFR NDS (no CCP clears one); and building an
//! NDS curve from NDS par quotes.

use std::sync::Arc;

use jiff::civil::Date;

use super::AnyTemplate;
use super::irs::{ibor_swap, ois};
use crate::statics::calendars::{Calendar, center};
use crate::statics::conventions::{BusinessDayConvention, Frequency, RollConvention};
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;
use crate::statics::time::period::{Period, PeriodUnit};

/// Where a non-deliverable row's FX fixing comes from — an NDS's or an
/// NDCCS's.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FxSource {
    /// The EMTA NDF template of the currency (`"KRW-USD-NDF"`): its rate
    /// option, settlement currency, valuation calendar and fixing lag.
    Ndf(&'static str),
    /// Terms stated in the row, for a currency without an EMTA NDF template.
    Terms {
        /// The Annex A settlement rate option.
        rate_option: &'static str,
        /// The settlement currency's ISO code.
        settlement: &'static str,
        /// Calendar expression the fixing is a business day of.
        centers: &'static str,
        /// Business days of that calendar from fixing to payment.
        lag: u32,
    },
}

/// A non-deliverable swap market's terms: the local swap, the FX fixing that
/// converts its payments, and the short-end rule.
#[derive(Clone)]
pub struct NdsTemplate {
    /// Template name (doubles as registry code), e.g. `KRW-CD-NDS`.
    pub name: String,
    /// The local swap's conventions — an OIS or a vanilla template, built
    /// here and not registered: the onshore deliverable market differs.
    pub swap: Box<AnyTemplate>,
    /// The FX fixing's source.
    pub fx: FxSource,
    /// The fixing lag, overriding the source's.
    pub fixing_lag: Option<u32>,
    /// The fixing calendar, overriding the source's.
    pub fixing_centers: Option<&'static str>,
    /// Tenors up to and including this pay once at maturity on both legs.
    pub zero_coupon_up_to: Option<Period>,
    /// Whether the fixed leg compounds its rate into its single payment,
    /// `(1 + K)^τ` — BRL's — rather than accruing it simply.
    pub fixed_compounds: bool,
    /// The date of the latest trade template the row follows.
    pub template_date: Date,
    /// The currency the swap settles in, overriding the source's — an ISO
    /// code the caller states, checked when the swap is drafted. Settling in
    /// a currency other than the source's crosses the source's fixing with
    /// the settlement currency's against USD (EMTA's Cross Currency
    /// Settlement Rate). ISDA's NDS standard terms allow USD, EUR, GBP, JPY,
    /// AUD, HKD or SGD; the supplement's non-USD settlement-rate mechanism is
    /// licence-gated, so this cross is the EMTA cross templates' and is
    /// UNVERIFIED against the supplement.
    pub settlement_override: Option<String>,
}

/// The FX terms an NDS or NDCCS template resolves to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NdsFxTerms {
    /// The settlement currency.
    pub settlement: Currency,
    /// The Annex A settlement rate option.
    pub rate_option: &'static str,
    /// Calendar expression the fixing is a business day of.
    pub centers: &'static str,
    /// Business days of that calendar from fixing to payment.
    pub lag: u32,
}

impl NdsFxTerms {
    /// The FX fixing date for a payment on `payment`: adjusted Preceding onto
    /// the fixing calendar, then stepped back the lag in its business days.
    #[must_use]
    pub fn fixing_before(&self, payment: Date) -> Date {
        let calendar = center(self.centers);
        let anchored = calendar.adjust(payment, BusinessDayConvention::Preceding);
        calendar.add_business_days(anchored, -i64::from(self.lag))
    }

    /// The `(fixing, value)` dates a payment on `payment` converts at: the
    /// fixing [`fixing_before`](Self::fixing_before) dates, for value the lag
    /// later on the same calendar — the payment date itself unless the
    /// payment falls on a day the fixing calendar is closed.
    #[must_use]
    pub fn fixing_for_payment(&self, payment: Date) -> (Date, Date) {
        let fixing = self.fixing_before(payment);
        let value = center(self.centers).add_business_days(fixing, i64::from(self.lag));
        (fixing, value)
    }

    /// The `(fixing, value)` dates a coupon whose period ends on
    /// `period_end` converts at: the lag before that end, for value on it —
    /// EMTA-ISDA MP8's timeline for a cross-currency coupon, which pays after
    /// its period end.
    #[must_use]
    pub fn fixing_for_period_end(&self, period_end: Date) -> (Date, Date) {
        (self.fixing_before(period_end), period_end)
    }
}

impl FxSource {
    /// The FX terms this source names: its NDF template's, or those stated.
    ///
    /// # Panics
    /// If an `Ndf` source names no registered NDF template, or a stated
    /// settlement currency is no ISO code — wiring errors the registry tests
    /// catch.
    #[must_use]
    pub fn terms(&self) -> NdsFxTerms {
        match self {
            FxSource::Ndf(code) => match super::registry::lookup(code) {
                Some(AnyTemplate::Ndf(t)) => NdsFxTerms {
                    settlement: t.settlement_ccy,
                    rate_option: t.rate_option,
                    centers: t.valuation_centers,
                    lag: t.fixing_lag,
                },
                _ => panic!("a row names an unregistered NDF template: {code}"),
            },
            FxSource::Terms {
                rate_option,
                settlement,
                centers,
                lag,
            } => NdsFxTerms {
                settlement: settlement.parse().expect("an ISO currency"),
                rate_option,
                centers,
                lag: *lag,
            },
        }
    }
}

impl NdsTemplate {
    /// This template settling in `code`: the swap reports and pays in it,
    /// each fixing crossed through USD where `code` is not the source's
    /// settlement currency, the fixing lag and calendar the source's.
    #[must_use]
    pub fn with_settlement_currency(mut self, code: &str) -> Self {
        self.settlement_override = Some(code.trim().to_ascii_uppercase());
        self
    }

    /// The local currency the swap accrues in.
    ///
    /// # Panics
    /// If the row's swap names no ISO currency — a wiring error the registry
    /// test catches.
    #[must_use]
    pub fn reference_ccy(&self) -> Currency {
        let code = match self.swap.as_ref() {
            AnyTemplate::Ois(t) => t.index.currency.clone(),
            AnyTemplate::Vanilla(t) => t.float_index.currency.clone(),
            _ => String::new(),
        };
        code.parse()
            .expect("an NDS row's swap names an ISO currency")
    }

    /// The FX fixing's terms: the source's, with the row's overrides applied.
    ///
    /// # Panics
    /// If the row names an unregistered NDF template or a malformed currency
    /// — a wiring error the registry test catches.
    #[must_use]
    pub fn fx_terms(&self) -> NdsFxTerms {
        let mut terms = self.fx.terms();
        if let Some(lag) = self.fixing_lag {
            terms.lag = lag;
        }
        if let Some(centers) = self.fixing_centers {
            terms.centers = centers;
        }
        terms
    }

    /// The calendar the FX fixing is a business day of.
    #[must_use]
    pub fn fixing_calendar(&self) -> Arc<dyn Calendar> {
        center(self.fx_terms().centers)
    }

    /// The FX fixing series: the pair's canonical key, settlement currency as
    /// base (`FX-USDKRW`).
    #[must_use]
    pub fn fx_index(&self) -> String {
        crate::statics::indices::FxIndex::canonical_name(
            &self.fx_terms().settlement,
            &self.reference_ccy(),
        )
    }

    /// The FX fixing date for a payment on `payment`: adjusted Preceding onto
    /// the fixing calendar, then stepped back the lag in its business days.
    #[must_use]
    pub fn fixing_date(&self, payment: Date) -> Date {
        self.fx_terms().fixing_before(payment)
    }

    /// The `(fixing, value)` dates a payment on `payment` converts at: the
    /// FX fixing [`fixing_date`](Self::fixing_date) dates, for value the lag
    /// later on the same calendar — the payment date itself, unless the
    /// payment falls on a day the fixing calendar is closed.
    #[must_use]
    pub fn fixing_for_payment(&self, payment: Date) -> (Date, Date) {
        self.fx_terms().fixing_for_payment(payment)
    }

    /// The local swap a `tenor` trade draws on: the row's, paying once at
    /// maturity on both legs when the tenor is within the zero-coupon limit.
    #[must_use]
    pub fn swap_for(&self, tenor: Period) -> AnyTemplate {
        let zero = self
            .zero_coupon_up_to
            .is_some_and(|limit| months(tenor) <= months(limit));
        match (self.swap.as_ref().clone(), zero) {
            (AnyTemplate::Ois(mut t), true) => {
                t.fixed_frequency = Frequency::Once;
                AnyTemplate::Ois(t)
            }
            (AnyTemplate::Vanilla(mut t), true) => {
                t.fixed_frequency = Frequency::Once;
                t.float_frequency = Frequency::Once;
                AnyTemplate::Vanilla(t)
            }
            (swap, _) => swap,
        }
    }

    /// This template with its local swap's spot lag overridden, in business
    /// days.
    #[must_use]
    pub fn with_spot_lag(mut self, days: i32) -> Self {
        self.swap = Box::new(match *self.swap {
            AnyTemplate::Ois(t) => AnyTemplate::Ois(t.with_spot_lag(days)),
            AnyTemplate::Vanilla(t) => AnyTemplate::Vanilla(t.with_spot_lag(days)),
            other => other,
        });
        self
    }

    /// The local swap's calendar, spot lag and business-day convention — the
    /// spot rule a drafted NDS starts from.
    ///
    /// # Panics
    /// If the row's swap is neither an OIS nor a vanilla template, which no
    /// registered row is.
    #[must_use]
    pub fn spot_rule(&self) -> (Arc<dyn Calendar>, Period, BusinessDayConvention) {
        match self.swap.as_ref() {
            AnyTemplate::Ois(t) => (
                Arc::clone(&t.calendar),
                t.spot_lag,
                t.business_day_convention,
            ),
            AnyTemplate::Vanilla(t) => (
                Arc::clone(&t.calendar),
                t.spot_lag,
                t.business_day_convention,
            ),
            _ => unreachable!("an NDS row's swap is an OIS or a vanilla template"),
        }
    }

    /// This template with its FX fixing lag overridden, in business days.
    #[must_use]
    pub fn with_fixing_lag(mut self, days: u32) -> Self {
        self.fixing_lag = Some(days);
        self
    }
}

/// A tenor in months, for comparing against the zero-coupon limit; a tenor
/// in days or weeks counts as under a month, and a whole-term tenor as
/// longer than any limit.
fn months(period: Period) -> i32 {
    match period.unit {
        PeriodUnit::Year => period.multiplier * 12,
        PeriodUnit::Month => period.multiplier,
        PeriodUnit::Week | PeriodUnit::Day => 0,
        PeriodUnit::Term => i32::MAX,
    }
}

/// Builds one row.
#[allow(clippy::too_many_arguments)]
fn nds(
    name: &str,
    swap: AnyTemplate,
    fx: FxSource,
    fixing_lag: Option<u32>,
    fixing_centers: Option<&'static str>,
    zero_coupon_up_to_months: Option<i32>,
    fixed_compounds: bool,
    template_date: (i32, u32, u32),
) -> NdsTemplate {
    let (y, m, d) = template_date;
    NdsTemplate {
        name: name.to_string(),
        swap: Box::new(swap),
        fx,
        fixing_lag,
        fixing_centers,
        zero_coupon_up_to: zero_coupon_up_to_months.map(|n| Period::new(n, PeriodUnit::Month)),
        fixed_compounds,
        template_date: crate::dates::from_ymd(y, m, d).expect("a template date"),
        settlement_override: None,
    }
}

const MF: BusinessDayConvention = BusinessDayConvention::ModifiedFollowing;
const NO_ROLL: RollConvention = RollConvention::Unadjusted;
const ACT365: DayCountFraction = DayCountFraction::Act365Fixed;
const ACT360: DayCountFraction = DayCountFraction::Act360;

/// A vanilla local swap with the same fixed and floating frequency, paying on
/// period end.
fn term(
    code: &str,
    index: &str,
    centers: &str,
    dc: DayCountFraction,
    freq: Frequency,
    spot: i32,
) -> AnyTemplate {
    AnyTemplate::Vanilla(ibor_swap(
        code, index, centers, dc, freq, freq, MF, NO_ROLL, spot, 0, false,
    ))
}

/// An OIS local swap paying on period end.
fn overnight(
    code: &str,
    index: &str,
    centers: &str,
    dc: DayCountFraction,
    freq: Frequency,
    spot: i32,
    pay: i32,
) -> AnyTemplate {
    AnyTemplate::Ois(ois(
        code, index, centers, dc, freq, MF, NO_ROLL, spot, pay, false,
    ))
}

/// CNY: quarterly payments compounding weekly FR007 resets straight.
fn cny_repo_swap() -> AnyTemplate {
    match term(
        "CNY-REPO-NDS",
        "CNY-FR007-1W",
        "CNSH.IB,USNY",
        ACT365,
        Frequency::Quarterly,
        1,
    ) {
        AnyTemplate::Vanilla(t) => {
            AnyTemplate::Vanilla(t.with_float_reset(Period::new(1, PeriodUnit::Week)))
        }
        other => other,
    }
}

/// THB: the THOR leg pays two Bangkok and New York business days after its
/// period ends, the fixed leg on it — LCH's shape for converted THBFIX trades.
fn thb_thor_swap() -> AnyTemplate {
    match overnight(
        "THB-THOR-NDS",
        "THB-THOR",
        "THBA,USNY",
        ACT365,
        Frequency::SemiAnnual,
        2,
        0,
    ) {
        AnyTemplate::Ois(mut t) => {
            t.float_payment_lag = Some(Period::new(2, PeriodUnit::Day));
            AnyTemplate::Ois(t)
        }
        other => other,
    }
}

// NDS table columns: (local swap, FX source, fixing-lag override, fixing-calendar override,
// zero-coupon limit in months, fixed leg compounds, template date). "LCH:" is
// the maximum tenor LCH SwapClear clears.
templates! {
    group = "nds",
    variant = Nds,
    ty = NdsTemplate,
    builder = nds,
    table = NDS,
    {
        // ── Verified markets ────────────────────────────────────────────────
        // KRW: CME Rulebook 901
        // (90102.E.2(2), F(b)). IRS vs KRW-CD 91-day: fixed and floating
        // quarterly ACT/365F, floating fixing 1 Seoul BD before reset, T+1,
        // MF on Seoul+New York, paying on period end. FX: KRW KFTC18 (KRW02),
        // 2 Seoul BD before payment. KRW02 averages the PREVIOUS day's brokered
        // trades. LCH: 7,700 days (~21Y). WATCH: the market still trades CD 3M;
        // Korea's FSC targets 70% KOFR swaps by June 2030 and ends CD's
        // critical-benchmark status at the end of 2030; no KOFR NDS is cleared
        // offshore.
        krw_cd = "KRW-CD-NDS" => (term("KRW-CD-NDS", "KRW-CD-3M", "KRSE,USNY", ACT365, Frequency::Quarterly, 1), FxSource::Ndf("KRW-USD-NDF"), None, None, None, false, (2022, 4, 1)),
        // INR: CME 901 F(c). OIS vs
        // INR-MIBOR-OIS Compound (FBIL overnight MIBOR): semi-annual ACT/365F
        // both legs, compounded in arrears, 0-day fixing, T+2 offshore (onshore
        // OIS is T+1), MF Mumbai+New York. FX: INR FBIL (INR01), 2 Mumbai BD
        // before payment. LCH: 4,050 days (11Y). WATCH: FBIL's SORR is slated to
        // replace MIBOR and is not cleared offshore; MIFOR ceased 30 Jun 2023.
        inr_mibor = "INR-MIBOR-NDS" => (overnight("INR-MIBOR-NDS", "INR-MIBOR", "INMU,USNY", ACT365, Frequency::SemiAnnual, 2, 0), FxSource::Ndf("INR-USD-NDF"), None, None, None, false, (2021, 5, 1)),
        // CNY: CME 901 F(d). IRS vs
        // CNY-CNREPOFIX (7-day fixing repo, FR007): fixed quarterly ACT/365F;
        // floating pays quarterly, resets weekly, straight compounding,
        // ACT/365F, fixing 1 Beijing BD before reset; T+1; MF Beijing+New
        // York. FX: CNY SAEC (CNY01), 2 Beijing BD before payment. LCH: 2,025
        // days (5.5Y).
        cny_repo = "CNY-REPO-NDS" => (cny_repo_swap(), FxSource::Ndf("CNY-USD-NDF"), None, None, None, false, (2021, 4, 1)),
        // TWD: IRS vs TWD-TAIBOR 3M:
        // quarterly ACT/365F both legs, floating fixing 2 Taipei BD before
        // reset, T+2, MF New York+Taipei. FX: TWD TAIFX1 (TWD03), 2 Taipei BD
        // before payment. LCH: 4,050 days (11Y); not in CME 901.
        twd_taibor = "TWD-TAIBOR-NDS" => (term("TWD-TAIBOR-NDS", "TWD-TAIBOR-3M", "TWTA,USNY", ACT365, Frequency::Quarterly, 2), FxSource::Ndf("TWD-USD-NDF"), None, None, None, false, (2022, 4, 1)),
        // CLP: CME 901
        // (90105); EMTA-ISDA MP4 (21 Jul 2009, https://isda.org/a/JEoEE/SwapsCDsMP4.pdf).
        // OIS vs CLP-ICP (Cámara): semi-annual ACT/360 both legs, reset in
        // arrears, T+2, MF New York+Santiago. Up to 18M pays once at maturity
        // (SECONDARY: a CME summary). FX: CLP DÓLAR OBS (CLP10), 2 New York+Santiago BD before
        // payment — CLP10 is published the MORNING AFTER the fixing date.
        // LCH: 5,700 days (15.5Y).
        clp_icp = "CLP-ICP-NDS" => (overnight("CLP-ICP-NDS", "CLP-ICP", "CLSA,USNY", ACT360, Frequency::SemiAnnual, 2, 0), FxSource::Ndf("CLP-USD-NDF"), None, None, Some(18), false, (2022, 4, 1)),
        // COP: CME 901
        // E.2(6). OIS vs COP-IBR-OIS Compound: quarterly ACT/360 both legs,
        // compounded in arrears, 0-day fixing, T+2, MF Bogotá+New York. Short
        // tenors (up to 18M) pay once (SECONDARY). FX: COP TRM (COP02), 2
        // Bogotá+New York BD before payment — COP02 may publish the morning
        // after. LCH: 5,700 days (15.5Y).
        cop_ibr = "COP-IBR-NDS" => (overnight("COP-IBR-NDS", "COP-IBR", "COBO,USNY", ACT360, Frequency::Quarterly, 2, 0), FxSource::Ndf("COP-USD-NDF"), None, None, Some(18), false, (2022, 4, 1)),
        // BRL: EMTA-ISDA MP1 (amended 13 Mar 2009, https://www.isda.org/a/LEoEE/SwapsCDsMP1Rev.pdf);
        // CME 901 (90102.E.2(1), 90104). Zero-coupon fixed vs BRL CDI on a
        // notional: fixed N·((1+K)^(BD/252) − 1), floating N·(∏(1+CDI)^(1/252)
        // − 1), BD the Brazil business days of the term. Pays one business day
        // after termination on Brazil+New York (CME 90104.C.7). Effective T+2
        // is UNVERIFIED — the sources leave it "per trade". FX: BRL PTAX
        // (BRL09) 2 BD before payment on Brazil AND New York business days
        // (MP1) — not the BRL NDF's Brazil-only rule.
        // LCH: 4,050 days (11Y). WATCH: CME and LCH re-strike the fixed rate
        // when a new holiday is declared, as LCH did for 20 November in Jan
        // 2024; CME keeps a 30-day deferral where the BRL NDF template uses 14.
        brl_cdi = "BRL-CDI-NDS" => (overnight("BRL-CDI-NDS", "BRL-CDI", "BRBD,USNY", DayCountFraction::Bus252, Frequency::Once, 2, 1), FxSource::Ndf("BRL-USD-NDF"), None, Some("BRBD,USNY"), None, true, (2009, 3, 13)),
        // ── Partly or wholly unverified ─────────────────────────────────────
        // THB: OIS vs THB-THOR-OIS Compound. LCH converted every THBFIX trade
        // to THOR on the weekend of 9 Jun 2023 (LCH SGD SOR and THB THBFIX
        // Conversion Quick Guide, Mar 2023): THOR leg compounded, 0-day
        // fixing, paying 2 THBA+USNY BD after period end; fixed leg unchanged
        // (S/A ACT/365F, paying on period end); T+2; MF Bangkok+New York. New-trade frequency
        // and lags UNVERIFIED. No EMTA THB NDF template exists, so the row
        // states the FX: THB VWAP (THB01, ABS Benchmarks, ~11:30 Singapore),
        // 2 Bangkok+Singapore BD before payment (TP-THB). LCH: 4,050 days.
        thb_thor = "THB-THOR-NDS" => (thb_thor_swap(), FxSource::Terms { rate_option: "THB01", settlement: "USD", centers: "THBA,SGSI", lag: 2 }, None, None, None, false, (2023, 6, 9)),
        // MYR: IRS vs MYR-KLIBOR 3M. LCH clears it since 3 Apr 2025 (LCH
        // self-certification, 25 Feb 2025, 4,050 days). Quarterly ACT/365F,
        // T+2, MF Kuala Lumpur+New York and the 2-day FX fixing are all
        // UNVERIFIED — the usual Asian-terms reading. FX: MYR KL REF (MYR04).
        myr_klibor = "MYR-KLIBOR-NDS" => (term("MYR-KLIBOR-NDS", "MYR-KLIBOR-3M", "MYKL,USNY", ACT365, Frequency::Quarterly, 2), FxSource::Ndf("MYR-USD-NDF"), None, None, None, false, (2025, 4, 3)),
    }
}
