//! Each registered OIS template carries its market's spot lag, payment lag and
//! end-of-month rule, and a swap drafted from it
//! pays on the market's dates. The values are the ones the table in
//! `statics/templates/irs.rs` cites to their sources.

use crate::common::d;
use jiff::civil::Date;

use helixrs::statics::calendars::center;
use helixrs::statics::indices::{AnyIndex, registry as indices};
use helixrs::statics::templates::{AnyTemplate, registry};
use helixrs::{
    AccrualCompounding, AnyInstrument, BusinessDayConvention, Calendar, CollateralSpec, CurveId,
    DayCountFraction, Frequency, Locator, MarketContext, Period, QuoteSheet, Side, Termination,
    template,
};

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

const TRADE: (i32, u32, u32) = (2026, 10, 5);

/// `(template, spot lag, payment lag, end-of-month)` for every registered OIS,
/// the averaged Fed Funds template among them.
const TABLE: [(&str, i64, i64, bool); 23] = [
    ("USD-SOFR-OIS", 2, 2, false),
    ("EUR-ESTR-OIS", 2, 1, false),
    ("GBP-SONIA-OIS", 0, 0, false),
    ("JPY-TONA-OIS", 2, 2, true),
    ("CHF-SARON-OIS", 2, 2, false),
    ("CAD-CORRA-OIS", 0, 1, false),
    ("AUD-AONIA-OIS", 1, 2, true),
    ("NZD-NZIONA-OIS", 2, 2, false),
    ("NOK-NOWA-OIS", 2, 2, false),
    ("SEK-SWESTR-OIS", 2, 1, false),
    ("ILS-SHIR-OIS", 2, 2, true),
    ("USD-EFFR-OIS", 2, 2, true),
    ("USD-EFFR-AVERAGED-OIS", 2, 2, true),
    ("ZAR-ZARONIA-OIS", 0, 1, true),
    ("MXN-F-TIIE-OIS", 2, 2, false),
    ("INR-MIBOR-OIS", 1, 0, false),
    ("TRY-TLREF-OIS", 1, 0, true),
    ("HKD-HONIA-OIS", 0, 2, false),
    ("SGD-SORA-OIS", 2, 2, false),
    ("DKK-DESTR-OIS", 2, 2, false),
    ("THB-THOR-OIS", 2, 2, false),
    ("KRW-KOFR-OIS", 1, 2, true),
    ("PLN-POLSTR-OIS", 2, 1, false),
];

/// `(template, index, day count, calendar, publication lag, frequency)` for the
/// six overnight markets registered with their own indices: each template's
/// fixed leg is on its index's day count, and both legs pay at the frequency.
const NEW_MARKETS: [(&str, &str, DayCountFraction, &str, u16, Frequency); 6] = [
    (
        "HKD-HONIA-OIS",
        "HKD-HONIA",
        DayCountFraction::Act365Fixed,
        "HKHK",
        0,
        Frequency::Quarterly,
    ),
    (
        "SGD-SORA-OIS",
        "SGD-SORA",
        DayCountFraction::Act365Fixed,
        "SGSI",
        1,
        Frequency::SemiAnnual,
    ),
    (
        "DKK-DESTR-OIS",
        "DKK-DESTR",
        DayCountFraction::Act360,
        "DKCO",
        1,
        Frequency::Annual,
    ),
    (
        "THB-THOR-OIS",
        "THB-THOR",
        DayCountFraction::Act365Fixed,
        "THBA",
        0,
        Frequency::Quarterly,
    ),
    (
        "KRW-KOFR-OIS",
        "KRW-KOFR",
        DayCountFraction::Act365Fixed,
        "KRSE",
        1,
        Frequency::Quarterly,
    ),
    (
        "PLN-POLSTR-OIS",
        "PLN-POLSTR",
        DayCountFraction::Act365Fixed,
        "PLWA",
        1,
        Frequency::Annual,
    ),
];

