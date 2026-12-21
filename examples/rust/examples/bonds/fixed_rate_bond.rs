//! A ten-year US Treasury-style note at the 2 November 2026 close, in nine
//! steps — the Rust twin of `examples/python/bonds/fixed_rate_bond.py`, step
//! for step on the same verbs.
//!
//! What it is: a fixed-rate bullet bond pays a fixed coupon twice a year and
//! returns its face at maturity. A bond desk quotes it, risks it, measures it
//! against the swap curve and against an issuer's credit, and sets it beside
//! its callable and zero-coupon cousins.
//!
//! Convention: a US Treasury note pays semi-annually on ACT/ACT ICMA (each
//! coupon is half the annual rate; accrued interest is the coupon times the
//! days elapsed over the days in the period) and settles T+1. It is quoted on
//! a clean price, the cash price less accrued, and a street yield compounded
//! semi-annually; the buyer pays the dirty price, clean plus accrued.
//!
//! What it shows:
//! 1. the quote both ways: clean, accrued, dirty, and the yield behind them;
//! 2. the yield risk: durations, convexity and DV01 from one pricing pass;
//! 3. the flows the yield discounts, and the price rebuilt from them by hand;
//! 4. one price under each yield convention, and the compounding identities;
//! 5. trading ex-dividend, and the negative accrued it produces;
//! 6. the z-spread over the SOFR curve, and a pin that leaves none;
//! 7. the bond tagged to an issuer, valued off its survival curve;
//! 8. the bullet as an instrument, and a callable built on the same bond;
//! 9. a zero-coupon bill beside it, quoted three ways.
//!
//! Limitations: no US Treasury bill calculation method is registered, so step
//! 9 books a French BTF (calculation code 108), quoted on the same discount
//! basis. US Treasuries do not trade ex-dividend; step 5 applies a gilt-style
//! rule to show what one does.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`. The bond's terms, its clean price, the call schedule, the
//! hazard rate, the Hull-White parameters and the bill are made up for
//! illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example bonds-fixed_rate_bond

use helixrs::Result;
use jiff::civil::{Date, date};
use std::sync::Arc;

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::{
    AnyInstrument, Book, Callability, CallableBond, Currency, Curve, DayCountFraction, DayType,
    ExDivRule, FixedRateBond, FlatHazard, FlatSpread, Frequency, MarketContext, PriceBasis,
    Survival, YieldQuoteConvention, ZeroCouponBond, callable_oas, clean_price_at_oas,
    effective_risk, pv_weighted_time, yield_to_maturity_scenario, yield_to_worst, z_spread,
    zero_coupon_quotes,
};

// Made-up data for illustration, not a market record: a 4.125% note of 15
// August 2036, issued 15 August 2026, quoted 101.25 clean at the close.
const ISSUE: Date = date(2026, 8, 15);
const MATURITY: Date = date(2036, 8, 15);
const COUPON: f64 = 0.04125;
const CLEAN_QUOTE: f64 = 101.25;
/// T+1, the Treasury convention.
const SETTLEMENT: Date = date(2026, 11, 3);
const PERIOD_START: Date = date(2026, 8, 15);
const PERIOD_END: Date = date(2027, 2, 15);
const ISSUER: &str = "UST/SeniorUnSec/XR14/USD";
const HAZARD: f64 = 0.004;
const RECOVERY: f64 = 0.40;
const CALLS: [(Date, f64); 2] = [(date(2031, 8, 15), 100.0), (date(2033, 8, 15), 100.0)];
/// Mean reversion, normal volatility.
const HULL_WHITE: (f64, f64) = (0.03, 0.010);
const UST: YieldQuoteConvention = YieldQuoteConvention::UsStreet;

fn settlement() -> Date {
    SETTLEMENT
}

fn days(from: Date, to: Date) -> f64 {
    f64::from((to - from).get_days())
}

