//! Every EMTA NDF market's template, pinned, and an NDF drafted from it.
//!
//! One template per currency with an EMTA NDF
//! template, carrying its rate option, fixing lag, valuation and settlement
//! calendars and template date, cited beside its row in
//! `statics/templates/ndf.rs`. `AnyTemplate::ndf` drafts the
//! cash-settled `FxForward` those terms describe.

use crate::common::d;
use jiff::civil::Date;

use helixrs::instruments::fx::Settlement;
use helixrs::products::NdfError;
use helixrs::statics::templates::AnyTemplate;
use helixrs::statics::templates::ndf::NdfTemplate;
use helixrs::statics::templates::registry::{codes, lookup};
use helixrs::statics::time::period::{Period, PeriodUnit};
use helixrs::{
    CollateralSpec, CurrencyPair, Curve, DayCountFraction, FxForward, FxRates, MarketContext,
    PiecewiseDiscount, Priceable, PricingRiskFactors,
};

fn months(n: i32) -> Period {
    Period::new(n, PeriodUnit::Month)
}

/// `(code, rate option, fixing lag, valuation calendar, settlement calendar,
/// template date)` — one row of the convention table.
type Row = (
    &'static str,
    &'static str,
    u32,
    &'static str,
    &'static str,
    (i32, u32, u32),
);

const TABLE: [Row; 32] = [
    ("AOA-USD-NDF", "AOA1", 2, "AOLU", "USNY", (2020, 3, 16)),
    (
        "ARS-USD-NDF",
        "ARS05",
        2,
        "ARBA,USNY",
        "USNY",
        (2019, 10, 7),
    ),
    ("AZN-USD-NDF", "AZN01", 2, "AZBA", "USNY", (2025, 1, 2)),
    ("BRL-USD-NDF", "BRL09", 2, "BRBD", "USNY", (2021, 12, 3)),
    (
        "CLP-USD-NDF",
        "CLP10",
        2,
        "CLSA,USNY",
        "USNY",
        (2021, 12, 3),
    ),
    ("CNY-USD-NDF", "CNY01", 2, "CNSH.IB", "USNY", (2006, 5, 17)),
    (
        "COP-USD-NDF",
        "COP02",
        2,
        "COBO,USNY",
        "USNY",
        (2021, 12, 3),
    ),
    ("CRC-USD-NDF", "CRC01", 2, "CRSJ", "USNY", (2025, 1, 2)),
    ("DOP-USD-NDF", "DOP01", 2, "DOSD", "USNY", (2025, 1, 2)),
    ("DZD-USD-NDF", "DZD01", 2, "DZAL", "USNY", (2025, 1, 2)),
    ("EGP-USD-NDF", "EGP01", 2, "EGCA.NDF", "USNY", (2018, 1, 1)),
    ("GHS-USD-NDF", "GHS04", 2, "GHAC", "USNY", (2020, 5, 1)),
    ("IDR-USD-NDF", "IDR04", 2, "IDJA", "USNY", (2014, 3, 28)),
    ("INR-USD-NDF", "INR01", 2, "INMU", "USNY", (2018, 7, 10)),
    ("KES-USD-NDF", "KES03", 2, "KENA", "USNY", (2020, 5, 1)),
    ("KRW-USD-NDF", "KRW02", 2, "KRSE", "USNY", (2006, 5, 17)),
    ("KZT-USD-NDF", "KZT01", 1, "KZAL", "USNY", (2020, 3, 16)),
    ("MAD-USD-NDF", "MAD01", 2, "MARA", "USNY", (2025, 1, 2)),
    ("MYR-USD-NDF", "MYR04", 2, "MYKL", "USNY", (2016, 7, 18)),
    ("MZN-USD-NDF", "MZN01", 2, "MZMA", "USNY", (2025, 1, 2)),
    ("NGN-USD-NDF", "NGN03", 2, "NGLA", "USNY", (2017, 10, 13)),
    (
        "PEN-USD-NDF",
        "PEN05",
        2,
        "PELI,USNY",
        "USNY",
        (2021, 12, 3),
    ),
    ("PHP-USD-NDF", "PHP06", 1, "PHMA", "USNY", (2018, 4, 1)),
    ("RUB-USD-NDF", "WMR03", 2, "GBLO.WMR", "USNY", (2024, 9, 30)),
    ("TWD-USD-NDF", "TWD03", 2, "TWTA", "USNY", (2006, 5, 17)),
    ("UAH-USD-NDF", "UAH04", 2, "UAKI", "USNY", (2018, 11, 21)),
    ("UGX-USD-NDF", "UGX01", 2, "UGKA", "USNY", (2020, 3, 16)),
    (
        "UYU-USD-NDF",
        "UYU01",
        2,
        "UYMO,USNY",
        "USNY",
        (2020, 3, 16),
    ),
    ("UZS-USD-NDF", "UZS01", 1, "UZTA", "USNY", (2023, 6, 30)),
    ("VND-USD-NDF", "VND02", 2, "VNHA", "USNY", (2025, 1, 2)),
    ("XOF-EUR-NDF", "XOF01", 2, "SNDA", "EUTA", (2025, 1, 2)),
    ("ZMW-USD-NDF", "ZMW02", 2, "ZMLU", "USNY", (2020, 5, 1)),
];