fn days(n: i64) -> Period {
    format!("{n}D").parse().expect("a day count")
}

#[test]
fn every_ois_template_carries_its_markets_lags() {
    for (code, spot, pay, eom) in TABLE {
        let Some(AnyTemplate::Ois(t)) = registry::lookup(code) else {
            panic!("{code} is a registered OIS template");
        };
        assert_eq!(t.spot_lag, days(spot), "{code} spot lag");
        assert_eq!(t.payment_lag, days(pay), "{code} payment lag");
        assert_eq!(t.end_of_month, eom, "{code} end-of-month rule");
    }
}

/// `date` moved forward `n` business days on `calendar`.
fn business_days_after(calendar: &dyn Calendar, date: Date, n: i64) -> Date {
    let mut out = date;
    for _ in 0..n {
        out = out.tomorrow().expect("a next day");
        while !calendar.is_business_day(out) {
            out = out.tomorrow().expect("a next day");
        }
    }
    out
}

/// A market holding `ccy`'s curve, marked from a swaps-only sheet on `code`
/// through the shipped recipe.
fn market(ccy: &str, code: &str) -> Outcome<MarketContext> {
    let sheet = [
        ("1Y", 0.03),
        ("2Y", 0.031),
        ("5Y", 0.033),
        ("10Y", 0.035),
        ("15Y", 0.036),
    ]
    .iter()
    .fold(QuoteSheet::new(), |sheet, (t, q)| {
        sheet.with(
            code,
            Locator::Tenor(t.parse::<Period>().expect("a tenor")),
            *q,
        )
    });
    Ok(MarketContext::new(d(TRADE.0, TRADE.1, TRADE.2))
        .with_recipe_quotes(CollateralSpec::Currency(ccy.parse()?), &sheet)?)
}

fn drafted(code: &str, tenor: &str) -> Outcome<AnyInstrument> {
    Ok(template(code)?
        .swap(d(TRADE.0, TRADE.1, TRADE.2))?
        .with_maturity(tenor.parse::<Termination>()?)?
        .with_notional(100_000_000.0)
        .with_side(Side::Payer)
        .with_fixed_rate(0.04)
        .build()?)
}

/// Every coupon's `(accrual end, payment date)`, fixed and floating alike.
fn coupons(swap: &AnyInstrument, market: &MarketContext) -> Outcome<Vec<(Date, Date)>> {
    let flows = swap.cashflow_records(market)?;
    let ends = flows["accrual_end"]
        .dates()
        .ok_or("an accrual end column")?;
    let pays = flows["payment_date"]
        .dates()
        .ok_or("a payment date column")?;
    Ok(ends
        .iter()
        .zip(pays.iter())
        .filter_map(|(end, pay)| Some(((*end)?, (*pay)?)))
        .collect())
}

fn pays_after_period_end(
    swap: &AnyInstrument,
    market: &MarketContext,
    calendar: &str,
    lag: i64,
) -> Outcome<Vec<Date>> {
    let calendar = center(calendar);
    let rows = coupons(swap, market)?;
    assert!(!rows.is_empty(), "the swap has coupons");
    for (end, pay) in &rows {
        assert_eq!(
            *pay,
            business_days_after(calendar.as_ref(), *end, lag),
            "the coupon ending {end} pays {lag} business days later"
        );
    }
    Ok(rows.iter().map(|(_, pay)| *pay).collect())
}

#[test]
fn an_aud_swap_pays_two_sydney_days_after_each_period() -> Outcome<()> {
    let swap = drafted("AUD-AONIA-OIS", "10Y")?;
    let pays = pays_after_period_end(&swap, &market("AUD", "AUD-AONIA-OIS")?, "AUSY", 2)?;
    assert_eq!(
        pays.iter().max(),
        Some(&d(2036, 10, 9)),
        "and not 7 October"
    );
    Ok(())
}

