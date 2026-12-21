//! Every NDS market's template, pinned, its indices, and a swap drafted from
//! it that settles in USD at the FX fixings its NDF template dates.
//!
//! The tests cover the templates and indices, each cited beside its row, then
//! the conversion, the pricing and the drafting. BUS/252 counts Brazilian
//! business days.

use crate::common::d;
use helixrs::cashflows::legs::Conversion;
use jiff::civil::Date;

use helixrs::cashflows::coupons::OvernightCoupon;
use helixrs::{
    AccrualCompounding, DayCountFraction, FixingStore, PiecewiseDiscount, YieldCurve,
    overnight_observations,
};

/// A flat continuously-compounded curve referenced at `valuation`.
fn flat_discount(valuation: Date, z: f64) -> PiecewiseDiscount {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2036, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation, date);
            (date, (-z * t).exp())
        })
        .collect();
    PiecewiseDiscount::from_discount_factors(valuation, &pillars).expect("flat")
}

// --- CDI ------------------------------------------------------------------------

/// A CDI coupon over the ten Brazilian business days of 21 September to 2
/// October 2026.
fn cdi_coupon() -> OvernightCoupon {
    let (start, end) = (d(2026, 9, 21), d(2026, 10, 5));
    let brbd = helixrs::statics::calendars::center("BRBD");
    let observations = overnight_observations(brbd.as_ref(), start, end, DayCountFraction::Bus252);
    assert_eq!(observations.len(), 10);
    OvernightCoupon::new(helixrs::OvernightCouponTerms {
        accrual_start: start,
        accrual_end: end,
        payment_date: end,
        notional: 1.0,
        gearing: 1.0,
        spread: 0.0,
        day_count: DayCountFraction::Bus252,
        currency: "BRL".parse().expect("a currency"),
        index: "BRL-CDI".into(),
        observations,
        accumulation: AccrualCompounding::Compounded,
    })
    .expect("a compounded overnight coupon")
}

#[test]
fn printed_cdi_compounds_per_business_day() {
    let coupon = cdi_coupon();
    let printed: Vec<(&str, Date, f64)> = coupon
        .observations
        .iter()
        .map(|o| ("BRL-CDI", o.start, 0.1475))
        .collect();
    let store = FixingStore::from_observations(&printed).expect("well formed");
    let rate = coupon
        .rate::<f64>(None, &store.view::<f64>(), d(2026, 10, 5))
        .expect("every day printed");
    let growth = rate * coupon.total_tau + 1.0;
    assert!((coupon.total_tau - 10.0 / 252.0).abs() < 1e-15);
    assert!(
        (growth - 1.1475_f64.powf(10.0 / 252.0)).abs() < 1e-14,
        "{growth}"
    );
    // Not the simple accrual every other overnight index compounds a day by.
    assert!((growth - (1.0_f64 + 0.1475 / 252.0).powi(10)).abs() > 1e-6);
}

#[test]
fn projected_cdi_telescopes_to_the_discount_factor_ratio() {
    let coupon = cdi_coupon();
    let storage = flat_discount(d(2026, 9, 18), 0.14);
    let curve = storage.view::<f64>();
    let store = FixingStore::from_observations(&[]).expect("empty");
    let rate = coupon
        .rate::<f64>(Some(&curve), &store.view::<f64>(), d(2026, 9, 18))
        .expect("every day projected");
    let growth = rate * coupon.total_tau + 1.0;
    let ratio =
        curve.discount(d(2026, 9, 21)).expect("df") / curve.discount(d(2026, 10, 5)).expect("df");
    assert!((growth - ratio).abs() < 1e-14, "{growth} vs {ratio}");
}

// --- the table ------------------------------------------------------------------

use std::sync::Arc;

use helixrs::cashflows::coupons::AnyCoupon;
use helixrs::cashflows::legs::Accumulation;
use helixrs::products::NdsError;
use helixrs::statics::conventions::Frequency;
use helixrs::statics::indices::{AnyIndex, registry as index_registry};
use helixrs::statics::templates::AnyTemplate;
use helixrs::statics::templates::nds::{FxSource, NdsTemplate};
use helixrs::statics::templates::registry::{codes, lookup};
use helixrs::statics::time::period::{Period, PeriodUnit};
use helixrs::{
    AnyInstrument, CollateralSpec, CurrencyPair, Curve, FxRates, MarketContext, swap_index_code,
};

/// `(code, index, fixed frequency, fixed day count, calendar, spot lag, FX
/// fixing calendar, FX lag, zero-coupon limit in months)` — one row of the
/// convention table.
type Row = (
    &'static str,
    &'static str,
    Frequency,
    DayCountFraction,
    &'static str,
    i32,
    &'static str,
    u32,
    Option<i32>,
);

