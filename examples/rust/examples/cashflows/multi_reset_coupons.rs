//! A multi-reset coupon: several EURIBOR fixings, one payment — the Rust twin
//! of `examples/python/cashflows/multi_reset_coupons.py`, step for step on the
//! same verbs.
//!
//! What it is: a coupon that pays every six months but resets every three:
//! EURIBOR 3M fixes twice inside each payment period, and the two fixings
//! combine into the one rate the coupon pays. Corporate loans and some
//! structured legs pay this way, so the borrower pays semiannually while the
//! rate follows the three-month market.
//!
//! Convention: the four combination methods are the ISDA 2006 ones (section
//! 6.3 and 6.4): straight compounding compounds the rate plus the spread; flat
//! compounding compounds the rate and the spread on the notional, but not
//! interest on the spread; spread-exclusive compounding compounds the rate
//! alone and adds the spread simply; averaging takes the accrual-weighted mean
//! of the fixings plus the spread, with nothing compounded. Each sub-period
//! accrues ACT/360. A final sub-period the reset tenor leaves short reads
//! EURIBOR by a stub rule the confirmation elects.
//!
//! What it shows:
//!   1. one statement from the EUR close to a market that projects EURIBOR 3M;
//!   2. four methods on one coupon with a spread, in the order they must pay;
//!   3. with no spread the three compounding methods are one;
//!   4. written out for two resets, the four rates are tied together by the
//!      sub-period accruals, whatever the two fixings are;
//!   5. a short final sub-period reads EURIBOR by its stub rule.
//!
//! Market: `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) from the shared
//! market in `src/lib.rs`. The coupon terms below are made up for illustration.
//!
//! Run:  cargo run -p helixio-examples --example cashflows-multi_reset_coupons

use helixio_examples::{EUR_CLOSE, MARKET_DATE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyCoupon, AnyIndex, CollateralSpec, Currency, Direction, Leg, MarketContext, MultiResetCoupon,
    ResetCompounding, StubRule, index,
};
use jiff::civil::{Date, date};

// Made-up coupon terms for illustration: 8 million, accruing from Friday 15
// January 2027, EURIBOR 3M plus 75 basis points.
const NOTIONAL: f64 = 8_000_000.0;
const SPREAD: f64 = 0.0075;
const START: Date = date(2027, 1, 15);
/// Two whole quarters: 15 Jan - 15 Apr - 15 Jul.
const SIX_MONTHS: Date = date(2027, 7, 15);
/// A quarter, then two months left over.
const FIVE_MONTHS: Date = date(2027, 6, 15);
const METHODS: [(&str, ResetCompounding); 4] = [
    ("straight", ResetCompounding::Straight),
    ("flat", ResetCompounding::Flat),
    ("spread_exclusive", ResetCompounding::SpreadExclusive),
    ("averaged", ResetCompounding::Averaged),
];

// --- 1. Mark the EUR market ----------------------------------------------------
// EURIBOR 3M is projected off the curve the EUR recipe builds from the
// EURIBOR 3M swaps, and the coupon is discounted on €STR. Both fixings are in
// 2027, so neither is printed yet: both are forwards off the curve.
fn mark_the_market() -> Result<MarketContext> {
    let eur = CollateralSpec::from(Currency::EUR);
    Ok(MarketContext::new(MARKET_DATE).with_recipe_quotes(&eur, &quote_sheet(&[EUR_CLOSE])?)?)
}

/// The rate the coupon from START to `end` pays, read off its own row.
fn rate(
    market: &MarketContext,
    end: Date,
    compounding: ResetCompounding,
    spread: f64,
    stub: &StubRule,
) -> Result<f64> {
    let Some(AnyIndex::Ibor(euribor)) = index("EUR-EURIBOR-3M") else {
        panic!("EUR-EURIBOR-3M is a registered term index");
    };
    let coupon = MultiResetCoupon::on_index(
        &euribor,
        START,
        end,
        end,
        NOTIONAL,
        "ACT/360".parse()?,
        Currency::EUR,
        "3M".parse()?,
        1.0,
        spread,
        compounding,
        stub,
    )?;
    let leg = Leg::new(vec![AnyCoupon::MultiReset(coupon)], Direction::Receive);
    let table = leg.cashflow_records(market, &Currency::EUR.into())?;
    Ok(table["rate"].numbers().expect("numbers")[0])
}