const SURVEYS: [(&str, &str); 7] = [
    ("CNY-USD-NDF", "CNY02"),
    ("INR-USD-NDF", "INR02"),
    ("IDR-USD-NDF", "IDR02"),
    ("KRW-USD-NDF", "KRW04"),
    ("MYR-USD-NDF", "MYR02"),
    ("PHP-USD-NDF", "PHP05"),
    ("TWD-USD-NDF", "TWD04"),
];

fn template(code: &str) -> NdfTemplate {
    match lookup(code) {
        Some(AnyTemplate::Ndf(t)) => t,
        _ => panic!("{code} is not a registered NDF template"),
    }
}

// --- the table ------------------------------------------------------------------

#[test]
fn the_table_is_pinned() {
    for (code, rate_option, fixing_lag, valuation, settlement, (y, m, day)) in TABLE {
        let t = template(code);
        assert_eq!(t.name, code);
        assert_eq!(t.rate_option, rate_option, "{code}");
        assert_eq!(t.fixing_lag, fixing_lag, "{code}");
        assert_eq!(t.valuation_centers, valuation, "{code}");
        assert_eq!(t.settlement_centers, settlement, "{code}");
        assert_eq!(t.template_date, d(y, m, day), "{code}");
        assert_eq!(t.spot_lag, Period::new(2, PeriodUnit::Day), "{code}");
        assert_eq!(
            (t.max_postponement_days, t.deferral_days, t.cumulative_days),
            (14, 14, 14),
            "{code}"
        );
        let reference = &code[..3];
        assert_eq!(t.reference_ccy.code(), reference, "{code}");
        assert_eq!(t.settlement_ccy.code(), &code[4..7], "{code}");
        // Each calendar the row names resolves.
        let _ = (
            t.valuation_calendar(),
            t.settlement_calendar(),
            t.joint_calendar(),
        );
    }
}

#[test]
fn the_latest_settlement_after_a_moved_fixing_follows_each_template() {
    for (code, ..) in TABLE {
        let expected = match code {
            "KZT-USD-NDF" | "RUB-USD-NDF" | "UZS-USD-NDF" => 1,
            "UAH-USD-NDF" | "AZN-USD-NDF" => 0,
            _ => 2,
        };
        assert_eq!(template(code).settle_after_moved_fixing, expected, "{code}");
    }
}