const TABLE: [Row; 9] = [
    (
        "KRW-CD-NDS",
        "KRW-CD-3M",
        Frequency::Quarterly,
        DayCountFraction::Act365Fixed,
        "KRSE,USNY",
        1,
        "KRSE",
        2,
        None,
    ),
    (
        "INR-MIBOR-NDS",
        "INR-MIBOR",
        Frequency::SemiAnnual,
        DayCountFraction::Act365Fixed,
        "INMU,USNY",
        2,
        "INMU",
        2,
        None,
    ),
    (
        "CNY-REPO-NDS",
        "CNY-FR007-1W",
        Frequency::Quarterly,
        DayCountFraction::Act365Fixed,
        "CNSH.IB,USNY",
        1,
        "CNSH.IB",
        2,
        None,
    ),
    (
        "TWD-TAIBOR-NDS",
        "TWD-TAIBOR-3M",
        Frequency::Quarterly,
        DayCountFraction::Act365Fixed,
        "TWTA,USNY",
        2,
        "TWTA",
        2,
        None,
    ),
    (
        "CLP-ICP-NDS",
        "CLP-ICP",
        Frequency::SemiAnnual,
        DayCountFraction::Act360,
        "CLSA,USNY",
        2,
        "CLSA,USNY",
        2,
        Some(18),
    ),
    (
        "COP-IBR-NDS",
        "COP-IBR",
        Frequency::Quarterly,
        DayCountFraction::Act360,
        "COBO,USNY",
        2,
        "COBO,USNY",
        2,
        Some(18),
    ),
    (
        "BRL-CDI-NDS",
        "BRL-CDI",
        Frequency::Once,
        DayCountFraction::Bus252,
        "BRBD,USNY",
        2,
        "BRBD,USNY",
        2,
        None,
    ),
    (
        "THB-THOR-NDS",
        "THB-THOR",
        Frequency::SemiAnnual,
        DayCountFraction::Act365Fixed,
        "THBA,USNY",
        2,
        "THBA,SGSI",
        2,
        None,
    ),
    (
        "MYR-KLIBOR-NDS",
        "MYR-KLIBOR-3M",
        Frequency::Quarterly,
        DayCountFraction::Act365Fixed,
        "MYKL,USNY",
        2,
        "MYKL",
        2,
        None,
    ),
];

fn template(code: &str) -> NdsTemplate {
    match lookup(code) {
        Some(AnyTemplate::Nds(t)) => t,
        _ => panic!("{code} is not a registered NDS template"),
    }
}

fn months(n: i32) -> Period {
    Period::new(n, PeriodUnit::Month)
}

#[test]
fn the_table_is_pinned() {
    for (code, index, fixed_freq, fixed_dc, calendar, spot, fx_centers, fx_lag, zero) in TABLE {
        let t = template(code);
        assert_eq!(t.name, code);
        assert_eq!(swap_index_code(&t.swap).as_deref(), Some(index), "{code}");
        let (cal, spot_lag, bdc) = t.spot_rule();
        let expected = helixrs::statics::calendars::center(calendar);
        let mut day = d(2026, 1, 1);
        while day < d(2028, 1, 1) {
            assert_eq!(
                cal.is_business_day(day),
                expected.is_business_day(day),
                "{code} {day}"
            );
            day = day.tomorrow().expect("a next day");
        }
        assert_eq!(spot_lag, Period::new(spot, PeriodUnit::Day), "{code}");
        assert_eq!(
            bdc,
            helixrs::statics::conventions::BusinessDayConvention::ModifiedFollowing,
            "{code}"
        );
        let (freq, dc) = match t.swap.as_ref() {
            AnyTemplate::Ois(s) => (s.fixed_frequency, s.fixed_day_count),
            AnyTemplate::Vanilla(s) => (s.fixed_frequency, s.fixed_day_count),
            _ => panic!("{code}: an OIS or vanilla swap"),
        };
        assert_eq!((freq, dc), (fixed_freq, fixed_dc), "{code}");
        let fx = t.fx_terms();
        assert_eq!((fx.centers, fx.lag), (fx_centers, fx_lag), "{code}");
        assert_eq!(fx.settlement.code(), "USD", "{code}");
        assert_eq!(t.zero_coupon_up_to, zero.map(months), "{code}");
        assert_eq!(t.fixed_compounds, code == "BRL-CDI-NDS", "{code}");
    }
    // Every row's FX source is its NDF template, except THB's stated terms.
    for (code, ..) in TABLE {
        let expected_terms = code == "THB-THOR-NDS";
        assert_eq!(
            matches!(template(code).fx, FxSource::Terms { .. }),
            expected_terms,
            "{code}"
        );
    }
}