// --- 1. The quote both ways ----------------------------------------------------
// The screen shows a clean price; the cash that changes hands is the dirty
// price, because the buyer pays the seller the coupon earned since the last
// payment date. Under ACT/ACT ICMA that accrued is half the coupon times the
// days elapsed over the days in the period. The street yield is the one rate
// that discounts every remaining flow back to the dirty price, compounded
// semi-annually; it and the price are inverses, and price falls as yield rises.
fn the_quote(bond: &FixedRateBond) -> Result<(f64, f64, f64)> {
    let accrued = bond.accrued(settlement());
    let dirty = CLEAN_QUOTE + accrued;
    let street = bond.yield_(CLEAN_QUOTE, settlement(), PriceBasis::Clean, UST, None)?;
    println!(
        "4.125% Aug-2036: clean {CLEAN_QUOTE:.4} + accrued {accrued:.6} = dirty {dirty:.6}; yield {:.5}%",
        street * 100.0
    );
    let by_days =
        100.0 * COUPON / 2.0 * days(PERIOD_START, SETTLEMENT) / days(PERIOD_START, PERIOD_END);
    assert!(
        (accrued - by_days).abs() < 1e-12,
        "accrued is the coupon over the days elapsed"
    );
    let price = |y: f64, basis| bond.price(y, settlement(), basis, UST, None);
    assert!(
        (price(street, PriceBasis::Clean) - CLEAN_QUOTE).abs() < 1e-10,
        "the quote inverts"
    );
    assert!(
        (price(street, PriceBasis::Dirty) - dirty).abs() < 1e-10,
        "dirty is clean plus accrued"
    );
    assert!(
        price(street + 0.0001, PriceBasis::Clean) < CLEAN_QUOTE,
        "price falls as yield rises"
    );
    assert_eq!(
        street < COUPON,
        CLEAN_QUOTE > 100.0,
        "a premium bond yields below its coupon"
    );
    Ok((accrued, dirty, street))
}

// --- 2. The yield risk ---------------------------------------------------------
// One pricing pass gives the dirty price and its first two derivatives in
// yield. Modified duration is the first over the price (the percentage move for
// a unit of yield); Macaulay is the PV-weighted mean time of the flows, one
// half-year compounding period longer than modified; convexity is the second
// derivative over price; DV01 is the price change for one basis point per 100
// face. Each is checked against a bump of the yield by a basis point.
fn the_yield_risk(bond: &FixedRateBond, dirty: f64, street: f64) -> Result<(f64, f64)> {
    let moments = bond.yield_moments(street, settlement(), UST, None)?;
    let modified = bond.modified_duration(street, settlement(), UST, None)?;
    let macaulay = bond.macaulay_duration(street, settlement(), UST, None)?;
    let convexity = bond.convexity(street, settlement(), UST, None)?;
    let dv01 = bond.dv01(street, settlement(), UST, None)?;
    println!(
        "modified {modified:.4}, Macaulay {macaulay:.4}, convexity {convexity:.2}, DV01 {dv01:.5} per 100"
    );
    assert!(
        modified == moments.modified_duration() && (moments.convexity() - convexity).abs() < 1e-9
    );
    assert!(
        (macaulay - modified * (1.0 + street / 2.0)).abs() < 1e-12,
        "Macaulay is modified over one period"
    );
    let h = 0.0001;
    let up = bond.price(street + h, settlement(), PriceBasis::Dirty, UST, None);
    let down = bond.price(street - h, settlement(), PriceBasis::Dirty, UST, None);
    assert!(
        (dv01 - (down - up) / 2.0).abs() < 1e-7,
        "DV01 is the one-basis-point bump"
    );
    assert!((modified - (down - up) / (2.0 * h) / dirty).abs() < 1e-5);
    assert!((convexity - (up - 2.0 * dirty + down) / (h * h) / dirty).abs() < 1e-2);
    Ok((modified, macaulay))
}

