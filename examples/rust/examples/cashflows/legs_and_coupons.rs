//! From a schedule to two legs, with every fixed coupon checked by hand — the
//! Rust twin of `examples/python/cashflows/legs_and_coupons.py`, step for step
//! on the same verbs.
//!
//! What it is: the two legs of a EUR swap built from their terms rather than
//! from a template: a schedule of accrual periods, the dates each period pays,
//! a strip of coupons over them, and the side the desk is on. The fixed coupons
//! are then built one at a time and discounted by hand, to show that a leg is
//! nothing more than its coupons.
//!
//! Convention: EUR fixed against EURIBOR 3M on the TARGET calendar. Periods are
//! measured back from the termination date, so an odd first period is the short
//! one (a short front stub); dates roll Modified Following. The fixed leg pays
//! annually on 30E/360, the floating leg quarterly on ACT/360, each two TARGET
//! business days after its period ends. EURIBOR fixes two TARGET days before
//! each period starts and spans three months from its value date.
//!
//! What it shows:
//!   1. one statement from the EUR close to a market that discounts on €STR and
//!      projects EURIBOR 3M;
//!   2. a schedule with a short front stub, read period by period;
//!   3. a payment lag moves each payment two business days past its period end;
//!   4. a fixed and a floating strip over those dates, each on its side;
//!   5. the fixed coupons built one at a time are the same leg, and their
//!      amounts discounted by hand are the strip's value;
//!   6. the floating leg's value is the sum of its cashflow rows;
//!   7. how the stub reads EURIBOR changes the stub's rate and no other.
//!
//! Market: `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) from the shared
//! market in `src/lib.rs`. The trade terms below are made up for illustration.
//!
//! Run:  cargo run -p helixio-examples --example cashflows-legs_and_coupons

use helixrs::Result;
use jiff::civil::{Date, date};
use std::sync::Arc;

use helixio_examples::{EUR_CLOSE, MARKET_DATE, quote_sheet};
use helixrs::{
    AnyCoupon, AnyIndex, Calendar, CollateralSpec, Currency, DayCountFraction, Direction,
    FixedRateCoupon, IborIndex, LagAdjustment, Leg, LegTerms, MarketContext, PaymentRule, Schedule,
    StubRule, YieldCurve, calendar, fixed_rate_leg, ibor_leg_on_index, ibor_leg_with_stubs, index,
};

// Made-up trade terms for illustration: 15 million, receive 2.45% fixed, pay
// EURIBOR 3M, from 14 December 2026 to 15 October 2029.
const NOTIONAL: f64 = 15_000_000.0;
const FIXED_RATE: f64 = 0.0245;
const EFFECTIVE: Date = date(2026, 12, 14);
const TERMINATION: Date = date(2029, 10, 15);

/// The leg's present value on `market`, discounted on EUR collateral.
fn npv(leg: &Leg, market: &MarketContext) -> Result<f64> {
    Ok(leg.npv_on(market, &Currency::EUR.into())?)
}

/// The leg's cashflow rows on `market`: one column per name.
fn rows(leg: &Leg, market: &MarketContext) -> Result<helixrs::Records> {
    Ok(leg.cashflow_records(market, &Currency::EUR.into())?)
}

/// Periods every `frequency` from the effective date to the termination date,
/// measured back from the end, rolled Modified Following on `target`.
fn schedule(frequency: &str, target: &Arc<dyn Calendar>) -> Result<Schedule> {
    Ok(Schedule::builder(
        EFFECTIVE,
        TERMINATION,
        frequency.parse::<helixrs::Period>()?,
        target.as_ref(),
    )
    .with_business_day_convention("ModFollowing".parse()?)
    .with_roll_convention("None".parse()?)
    .with_stub("ShortInitial".parse()?)
    .build()?)
}

/// What a leg's strip needs beyond its schedule: notional, day count,
/// currency, side, and when each period pays.
fn terms(day_count: &str, direction: Direction, target: &Arc<dyn Calendar>) -> Result<LegTerms> {
    Ok(LegTerms {
        notional: NOTIONAL,
        day_count: day_count.parse()?,
        currency: Currency::EUR,
        direction,
        payment: PaymentRule::business_days(2, target.clone()),
    })
}

fn euribor_3m() -> IborIndex {
    let Some(AnyIndex::Ibor(euribor)) = index("EUR-EURIBOR-3M") else {
        panic!("EUR-EURIBOR-3M is a registered term index");
    };
    euribor
}