// --- 2. Four ways to combine two fixings ---------------------------------------
// With a positive spread the order is fixed by what each method compounds:
// straight compounds interest on the spread too, so it pays most; flat drops
// the interest on the spread's interest; spread-exclusive compounds only the
// rate; averaging compounds nothing, so it pays least. A loan document that
// says only "compounded" is ambiguous by exactly these differences.
fn four_methods(market: &MarketContext) -> Result<[f64; 4]> {
    let mut rates = [0.0; 4];
    for (slot, (name, method)) in rates.iter_mut().zip(METHODS) {
        *slot = rate(market, SIX_MONTHS, method, SPREAD, &StubRule::OwnAccrual)?;
        println!("{name:<17} {:.8}%", *slot * 100.0);
    }
    assert!(rates.windows(2).all(|pair| pair[0] > pair[1]));
    Ok(rates)
}

// --- 3. No spread, nothing to tell apart ---------------------------------------
// The three compounding methods differ only in how they treat the spread, so
// with no spread they all compound the bare fixings and agree to round-off.
// Averaging still differs: it never compounds.
fn no_spread(market: &MarketContext) -> Result<()> {
    let mut bare = [0.0; 4];
    for (slot, (name, method)) in bare.iter_mut().zip(METHODS) {
        *slot = rate(market, SIX_MONTHS, method, 0.0, &StubRule::OwnAccrual)?;
        println!("spread 0, {name:<17} {:.8}%", *slot * 100.0);
    }
    let compounded = &bare[..3];
    let high = compounded.iter().copied().fold(f64::MIN, f64::max);
    let low = compounded.iter().copied().fold(f64::MAX, f64::min);
    assert!(high - low < 1e-12);
    assert!(
        bare[3] < bare[0],
        "compounding positive rates pays interest on interest"
    );
    Ok(())
}

// --- 4. The four rates by hand -------------------------------------------------
// Two resets, 15 January to 15 April (90 days) and 15 April to 15 July (91
// days) on ACT/360, so t1 = 90/360, t2 = 91/360 and t = t1 + t2. Write X =
// r1 t1 and Y = r2 t2 for the two fixings' accrued interest and s for the
// spread. Expanding the ISDA formulas, each step down the order loses one
// product term:
//   (straight - flat) t           = (X + s t1) s t2
//   (flat - spread_exclusive) t   = s t1 Y
//   (spread_exclusive - averaged) t = X Y
// The first two give X and Y back from the rates; the third must then hold.
fn by_hand(rates: [f64; 4]) {
    let [straight, flat, spread_exclusive, averaged] = rates;
    let (t1, t2) = (90.0 / 360.0, 91.0 / 360.0);
    let t = t1 + t2;
    let y = (flat - spread_exclusive) * t / (SPREAD * t1);
    let x = (straight - flat) * t / (SPREAD * t2) - SPREAD * t1;
    println!(
        "implied fixings  r1 {:.6}%  r2 {:.6}%",
        x / t1 * 100.0,
        y / t2 * 100.0
    );
    assert!((x * y - (spread_exclusive - averaged) * t).abs() < 1e-12);
    // The averaged rate is the accrual-weighted mean of the fixings plus spread.
    assert!((averaged - ((x + y) / t + SPREAD)).abs() < 1e-12);
}

// --- 5. A short final sub-period ----------------------------------------------
// Five months of quarterly resets leave a two-month sub-period at the end.
// Read over its own accrual, it projects a two-month forward; read at the
// index tenor, it projects EURIBOR's full three months from its start. The
// two differ by the slope of the curve between two and three months.
fn short_final(market: &MarketContext) -> Result<()> {
    let own = rate(
        market,
        FIVE_MONTHS,
        ResetCompounding::Straight,
        0.0,
        &StubRule::OwnAccrual,
    )?;
    let tenor = rate(
        market,
        FIVE_MONTHS,
        ResetCompounding::Straight,
        0.0,
        &StubRule::IndexTenor,
    )?;
    println!("short final, own accrual  {:.8}%", own * 100.0);
    println!("short final, index tenor  {:.8}%", tenor * 100.0);
    assert!(own != tenor && (own - tenor).abs() < 0.001);
    Ok(())
}

fn main() -> Result<()> {
    let market = mark_the_market()?;
    let rates = four_methods(&market)?;
    no_spread(&market)?;
    by_hand(rates);
    short_final(&market)
}