#[test]
fn the_family_is_enumerated() {
    let mut found: Vec<&str> = codes()
        .into_iter()
        .filter(|(group, _, _)| *group == "nds")
        .map(|(_, _, code)| code)
        .collect();
    let mut expected: Vec<&str> = TABLE.iter().map(|row| row.0).collect();
    found.sort_unstable();
    expected.sort_unstable();
    assert_eq!(found, expected);
    for (group, _, code) in codes() {
        assert_eq!(
            matches!(lookup(code), Some(AnyTemplate::Nds(_))),
            group == "nds",
            "{code}"
        );
    }
}

/// No clearing house or published template states the floating index of an
/// offshore IDR or PHP swap, so neither the swap nor an index for it is
/// registered. Their NDF templates stand.
#[test]
fn a_swap_whose_terms_no_public_source_states_is_not_registered() {
    for code in ["IDR-JIBOR-NDS", "PHP-BVAL-NDS"] {
        assert!(lookup(code).is_none(), "{code}");
    }
    for code in ["IDR-JIBOR-3M", "PHP-BVAL-3M"] {
        assert!(index_registry::lookup(code).is_none(), "{code}");
    }
    for code in ["IDR-USD-NDF", "PHP-USD-NDF"] {
        assert!(lookup(code).is_some(), "{code}");
    }
}

#[test]
fn the_nds_indices_resolve_with_their_conventions() {
    let term = |code: &str| match index_registry::lookup(code) {
        Some(AnyIndex::Ibor(i)) => (
            i.tenor,
            i.day_count,
            i.fixing_calendar.name().to_owned(),
            i.fixing_lag_days,
        ),
        _ => panic!("{code} is a term index"),
    };
    let overnight = |code: &str| match index_registry::lookup(code) {
        Some(AnyIndex::Overnight(i)) => (
            i.day_count,
            i.fixing_calendar.name().to_owned(),
            i.publication_lag_days,
        ),
        _ => panic!("{code} is an overnight index"),
    };
    let act365 = DayCountFraction::Act365Fixed;
    let act360 = DayCountFraction::Act360;
    assert_eq!(term("KRW-CD-3M"), (months(3), act365, "KRSE".into(), 1));
    assert_eq!(
        term("CNY-FR007-1W"),
        (
            Period::new(1, PeriodUnit::Week),
            act365,
            "CNSH.IB".into(),
            1
        )
    );
    assert_eq!(term("TWD-TAIBOR-3M"), (months(3), act365, "TWTA".into(), 2));
    assert_eq!(term("MYR-KLIBOR-3M"), (months(3), act365, "MYKL".into(), 0));
    assert_eq!(overnight("CLP-ICP"), (act360, "CLSA".into(), 0));
    assert_eq!(overnight("COP-IBR"), (act360, "COBO".into(), 0));
    assert_eq!(
        overnight("BRL-CDI"),
        (DayCountFraction::Bus252, "BRBD".into(), 1)
    );
}

// --- drafting -------------------------------------------------------------------

fn draft(code: &str, tenor: Period, notional: f64, rate: f64, pays_fixed: bool) -> AnyInstrument {
    lookup(code)
        .expect("registered")
        .nds(d(2026, 10, 6), tenor, notional, rate, pays_fixed)
        .expect("drafts")
}

fn legs(
    instrument: &AnyInstrument,
) -> (helixrs::cashflows::legs::Leg, helixrs::cashflows::legs::Leg) {
    let legs = instrument.legs().expect("a swap has legs");
    (legs[0].clone(), legs[1].clone())
}

#[test]
fn a_krw_1y_nds() {
    let swap = draft("KRW-CD-NDS", months(12), 10_000_000_000.0, 0.028, false);
    let (fixed, floating) = legs(&swap);
    let pays = vec![d(2027, 1, 7), d(2027, 4, 7), d(2027, 7, 7), d(2027, 10, 7)];
    let fixings = [d(2027, 1, 5), d(2027, 4, 5), d(2027, 7, 5), d(2027, 10, 5)];
    for leg in [&fixed, &floating] {
        assert_eq!(leg.payment_dates(), pays);
        let nd = leg.non_deliverable().expect("settles non-deliverably");
        // Each converts at its fixing, for value on its payment date.
        let conversions: Vec<Conversion> = fixings
            .iter()
            .zip(&pays)
            .map(|(&fixing, &value)| Conversion::Fixing { fixing, value })
            .collect();
        assert_eq!(nd.conversions, conversions);
        assert_eq!(nd.fx_index, "FX-USDKRW".into());
        assert_eq!(nd.settlement.code(), "USD");
    }
    assert_eq!(fixed.coupons()[0].accrual_start(), Some(d(2026, 10, 7)));
    assert_eq!(swap.currency().code(), "USD");
}