// --- 3. The flows the yield discounts --------------------------------------------
// Every flow after settlement, as the yield sees it: the time to it in years,
// counted in coupon periods, and its amount per 100 face; the last carries the
// redemption. Discounting each at (1 + y/2) per half-year and summing is the
// dirty price, and the PV-weighted mean of the times is the Macaulay duration.
fn the_flows(bond: &FixedRateBond, dirty: f64, street: f64, macaulay: f64) {
    let table = bond.flows(settlement(), None);
    println!("{table}");
    let flows: Vec<(f64, f64)> = table["time"]
        .numbers()
        .expect("numbers")
        .iter()
        .copied()
        .zip(table["amount"].numbers().expect("numbers").iter().copied())
        .collect();
    let discount = |t: f64| (1.0 + street / 2.0).powf(-2.0 * t);
    let by_hand: f64 = flows.iter().map(|&(t, amount)| amount * discount(t)).sum();
    let mean_time = flows
        .iter()
        .map(|&(t, amount)| t * amount * discount(t))
        .sum::<f64>()
        / by_hand;
    assert!(
        (by_hand - dirty).abs() < 1e-9 * dirty,
        "the flows are what the yield discounts"
    );
    let basis = UST.basis(bond.frequency).expect("a compounding convention");
    assert!((pv_weighted_time(&flows, street, basis) - macaulay).abs() < 1e-12);
    assert!((mean_time - macaulay).abs() < 1e-9);
    let last = flows.last().expect("a final flow");
    assert!(
        (last.1 - (100.0 + 100.0 * COUPON / 2.0)).abs() < 1e-12,
        "the last flow carries the face"
    );
}

// --- 4. One price under each convention --------------------------------------------
// The flows and their times do not change; only the compounding the yield is
// stated in. A semi-annual bond's own convention is the street's. The rest are
// the same growth factor re-expressed: (1 + y_a) = (1 + y_s/2)^2 =
// (1 + y_q/4)^4 = exp(y_c), so the more often a yield compounds, the lower it
// reads for the same price.
fn each_convention(bond: &FixedRateBond, street: f64) -> Result<()> {
    let names = [
        "default",
        "ust",
        "semiannual",
        "annual",
        "quarterly",
        "continuous",
    ];
    let mut yields = Vec::new();
    for name in names {
        let convention: YieldQuoteConvention = name.parse()?;
        yields.push(bond.yield_(
            CLEAN_QUOTE,
            settlement(),
            PriceBasis::Clean,
            convention,
            None,
        )?);
    }
    let line: Vec<String> = names
        .iter()
        .zip(&yields)
        .map(|(n, y)| format!("{n} {:.5}%", y * 100.0))
        .collect();
    println!("{}", line.join("  "));
    let [default, ust, semiannual, annual, quarterly, continuous]: [f64; 6] =
        yields[..].try_into().expect("six conventions");
    assert!(default == ust && ust == semiannual && semiannual == street);
    let growth = 1.0 + annual;
    assert!(annual > semiannual && semiannual > quarterly && quarterly > continuous);
    assert!(((1.0 + semiannual / 2.0).powi(2) - growth).abs() < 1e-12);
    assert!(((1.0 + quarterly / 4.0).powi(4) - growth).abs() < 1e-12);
    assert!((continuous.exp() - growth).abs() < 1e-12);
    Ok(())
}