#[test]
fn the_family_is_enumerated() {
    let ndf: Vec<&str> = codes()
        .into_iter()
        .filter(|(group, _, _)| *group == "ndf")
        .map(|(_, _, code)| code)
        .collect();
    // The 32 rows against USD (and XOF/EUR), and the nine cross-currency rows.
    let mut expected: Vec<&str> = TABLE.iter().map(|row| row.0).collect();
    expected.extend([
        "BRL-EUR-NDF",
        "CLP-EUR-NDF",
        "CNY-EUR-NDF",
        "COP-EUR-NDF",
        "INR-EUR-NDF",
        "INR-GBP-NDF",
        "KRW-EUR-NDF",
        "KRW-JPY-NDF",
        "TWD-EUR-NDF",
    ]);
    assert_eq!(expected.len(), 41);
    let mut found = ndf.clone();
    expected.sort_unstable();
    found.sort_unstable();
    assert_eq!(found, expected);
    // No template outside the group is an NDF, and none inside is anything else.
    for (group, _, code) in codes() {
        let is_ndf = matches!(lookup(code), Some(AnyTemplate::Ndf(_)));
        assert_eq!(is_ndf, group == "ndf", "{code}");
    }
}

#[test]
fn the_survey_fallback_is_asian_only() {
    for (code, ..) in TABLE {
        let expected = SURVEYS
            .iter()
            .find(|(c, _)| *c == code)
            .map(|(_, survey)| *survey);
        assert_eq!(template(code).survey_rate_option, expected, "{code}");
    }
}

// --- the fixing date ------------------------------------------------------------

#[test]
fn brl_fixes_on_a_new_york_holiday() {
    // Wednesday 11 November 2026 is Veterans Day in New York and a Brazilian
    // business day; the 2021 template leaves such a scheduled date unadjusted.
    assert_eq!(
        template("BRL-USD-NDF").fixing_date(d(2026, 11, 13)),
        d(2026, 11, 11)
    );
}

#[test]
fn egp_never_fixes_on_a_sunday() {
    // Monday 16 November counts back one; Friday 13 to Sunday 15 are skipped,
    // where a Friday/Saturday Cairo calendar would have fixed on Sunday 15th.
    assert_eq!(
        template("EGP-USD-NDF").fixing_date(d(2026, 11, 17)),
        d(2026, 11, 12)
    );
}

#[test]
fn php_fixes_one_day_before_settlement() {
    assert_eq!(
        template("PHP-USD-NDF").fixing_date(d(2026, 11, 9)),
        d(2026, 11, 6)
    );
}

// --- drafting -------------------------------------------------------------------

fn draft(
    code: &str,
    trade: Date,
    tenor: Period,
    notional: f64,
    rate: f64,
    short: bool,
) -> FxForward {
    let t = lookup(code).expect("registered");
    t.ndf(trade, tenor, notional, rate, short).expect("drafts")
}

fn cash_terms(forward: &FxForward) -> (&str, Date, &str) {
    match &forward.settlement {
        Settlement::Cash {
            index,
            fixing_date,
            settle,
        } => {
            let helixrs::instruments::fx::FixingSource::Single(key) = index else {
                panic!("a USD row fixes on one series, got {index}")
            };
            (key.as_str(), *fixing_date, settle.code())
        }
        other => panic!("a drafted NDF is cash-settled, got {other:?}"),
    }
}

#[test]
fn a_krw_3m_ndf() {
    let f = draft(
        "KRW-USD-NDF",
        d(2026, 10, 6),
        months(3),
        10_000_000.0,
        1_385.50,
        false,
    );
    // Spot is two Seoul and New York business days on.
    assert_eq!(
        template("KRW-USD-NDF").spot_date(d(2026, 10, 6)),
        d(2026, 10, 8)
    );
    assert_eq!(f.value_date, d(2027, 1, 8));
    assert_eq!(cash_terms(&f), ("FX-USDKRW", d(2027, 1, 6), "USD"));
    assert_eq!(f.base.code(), "USD");
    assert_eq!(f.quote.code(), "KRW");
    assert!((f.base_amount - 10_000_000.0).abs() < 1e-9);
}

#[test]
fn an_egp_ndf_takes_cairos_weekend_and_new_yorks_holidays() {
    let f = draft(
        "EGP-USD-NDF",
        d(2026, 10, 6),
        months(1),
        1_000_000.0,
        50.0,
        false,
    );
    // 8 October a Cairo holiday, 9-11 October outside Monday-Thursday, 12
    // October Columbus Day in New York.
    assert_eq!(
        template("EGP-USD-NDF").spot_date(d(2026, 10, 6)),
        d(2026, 10, 13)
    );
    assert_eq!(f.value_date, d(2026, 11, 16));
    assert_eq!(cash_terms(&f), ("FX-USDEGP", d(2026, 11, 11), "USD"));
}