#[test]
fn a_short_clp_nds_pays_once() {
    let (short_fixed, short_float) = legs(&draft("CLP-ICP-NDS", months(18), 1.0e9, 0.05, false));
    assert_eq!(
        (short_fixed.coupons().len(), short_float.coupons().len()),
        (1, 1)
    );
    let (long_fixed, long_float) = legs(&draft("CLP-ICP-NDS", months(24), 1.0e9, 0.05, false));
    assert_eq!(
        (long_fixed.coupons().len(), long_float.coupons().len()),
        (4, 4)
    );
}

#[test]
fn a_cny_quarter_holds_its_weekly_resets() {
    let (_, floating) = legs(&draft("CNY-REPO-NDS", months(12), 1.0e8, 0.018, false));
    let beijing = helixrs::statics::calendars::center("CNSH.IB");
    assert_eq!(floating.coupons().len(), 4);
    for coupon in floating.coupons() {
        let AnyCoupon::MultiReset(c) = coupon else {
            panic!("a CNY floating coupon resets weekly");
        };
        assert_eq!(c.index, "CNY-FR007-1W");
        assert!(
            (12..=14).contains(&c.resets.len()),
            "{} resets",
            c.resets.len()
        );
        for r in &c.resets {
            assert_eq!(
                r.fixing_date,
                beijing.add_business_days(r.accrual_start, -1)
            );
        }
    }
}

#[test]
fn brl_is_a_zero_coupon_cdi_swap_on_brazilian_days() {
    let swap = draft("BRL-CDI-NDS", months(12), 10_000_000.0, 0.14, false);
    let (fixed, floating) = legs(&swap);
    assert_eq!(fixed.coupons().len(), 1);
    assert_eq!(fixed.coupons()[0].accrual_start(), Some(d(2026, 10, 8)));
    assert_eq!(fixed.coupons()[0].accrual_end(), Some(d(2027, 10, 8)));
    assert!(matches!(
        fixed.accumulation(),
        Accumulation::AccruedRate { .. }
    ));
    let expected = 10_000_000.0 * (1.14_f64.powf(250.0 / 252.0) - 1.0);
    let amount = fixed.accrued_amount().expect("contract arithmetic");
    assert!((amount - expected).abs() < 1e-6, "{amount} vs {expected}");
    for leg in [&fixed, &floating] {
        assert_eq!(leg.payment_dates(), vec![d(2027, 10, 13)]);
        assert_eq!(
            leg.non_deliverable().expect("nd").conversions,
            vec![Conversion::Fixing {
                fixing: d(2027, 10, 7),
                value: d(2027, 10, 13),
            }]
        );
    }
}

#[test]
fn a_ndf_template_drafts_no_nds() {
    let err = lookup("KRW-USD-NDF")
        .expect("registered")
        .nds(d(2026, 10, 6), months(12), 1.0, 0.01, false)
        .expect_err("an NDF template drafts no NDS");
    assert_eq!(err, NdsError::NotNds { family: "NDF" });
    assert!(err.to_string().contains("NDF"));
}

// --- pricing --------------------------------------------------------------------

fn flat_curve(valuation: Date, z: f64) -> Arc<Curve> {
    Arc::new(Curve::Piecewise(flat_discount(valuation, z)))
}

/// USD discounting, the local currency under USD collateral, the local
/// index's projection and the USD/local spot, valued on 6 October 2026.
fn nds_market(
    local: &str,
    index: &str,
    spot: f64,
    fx_fixings: &[(&str, Date, f64)],
) -> MarketContext {
    let v = d(2026, 10, 6);
    let usd: helixrs::Currency = "USD".parse().expect("usd");
    let loc: helixrs::Currency = local.parse().expect("local");
    let mut m = MarketContext::new(v)
        .with_discount(CollateralSpec::Currency(usd), flat_curve(v, 0.042))
        .with_discount(CollateralSpec::under_csa(loc, usd), flat_curve(v, 0.031))
        .with_projection(index, flat_curve(v, 0.029))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(usd, loc), spot)]).expect("quotes"),
        );
    if !fx_fixings.is_empty() {
        m = m.with_fixings(FixingStore::from_observations(fx_fixings).expect("fixings"));
    }
    m
}

