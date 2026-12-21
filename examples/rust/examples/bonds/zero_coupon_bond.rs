//! A zero-coupon bill at the 2 November 2026 close: one payment, several
//! yields — the Rust twin of `examples/python/bonds/zero_coupon_bond.py`, step
//! for step on the same verbs.
//!
//! What it is: a short-dated government discount bill. The buyer pays a price
//! below the face at settlement and receives the face at maturity, nothing in
//! between. The bill desk trades it on a discount yield, sells it to
//! money-market funds on a money-market yield, and compares it with coupon
//! bonds on a bond-equivalent yield. All three describe the one price.
//!
//! Convention: a euro bill quotes a discount yield `d` taken on the face over
//! ACT/360: price = 1 - d x days/360. The money-market yield is the same
//! interest earned on the price instead of the face, so it is always higher.
//! The bond-equivalent yield compounds twice a year on ACT/365 Fixed, the basis
//! a coupon bond's yield is read on. Which yield the market *quotes* is fixed
//! by the vendor calculation method the security books under (108 here, a
//! euro-area discount bill): the security master owns that, not the caller.
//!
//! What it shows:
//!   1. one discount yield, read as a price and three yields;
//!   2. the calculation method decides which yield the market quotes;
//!   3. a method that books coupons is refused for a zero;
//!   4. the bill against the €STR curve: a purchase, its par yield, and short;
//!   5. price falls as the discount yield rises, and the yields stay ordered.
//!
//! Market: `EUR_CLOSE` (made-up €STR and EURIBOR par closes) from the shared
//! market in `src/lib.rs`. The bill itself is made-up data for illustration,
//! not a market record: a fictional six-month euro-area bill.
//!
//! Run:  cargo run -p helixio-examples --example bonds-zero_coupon_bond

