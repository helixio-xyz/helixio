//! A credit-linked swap: legs whose cash depends on a name surviving, in eight
//! steps — the Rust twin of `examples/python/credit/credit_linked_swap.py`,
//! step for step on the same verbs.
//!
//! What it is: a swap some of whose legs are tied to a reference entity. A leg
//! may pay whatever happens, pay only while the entity survives, pay on its
//! default, or pay the recovery. Banks use them to wrap a name's credit into a
//! bespoke swap: an enhanced coupon that stops on default, the notional at
//! risk settled as protection would be.
//!
//! Convention: four roles. Independent: discounted as an ordinary leg.
//! Contingent: each payment weighted by survival to it, the coupon accrued to
//! a default settled by a stated rule (halfway, proportional or none).
//! Default: each amount paid on a default in its period times (1 - R).
//! Recovery: the same amount times R. A default payment is made at the
//! default, at the period's end, or at maturity. Recovery is the market's
//! unless the contract fixes it.
//!
//! What it shows: 1. the rates curve; 2. the reference name; 3. the legs; 4.
//! independent and contingent; 5. the coupon accrued to a default; 6. the
//! default role is CDS protection, and default plus recovery ignores R; 7.
//! paying the default later is worth less; 8. the swap is the sum of its legs,
//! and the payer the mirror.
//!
//! Market: `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared market in
//! `src/lib.rs`. The name's hazard and recovery and the swap's terms are
//! made-up data for illustration, not a market record; the reference entity is
//! fictional.
//!
//! Run:  cargo run -p helixio-examples --example credit-credit_linked_swap

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::Result;
use helixrs::cashflows::coupons::Redemption;
use helixrs::{
    AccrualOnDefault, AnyCoupon, AnyInstrument, CollateralSpec, CreditCurveId, CreditDefaultSwap,
    CreditLinkedSwap, Currency, DayCountFraction, DefaultPaymentTime, Direction, FlatHazard, Leg,
    LegRole, LegTerms, MarketContext, PaymentRule, RoleLeg, Schedule, Survival, cds_standard,
    fixed_rate_leg,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record. A fictional shipping
// group, Meridian Lines, on a flat 2% hazard with 40% recovery, and a five-year
// swap on 10 million: 4.75% annual coupons, 30/360, paid each 20 December.
const MERIDIAN: &str = "MERIDIAN/SeniorUnSec/XR14/USD";
const HAZARD: f64 = 0.020;
const RECOVERY: f64 = 0.40;
const NOTIONAL: f64 = 10_000_000.0;
const RATE: f64 = 0.0475;

fn dates() -> Vec<Date> {
    std::iter::once(date(2026, 12, 21))
        .chain((1..6).map(|i| date(2026 + i, 12, 20)))
        .collect()
}

/// The rates market with Meridian on a flat `hazard`.
fn name_on(rates: &MarketContext, hazard: f64, recovery: f64) -> Result<MarketContext> {
    let curve = Survival::FlatHazard(FlatHazard::new(
        MARKET_DATE,
        hazard,
        DayCountFraction::Act365Fixed,
    )?);
    Ok(rates
        .clone()
        .with_credit_curve(MERIDIAN.parse()?, curve, Some(recovery)))
}

/// The terms a swap books its legs under: the accrual rule and when a default pays.
#[derive(Clone, Copy)]
struct Terms {
    accrual: AccrualOnDefault,
    paid: DefaultPaymentTime,
}

const STANDARD: Terms = Terms {
    accrual: AccrualOnDefault::Halfway,
    paid: DefaultPaymentTime::AtDefault,
};

/// A credit-linked swap on Meridian paying `legs`, each a (leg, role) pair.
fn swap(legs: &[(&Leg, LegRole)], terms: Terms) -> Result<AnyInstrument> {
    let usd: Currency = Currency::USD;
    let collateral = CollateralSpec::from(usd);
    let legs = legs
        .iter()
        .map(|(leg, role)| RoleLeg::new((*leg).clone(), *role, collateral.clone()))
        .collect();
    let credit: CreditCurveId = MERIDIAN.parse()?;
    let swap = CreditLinkedSwap::new(
        credit,
        usd,
        collateral,
        legs,
        terms.accrual,
        None,
        terms.paid,
    )?;
    Ok(AnyInstrument::from(swap))
}

/// The coupon leg on `schedule`, on `direction`'s side.
fn coupon_leg(schedule: &Schedule, usd: Currency, direction: Direction) -> Leg {
    let terms = LegTerms {
        notional: NOTIONAL,
        day_count: DayCountFraction::Thirty360,
        currency: usd,
        direction,
        payment: PaymentRule::none(),
    };
    fixed_rate_leg(schedule, &terms, RATE)
}

/// The notional as one dated amount at maturity, on `direction`'s side.
fn principal_leg(usd: Currency, direction: Direction) -> Leg {
    let maturity = *dates().last().expect("a maturity");
    let flow = Redemption {
        payment_date: maturity,
        payment_ordinal: helixrs::dates::ordinal(maturity),
        amount: NOTIONAL,
        currency: usd,
    };
    Leg::new(vec![AnyCoupon::Redemption(flow)], direction)
}

// --- 1. Mark the rates curve ---------------------------------------------------
// Every leg, whatever its role, discounts on USD SOFR OIS.
fn mark_the_rates(usd: Currency) -> Result<MarketContext> {
    let rates = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    println!("rates: {:?}", &rates.contents()[..2]);
    Ok(rates)
}

// --- 2. The reference name -------------------------------------------------------
// Meridian's survival curve, keyed by its full identity, with the recovery the
// market assumes. A second market on a zero hazard is the same name unable to
// default: the reference every credit effect is measured from.
fn the_name(rates: &MarketContext) -> Result<(MarketContext, MarketContext)> {
    let (market, riskless) = (
        name_on(rates, HAZARD, RECOVERY)?,
        name_on(rates, 0.0, RECOVERY)?,
    );
    let (_, recovery) = market.credit_curve(&MERIDIAN.parse()?)?;
    println!(
        "{MERIDIAN} at a {:.1}% hazard, recovering {:.0}%",
        HAZARD * 100.0,
        recovery.expect("pinned with its recovery") * 100.0
    );
    Ok((market, riskless))
}

// --- 3. The legs --------------------------------------------------------------------
// A fixed leg of five annual coupons, received, from a schedule the swap states
// date by date; and the notional as one dated amount at maturity. A leg is
// just cash on dates: what the name does to it is the role it is given below.
fn the_legs(usd: Currency) -> Result<(Schedule, Leg, Leg)> {
    let schedule = Schedule::from_dates(dates())?;
    let coupons = coupon_leg(&schedule, usd, Direction::Receive);
    let principal = principal_leg(usd, Direction::Receive);
    println!(
        "{} coupons of {:.2}% on {NOTIONAL:.0}, the notional on {}",
        schedule.dates.len() - 1,
        RATE * 100.0,
        schedule.dates[schedule.dates.len() - 1]
    );
    Ok((schedule, coupons, principal))
}

// --- 4. Independent and contingent --------------------------------------------------
// An independent leg ignores the name: it is worth the same on any credit
// curve. A contingent leg pays each coupon only if the name survives to it, so
// credit risk lowers it; where the name cannot default, the two agree.
fn independent_and_contingent(
    coupons: &Leg,
    market: &MarketContext,
    riskless: &MarketContext,
) -> Result<f64> {
    let independent = swap(&[(coupons, LegRole::Independent)], STANDARD)?.npv(market)?;
    let contingent = swap(&[(coupons, LegRole::Contingent)], STANDARD)?.npv(market)?;
    let certain = swap(&[(coupons, LegRole::Contingent)], STANDARD)?.npv(riskless)?;
    println!("independent {independent:.2}  contingent {contingent:.2}  no default {certain:.2}");
    assert_eq!(
        independent,
        swap(&[(coupons, LegRole::Independent)], STANDARD)?.npv(riskless)?
    );
    assert!(contingent < independent);
    assert!((certain - independent).abs() < 1e-6);
    Ok(contingent)
}

// --- 5. The coupon accrued to a default --------------------------------------------
// A default between coupon dates interrupts a coupon. Settling its accrual to
// the default date pays part of it: half a period's worth under the halfway
// rule, the exact share under the proportional rule; settling none pays
// nothing. The halfway rule is the default for a contingent leg.
fn accrual_to_default(coupons: &Leg, market: &MarketContext, contingent: f64) -> Result<()> {
    let under = |accrual| -> Result<f64> {
        Ok(swap(
            &[(coupons, LegRole::Contingent)],
            Terms {
                accrual,
                ..STANDARD
            },
        )?
        .npv(market)?)
    };
    let (halfway, proportional, none) = (
        under(AccrualOnDefault::Halfway)?,
        under(AccrualOnDefault::Proportional)?,
        under(AccrualOnDefault::None)?,
    );
    println!(
        "accrual to default: halfway {halfway:.2}, proportional {proportional:.2}, none {none:.2}"
    );
    assert_eq!(halfway, contingent);
    assert!(none < proportional && none < halfway);
    assert!((halfway - proportional).abs() < (halfway - none) / 10.0);
    Ok(())
}

// --- 6. The default and recovery roles -----------------------------------------------
// The notional in the default role pays notional x (1 - R) on a default before
// maturity: it is the protection leg of a CDS on the same dates, here one at a
// zero coupon so the premium leg is empty. In the recovery role it pays
// notional x R instead; the two together pay the notional on default whatever
// the recovery, so their sum does not move when R does.
fn default_and_recovery(
    usd: Currency,
    principal: &Leg,
    rates: &MarketContext,
    market: &MarketContext,
) -> Result<f64> {
    let protection = swap(&[(principal, LegRole::Default)], STANDARD)?.npv(market)?;
    let maturity = *dates().last().expect("a maturity");
    let cds = CreditDefaultSwap::standard(
        &cds_standard(),
        MARKET_DATE,
        "MERIDIAN",
        usd,
        maturity,
        NOTIONAL,
    )
    .with_coupon(0.0)
    .build()
    .expect("a standard contract");
    let cds = AnyInstrument::Cds(cds).npv(market)?;
    println!("default role {protection:.2}  against CDS protection {cds:.2}");
    assert!(
        (protection / cds - 1.0).abs() < 1e-3,
        "the same protection, one day longer"
    );
    let low = name_on(rates, HAZARD, 0.25)?;
    let both = |m: &MarketContext| -> Result<f64> {
        Ok(swap(&[(principal, LegRole::Default)], STANDARD)?.npv(m)?
            + swap(&[(principal, LegRole::Recovery)], STANDARD)?.npv(m)?)
    };
    let (at_40, at_25) = (both(market)?, both(&low)?);
    println!("default + recovery at 40% {at_40:.2}, at 25% {at_25:.2}");
    assert!((at_40 - at_25).abs() < 1e-6);
    assert!(
        swap(&[(principal, LegRole::Default)], STANDARD)?.npv(&low)? > protection,
        "less recovered, more lost"
    );
    Ok(protection)
}

// --- 7. When the default is paid -------------------------------------------------------
// Paid at the default, at the end of its period, or only at maturity: the same
// amount, later, so discounted more and worth less.
fn when_paid(principal: &Leg, market: &MarketContext, protection: f64) -> Result<()> {
    let paid = |paid| -> Result<f64> {
        Ok(swap(&[(principal, LegRole::Default)], Terms { paid, ..STANDARD })?.npv(market)?)
    };
    let (at_default, at_period_end, at_maturity) = (
        paid(DefaultPaymentTime::AtDefault)?,
        paid(DefaultPaymentTime::AtPeriodEnd)?,
        paid(DefaultPaymentTime::AtMaturity)?,
    );
    println!(
        "default paid: at default {at_default:.2}, at period end {at_period_end:.2}, at maturity {at_maturity:.2}"
    );
    assert_eq!(at_default, protection);
    assert!(at_default > at_period_end && at_period_end >= at_maturity);
    Ok(())
}

// --- 8. The whole swap ------------------------------------------------------------------
// The investor's swap: contingent coupons, and the notional at risk sold as
// protection, a default leg paid. Each role is valued on its own, so the swap
// is the sum of its single-leg swaps; the bank that is the other side holds
// every leg paid instead of received and is worth the opposite.
fn whole_swap(
    usd: Currency,
    schedule: &Schedule,
    (coupons, principal): (&Leg, &Leg),
    market: &MarketContext,
    (contingent, protection): (f64, f64),
) -> Result<()> {
    let paid_principal = principal_leg(usd, Direction::Pay);
    let investor = swap(
        &[
            (coupons, LegRole::Contingent),
            (&paid_principal, LegRole::Default),
        ],
        STANDARD,
    )?
    .npv(market)?;
    let paid_coupons = coupon_leg(schedule, usd, Direction::Pay);
    let bank = swap(
        &[
            (&paid_coupons, LegRole::Contingent),
            (principal, LegRole::Default),
        ],
        STANDARD,
    )?
    .npv(market)?;
    println!("investor {investor:.2}  bank {bank:.2}");
    assert!((investor - (contingent - protection)).abs() < 1e-6);
    assert!((bank + investor).abs() < 1e-6);
    Ok(())
}

fn main() -> Result<()> {
    let usd: Currency = Currency::USD;
    let rates = mark_the_rates(usd)?;
    let (market, riskless) = the_name(&rates)?;
    let (schedule, coupons, principal) = the_legs(usd)?;
    let contingent = independent_and_contingent(&coupons, &market, &riskless)?;
    accrual_to_default(&coupons, &market, contingent)?;
    let protection = default_and_recovery(usd, &principal, &rates, &market)?;
    when_paid(&principal, &market, protection)?;
    whole_swap(
        usd,
        &schedule,
        (&coupons, &principal),
        &market,
        (contingent, protection),
    )
}
