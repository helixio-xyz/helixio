//! A range accrual on EURIBOR 3M, coupon and leg, in 6 steps — the Rust twin
//! of `examples/python/rates/range_accrual.py`, step for step on the same
//! verbs.
//!
//! What it is: a coupon that pays a fixed rate only for the days a reference
//! rate spends inside a range. Each calendar day of the period looks at that
//! day's EURIBOR 3M fixing: in range, the day earns the coupon rate; out of
//! range, it earns nothing. The investor is paid an above-market rate for
//! betting that rates stay where they are, and gives the coupon up day by day
//! when they do not.
//!
//! Convention: every calendar day from the accrual start up to, not including,
//! the accrual end observes the fixing of the latest TARGET business day on or
//! before it, so a Friday fixing counts three times. A day is in range when its
//! fixing lies in [lower, upper], bounds included. The coupon pays notional x
//! fixed rate x ACT/360 fraction x days in range / days. A day still to fix is
//! in range with the probability two digital calls give, one at each bound,
//! each replicated as a call spread one basis point wide under the normal
//! (Bachelier) model on the EUR cap vol grid.
//!
//! What it shows:
//!   1. one market from the EUR close and a cap vol grid;
//!   2. one coupon, the fixings it observes and the inputs it declares;
//!   3. its rate by hand: the coupon rate times the expected fraction of days
//!      in range, each day's probability read off a pair of digital calls;
//!   4. the limits: a range around every rate pays the whole coupon, a range
//!      out of reach pays nothing, and two ranges side by side add up;
//!   5. a two-year leg against EURIBOR 3M, and the coupon rate that makes the
//!      exchange fair;
//!   6. shifting the range away from the forwards, either way, loses value.
//!
//! Limitations: the leg is valued coupon by coupon. `swap_from_legs` refuses a
//! range accrual, so the trade here is two legs and not a booked swap.
//!
//! Market: `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) from the shared
//! market in `src/lib.rs`. The cap vol grid and the trade terms below are made
//! up for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example rates-range_accrual

use helixrs::Currency;
use helixrs::Result;
use jiff::civil::{Date, date};
use std::sync::Arc;

use helixio_examples::{EUR_CLOSE, MARKET_DATE, quote_sheet};
use helixrs::{
    AnyCoupon, AnyIndex, Calendar, CollateralSpec, Digital, DigitalStrike, Direction, IborCoupon,
    IborIndex, LagAdjustment, Leg, LegTerms, MarketContext, PaymentRule, Period,
    RangeAccrualCoupon, RatePayoff, RateVolSurface, Schedule, VolConvention, calendar,
    ibor_leg_on_index, index, range_accrual_leg,
};

// Made-up data for illustration, not a market record: normal caplet vols for
// EURIBOR 3M, by expiry in years, one column for the index's 0.25Y tenor.
const CAP_EXPIRIES: [f64; 5] = [0.5, 1.0, 2.0, 3.0, 5.0];
const CAP_TENORS: [f64; 1] = [0.25];
const CAP_VOLS: [f64; 5] = [0.0068, 0.0074, 0.0079, 0.0081, 0.0083];
// Made-up trade terms: 10 million earning 3.40% on the days EURIBOR 3M fixes
// between 2.00% and 3.00%, quarterly for two years.
const INDEX: &str = "EUR-EURIBOR-3M";
const NOTIONAL: f64 = 10_000_000.0;
const COUPON_RATE: f64 = 0.0340;
const LOWER: f64 = 0.0200;
const UPPER: f64 = 0.0300;
const EFFECTIVE: Date = date(2026, 12, 7);
const TERMINATION: Date = date(2028, 12, 7);
// The single coupon studied in steps 2 to 4: the leg's second period.
const START: Date = date(2027, 3, 8);
const END: Date = date(2027, 6, 7);
const PAID: Date = date(2027, 6, 9);

fn eur() -> CollateralSpec {
    CollateralSpec::from(Currency::EUR)
}