/// One fixed KRW coupon of 1,000,000 paying 7 October 2027, settled in USD at
/// the fixing on `fixing`.
fn one_krw_coupon(fixing: Date) -> AnyInstrument {
    one_krw_coupon_converting(Conversion::Fixing {
        fixing,
        value: d(2027, 10, 7),
    })
    .expect("settles")
}

/// One KRW 1,000,000 coupon paying 7 October 2027, converting as `how`.
fn one_krw_coupon_converting(
    how: Conversion,
) -> Result<AnyInstrument, helixrs::cashflows::legs::NonDeliverableError> {
    one_krw_coupon_on("FX-USDKRW", how)
}

/// [`one_krw_coupon_converting`] on the FX series `key`.
fn one_krw_coupon_on(
    key: &str,
    how: Conversion,
) -> Result<AnyInstrument, helixrs::cashflows::legs::NonDeliverableError> {
    use helixrs::cashflows::coupons::{Direction, FixedRateCoupon};
    use helixrs::cashflows::legs::Leg;
    let krw: helixrs::Currency = "KRW".parse().expect("krw");
    let usd: helixrs::Currency = "USD".parse().expect("usd");
    let coupon = AnyCoupon::Fixed(FixedRateCoupon {
        accrual_start: d(2026, 10, 7),
        accrual_end: d(2027, 10, 7),
        payment_date: d(2027, 10, 7),
        notional: 1_000_000.0,
        fixed_rate: 1.0,
        day_count: DayCountFraction::Act365Fixed,
        accrual: 1.0,
        payment_ordinal: helixrs::dates::ordinal(d(2027, 10, 7)),
        currency: krw,
    });
    let fixed = Leg::new(vec![coupon], Direction::Receive);
    let floating = Leg::new(Vec::new(), Direction::Pay);
    let swap = helixrs::VanillaSwap::new(
        fixed,
        floating,
        krw,
        "KRW-CD-3M",
        CollateralSpec::Currency(krw),
    )
    .settled_in(usd, key, vec![how], Vec::new())?;
    Ok(AnyInstrument::Vanilla(swap))
}

#[test]
fn an_agreed_rate_is_not_a_fixing() {
    let how = Conversion::Agreed(1_385.0);
    let swap = one_krw_coupon_converting(how).expect("settles");
    let df_usd = flat_discount(d(2026, 10, 6), 0.042)
        .view::<f64>()
        .discount(d(2027, 10, 7))
        .expect("df");
    let expected = 1_000_000.0 / 1_385.0 * df_usd;
    // Whatever the spot, and whatever is printed on any date.
    for (spot, printed) in [(1_300.0, 1_250.0), (1_500.0, 1_600.0)] {
        let market = nds_market(
            "KRW",
            "KRW-CD-3M",
            spot,
            &[("FX-USDKRW", d(2026, 10, 1), printed)],
        );
        let value = swap.npv(&market).expect("prices");
        assert!((value - expected).abs() < 1e-9, "{value} vs {expected}");
    }
    assert!(
        swap.fixings_needed(d(2027, 10, 6))
            .iter()
            .all(|(index, _)| index != "FX-USDKRW")
    );
}

#[test]
fn a_value_date_before_payment_reads_the_forward_there() {
    // Fixing 1 October 2027 for value 5 October, paid four business days
    // later on 7 October... read at the forward for 5 October.
    let (fixing, value_date, pays) = (d(2027, 10, 1), d(2027, 10, 5), d(2027, 10, 7));
    let swap = one_krw_coupon_converting(Conversion::Fixing {
        fixing,
        value: value_date,
    })
    .expect("settles");
    let market = nds_market("KRW", "KRW-CD-3M", 1_385.0, &[]);
    let value = swap.npv(&market).expect("prices");
    let usd = flat_discount(d(2026, 10, 6), 0.042);
    let krw = flat_discount(d(2026, 10, 6), 0.031);
    let (usd, krw) = (usd.view::<f64>(), krw.view::<f64>());
    let df = |c: &dyn YieldCurve<f64>, t| c.discount(t).expect("df");
    let today = today_usd_krw(&market);
    let expected =
        1_000_000.0 * df(&krw, value_date) / (today * df(&usd, value_date)) * df(&usd, pays);
    assert!((value - expected).abs() < 1e-9, "{value} vs {expected}");
    let at_payment = 1_000_000.0 * df(&krw, pays) / today;
    assert!(
        (value - at_payment).abs() > 1e-6,
        "the payment-date forward is not read"
    );
}