#[test]
fn xof_settles_in_euro_on_target_days() {
    let f = draft(
        "XOF-EUR-NDF",
        d(2026, 10, 6),
        months(6),
        1_000_000.0,
        655.957,
        true,
    );
    assert_eq!(f.base.code(), "EUR");
    assert!(f.base_amount < 0.0, "short sells the settlement currency");
    assert_eq!(f.value_date, d(2027, 4, 8));
    assert_eq!(cash_terms(&f), ("FX-EURXOF", d(2027, 4, 6), "EUR"));
}

/// A flat continuously-compounded curve referenced at `valuation`.
fn flat(valuation: Date, z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2033, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation, date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation, &pillars).expect("flat"))
}

fn npv(product: &FxForward, market: &MarketContext) -> f64 {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    product.npv(&resolved).expect("prices")
}

#[test]
fn a_drafted_ndf_prices_as_the_same_ndf_built_by_hand() {
    let usd: helixrs::Currency = "USD".parse().expect("a currency");
    let inr: helixrs::Currency = "INR".parse().expect("a currency");
    let valuation = d(2026, 10, 6);
    let market = MarketContext::new(valuation)
        .with_discount(
            CollateralSpec::Currency(usd),
            std::sync::Arc::new(flat(valuation, 0.042)),
        )
        .with_discount(
            CollateralSpec::under_csa(inr, usd),
            std::sync::Arc::new(flat(valuation, 0.064)),
        )
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(usd, inr), 88.25)]).expect("quotes"),
        );
    let drafted = draft(
        "INR-USD-NDF",
        valuation,
        months(3),
        5_000_000.0,
        88.90,
        false,
    );
    let (index, fixing, _) = cash_terms(&drafted);
    let by_hand = FxForward::new(usd, inr, 5_000_000.0, 88.90, drafted.value_date)
        .cash_settled(index, fixing, usd)
        .expect("USD is in the pair");
    let (a, b) = (npv(&drafted, &market), npv(&by_hand, &market));
    assert!(a.abs() > 1.0, "a non-trivial value: {a}");
    assert!((a - b).abs() < 1e-9, "{a} vs {b}");
}

/// A won NDF never pays won: its won leg discounts on the offshore curve
/// dollar NDF outrights mark, `KRW-CSA-USD`, not on the onshore KOFR curve —
/// and a market holding only the onshore curve is refused naming the key.
#[test]
fn an_ndf_reads_the_offshore_curve_its_recipe_marks() {
    let usd: helixrs::Currency = "USD".parse().expect("a currency");
    let krw: helixrs::Currency = "KRW".parse().expect("a currency");
    let valuation = d(2026, 10, 6);
    let onshore = MarketContext::new(valuation)
        .with_discount(
            CollateralSpec::Currency(usd),
            std::sync::Arc::new(flat(valuation, 0.042)),
        )
        .with_discount(
            CollateralSpec::Currency(krw),
            std::sync::Arc::new(flat(valuation, 0.026)),
        )
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(usd, krw), 1_390.0)]).expect("quotes"),
        );
    let drafted = draft(
        "KRW-USD-NDF",
        valuation,
        months(6),
        1_000_000.0,
        1_380.0,
        false,
    );
    let lifted = onshore.lift::<f64>();
    let view = onshore.view(&lifted).expect("layout");
    let refused = view
        .resolve(&drafted.risk_factors().expect("declares"))
        .expect_err("no offshore curve");
    assert!(refused.to_string().contains("KRW-CSA-USD"), "{refused}");
    let at = |offshore: f64| {
        let m = onshore.clone().with_discount(
            CollateralSpec::under_csa(krw, usd),
            std::sync::Arc::new(flat(valuation, offshore)),
        );
        npv(&drafted, &m)
    };
    // The onshore rate moves nothing; the offshore one is the forward.
    let (same, apart) = (at(0.026), at(0.018));
    assert!((same - apart).abs() > 1.0, "{same} vs {apart}");
    let bumped_onshore = onshore
        .clone()
        .with_discount(
            CollateralSpec::Currency(krw),
            std::sync::Arc::new(flat(valuation, 0.010)),
        )
        .with_discount(
            CollateralSpec::under_csa(krw, usd),
            std::sync::Arc::new(flat(valuation, 0.018)),
        );
    assert_eq!(npv(&drafted, &bumped_onshore).to_bits(), apart.to_bits());
}