use helixio_examples::{EUR_CLOSE, MARKET_DATE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, CollateralSpec, Currency, DayCountFraction, MarketContext, YieldCurve,
    ZeroCouponBond, zero_coupon_quotes,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: a six-month euro bill
// bought at the close for standard T+2 settlement, struck at a 2.31% discount
// yield on five million of face.
const SETTLEMENT: Date = date(2026, 11, 4);
const MATURITY: Date = date(2027, 5, 5);
const FACE: f64 = 5_000_000.0;
const DISCOUNT_YIELD: f64 = 0.0231;

fn days() -> f64 {
    f64::from((MATURITY - SETTLEMENT).get_days())
}

/// A bill on the trade dates under `code`, as the instrument every reading takes.
fn zero(
    currency: &str,
    code: u16,
    yield_: f64,
    day_count: DayCountFraction,
) -> Result<AnyInstrument> {
    let bond = ZeroCouponBond::new(
        Currency::new(currency)?,
        code,
        SETTLEMENT,
        MATURITY,
        FACE,
        yield_,
        day_count,
    )?;
    Ok(AnyInstrument::from(bond))
}

// --- 1. One discount yield, read as a price and three yields --------------------
// The desk books the bill on the one number it trades: the discount yield. The
// price per unit of face is 1 - d x days/360, so the buyer pays the face less a
// "discount" computed as simple interest on the face. That understates the
// return, because the buyer only lends the price: the money-market yield is
// the same dollar of interest earned on the price, (1 - p) / (p x tau), and is
// therefore always above the discount yield. The bond-equivalent yield
// restates the bill as if it were a semiannual coupon bond, on ACT/365 Fixed,
// so a portfolio manager can line it up against the curve of coupon bonds.
fn one_yield_many_readings(bill: &AnyInstrument) -> Result<f64> {
    let helixrs::ZeroCouponQuotes {
        unit_price: price,
        discount_yield,
        money_market_yield: money_market,
        bond_equivalent_yield: bey,
        quoted_yield: quoted,
    } = zero_coupon_quotes(bill)?;
    let (tau, tau_365) = (days() / 360.0, days() / 365.0);
    println!("days to maturity    {}", days());
    println!("price per 100       {:.6}", price * 100.0);
    println!("cash for the face   {:.2}", price * FACE);
    println!("discount yield      {:.6}%", discount_yield * 100.0);
    println!("money-market yield  {:.6}%", money_market * 100.0);
    println!("bond-equivalent     {:.6}%", bey * 100.0);
    println!("quoted yield        {:.6}%", quoted * 100.0);
    assert_eq!(discount_yield, DISCOUNT_YIELD);
    assert!(
        (price - (1.0 - DISCOUNT_YIELD * tau)).abs() < 1e-15,
        "price is 1 - d x tau on ACT/360"
    );
    assert!(
        (money_market - (1.0 - price) / (price * tau)).abs() < 1e-14,
        "the same interest, earned on the price"
    );
    assert!(
        (bey - 2.0 * (price.powf(-1.0 / (2.0 * tau_365)) - 1.0)).abs() < 1e-14,
        "semiannual on ACT/365F"
    );
    assert!(
        money_market > discount_yield,
        "interest on the price beats interest on the face"
    );
    // Method 108 quotes simple interest on the price: its quoted yield is the
    // money-market yield.
    assert_eq!(quoted, money_market);
    Ok(price)
}

// --- 2. The calculation method decides which yield the market quotes ---------
// The same discount yield booked under three vendor methods. A euro bill (108)
// and a Japanese treasury discount bill (127) both quote a simple
// money-market yield; a Norwegian government zero (273) quotes an annually
// compounded yield instead. There is no argument to override this: a caller
// who could pass a convention could contradict the security master. Here the
// three are booked on ACT/365 Fixed so only the method differs.
fn methods() -> Result<()> {
    let tau_365 = days() / 365.0;
    for (code, currency) in [(108, "EUR"), (127, "JPY"), (273, "NOK")] {
        let bill = zero(
            currency,
            code,
            DISCOUNT_YIELD,
            DayCountFraction::Act365Fixed,
        )?;
        let quotes = zero_coupon_quotes(&bill)?;
        let (p, simple, q) = (
            quotes.unit_price,
            quotes.money_market_yield,
            quotes.quoted_yield,
        );
        println!(
            "method {code} ({currency})  price {:.6}  quoted {:.6}%",
            p * 100.0,
            q * 100.0
        );
        if code == 273 {
            assert!(
                (q - (p.powf(-1.0 / tau_365) - 1.0)).abs() < 1e-14,
                "annual compounding on ACT/365F"
            );
            // Under one year, annual compounding needs a higher rate than
            // simple interest to earn the same pull to par.
            assert!(q > simple);
        } else {
            assert_eq!(
                q, simple,
                "a simple-yield method quotes the money-market yield"
            );
        }
    }
    Ok(())
}

// --- 3. A method that books coupons is refused for a zero ---------------------
// Method 999 is not a discount-quoted method. Booking a zero under it would
// leave the bill with a yield convention it cannot honour, so the constructor
// refuses rather than price something no desk would recognise.
fn coupon_method_refused() {
    let Err(refused) = zero("USD", 999, DISCOUNT_YIELD, DayCountFraction::Act360) else {
        panic!("a coupon method must be refused for a zero");
    };
    println!("method 999 refused: {refused}");
}

// --- 4. The bill against the €STR curve --------------------------------------
// Off the curve the bill is a purchase: pay the price on the settlement date,
// receive the face at maturity, both discounted on €STR (the collateral rate
// a repo-funded desk is charged). Its value today is the face times the gap
// between the two discounted amounts. The par discount yield is the one that
// makes that gap zero: the forward discount from settlement to maturity,
// restated as a discount yield. A short position is the same flows reversed.
fn against_the_curve(bill: &AnyInstrument, price: f64) -> Result<()> {
    let eur = CollateralSpec::from(Currency::EUR);
    let market =
        MarketContext::new(MARKET_DATE).with_recipe_quotes(&eur, &quote_sheet(&[EUR_CLOSE])?)?;
    let (estr, _) = market
        .curve(&"discount(EUR)".parse()?)
        .expect("the EUR discount curve");
    let estr = estr.view::<f64>();
    let df = |day: Date| estr.discount(day).expect("a date on the curve");
    let value = bill.npv(&market)?;
    let par = bill.par_rate(&market)?;
    let at_par = zero("EUR", 108, par, DayCountFraction::Act360)?;
    let short = match bill {
        AnyInstrument::ZeroCouponBond(long) => {
            AnyInstrument::from((**long).clone().with_position(helixrs::Position::Short))
        }
        _ => unreachable!("the bill is a zero"),
    };
    println!("value held          {value:.2}");
    println!("par discount yield  {:.6}%", par * 100.0);
    println!("value at par        {:.2}", at_par.npv(&market)?);
    println!("value held short    {:.2}", short.npv(&market)?);
    let (df_settle, df_maturity) = (df(SETTLEMENT), df(MATURITY));
    let tau = days() / 360.0;
    assert!(
        (value - FACE * (df_maturity - price * df_settle)).abs() < 1e-6,
        "face at maturity less price at settlement"
    );
    assert!(
        (par - (1.0 - df_maturity / df_settle) / tau).abs() < 1e-14,
        "the forward discount as a discount yield"
    );
    assert!(
        at_par.npv(&market)?.abs() < 1e-6,
        "struck at par, worth nothing"
    );
    assert_eq!(short.npv(&market)?, -value);
    // Bought at a discount yield below par, the bill is dear: the buyer overpays.
    assert_eq!(DISCOUNT_YIELD < par, value < 0.0);
    Ok(())
}

// --- 5. Price falls as the discount yield rises -----------------------------
// A ladder of discount yields around the trade. The price moves one for one
// with the yield times the year fraction (it is linear in d), while the
// money-market and bond-equivalent yields stay above it at every level.
fn price_yield_ladder() -> Result<()> {
    println!("discount   price per 100   money-market   bond-equivalent");
    let mut ladder = Vec::new();
    for bp in [-50.0, -25.0, 0.0, 25.0, 50.0] {
        let d = DISCOUNT_YIELD + bp / 10_000.0;
        let quotes = zero_coupon_quotes(&zero("EUR", 108, d, DayCountFraction::Act360)?)?;
        let (p, mm, be) = (
            quotes.unit_price,
            quotes.money_market_yield,
            quotes.bond_equivalent_yield,
        );
        ladder.push(p);
        println!(
            "{:7.4}%   {:13.6}   {:11.6}%   {:14.6}%",
            d * 100.0,
            p * 100.0,
            mm * 100.0,
            be * 100.0
        );
        assert!(mm > d && be > d);
    }
    assert!(
        ladder.windows(2).all(|w| w[0] > w[1]),
        "price falls as the yield rises"
    );
    let steps: Vec<f64> = ladder.windows(2).map(|w| w[0] - w[1]).collect();
    assert!(
        steps.iter().all(|s| (s - steps[0]).abs() < 1e-12),
        "linear in the discount yield: equal steps in price"
    );
    Ok(())
}

fn main() -> Result<()> {
    let bill = zero("EUR", 108, DISCOUNT_YIELD, DayCountFraction::Act360)?;
    let price = one_yield_many_readings(&bill)?;
    methods()?;
    coupon_method_refused();
    against_the_curve(&bill, price)?;
    price_yield_ladder()
}
