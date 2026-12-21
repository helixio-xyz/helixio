//! A payment-in-kind bond at the 2 November 2026 close: coupons paid in more
//! bond — the Rust twin of `examples/python/bonds/pik_bond.py`, step for step
//! on the same verbs.
//!
//! What it is: a high-yield or holding-company note whose issuer, short of
//! cash, pays each coupon by issuing the holder more of the same bond. Nothing
//! is paid in cash until maturity: the face grows at every coupon date, and
//! the whole accreted face is redeemed at the end. A leveraged-finance desk
//! prices it as a single long-dated cash flow with a lot of credit in it.
//!
//! Convention: each coupon date capitalises the period's interest into the
//! face: face_after = face_before x (1 + rate x year fraction), the year
//! fraction on the bond's day count. The face is flat between coupon dates, so
//! it compounds at the coupon frequency, not continuously. Prices and the
//! redemption are quoted per 100 of the original (par) face.
//!
//! What it shows:
//!   1. the capitalisation schedule, one row per coupon date;
//!   2. the accreted face compounds, and beats simple interest;
//!   3. one cash flow, the accreted redemption, valued off the €STR curve;
//!   4. a rate that is not positive is refused.
//!
//! Market: `EUR_CLOSE` (made-up €STR and EURIBOR par closes) from the shared
//! market in `src/lib.rs`. The bond is made-up data for illustration, not a
//! market record: a fictional five-year 9.5% semiannual PIK note, issued May
//! 2025.
//!
//! Run:  cargo run -p helixio-examples --example bonds-pik_bond

use helixio_examples::{EUR_CLOSE, MARKET_DATE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, CollateralSpec, Currency, DayCountFraction, Frequency, MarketContext,
    PaymentInKindBond, PikError, Records, YieldCurve, pik_accreted_face, pik_accreted_redemption,
    pik_capitalisations,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: fifteen million of a
// five-year PIK note paying 9.5% a year semiannually on ACT/365 Fixed.
const ISSUE: Date = date(2025, 5, 15);
const MATURITY: Date = date(2030, 5, 15);
const RATE: f64 = 0.095;
const FACE: f64 = 15_000_000.0;

fn payment_in_kind_bond(rate: f64) -> std::result::Result<PaymentInKindBond, PikError> {
    PaymentInKindBond::new(
        Currency::new("EUR").expect("a registered currency"),
        ISSUE,
        MATURITY,
        rate,
        Frequency::SemiAnnual,
        DayCountFraction::Act365Fixed,
        FACE,
    )
}

fn numbers<'a>(table: &'a Records, name: &str) -> &'a [f64] {
    table[name].numbers().expect("a number column")
}

// --- 1. The capitalisation schedule -----------------------------------------
// One row per coupon date: the face going in, the period's year fraction, the
// interest capitalised (face x rate x year fraction) and the face coming out.
// Each row's face after is the next row's face before: the holder's position
// simply grows, and the interest on it grows with it.
fn schedule(pik: &AnyInstrument) -> Result<Records> {
    let table = pik_capitalisations(pik)?;
    println!("{table}");
    let dates = table["date"].dates().expect("a date column");
    let (before, tau, amount, after) = (
        numbers(&table, "face_before"),
        numbers(&table, "year_fraction"),
        numbers(&table, "amount"),
        numbers(&table, "face_after"),
    );
    assert_eq!(dates.len(), 10, "ten semiannual coupon dates in five years");
    assert_eq!(dates[dates.len() - 1], Some(MATURITY));
    for k in 0..dates.len() {
        assert!(
            (amount[k] - before[k] * RATE * tau[k]).abs() < 1e-6,
            "the period's interest on the face going in"
        );
        assert!((after[k] - (before[k] + amount[k])).abs() < 1e-6);
        if k > 0 {
            assert_eq!(
                before[k],
                after[k - 1],
                "each period starts where the last ended"
            );
        }
    }
    Ok(table)
}