// --- 5. Trading ex-dividend --------------------------------------------------------
// Some markets (gilts, for one) close the register before a coupon: a buyer
// settling inside the ex-dividend window does not receive the next coupon, so
// the seller owes the buyer the interest from settlement to the coupon date and
// the accrued turns negative. Seven business days before the February coupon,
// the same note under such a rule:
fn ex_dividend(bond: &FixedRateBond, accrued: f64) {
    let ex_div = bond.clone().with_ex_div(ExDivRule {
        days: 7,
        day_type: DayType::Business,
    });
    let late_day: Date = date(2027, 2, 10);
    let late = late_day;
    println!(
        "ex-dividend on {}; accrued on {late} {:.6}",
        ex_div.ex_div_date(PERIOD_END).expect("an ex-dividend rule"),
        ex_div.accrued(late)
    );
    assert!(ex_div.is_ex_div(late) && !bond.is_ex_div(late));
    assert_eq!(ex_div.forgone_coupon_date(late), Some(PERIOD_END));
    let owed = -100.0 * COUPON / 2.0 * days(late_day, PERIOD_END) / days(PERIOD_START, PERIOD_END);
    assert!((ex_div.accrued(late) - owed).abs() < 1e-12);
    assert_eq!(
        ex_div.accrued(settlement()),
        accrued,
        "outside the window nothing changes"
    );
}

// --- 6. The z-spread over the SOFR curve ---------------------------------------------
// A curve prices each flow at its own discount factor rather than one yield.
// The z-spread is the flat spread over the curve's zero rates that reprices the
// quote: the bond's value relative to swaps, in one number. Pinned as the
// bond's own security spread, it leaves nothing to explain. The Hull-White
// parameters are for the callable in step 8.
fn the_z_spread(bond: &FixedRateBond, dirty: f64) -> Result<(MarketContext, f64)> {
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_hull_white(Currency::USD, HULL_WHITE.0, HULL_WHITE.1);
    let z = z_spread(bond, &market, CLEAN_QUOTE, PriceBasis::Clean, None)?;
    let on_curve = bond.instrument().npv(&market)?;
    let pinned = market.clone().with_security_spread(
        "UST-2036",
        Arc::new(Curve::FlatSpread(FlatSpread::new(MARKET_DATE, z)?)),
    );
    println!(
        "\noff the SOFR curve: dirty {on_curve:.6}; z-spread of the quote {:+.2}bp",
        z * 1e4
    );
    assert!(
        z_spread(
            bond,
            &pinned,
            CLEAN_QUOTE,
            PriceBasis::Clean,
            Some("UST-2036")
        )?
        .abs()
            < 1e-10
    );
    assert_eq!(
        z > 0.0,
        on_curve > dirty,
        "a bond cheaper than the curve trades at a positive spread"
    );
    Ok((market, on_curve))
}

// --- 7. Tagged to its issuer ----------------------------------------------------------
// Tagged to an issuer, the bullet is valued risky: each flow is weighted by the
// probability the issuer survives to pay it, with recovery of a fraction of
// face on default. With no hazard it is the curve price; any hazard lowers it.
fn tagged_to_its_issuer(bond: &FixedRateBond, market: &MarketContext, on_curve: f64) -> Result<()> {
    let on_hazard = |hazard: f64| -> Result<MarketContext> {
        let survival = Survival::FlatHazard(FlatHazard::new(
            MARKET_DATE,
            hazard,
            DayCountFraction::Act365Fixed,
        )?);
        Ok(market
            .clone()
            .with_credit_curve(ISSUER.parse()?, Arc::new(survival), Some(RECOVERY)))
    };
    let tagged =
        AnyInstrument::from(CallableBond::new(bond.clone(), Vec::new()).issued_by(ISSUER.parse()?));
    let (risky, riskless) = (
        tagged.npv(&on_hazard(HAZARD)?)?,
        tagged.npv(&on_hazard(0.0)?)?,
    );
    println!(
        "tagged to {ISSUER}: {risky:.6} at {:.2}% hazard, {riskless:.6} at none",
        HAZARD * 100.0
    );
    assert!(
        (riskless - on_curve).abs() < 1e-9 && risky < riskless,
        "credit risk costs value"
    );
    Ok(())
}