fn euribor() -> IborIndex {
    let Some(AnyIndex::Ibor(euribor)) = index(INDEX) else {
        panic!("EUR-EURIBOR-3M is a registered term index");
    };
    euribor
}

/// The leg's present value on `market`, discounted on EUR collateral.
fn npv(leg: &Leg, market: &MarketContext) -> Result<f64> {
    Ok(leg.npv_on(market, &eur())?)
}

/// The `rate` column of the leg's cashflow table on `market`.
fn rates(leg: &Leg, market: &MarketContext) -> Result<Vec<f64>> {
    let table = leg.cashflow_records(market, &eur())?;
    Ok(table["rate"].numbers().expect("numbers").to_vec())
}

/// What the leg declares it needs from a market, as `(role, key)` pairs.
fn market_data_needs(leg: &Leg) -> Vec<(String, String)> {
    let projections = leg.projections();
    let eur = eur();
    leg.risk_factors(&eur, &projections).needs()
}

// --- 1. Mark the EUR market with its cap vols ----------------------------------
// The recipe builds the €STR discount curve and the EURIBOR 3M projection from
// the sheet. A range accrual is a strip of options on daily fixings, so it
// also needs vols: the cap vol grid is joined under the currency it prices.
fn marked() -> Result<MarketContext> {
    let rows: Vec<Vec<f64>> = CAP_VOLS.iter().map(|v| vec![*v]).collect();
    let surface = RateVolSurface::new(
        CAP_EXPIRIES.to_vec(),
        CAP_TENORS.to_vec(),
        &rows,
        VolConvention::Normal,
    )?;
    Ok(MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(eur(), &quote_sheet(&[EUR_CLOSE])?)?
        .with_cap_vols(Currency::EUR, surface))
}

/// The studied coupon with the range [lower, upper].
fn coupon(lower: f64, upper: f64) -> Result<RangeAccrualCoupon> {
    Ok(RangeAccrualCoupon::on_index(
        &euribor(),
        START,
        END,
        PAID,
        NOTIONAL,
        COUPON_RATE,
        "ACT/360".parse()?,
        Currency::EUR,
        Some(lower),
        Some(upper),
        Digital::DEFAULT_GAP,
    )?)
}

/// The rate a coupon is expected to pay, read off its own cashflow row.
fn rate(one: RangeAccrualCoupon, market: &MarketContext) -> Result<f64> {
    let leg = Leg::new(vec![AnyCoupon::RangeAccrual(one)], Direction::Receive);
    Ok(rates(&leg, market)?[0])
}

// --- 2. One coupon and the fixings it observes ---------------------------------
// The period has 91 calendar days but only 63 fixings: a weekend or a holiday
// reads the fixing of the business day before it. Each fixing is listed with
// the number of days that read it. Beyond a discount curve the coupon needs
// the EURIBOR projection, for each day's forward, and the cap vols, for the
// chance that day's fixing lands in range.
fn observed(target: &dyn Calendar) -> Result<Vec<(Date, u32)>> {
    let studied = coupon(LOWER, UPPER)?;
    assert!(
        target.is_business_day(START),
        "the first day reads its own fixing"
    );
    let mut fixings: Vec<(Date, u32)> = Vec::new(); // (fixing date, calendar days reading it)
    let mut day = START;
    while day < END {
        match fixings.last_mut() {
            Some(last) if !target.is_business_day(day) => last.1 += 1,
            _ => fixings.push((day, 1)),
        }
        day = day.tomorrow().expect("a next day");
    }
    let days: u32 = fixings.iter().map(|(_, count)| count).sum();
    let any = AnyCoupon::RangeAccrual(studied.clone());
    let needs = market_data_needs(&Leg::new(vec![any.clone()], Direction::Receive));
    println!(
        "{} from {} to {}, paid {}",
        any.kind(),
        any.accrual_start().expect("it accrues"),
        any.accrual_end().expect("it accrues"),
        any.payment_date()
    );
    println!(
        "{days} days read {} fixings, first {}, last {}",
        fixings.len(),
        fixings[0].0,
        fixings[fixings.len() - 1].0
    );
    println!(
        "three-day fixings {}, accrual fraction {:.8}",
        fixings.iter().filter(|(_, count)| *count == 3).count(),
        any.year_fraction()
    );
    println!("needs {needs:?}");
    assert_eq!(i64::from(days), i64::from((END - START).get_days()));
    assert_eq!(days, 91);
    assert!((any.year_fraction() - f64::from(days) / 360.0).abs() < 1e-15);
    let has = |role: &str, key: &str| needs.iter().any(|(r, k)| r == role && k == key);
    assert!(has("projection", INDEX) && has("cap_vol", "EUR"));
    // The typed coupon carries the same list, which Python rebuilds by calendar.
    let carried: Vec<(Date, u32)> = studied
        .observations
        .iter()
        .map(|o| (o.fixing_date, o.days))
        .collect();
    assert_eq!(carried, fixings);
    Ok(fixings)
}