#[test]
fn a_cad_swap_starts_on_its_trade_date_and_pays_a_day_later() -> Outcome<()> {
    let swap = drafted("CAD-CORRA-OIS", "5Y")?;
    assert_eq!(swap.contract_dates()[0], ("effective", d(2026, 10, 5)));
    pays_after_period_end(&swap, &market("CAD", "CAD-CORRA-OIS")?, "CATO", 1)?;
    Ok(())
}

#[test]
fn the_chf_recipe_marks_on_the_corrected_lag() -> Outcome<()> {
    let chf = CollateralSpec::Currency("CHF".parse()?);
    let sheet = [("1Y", 0.0045), ("5Y", 0.0066), ("10Y", 0.0084)]
        .iter()
        .fold(QuoteSheet::new(), |sheet, (t, q)| {
            sheet.with(
                "CHF-SARON-OIS",
                Locator::Tenor(t.parse::<Period>().expect("a tenor")),
                *q,
            )
        });
    let base = MarketContext::new(d(TRADE.0, TRADE.1, TRADE.2));
    let marked = base.with_recipe_quotes(&chf, &sheet)?;
    for calibration_instrument in base.recipe_calibration_instruments(&chf, &sheet)? {
        assert!(
            calibration_instrument.instrument.npv(&marked)?.abs() < 1e-9,
            "{:?} reprices",
            calibration_instrument.label
        );
        pays_after_period_end(&calibration_instrument.instrument, &marked, "CHZU", 2)?;
    }
    Ok(())
}

#[test]
fn each_new_overnight_market_has_its_index_and_fixed_leg() {
    for (code, index_code, day_count, calendar, publication_lag, frequency) in NEW_MARKETS {
        let Some(AnyIndex::Overnight(index)) = indices::lookup(index_code) else {
            panic!("{index_code} is a registered overnight index");
        };
        assert_eq!(index.day_count, day_count, "{index_code} day count");
        assert_eq!(
            index.fixing_calendar.name(),
            calendar,
            "{index_code} calendar"
        );
        assert_eq!(
            index.publication_lag_days, publication_lag,
            "{index_code} publication lag"
        );

        let Some(AnyTemplate::Ois(t)) = registry::lookup(code) else {
            panic!("{code} is a registered OIS template");
        };
        assert_eq!(
            (t.index.name.as_str(), t.index.currency.as_str()),
            (index.name.as_str(), index.currency.as_str()),
            "{code} is on {index_code}"
        );
        assert_eq!(
            t.accumulation,
            AccrualCompounding::Compounded,
            "{code} compounds"
        );
        assert_eq!(t.fixed_day_count, day_count, "{code} fixed day count");
        assert_eq!(t.fixed_frequency, frequency, "{code} fixed frequency");
        assert_eq!(t.calendar.name(), calendar, "{code} calendar");
        assert_eq!(
            t.business_day_convention,
            BusinessDayConvention::ModifiedFollowing,
            "{code} business-day convention"
        );
    }
}

#[test]
fn a_krw_swap_starts_the_next_seoul_day_and_pays_two_days_later() -> Outcome<()> {
    let swap = drafted("KRW-KOFR-OIS", "5Y")?;
    let effective = business_days_after(center("KRSE").as_ref(), d(2026, 10, 5), 1);
    assert_eq!(swap.contract_dates()[0], ("effective", effective));
    pays_after_period_end(&swap, &market("KRW", "KRW-KOFR-OIS")?, "KRSE", 2)?;
    Ok(())
}

#[test]
fn an_hkd_swap_starts_on_its_trade_date_and_pays_two_days_later() -> Outcome<()> {
    let swap = drafted("HKD-HONIA-OIS", "5Y")?;
    assert_eq!(swap.contract_dates()[0], ("effective", d(2026, 10, 5)));
    pays_after_period_end(&swap, &market("HKD", "HKD-HONIA-OIS")?, "HKHK", 2)?;
    Ok(())
}