// --- 8. The bullet, and a callable on the same bond ----------------------------------------
// A bond books itself: its instrument is the callable with no calls, and values
// exactly as that does. With two par calls the issuer holds an option, so the
// callable is worth less to the holder. Its option-adjusted spread is the
// spread over the curve, on a Hull-White lattice, that reprices the quote; the
// yield to worst is the lowest yield across the call dates and maturity; the
// effective duration is the lattice's own rate sensitivity.
fn the_callable(
    bond: &FixedRateBond,
    market: &MarketContext,
    dirty: f64,
    modified: f64,
) -> Result<()> {
    let book = Book::new()
        .add("UST-2036", bond.instrument(), 1.0)
        .attach_market(market.clone());
    let bullet = AnyInstrument::from(CallableBond::new(bond.clone(), Vec::new()));
    let value = book.npv(MARKET_DATE)?;
    assert_eq!(value, bullet.npv(market)?, "one bullet, one value");
    let calls = CALLS
        .iter()
        .map(|&(d, px)| Callability::call(d, px))
        .collect();
    let callable_bond = AnyInstrument::from(CallableBond::new(bond.clone(), calls));
    assert!(
        callable_bond.npv(market)? < value,
        "the issuer's option costs the holder"
    );
    let oas = callable_oas(&callable_bond, market, CLEAN_QUOTE)?;
    assert!(
        (clean_price_at_oas(&callable_bond, market, oas)? - CLEAN_QUOTE).abs() < 1e-8,
        "the OAS reprices"
    );
    let (worst_date, worst) = yield_to_worst(&callable_bond, dirty, settlement(), UST, None)?;
    let to_maturity = yield_to_maturity_scenario(&callable_bond, dirty, settlement(), UST, None)?;
    let risk = effective_risk(&callable_bond, market, oas)?;
    let duration = risk.effective_duration();
    println!(
        "callable: OAS {:+.2}bp, worst {:.4}% to {worst_date}, effective duration {duration:.4}",
        oas * 1e4,
        worst * 100.0
    );
    assert!(
        worst <= to_maturity + 1e-12,
        "the worst is never above the maturity scenario"
    );
    assert!(
        0.0 < duration && duration < modified,
        "the call shortens the bond"
    );
    Ok(())
}

// --- 9. A zero-coupon bill beside it -------------------------------------------------------
// A bill pays only its face, so it is quoted on a discount yield taken on the
// face, a money-market yield taken on the price, and a bond-equivalent yield
// that sets it beside a coupon note. The price is below face, so the same
// dollar discount is a larger rate on the price than on the face.
fn the_bill() -> Result<()> {
    let bill = ZeroCouponBond::new(
        Currency::EUR,
        108,
        MARKET_DATE,
        date(2027, 5, 5),
        1_000_000.0,
        0.0231,
        DayCountFraction::Act360,
    )?;
    let helixrs::ZeroCouponQuotes {
        unit_price: price,
        discount_yield,
        money_market_yield: money_market,
        bond_equivalent_yield: bond_equivalent,
        ..
    } = zero_coupon_quotes(&AnyInstrument::from(bill))?;
    println!(
        "\nbill: price {price:.6}, discount {:.4}%, money-market {:.4}%, BEY {:.4}%",
        discount_yield * 100.0,
        money_market * 100.0,
        bond_equivalent * 100.0
    );
    assert!(
        0.0 < price && price < 1.0 && discount_yield < money_market,
        "the discount is on the face, the money-market yield on the price"
    );
    Ok(())
}

fn main() -> Result<()> {
    let bond = FixedRateBond::bullet(
        Currency::USD,
        ISSUE,
        MATURITY,
        COUPON,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )?;
    let (accrued, dirty, street) = the_quote(&bond)?;
    let (modified, macaulay) = the_yield_risk(&bond, dirty, street)?;
    the_flows(&bond, dirty, street, macaulay);
    each_convention(&bond, street)?;
    ex_dividend(&bond, accrued);
    let (market, on_curve) = the_z_spread(&bond, dirty)?;
    tagged_to_its_issuer(&bond, &market, on_curve)?;
    the_callable(&bond, &market, dirty, modified)?;
    the_bill()
}