// --- 3. The rate by hand, one digital pair per fixing ---------------------------
// The chance a fixing ends in range is the chance it ends above the lower
// bound less the chance it ends above the upper. Each is a digital call: a
// EURIBOR coupon fixing that day, made to pay 1 above the strike and nothing
// else, shows the probability as its rate. Weighting each fixing by the days
// that read it gives the expected fraction of days in range, and the coupon
// rate times that fraction is the rate the range accrual reports.
/// P(fixing > strike) for every fixing of the period, off the cap vols.
fn chance_above(
    strike: f64,
    fixings: &[(Date, u32)],
    target: &dyn Calendar,
    market: &MarketContext,
) -> Result<Vec<f64>> {
    let euribor = euribor();
    let mut dailies = Vec::new();
    for (fixing, _) in fixings {
        // EURIBOR fixes for value two days on.
        // Python's `advance(fixing, "2B")` is this count of business days.
        let value = target.add_business_days(*fixing, 2);
        let end = value
            .checked_add(jiff::Span::new().days(30))
            .expect("a date");
        let window_end = euribor.maturity_date(value);
        assert_eq!(
            window_end,
            target.advance(
                value,
                euribor.tenor,
                euribor.business_day_convention,
                euribor.end_of_month
            ),
            "the index's own three months from the value date"
        );
        let day_count: helixrs::DayCountFraction = "ACT/360".parse()?;
        dailies.push(AnyCoupon::Ibor(IborCoupon {
            accrual_start: value,
            accrual_end: end,
            payment_date: end,
            notional: 1.0,
            gearing: 1.0,
            spread: 0.0,
            index: INDEX.to_owned(),
            fixing_date: Some(*fixing),
            day_count,
            accrual: day_count.year_fraction(value, end),
            accrual_start_ordinal: helixrs::dates::ordinal(value),
            accrual_end_ordinal: helixrs::dates::ordinal(end),
            payment_ordinal: helixrs::dates::ordinal(end),
            currency: Currency::EUR,
            fixing_window: Some(helixrs::cashflows::coupons::FixingWindow {
                start: value,
                end: window_end,
                tau: euribor.day_count.year_fraction(value, window_end),
            }),
            interpolation: None,
            payoff: None::<RatePayoff>,
        }));
    }
    let call = DigitalStrike {
        strike,
        payoff: Some(1.0),
        long: true,
    };
    let digital = Leg::new(dailies, Direction::Receive).with_digital(Digital::new(
        Some(call),
        None,
        true,
        Digital::DEFAULT_GAP,
    )?);
    rates(&digital, market)
}

