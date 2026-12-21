//! USD, EUR and GBP rates conventions side by side, in six steps — the Rust
//! twin of `examples/python/rates/conventions.py`, step for step on the same
//! verbs.
//!
//! What it is: before a rates trade has a price it has conventions: which
//! overnight or term rate it references, how days are counted, how many
//! business days after the trade it starts, on which holiday calendar, how
//! often each leg pays. They differ by currency, and getting one wrong moves
//! real money. This example reads them from the registries every product books
//! through, so what it prints is what the library applies, never a copy of it.
//!
//! Convention: the three benchmark overnight rates: SOFR (USD, New York Fed),
//! €STR (EUR, ECB) and SONIA (GBP, Bank of England). USD and EUR count Act/360
//! and start two business days after the trade (T+2); GBP counts Act/365 Fixed
//! and starts the same day (T+0). OIS pay annually on both legs. EURIBOR
//! survives as a term rate (fixing two TARGET days before its period); USD term
//! SOFR is quoted on a 3M tenor; GBP has no term benchmark left.
//!
//! What it shows:
//!  1. the overnight benchmarks: day count, publication lag, calendar;
//!  2. the term benchmarks: tenor, fixing lag, end-of-month rule;
//!  3. spot: the start date each currency's swaps take from the close;
//!  4. the OIS conventions side by side, read from the booking builder;
//!  5. the day count is money: one year at 3% pays N x 3% x days/360 or /365;
//!  6. the rates templates each currency trades.
//!
//! Market: `MARKET_DATE`, `USD_SOFR_CLOSE`, `EUR_CLOSE` and `GBP_CLOSE` (made-up
//! par closes) from the shared market in `src/lib.rs`. The trade terms are made
//! up for illustration; the conventions are the registry's.
//!
//! Run:  cargo run -p helixio-examples --example rates-conventions

use helixrs::Result;
use jiff::civil::date;
use std::collections::{BTreeMap, BTreeSet};

use helixio_examples::{EUR_CLOSE, GBP_CLOSE, MARKET_DATE, Sheet, USD_SOFR_CLOSE, quote_sheet};
// Python reaches every index through its one `Index` class; Rust resolves the
// same registry entry to the union of index kinds, read here under that name.
use helixrs::AnyIndex as Index;
use helixrs::{
    AnyTemplate, Currency, MarketContext, Termination, index, index_codes, spot_effective_date,
    swap_builder_on_overnight_template, template, template_registry,
};

const CURRENCIES: [&str; 3] = ["USD", "EUR", "GBP"];
/// Per currency: its OIS template, its overnight benchmark and its close.
const DESKS: [(&str, &str, Sheet); 3] = [
    ("USD-SOFR-OIS", "USD-SOFR", USD_SOFR_CLOSE),
    ("EUR-ESTR-OIS", "EUR-ESTR", EUR_CLOSE),
    ("GBP-SONIA-OIS", "GBP-SONIA", GBP_CLOSE),
];

fn lookup(code: &str) -> Index {
    index(code).unwrap_or_else(|| panic!("{code} is a registered index"))
}

fn day_count(code: &str) -> String {
    match lookup(code) {
        Index::Overnight(i) => i.day_count.code().to_owned(),
        Index::Ibor(i) => i.day_count.code().to_owned(),
        _ => unreachable!("a rates index"),
    }
}

// --- 1. The overnight benchmarks ----------------------------------------------
// Each currency's risk-free rate is an overnight rate published by its central
// bank. The day count turns a rate into interest; the publication lag is how
// many business days after the day it covers a print appears; the calendar is
// whose holidays skip a print. USD and EUR count Act/360, sterling Act/365F.
fn overnight_benchmarks() {
    println!("| Code | Name | Currency | Day count | Publication lag | Calendar |");
    for (_, _, code) in index_codes() {
        let index = lookup(code);
        if let Index::Overnight(i) = &index
            && CURRENCIES.contains(&i.currency.as_str())
        {
            println!(
                "| {code} | {} | {} | {} | {}d | {} |",
                index.name(),
                i.currency,
                i.day_count.code(),
                i.publication_lag_days,
                i.fixing_calendar.name()
            );
        }
    }
    assert!(day_count("USD-SOFR") == "ACT/360" && day_count("EUR-ESTR") == "ACT/360");
    assert_eq!(day_count("GBP-SONIA"), "ACT/365.FIXED");
}

// --- 2. The term benchmarks ---------------------------------------------------
// A term rate is fixed in advance for a whole period: EURIBOR (1M, 3M, 6M)
// fixes two TARGET days before the period starts; term SOFR is set on a 3M
// tenor. End-of-month means a period starting on a month's last business day
// ends on one too. Sterling LIBOR is gone, so GBP lists none.
fn term_benchmarks() {
    println!("| Code | Tenor | Day count | Fixing lag | Roll | End of month | Calendar |");
    let mut currencies = Vec::new();
    for (_, _, code) in index_codes() {
        if let Index::Ibor(i) = lookup(code)
            && CURRENCIES.contains(&i.currency.as_str())
        {
            println!(
                "| {code} | {} | {} | {}d | {} | {} | {} |",
                i.tenor,
                i.day_count.code(),
                i.fixing_lag_days,
                i.business_day_convention().code(),
                if i.end_of_month() { "yes" } else { "no" },
                i.fixing_calendar.name()
            );
            assert_eq!(i.fixing_lag_days, 2, "term rates fix T-2");
            currencies.push(i.currency.clone());
        }
    }
    assert!(!currencies.iter().any(|c| c == "GBP"));
}