#[test]
fn a_thb_swap_pays_quarterly_two_bangkok_days_after_each_period() -> Outcome<()> {
    let swap = drafted("THB-THOR-OIS", "2Y")?;
    let pays = pays_after_period_end(&swap, &market("THB", "THB-THOR-OIS")?, "THBA", 2)?;
    // Eight fixed and eight floating coupons, one quarter apart on each leg.
    assert_eq!(pays.len(), 16, "eight coupons a leg");
    Ok(())
}

#[test]
fn the_hkd_recipe_marks_a_swaps_only_sheet() -> Outcome<()> {
    let hkd = CollateralSpec::Currency("HKD".parse()?);
    let sheet = [("1Y", 0.035), ("2Y", 0.033), ("5Y", 0.032)].iter().fold(
        QuoteSheet::new(),
        |sheet, (t, q)| {
            sheet.with(
                "HKD-HONIA-OIS",
                Locator::Tenor(t.parse::<Period>().expect("a tenor")),
                *q,
            )
        },
    );
    let base = MarketContext::new(d(TRADE.0, TRADE.1, TRADE.2));
    let marked = base.with_recipe_quotes(&hkd, &sheet)?;
    let mut contents = marked.contents();
    contents.sort();
    assert_eq!(
        contents,
        vec![
            ("discount", "HKD".to_owned()),
            ("projection", "HKD-HONIA".to_owned())
        ]
    );
    let (curve, _) = marked
        .curve(&CurveId::Discount(hkd.clone()))
        .ok_or("discount(HKD) is held")?;
    assert_eq!(curve.parameter_count(), 3, "one pillar a quote");
    for calibration_instrument in base.recipe_calibration_instruments(&hkd, &sheet)? {
        assert!(
            calibration_instrument.instrument.npv(&marked)?.abs() < 1e-9,
            "{:?} reprices",
            calibration_instrument.label
        );
    }
    Ok(())
}

/// The NZD overnight market rolls on the New Zealand Business Day: both
/// anniversary days were holidays through 2025, and neither is from 2026.
#[test]
fn the_nzd_market_reads_the_new_zealand_business_day() -> Outcome<()> {
    let Some(AnyTemplate::Ois(t)) = registry::lookup("NZD-NZIONA-OIS") else {
        panic!("a registered OIS template");
    };
    assert_eq!(t.calendar.name(), "NZBD");
    assert!(
        !t.calendar.is_business_day(d(2025, 1, 20)),
        "Wellington Anniversary 2025"
    );
    assert!(
        !t.calendar.is_business_day(d(2025, 1, 27)),
        "Auckland Anniversary 2025"
    );

    // Spot 2026-01-23; the first annual period ends Saturday 2027-01-23 and
    // rolls Modified Following to Monday 2027-01-25, Wellington Anniversary
    // Day, which the market now trades.
    let swap = template("NZD-NZIONA-OIS")?
        .swap(d(2026, 1, 21))?
        .with_maturity("2Y".parse::<Termination>()?)?
        .with_notional(100_000_000.0)
        .with_fixed_rate(0.04)
        .build()?;
    let AnyInstrument::Ois(ois) = &swap else {
        panic!("an OIS")
    };
    let first = ois.fixed.coupons().first().ok_or("a fixed coupon")?;
    assert_eq!(first.accrual_end(), Some(d(2027, 1, 25)));

    let Some(AnyIndex::Overnight(index)) = indices::lookup("NZD-NZIONA") else {
        panic!("a registered overnight index");
    };
    assert_eq!(index.fixing_calendar.name(), "NZBD");
    let nzd: helixrs::Currency = "NZD".parse()?;
    assert_eq!(
        nzd.settlement_center().map(helixrs::BusinessCenter::code),
        Some("NZBD"),
        "the currency default agrees with the index"
    );
    Ok(())
}