fn by_hand(fixings: &[(Date, u32)], target: &dyn Calendar, market: &MarketContext) -> Result<f64> {
    let low = chance_above(LOWER, fixings, target, market)?;
    let high = chance_above(UPPER, fixings, target, market)?;
    let in_range: Vec<f64> = low.iter().zip(&high).map(|(l, h)| l - h).collect();
    let days: u32 = fixings.iter().map(|(_, count)| count).sum();
    let fraction = fixings
        .iter()
        .zip(&in_range)
        .map(|((_, count), chance)| f64::from(*count) * chance)
        .sum::<f64>()
        / f64::from(days);
    let reported = rate(coupon(LOWER, UPPER)?, market)?;
    let last = in_range[in_range.len() - 1];
    println!(
        "chance in range: first fixing {:.6}%, last fixing {:.6}%",
        in_range[0] * 100.0,
        last * 100.0
    );
    println!(
        "expected fraction of days in range {:.6}%",
        fraction * 100.0
    );
    println!(
        "rate by hand {:.8}%  reported {:.8}%",
        COUPON_RATE * fraction * 100.0,
        reported * 100.0
    );
    assert!(in_range.iter().all(|chance| 0.0 < *chance && *chance < 1.0));
    assert!(
        last < in_range[0],
        "a later fixing has more time to wander out"
    );
    assert!((COUPON_RATE * fraction - reported).abs() < 1e-12);
    Ok(reported)
}

// --- 4. The limits ---------------------------------------------------------------
// A range no fixing can leave pays the whole coupon rate: the trade is a fixed
// coupon. A range no fixing can reach pays nothing. And because each day is
// either below, inside or above, two ranges that share an edge are worth what
// the range spanning both is worth.
fn limits(reported: f64, market: &MarketContext) -> Result<()> {
    let always = rate(coupon(-0.50, 0.50)?, market)?;
    let never = rate(coupon(0.40, 0.50)?, market)?;
    let halves = rate(coupon(0.0100, 0.0250)?, market)? + rate(coupon(0.0250, 0.0400)?, market)?;
    let whole = rate(coupon(0.0100, 0.0400)?, market)?;
    println!(
        "always in range {:.8}%  never in range {:.8}%",
        always * 100.0,
        never * 100.0
    );
    println!(
        "1.00%-2.50% plus 2.50%-4.00% {:.8}%  1.00%-4.00% {:.8}%",
        halves * 100.0,
        whole * 100.0
    );
    assert!((always - COUPON_RATE).abs() < 1e-12 && never.abs() < 1e-12);
    assert!((halves - whole).abs() < 1e-12);
    assert!(
        never < reported && reported < whole && whole < always,
        "a wider range is worth more"
    );
    Ok(())
}

// --- 5. A leg against EURIBOR ------------------------------------------------------
// Eight quarterly coupons, received against paying plain EURIBOR 3M on the
// same schedule. The expected rate falls coupon by coupon: the forwards sit
// mid-range, but the further out a fixing is, the more room it has to leave.
// At 3.40% the range accrual is worth less than the EURIBOR it is swapped for.
// Its value is proportional to the coupon rate, so the fair rate is a ratio.
fn quarterly(target: &Arc<dyn Calendar>) -> Result<(Schedule, Vec<Date>)> {
    let schedule = Schedule::builder(
        EFFECTIVE,
        TERMINATION,
        "3M".parse::<Period>()?,
        target.as_ref(),
    )
    .build()?;
    let pays = schedule.payment_dates(&LagAdjustment::business_days(
        2,
        "Following".parse()?,
        target.clone(),
    ));
    Ok((schedule, pays))
}

/// The range accrual leg, received, its range moved by `shift`: the core's
/// `range_accrual_leg`, paying two business days after each period as Python's
/// explicit payment dates do.
fn range_leg(
    schedule: &Schedule,
    target: &Arc<dyn Calendar>,
    shift: f64,
    fixed_rate: f64,
) -> Result<Leg> {
    let terms = LegTerms {
        notional: NOTIONAL,
        day_count: "ACT/360".parse()?,
        currency: Currency::EUR,
        direction: Direction::Receive,
        payment: PaymentRule::business_days(2, target.clone()),
    };
    Ok(range_accrual_leg(
        schedule,
        &terms,
        &euribor(),
        fixed_rate,
        Some(LOWER + shift),
        Some(UPPER + shift),
        Digital::DEFAULT_GAP,
    )?)
}