// --- 3. Spot ----------------------------------------------------------------------
// A swap traded at the close starts on its spot date: the trade date plus the
// template's spot lag in business days on its calendar. USD and EUR are T+2,
// so Monday 2 November's trades start Wednesday the 4th; GBP is T+0.
fn spot() -> Result<()> {
    let mut spots = Vec::new();
    for (code, _, _) in DESKS {
        let AnyTemplate::Ois(t) = template(code)? else {
            unreachable!("an overnight swap template")
        };
        let spot = spot_effective_date(
            &t.calendar,
            MARKET_DATE,
            t.spot_lag,
            t.business_day_convention,
        );
        println!("{code}: spot lag {}, spot date {spot}", t.spot_lag);
        spots.push(spot);
    }
    assert_eq!(spots, [date(2026, 11, 4), date(2026, 11, 4), MARKET_DATE]);
    Ok(())
}

// --- 4. OIS conventions side by side --------------------------------------------
// What a five-year OIS on each template would carry, read from the builder a
// swap is booked through before anything is booked. Both legs pay annually; a
// USD and a EUR OIS pay two and one business days after each period ends (the
// lag that lets the last print be published), a GBP OIS on the period end.
fn ois_conventions() -> Result<Vec<BTreeMap<&'static str, String>>> {
    const FIELDS: [&str; 6] = [
        "index",
        "fixed_frequency",
        "fixed_day_count",
        "float_day_count",
        "calendar",
        "payment_lag",
    ];
    let (start, end) = (date(2026, 11, 4), date(2031, 11, 4));
    println!("| Template | {} |", FIELDS.join(" | "));
    let mut all = Vec::new();
    for (code, benchmark, _) in DESKS {
        let fields: BTreeMap<&str, String> = swap_builder_on_overnight_template(start, end, code)?
            .conventions()
            .into_iter()
            .collect();
        let row: Vec<&str> = FIELDS.iter().map(|f| fields[f].as_str()).collect();
        println!("| {code} | {} |", row.join(" | "));
        assert_eq!(
            fields["index"], benchmark,
            "an OIS references its currency's benchmark"
        );
        assert_eq!(
            fields["fixed_day_count"],
            day_count(benchmark),
            "fixed leg counts as the index"
        );
        assert_eq!(fields["fixed_frequency"], "1Y");
        all.push(fields);
    }
    Ok(all)
}

// --- 5. The day count is money ----------------------------------------------------
// Book a one-year OIS receiving 3% on 10 million in each currency and read its
// fixed coupon. It pays N x 3% x year fraction, and the year fraction is the
// period's days over 360 for USD and EUR, over 365 for GBP: on 365 days the
// dollar and euro coupons are 365/360 of the sterling one.
fn day_count_is_money(conventions: &[BTreeMap<&'static str, String>]) -> Result<()> {
    let mut coupons = Vec::new();
    for ((code, _, close), fields) in DESKS.iter().zip(conventions) {
        let ccy = &code[..3];
        let market = MarketContext::new(MARKET_DATE)
            .with_recipe_quotes(ccy.parse::<Currency>()?, &quote_sheet(&[close])?)?;
        let swap = template(code)?
            .swap(MARKET_DATE)?
            .with_maturity("1Y".parse::<Termination>()?)?
            .with_notional(10e6)
            .with_fixed_rate(0.03)
            .build()?;
        let rows = swap.cashflow_records(&market)?;
        let i = rows["kind"]
            .text()
            .expect("text")
            .iter()
            .position(|k| k == "Fixed")
            .expect("a fixed coupon");
        let (starts, ends) = (
            rows["accrual_start"].dates().expect("dates"),
            rows["accrual_end"].dates().expect("dates"),
        );
        let days = f64::from((ends[i].expect("an end") - starts[i].expect("a start")).get_days());
        let basis = if ccy == "GBP" { 365.0 } else { 360.0 };
        let amount = rows["amount"].numbers().expect("numbers")[i];
        println!(
            "{ccy}: {days} days on {} pays {amount:.2}",
            fields["fixed_day_count"]
        );
        assert!(
            (rows["year_fraction"].numbers().expect("numbers")[i] - days / basis).abs() < 1e-12
        );
        assert!((amount - 10e6 * 0.03 * days / basis).abs() < 1e-6);
        coupons.push(amount);
    }
    assert!(
        coupons[0] > coupons[2],
        "Act/360 pays more than Act/365F on the same days"
    );
    Ok(())
}

// --- 6. The templates each currency trades ----------------------------------------
// Every rates product is booked from a registered template, which carries the
// conventions above. The catalogue lists them; pick one by code to book it.
fn templates_traded() {
    let mut families: BTreeMap<&str, BTreeSet<&str>> =
        CURRENCIES.iter().map(|c| (*c, BTreeSet::new())).collect();
    for (_, _, code) in template_registry::codes() {
        // A template code opens with its currency.
        let ccy = code.split('-').next().unwrap_or_default();
        if let (Some(set), Some(t)) = (families.get_mut(ccy), template_registry::lookup(code)) {
            set.insert(t.family());
        }
    }
    for ccy in CURRENCIES {
        println!(
            "{ccy}: {}",
            families[ccy].iter().copied().collect::<Vec<_>>().join(", ")
        );
    }
    assert!(
        families
            .values()
            .all(|f| f.contains("OIS") && f.contains("swaption"))
    );
}

fn main() -> Result<()> {
    overnight_benchmarks();
    term_benchmarks();
    spot()?;
    let conventions = ois_conventions()?;
    day_count_is_money(&conventions)?;
    templates_traded();
    Ok(())
}