// --- 1. Mark the EUR market ----------------------------------------------------
// The EUR recipe reads two strips off the sheet: €STR OIS, which builds the
// curve every EUR cash flow collateralised in EUR is discounted on, and
// EURIBOR 3M swaps, which build the curve EURIBOR 3M is projected off. Two
// curves, because since the move to overnight discounting the rate a coupon
// pays and the rate its payment is discounted at are no longer the same rate.
fn mark_the_market() -> Result<MarketContext> {
    let eur = CollateralSpec::from(Currency::EUR);
    let market =
        MarketContext::new(MARKET_DATE).with_recipe_quotes(&eur, &quote_sheet(&[EUR_CLOSE])?)?;
    for (role, key) in market.contents() {
        println!("{role:<11} {key}");
    }
    Ok(market)
}

// --- 2. A schedule with a short front stub ------------------------------------
// A schedule is the accrual periods and nothing else: no rate, no notional, no
// side. Generated backwards from the termination date, every period but the
// first is a whole frequency long; the first takes what is left over. A date
// that lands on a weekend or a TARGET holiday rolls to the next good day,
// unless that crosses a month end (Modified Following). Both legs share an end
// date but not a frequency, so each gets its own schedule.
fn schedules(target: &Arc<dyn Calendar>) -> Result<(Schedule, Schedule)> {
    let annual = schedule("1Y", target)?;
    let quarterly = schedule("3M", target)?;
    println!("annual periods:");
    for (start, end) in annual.periods() {
        println!("  {start}  {end}");
    }
    let (first_start, first_end) = quarterly.periods()[0];
    let days = (first_end - first_start).get_days();
    println!("first quarterly period {first_start} to {first_end}, {days} days");
    assert_eq!(annual.periods()[0].0, EFFECTIVE);
    assert_eq!(quarterly.periods().last().expect("periods").1, TERMINATION);
    assert!(days < 80, "the leftover first period is the short one");
    Ok((annual, quarterly))
}

// --- 3. When each period pays ---------------------------------------------------
// A schedule carries no payment lag: when a period pays belongs to the leg,
// and two legs on one schedule may pay on different lags. Here both pay two
// TARGET business days after the period ends, the usual lag on a cleared
// trade, which gives operations time to confirm the floating amounts.
fn payment_dates(annual: &Schedule, target: &Arc<dyn Calendar>) -> Result<Vec<Date>> {
    let lag = LagAdjustment::business_days(2, "Following".parse()?, target.clone());
    let fixed_pays = annual.payment_dates(&lag);
    for ((_, end), pay) in annual.periods().into_iter().zip(&fixed_pays) {
        println!("  period ends {end}, pays {pay}");
        assert_eq!(*pay, target.add_business_days(end, 2));
    }
    Ok(fixed_pays)
}

// --- 4. Two strips, each on its side -------------------------------------------
// A strip is one coupon per period. The fixed coupon is notional x rate x the
// period's 30E/360 fraction; the floating coupon is the same with EURIBOR in
// place of the rate, fixed two days before the period starts. A leg wraps the
// coupons with the side the desk is on and the collateral key it discounts
// on: the desk receives fixed and pays floating.
fn strips(
    annual: &Schedule,
    quarterly: &Schedule,
    target: &Arc<dyn Calendar>,
) -> Result<(Leg, Leg)> {
    let fixed = fixed_rate_leg(
        annual,
        &terms("30E/360", Direction::Receive, target)?,
        FIXED_RATE,
    );
    let floating = ibor_leg_on_index(
        quarterly,
        &terms("ACT/360", Direction::Pay, target)?,
        &euribor_3m(),
        1.0,
        0.0,
    );
    println!(
        "fixed     {} coupons, {:?}",
        fixed.coupons().len(),
        fixed.direction()
    );
    println!(
        "floating  {} coupons, {:?}",
        floating.coupons().len(),
        floating.direction()
    );
    assert_eq!(fixed.coupons().len(), annual.periods().len());
    assert_eq!(floating.coupons().len(), quarterly.periods().len());
    Ok((fixed, floating))
}