#[test]
fn a_non_ndf_template_is_refused() {
    let t = lookup("USD-SOFR-OIS").expect("registered");
    let err = t
        .ndf(d(2026, 10, 6), months(3), 1.0, 1.0, false)
        .expect_err("an OIS template drafts no NDF");
    assert_eq!(err, NdfError::NotNdf { family: "OIS" });
    let text = err.to_string();
    assert!(text.contains("OIS") && text.contains("NDF"), "{text}");
}

#[test]
fn a_fixing_on_or_before_the_trade_date_is_refused() {
    // A zero tenor settles at spot; a two-day fixing lag puts the fixing on
    // the trade date.
    let t = lookup("KRW-USD-NDF").expect("registered");
    let err = t
        .ndf(
            d(2026, 10, 6),
            Period::new(0, PeriodUnit::Day),
            1.0,
            1.0,
            false,
        )
        .expect_err("the fixing is not after the trade");
    match err {
        NdfError::FixingNotAfterTrade {
            code, fixing_date, ..
        } => {
            assert_eq!(code, "KRW-USD-NDF");
            assert!(fixing_date <= d(2026, 10, 6));
        }
        other => panic!("expected the fixing refusal, got {other:?}"),
    }
}

/// A won NDF pays dollars, so it values in dollars: the net at the parity
/// forward discounted on the dollar curve, with no conversion through spot.
#[test]
fn a_krw_ndf_values_in_the_dollars_it_settles_in() {
    use helixrs::instruments::Product;
    let usd: helixrs::Currency = "USD".parse().expect("a currency");
    let krw: helixrs::Currency = "KRW".parse().expect("a currency");
    let valuation = d(2026, 10, 6);
    let (z_usd, z_krw, spot) = (0.042, 0.018, 1_390.0);
    let market = MarketContext::new(valuation)
        .with_discount(
            CollateralSpec::Currency(usd),
            std::sync::Arc::new(flat(valuation, z_usd)),
        )
        .with_discount(
            CollateralSpec::under_csa(krw, usd),
            std::sync::Arc::new(flat(valuation, z_krw)),
        )
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(usd, krw), spot)]).expect("quotes"),
        );
    let drafted = draft(
        "KRW-USD-NDF",
        valuation,
        months(6),
        1_000_000.0,
        1_380.0,
        false,
    );
    assert_eq!(drafted.currency(), usd);
    let t = DayCountFraction::Act365Fixed.year_fraction(valuation, drafted.value_date);
    let (df_usd, df_krw) = ((-z_usd * t).exp(), (-z_krw * t).exp());
    // The quote settles on its spot date; today's rate carries it back
    // through both curves, and the forward carries today's rate out.
    let settle = market
        .fx_settlement(CurrencyPair::new(usd, krw))
        .expect("dated");
    let ts = DayCountFraction::Act365Fixed.year_fraction(valuation, settle);
    let today = spot * (-z_krw * ts).exp() / (-z_usd * ts).exp();
    let forward = today * df_usd / df_krw;
    let expected = (drafted.quote_amount / forward + drafted.base_amount) * df_usd;
    let value = npv(&drafted, &market);
    assert!(
        (value - expected).abs() <= 1e-9 * drafted.base_amount.abs(),
        "{value} vs {expected}"
    ); // A book reporting in dollars reads the same number: no round trip
    // through the won.
    let book = helixrs::Book::new()
        .add("NDF", helixrs::AnyInstrument::FxForward(drafted), 1.0)
        .reporting_in(usd);
    let total = book.npv_on(&market).expect("values");
    assert!(
        (total - value).abs() <= 1e-10 * value.abs(),
        "{total} vs {value}"
    );
}