#[test]
fn a_mismatched_conversion_schedule_is_refused() {
    use helixrs::cashflows::legs::NonDeliverableError;
    let late_value = one_krw_coupon_converting(Conversion::Fixing {
        fixing: d(2027, 10, 5),
        value: d(2027, 10, 4),
    });
    assert!(matches!(
        late_value,
        Err(NonDeliverableError::ValueBeforeFixing { payment: 0, .. })
    ));
    let after = one_krw_coupon_converting(Conversion::Fixing {
        fixing: d(2027, 10, 8),
        value: d(2027, 10, 8),
    });
    assert!(matches!(
        after,
        Err(NonDeliverableError::FixingAfterPayment { payment: 0, .. })
    ));
    let negative = one_krw_coupon_converting(Conversion::Agreed(0.0));
    assert!(matches!(
        negative,
        Err(NonDeliverableError::NonPositiveAgreedRate { payment: 0, .. })
    ));
}

#[test]
fn an_unfixed_coupon_converts_at_the_forward() {
    let market = nds_market("KRW", "KRW-CD-3M", 1_385.0, &[]);
    let value = one_krw_coupon(d(2027, 10, 5)).npv(&market).expect("prices");
    let df_krw = flat_discount(d(2026, 10, 6), 0.031)
        .view::<f64>()
        .discount(d(2027, 10, 7))
        .expect("df");
    let expected = 1_000_000.0 * df_krw / today_usd_krw(&market);
    assert!((value - expected).abs() < 1e-9, "{value} vs {expected}");
}

/// Today's USD/KRW rate on `market`: the quote, settling on its spot date,
/// carried back through the dollar curve and the KRW curve under dollars.
fn today_usd_krw(market: &MarketContext) -> f64 {
    let usd: helixrs::Currency = "USD".parse().expect("usd");
    let krw: helixrs::Currency = "KRW".parse().expect("krw");
    market
        .fx_rate_today(CurrencyPair::new(usd, krw), usd, usd)
        .expect("today")
}

#[test]
fn a_printed_fixing_replaces_the_forward() {
    // A fixing already behind the valuation date, printed at 1,400.
    let fixing = d(2026, 10, 1);
    let expected_df = flat_discount(d(2026, 10, 6), 0.042)
        .view::<f64>()
        .discount(d(2027, 10, 7))
        .expect("df");
    for spot in [1_300.0, 1_500.0] {
        let market = nds_market("KRW", "KRW-CD-3M", spot, &[("FX-USDKRW", fixing, 1_400.0)]);
        let value = one_krw_coupon(fixing).npv(&market).expect("prices");
        let expected = 1_000_000.0 / 1_400.0 * expected_df;
        assert!((value - expected).abs() < 1e-9, "{value} vs {expected}");
    }
}

#[test]
fn an_inr_nds_at_par_is_worth_nothing() {
    let market = nds_market("INR", "INR-MIBOR", 88.25, &[]);
    let swap = draft("INR-MIBOR-NDS", months(24), 1.0e9, 0.06, false);
    let par = swap.par_rate(&market).expect("a par rate");
    let at_par = swap.restruck_at_rate(par).expect("restrikes");
    let value = at_par.npv(&market).expect("prices");
    assert!(value.abs() < 1e-6 * 1.0e9 / 88.25, "{value} at par {par}");
}

#[test]
fn a_brl_nds_at_par_is_worth_nothing() {
    let market = nds_market("BRL", "BRL-CDI", 5.40, &[]);
    let swap = draft("BRL-CDI-NDS", months(24), 1.0e8, 0.14, false);
    let par = swap.par_rate(&market).expect("a par rate");
    let value = swap
        .restruck_at_rate(par)
        .expect("restrikes")
        .npv(&market)
        .expect("prices");
    assert!(value.abs() < 1e-6, "{value} at par {par}");
}

#[test]
fn fixings_needed_name_both_kinds() {
    let swap = draft("KRW-CD-NDS", months(12), 1.0e9, 0.028, false);
    // On 6 January the first payment (7 January) is still to come and its
    // FX fixing (5 January) has passed.
    let needed = swap.fixings_needed(d(2027, 1, 6));
    assert!(
        needed.contains(&("FX-USDKRW".to_owned(), d(2027, 1, 5))),
        "{needed:?}"
    );
    assert!(
        needed.iter().any(|(index, _)| index == "KRW-CD-3M"),
        "{needed:?}"
    );
    let mut sorted = needed.clone();
    sorted.dedup();
    assert_eq!(sorted.len(), needed.len());
}