// --- 5. The fixed leg, coupon by coupon ----------------------------------------
// Building each coupon on its own from its accrual dates and its payment date
// gives the same leg the strip gave. A fixed coupon's amount is known today,
// so its value is that amount times the discount factor to its payment date,
// and the leg's value is the sum: the strip's npv is that sum (to round-off
// in the order it is added), not an approximation of it.
fn coupon_by_coupon(
    annual: &Schedule,
    fixed_pays: &[Date],
    fixed: &Leg,
    market: &MarketContext,
) -> Result<f64> {
    let day_count: DayCountFraction = "30E/360".parse()?;
    let by_hand: Vec<AnyCoupon> = annual
        .periods()
        .into_iter()
        .zip(fixed_pays)
        .map(|((start, end), pay)| {
            Ok(AnyCoupon::Fixed(FixedRateCoupon {
                accrual_start: start,
                accrual_end: end,
                payment_date: *pay,
                notional: NOTIONAL,
                fixed_rate: FIXED_RATE,
                day_count,
                accrual: day_count.year_fraction(start, end),
                payment_ordinal: helixrs::dates::ordinal(*pay),
                currency: Currency::EUR,
            }))
        })
        .collect::<Result<_>>()?;
    let (discount, _) = market
        .curve(&"discount(EUR)".parse()?)
        .expect("the EUR discount curve");
    let curve = discount.view::<f64>();
    let mut by_hand_npv = 0.0;
    for coupon in &by_hand {
        let amount = coupon.amount().expect("a fixed amount");
        let df = curve.discount(coupon.payment_date())?;
        println!(
            "  {}  tau {:.6}  amount {amount:12.2}  df {df:.6}",
            coupon.payment_date(),
            coupon.year_fraction()
        );
        assert!((amount - NOTIONAL * FIXED_RATE * coupon.year_fraction()).abs() < 1e-6);
        by_hand_npv += amount * df;
    }
    let fixed_npv = npv(fixed, market)?;
    println!("fixed leg by hand  {by_hand_npv:.2}");
    println!("fixed leg strip    {fixed_npv:.2}");
    assert_eq!(Leg::new(by_hand.clone(), Direction::Receive), *fixed);
    assert!((by_hand_npv - fixed_npv).abs() < 1e-6);
    assert!(
        by_hand[0].year_fraction() < 1.0,
        "the stub accrues less than a year"
    );
    Ok(fixed_npv)
}

// --- 6. The floating leg and its rows ------------------------------------------
// A floating amount is not known until EURIBOR fixes, so the leg projects each
// rate off the EURIBOR 3M curve and discounts on €STR. Its cashflow table
// shows each projected rate, amount and present value, and the present values
// add up to the leg's value. The floating leg is paid, so it is worth less
// than nothing; the swap is the two legs together.
fn floating_rows(floating: &Leg, fixed_npv: f64, market: &MarketContext) -> Result<()> {
    let table = rows(floating, market)?;
    let (pays, rates, pvs) = (
        table["payment_date"].dates().expect("dates"),
        table["rate"].numbers().expect("numbers"),
        table["pv"].numbers().expect("numbers"),
    );
    for i in 0..table.len() {
        println!(
            "  {}  {:.6}  {:14.2}",
            pays[i].expect("a payment date"),
            rates[i],
            pvs[i]
        );
    }
    let floating_npv = npv(floating, market)?;
    println!("floating leg  {floating_npv:.2}");
    println!("swap          {:.2}", fixed_npv + floating_npv);
    assert!((pvs.iter().sum::<f64>() - floating_npv).abs() < 1e-6);
    assert!(fixed_npv > 0.0 && 0.0 > floating_npv);
    Ok(())
}

// --- 7. How the stub reads EURIBOR ---------------------------------------------
// The first quarterly period is about a month long, but EURIBOR 3M is a
// three-month rate. The confirmation elects how the stub reads it: projected
// over the stub's own dates (the default), or at the index's full three-month
// tenor from the stub's start. Only the stub's rate moves; every regular
// coupon reads the same window either way.
fn stub_rules(
    quarterly: &Schedule,
    target: &Arc<dyn Calendar>,
    market: &MarketContext,
) -> Result<()> {
    let floating_rates = |rule: StubRule| -> Result<Vec<f64>> {
        let terms = terms("ACT/360", Direction::Pay, target)?;
        let leg = ibor_leg_with_stubs(quarterly, &terms, &euribor_3m(), 1.0, 0.0, &rule)?;
        Ok(rows(&leg, market)?["rate"]
            .numbers()
            .expect("numbers")
            .to_vec())
    };
    let own = floating_rates(StubRule::OwnAccrual)?;
    let tenor = floating_rates(StubRule::IndexTenor)?;
    println!("stub rate over its own accrual  {:.6}%", own[0] * 100.0);
    println!("stub rate at the index tenor    {:.6}%", tenor[0] * 100.0);
    assert!(own[0] != tenor[0] && own[1..] == tenor[1..]);
    Ok(())
}

fn main() -> Result<()> {
    let market = mark_the_market()?;
    let target: Arc<dyn Calendar> = calendar("EUTA")?;
    let (annual, quarterly) = schedules(&target)?;
    let fixed_pays = payment_dates(&annual, &target)?;
    let (fixed, floating) = strips(&annual, &quarterly, &target)?;
    let fixed_npv = coupon_by_coupon(&annual, &fixed_pays, &fixed, &market)?;
    floating_rows(&floating, fixed_npv, &market)?;
    stub_rules(&quarterly, &target, &market)
}