// --- 2. The accreted face compounds ------------------------------------------
// The face on any date is the original face grown by every capitalisation on
// or before it, and flat in between. At the close the bond has capitalised
// two coupons (November 2025 and May 2026; November 2026's is two weeks away),
// so the holder already owns more than the original face. By maturity the
// factor is the product of the period factors, which beats simple interest on
// the original face: the coupon earns coupon.
fn the_face_compounds(pik: &AnyInstrument, table: &Records) -> Result<(f64, f64)> {
    let probes = [
        ISSUE,
        date(2026, 2, 1),
        MARKET_DATE,
        date(2028, 8, 1),
        MATURITY,
    ];
    let faces = probes
        .iter()
        .map(|at| pik_accreted_face(pik, *at))
        .collect::<std::result::Result<Vec<f64>, _>>()?;
    for (at, face) in probes.iter().zip(&faces) {
        println!("face on {at}   {face:.2}");
    }
    let after = numbers(table, "face_after");
    let factor = faces[faces.len() - 1] / FACE;
    let years: f64 = numbers(table, "year_fraction").iter().sum();
    println!("factor at maturity       {factor:.10}");
    println!("simple interest 1 + r t  {:.10}", 1.0 + RATE * years);
    assert_eq!(faces[0], FACE);
    assert!(
        faces.windows(2).all(|w| w[0] <= w[1]),
        "the face never shrinks"
    );
    assert_eq!(
        faces[2], after[1],
        "at the close: two capitalisations behind it"
    );
    assert_eq!(faces[faces.len() - 1], after[after.len() - 1]);
    assert!(
        factor > 1.0 + RATE * years,
        "compounding beats simple interest"
    );
    Ok((factor, faces[2]))
}

// --- 3. One cash flow, off the curve -----------------------------------------
// A PIK pays nothing until maturity, when it redeems the accreted face, quoted
// per 100 of par. Its value today is that one flow at the €STR discount
// factor. A real desk would add the issuer's credit spread on top; on the
// risk-free curve this is the value with no default.
fn one_flow_off_the_curve(pik: &AnyInstrument, factor: f64, face_today: f64) -> Result<()> {
    let eur = CollateralSpec::from(Currency::EUR);
    let market =
        MarketContext::new(MARKET_DATE).with_recipe_quotes(&eur, &quote_sheet(&[EUR_CLOSE])?)?;
    let redemption = pik_accreted_redemption(pik)?;
    let value = pik.npv(&market)?;
    let (curve, _) = market
        .curve(&"discount(EUR)".parse()?)
        .expect("the EUR discount curve");
    let df = curve.view::<f64>().discount(MATURITY)?;
    println!("redemption per 100   {redemption:.6}");
    println!("value off the curve  {value:.2}");
    assert!((redemption - 100.0 * factor).abs() < 1e-9);
    assert!(
        (value - redemption / 100.0 * FACE * df).abs() < 1e-6,
        "one flow at its discount factor"
    );
    assert!(
        value > face_today,
        "a 9.5% coupon over a ~2.5% curve: worth more than its face today"
    );
    Ok(())
}

// --- 4. A rate that is not positive is refused ---------------------------------
// A zero rate capitalises nothing (it is a zero-coupon bond under another
// name) and a negative one would shrink the face, which no PIK indenture
// writes. Both are refused at booking.
fn non_positive_rate_refused() {
    let mut refusals = 0;
    for rate in [0.0, -0.01] {
        if let Err(refused @ PikError::NonPositiveRate) = payment_in_kind_bond(rate) {
            refusals += 1;
            println!("rate {:.2}% refused: {refused}", rate * 100.0);
        }
    }
    assert_eq!(refusals, 2);
}

fn main() -> Result<()> {
    let pik = AnyInstrument::from(payment_in_kind_bond(RATE)?);
    let table = schedule(&pik)?;
    let (factor, face_today) = the_face_compounds(&pik, &table)?;
    one_flow_off_the_curve(&pik, factor, face_today)?;
    non_positive_rate_refused();
    Ok(())
}