#[test]
fn an_nds_table_converts_its_rows() {
    let market = nds_market("KRW", "KRW-CD-3M", 1_385.0, &[]);
    let swap = draft("KRW-CD-NDS", months(12), 1.0e9, 0.028, true);
    let table = swap.cashflow_records(&market).expect("a converted table");
    let currency = table["currency"].text().expect("text");
    let settlement = table["settlement_currency"].text().expect("text");
    let fixings = table["fx_fixing_date"].dates().expect("dates");
    assert!(currency.iter().all(|c| c == "KRW"));
    assert!(settlement.iter().all(|c| c == "USD"));
    assert!(fixings.iter().all(Option::is_some));
    let pv: f64 = table["pv"].numbers().expect("numbers").iter().sum();
    let npv = swap.npv(&market).expect("prices");
    assert!((pv - npv).abs() < 1e-6, "{pv} vs {npv}");
}

#[test]
fn an_nds_values_identically_in_every_mode_and_its_spot_delta_matches_a_bump() {
    use helixrs::qad::FirstOrderForward;
    use helixrs::{Priceable, PricingRiskFactors};
    let AnyInstrument::Vanilla(swap) = draft("KRW-CD-NDS", months(24), 1.0e9, 0.028, true) else {
        panic!("a vanilla NDS");
    };
    let factors = swap.risk_factors().expect("declares");
    let value_at = |spot: f64| -> f64 {
        let m = nds_market("KRW", "KRW-CD-3M", spot, &[]);
        let lifted = m.lift::<f64>();
        swap.npv(
            &m.view(&lifted)
                .expect("layout")
                .resolve(&factors)
                .expect("resolves"),
        )
        .expect("prices")
    };
    let m = nds_market("KRW", "KRW-CD-3M", 1_385.0, &[]);
    let lifted = m.lift::<FirstOrderForward<f64>>();
    let forward: FirstOrderForward<f64> = swap
        .npv(
            &m.view(&lifted)
                .expect("layout")
                .resolve(&factors)
                .expect("resolves"),
        )
        .expect("prices");
    assert_eq!(forward.value(), value_at(1_385.0));
    let h = 0.01;
    let bumped = (value_at(1_385.0 + h) - value_at(1_385.0 - h)) / (2.0 * h);
    // Every unfixed payment is amount·DF/spot, so the spot delta is −npv/spot.
    let analytic = -value_at(1_385.0) / 1_385.0;
    assert!(
        (bumped - analytic).abs() < 1e-6 * analytic.abs().max(1.0),
        "{bumped} vs {analytic}"
    );
}

/// Every NDS payment converts for value on its payment date — the fixing is
/// the payment stepped back the lag on the fixing calendar, and the value
/// date that fixing stepped forward again — save where the payment falls on
/// a day the fixing calendar is closed. Those payments are the only ones
/// value-date forecasting reads at another date; they are listed here, by
/// row, tenor and payment, so a convention change that moves one shows.
#[test]
fn nds_value_dates_are_payment_dates_bar_closed_fixing_days() {
    let mut moved = Vec::new();
    let mut checked = 0;
    for (group, _, code) in helixrs::statics::templates::registry::codes() {
        if group != "nds" {
            continue;
        }
        for tenor in [months(12), months(24), months(60), months(120)] {
            let Ok(swap) =
                lookup(code)
                    .expect("registered")
                    .nds(d(2026, 10, 6), tenor, 1.0, 0.01, false)
            else {
                continue;
            };
            for leg in swap.legs().expect("a swap has legs") {
                let nd = leg.non_deliverable().expect("settles");
                for (pays, how) in leg.payment_dates().into_iter().zip(&nd.conversions) {
                    let Conversion::Fixing { value, .. } = *how else {
                        panic!("{code}: an NDS converts at fixings")
                    };
                    checked += 1;
                    if value != pays {
                        moved.push(format!("{code} {tenor:?} pays {pays} value {value}"));
                    }
                }
            }
        }
    }
    // Eleven rows at four tenors, both legs: hundreds of payments.
    assert!(checked > 400, "only {checked} payments checked");
    moved.sort();
    moved.dedup();
    assert!(
        moved.is_empty(),
        "{} payments value off their date",
        moved.len()
    );
}

/// A receive-oriented KRW leg of one coupon between its two exchanges,
/// settling in USD with a distinct conversion for each payment.
fn exchanging_krw_leg() -> helixrs::cashflows::legs::Leg {
    use helixrs::cashflows::coupons::{Direction, FixedRateCoupon};
    use helixrs::cashflows::legs::{Leg, NonDeliverable};
    let krw: helixrs::Currency = "KRW".parse().expect("krw");
    let usd: helixrs::Currency = "USD".parse().expect("usd");
    let (start, end) = (d(2026, 10, 7), d(2027, 10, 7));
    let coupon = AnyCoupon::Fixed(FixedRateCoupon {
        accrual_start: start,
        accrual_end: end,
        payment_date: end,
        notional: 1_000_000.0,
        fixed_rate: 0.03,
        day_count: DayCountFraction::Act365Fixed,
        accrual: 1.0,
        payment_ordinal: helixrs::dates::ordinal(end),
        currency: krw,
    });
    let fixing = Conversion::Fixing {
        fixing: d(2027, 10, 5),
        value: end,
    };
    Leg::new(vec![coupon], Direction::Receive)
        .with_exchanges(Some((start, -1_000_000.0)), Some((end, 1_000_000.0)))
        .expect("deliverable")
        .with_non_deliverable(NonDeliverable {
            settlement: usd,
            fx_index: "FX-USDKRW".into(),
            conversions: vec![Conversion::Agreed(1_385.0), fixing, fixing],
        })
        .expect("settles")
}