fn against_euribor(
    schedule: &Schedule,
    pays: &[Date],
    target: &Arc<dyn Calendar>,
    reported: f64,
    market: &MarketContext,
) -> Result<f64> {
    let eur = eur();
    let terms = LegTerms {
        notional: NOTIONAL,
        day_count: "ACT/360".parse()?,
        currency: Currency::EUR,
        direction: Direction::Pay,
        payment: PaymentRule::business_days(2, target.clone()),
    };
    let floating = ibor_leg_on_index(schedule, &terms, &euribor(), 1.0, 0.0);
    let leg = range_leg(schedule, target, 0.0, COUPON_RATE)?;
    let table = leg.cashflow_records(market, &eur)?;
    let expected = table["rate"].numbers().expect("numbers");
    let pvs = table["pv"].numbers().expect("numbers");
    let paid = table["payment_date"].dates().expect("dates");
    assert!(
        paid.iter()
            .map(|d| d.expect("a payment date"))
            .eq(pays.iter().copied()),
        "the leg pays on the schedule's payment dates"
    );
    for ((paid, expected), pv) in paid.iter().zip(expected).zip(pvs) {
        println!(
            "paid {}  expected rate {:.6}%  pv {pv:.2}",
            paid.expect("a payment date"),
            expected * 100.0
        );
    }
    let (received, paid_away) = (npv(&leg, market)?, npv(&floating, market)?);
    let fair = COUPON_RATE * -paid_away / received;
    println!(
        "range accrual {received:.2}  EURIBOR paid {paid_away:.2}  net {:.2}",
        received + paid_away
    );
    println!("fair coupon rate {:.6}%", fair * 100.0);
    assert!(
        (expected[1] - reported).abs() < 1e-15,
        "the leg's second coupon is the one studied"
    );
    assert!(
        expected.windows(2).all(|pair| pair[0] >= pair[1]) && expected[expected.len() - 1] > 0.0
    );
    assert!((pvs.iter().sum::<f64>() - received).abs() < 1e-6);
    assert!(received + paid_away < 0.0 && fair > COUPON_RATE);
    let at_fair = npv(&range_leg(schedule, target, 0.0, fair)?, market)?;
    assert!((at_fair + paid_away).abs() < 1e-6);
    Ok(received)
}

// --- 6. Shifting the range ---------------------------------------------------------
// The range is one percentage point wide wherever it sits. Centred near the
// forwards it catches the most days; moved up or down it catches fewer, and
// the leg loses value both ways. This is the investor's risk: a range accrual
// is short volatility and hurt by a move in either direction.
fn shifted(
    schedule: &Schedule,
    target: &Arc<dyn Calendar>,
    received: f64,
    market: &MarketContext,
) -> Result<()> {
    let shifts = [-0.0100, -0.0050, 0.0, 0.0050, 0.0100];
    let mut values = Vec::new();
    for shift in shifts {
        let value = npv(&range_leg(schedule, target, shift, COUPON_RATE)?, market)?;
        println!(
            "range {:.2}% to {:.2}%  leg {value:.2}",
            (LOWER + shift) * 100.0,
            (UPPER + shift) * 100.0
        );
        values.push(value);
    }
    assert!(values[0] < values[1] && values[1] < values[2]);
    assert!(values[2] > values[3] && values[3] > values[4] && values[4] > 0.0);
    assert!((values[2] - received).abs() < 1e-9);
    Ok(())
}

fn main() -> Result<()> {
    let market = marked()?;
    println!("{:?}", market.contents());
    let target: Arc<dyn Calendar> = calendar("EUTA")?;
    let fixings = observed(target.as_ref())?;
    let reported = by_hand(&fixings, target.as_ref(), &market)?;
    limits(reported, &market)?;
    let (schedule, pays) = quarterly(&target)?;
    let received = against_euribor(&schedule, &pays, &target, reported, &market)?;
    shifted(&schedule, &target, received, &market)
}