#[test]
fn taking_exchanges_out_takes_their_conversions_with_them() {
    let leg = exchanging_krw_leg();
    let all = leg.non_deliverable().expect("nd").conversions.clone();
    let end_only = leg.clone().without_initial_exchange();
    assert_eq!(end_only.payment_dates().len(), 2);
    assert_eq!(
        end_only.non_deliverable().expect("nd").conversions,
        all[1..].to_vec()
    );
    let coupons_only = leg.without_exchanges();
    assert_eq!(coupons_only.payment_dates().len(), 1);
    assert_eq!(
        coupons_only.non_deliverable().expect("nd").conversions,
        all[1..2].to_vec()
    );
}

#[test]
fn an_exchange_cannot_be_added_to_a_settled_leg() {
    use helixrs::cashflows::legs::NonDeliverableError;
    let settled = exchanging_krw_leg().without_exchanges();
    assert_eq!(
        settled
            .clone()
            .with_exchanges(None, Some((d(2027, 10, 7), 1.0)))
            .err(),
        Some(NonDeliverableError::UnconvertedExchange)
    );
    // Nor does a cross-currency leg add its own around one.
    let krw: helixrs::Currency = "KRW".parse().expect("krw");
    let side = helixrs::CrossCurrencyLeg::new(
        settled.clone(),
        krw,
        CollateralSpec::Currency(krw),
        None,
        1_000_000.0,
        0.0,
    );
    assert_eq!(side.coupons, settled);
}

#[test]
fn the_initial_exchange_is_the_first_on_a_short_notional() {
    use helixrs::cashflows::coupons::{Direction, FixedRateCoupon};
    use helixrs::cashflows::legs::Leg;
    let krw: helixrs::Currency = "KRW".parse().expect("krw");
    let (start, end) = (d(2026, 10, 7), d(2027, 10, 7));
    let coupon = AnyCoupon::Fixed(FixedRateCoupon {
        accrual_start: start,
        accrual_end: end,
        payment_date: end,
        notional: -1_000_000.0,
        fixed_rate: 0.03,
        day_count: DayCountFraction::Act365Fixed,
        accrual: 1.0,
        payment_ordinal: helixrs::dates::ordinal(end),
        currency: krw,
    });
    let short = Leg::new(vec![coupon], Direction::Receive)
        .with_exchanges(Some((start, 1_000_000.0)), Some((end, -1_000_000.0)))
        .expect("deliverable")
        .without_initial_exchange();
    assert_eq!(short.exchanges(), vec![(end, -1_000_000.0)]);
}

#[test]
fn a_fixing_printed_on_the_reversed_key_is_turned() {
    // The same coupon on FX-KRWUSD, printing USD per KRW, is worth what it
    // is on FX-USDKRW printing KRW per USD, near its unprinted forward.
    let how = Conversion::Fixing {
        fixing: d(2026, 10, 1),
        value: d(2027, 10, 7),
    };
    let usdkrw = one_krw_coupon_on("FX-USDKRW", how).expect("settles");
    let krwusd = one_krw_coupon_on("FX-KRWUSD", how).expect("settles");
    let forward = one_krw_coupon(d(2027, 10, 5))
        .npv(&nds_market("KRW", "KRW-CD-3M", 1_385.0, &[]))
        .expect("prices");
    let printed =
        |key, rate| nds_market("KRW", "KRW-CD-3M", 1_385.0, &[(key, d(2026, 10, 1), rate)]);
    let on_usdkrw = usdkrw.npv(&printed("FX-USDKRW", 1_400.0)).expect("prices");
    let on_krwusd = krwusd
        .npv(&printed("FX-KRWUSD", 1.0 / 1_400.0))
        .expect("prices");
    assert!(
        (on_krwusd - on_usdkrw).abs() < 1e-6,
        "{on_krwusd} vs {on_usdkrw}"
    );
    assert!((on_usdkrw - forward).abs() < 0.05 * forward.abs());
}
