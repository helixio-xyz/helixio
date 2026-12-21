//! Eight contracts on one explicit EUR payment schedule at the 2 November 2026
//! close, in seven steps — the Rust twin of
//! `examples/python/rates/scheduled_products.py`, step for step on the same
//! verbs.
//!
//! What it is: most swaps are booked from a template: a start, a tenor, and
//! the market's conventions fill in the dates. A scheduled contract is the
//! other kind. Its term sheet lists every date, and its rate, notional or
//! reset pattern may change from one period to the next. This example books
//! nine of them on one list of dates: a swap whose fixed rate steps up, the
//! right to enter it or cancel it, the same swap with two EURIBOR resets per payment, a
//! swap of inflation-indexed coupons against EURIBOR, two notes paying the
//! five-year swap rate, one repaid at maturity and one in instalments, a swap
//! of EURIBOR 3M against EURIBOR 6M, and a bond whose face is drawn in stages.
//!
//! Convention: every leg accrues on Act/360 between the listed dates and pays
//! on each period's end date. EURIBOR 3M fixes two TARGET days before each
//! period and is discounted on €STR. The EUR-EURIBOR-3M-IRS template supplies
//! the index and the exercise calendar; the legs supply everything else.
//! Grouped resets compound within a payment: (1 + L1 t1)(1 + L2 t2) - 1. An
//! indexed coupon pays its real rate scaled by I(t - 3 months) / I(base), and
//! the indexed principal the same ratio of the notional. The exercise right is
//! valued on a one-factor Hull-White lattice and the swap-rate (CMS) coupons
//! by replication off the swaption vols. The float-float swap and the
//! drawdown bond use every second date: EURIBOR 6M fixes two TARGET days
//! before each half-year period, and the bond shows each later drawing as a
//! negative principal row on the date it is paid out.
//!
//! What it shows:
//!   1. a EUR market marked from the close, with the model, vols and price
//!      index the first six contracts read;
//!   2. a swap whose fixed rate steps up: the fixed side rebuilt from each
//!      step;
//!   3. the right to enter it on either of two dates: worth more than the
//!      right on one date alone;
//!   4. two resets per payment: each grouped coupon rebuilt from its two
//!      quarterly rates;
//!   5. inflation-indexed coupons against EURIBOR: exchanging full principal
//!      or only its growth is worth the same;
//!   6. a bullet and an amortising swap-rate note: each repays its face, and
//!      each is worth its rows;
//!   7. a float-float swap and a drawdown bond: the swap is its two legs, on a
//!      EURIBOR 6M curve solved for it, and the bond is its rows discounted by
//!      hand.
//!
//! Market: `EUR_CLOSE` (made-up €STR OIS and EURIBOR 3M swap closes) and
//! `EUR_HICPXT` (made-up index prints) from the shared market in `src/lib.rs`.
//! The swaption vols, the Hull-White parameters, the forward index levels, the
//! EURIBOR 6M swap closes and every trade term are made-up data for
//! illustration, not a market record. The shared market holds no EURIBOR 6M
//! curve, so step 7 solves one from those closes.
//!
//! Where the twins differ: Python's `legs.fixed_rate_leg` and `legs.cms_leg`
//! take one rate or notional per period; the core's take one for the whole
//! strip, so the stepped rates and amortising notionals are written onto the
//! coupons here. Python's `legs.cpi_leg` is a helper of the Python binding:
//! the core has no public `cpi_leg`, only the `CpiCoupon` it is made of, so
//! this twin builds the strip coupon by coupon in its own `cpi_leg` below.
//! Python's `curves.InflationCurve` is `PiecewiseInflation`, and its
//! `calibration.curve(..., discount=)` is `calibrate_with`.
//!
//! Run:  cargo run -p helixio-examples --example rates-scheduled_products

use helixio_examples::{EUR_CLOSE, EUR_HICPXT, MARKET_DATE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyCoupon, AnyInstrument, AnyTemplate, CollateralSpec, CpiCoupon, Currency, DayCountFraction,
    Direction, Inflation, Leg, LegTerms, MarketContext, PaymentRule, Period, PiecewiseInflation,
    RateVolSurface, Records, ResetCompounding, Schedule, SwapIndex, VolConvention,
    calibrate_with_on, cms_leg, fixed_rate_leg, ibor_leg_on_index, par_calibration_instruments,
    template,
};
use jiff::civil::{Date, date};

// The term sheet's dates: eight quarterly periods from Thursday 4 February
// 2027, each date a TARGET business day.
const DATES: [Date; 9] = [
    date(2027, 2, 4),
    date(2027, 5, 4),
    date(2027, 8, 4),
    date(2027, 11, 4),
    date(2028, 2, 4),
    date(2028, 5, 4),
    date(2028, 8, 4),
    date(2028, 11, 6),
    date(2029, 2, 5),
];
const NOTIONAL: f64 = 20e6;
// Made-up terms: a fixed rate stepping up 15bp every half year; a 0.60% real
// coupon on the September 2026 index level; a note repaid in eight equal parts.
const STEPS: [f64; 8] = [
    0.0240, 0.0240, 0.0255, 0.0255, 0.0270, 0.0270, 0.0285, 0.0285,
];
const REAL_COUPON: f64 = 0.006;
const LAG_MONTHS: u32 = 3;
// Made-up data for illustration, not a market record: normal swaption vols by
// expiry (rows, years) and swap tenor (columns, years); Hull-White mean
// reversion 3% and a short-rate vol of 85bp a year; and HICPxT levels the index
// curve passes through after the last print, about 2% a year.
const EXPIRIES: [f64; 4] = [0.5, 1.0, 2.0, 5.0];
const TENORS: [f64; 3] = [2.0, 10.0, 30.0];
const VOLS: [[f64; 3]; 4] = [
    [0.0072, 0.0069, 0.0064],
    [0.0075, 0.0071, 0.0066],
    [0.0078, 0.0073, 0.0068],
    [0.0080, 0.0075, 0.0070],
];
const MEAN_REVERSION: f64 = 0.03;
const SIGMA: f64 = 0.0085;
const FORWARD_LEVELS: [(Date, f64); 3] = [
    (date(2027, 7, 1), 106.10),
    (date(2028, 7, 1), 108.20),
    (date(2029, 7, 1), 110.35),
];
const CODE: &str = "EUR-EURIBOR-3M-IRS";
const PRICE_INDEX: &str = "EUR-HICPXT";
// Made-up data for illustration, not a market record: EURIBOR 6M swap closes,
// some 8bp to 11bp above the 3M swaps on the shared sheet (the same closes as
// rates/float_float_swaption).
const EURIBOR_6M_CLOSE: [(&str, f64); 6] = [
    ("1Y", 0.02642),
    ("2Y", 0.02625),
    ("3Y", 0.02648),
    ("5Y", 0.02731),
    ("7Y", 0.02823),
    ("10Y", 0.02957),
];
// Made-up terms: EURIBOR 6M paid less 8bp; a 3.50% bond whose face is drawn in
// four equal parts, one at the start of each half-year period.
const BASIS_SPREAD: f64 = -0.0008;
const BOND_COUPON: f64 = 0.035;

/// The terms every strip shares: the notional on Act/360, paid on each
/// period's end date.
fn terms(direction: Direction) -> LegTerms {
    LegTerms {
        currency: Currency::EUR,
        day_count: DayCountFraction::Act360,
        notional: NOTIONAL,
        direction,
        payment: PaymentRule::none(),
    }
}

/// The last published HICPxT level, the base of the indexed leg.
fn last_level() -> f64 {
    EUR_HICPXT[EUR_HICPXT.len() - 1].1
}

/// A CPI coupon strip over `schedule`, one coupon per period. The core has no
/// public `cpi_leg` (Python's is a helper of its binding), so each
/// `CpiCoupon` is written out here.
fn cpi_leg(schedule: &Schedule, terms: &LegTerms) -> Leg {
    let coupons = schedule
        .dates
        .windows(2)
        .map(|w| {
            AnyCoupon::Cpi(CpiCoupon {
                accrual_start: w[0],
                accrual_end: w[1],
                payment_date: w[1],
                payment_ordinal: helixrs::dates::ordinal(w[1]),
                currency: terms.currency,
                day_count: terms.day_count,
                notional: terms.notional,
                accrual: terms.day_count.year_fraction(w[0], w[1]),
                fixed_rate: REAL_COUPON,
                index: PRICE_INDEX.into(),
                base_index: last_level(),
                lag_months: LAG_MONTHS,
            })
        })
        .collect();
    Leg::new(coupons, terms.direction)
}

/// A table's numeric column.
fn numbers(table: &Records, name: &str) -> Vec<f64> {
    table[name].numbers().expect("numbers").to_vec()
}

// --- 1. Mark the EUR market ----------------------------------------------------
// The recipe builds the €STR discount curve and the EURIBOR 3M projection from
// the close. The rest is joined by hand, each piece for one contract: the
// Hull-White parameters for the exercise right, the swaption vols for the
// swap-rate coupons, and the price index curve, which starts at the last
// published level (September 2026), for the indexed coupons.
fn mark_the_market() -> Result<(MarketContext, Schedule, AnyTemplate)> {
    let close = MARKET_DATE;
    let (last_month, _) = EUR_HICPXT[EUR_HICPXT.len() - 1];
    let mut nodes = vec![(last_month, last_level())];
    nodes.extend(FORWARD_LEVELS.iter().map(|(month, level)| (*month, *level)));
    let surface = RateVolSurface::new(
        EXPIRIES.to_vec(),
        TENORS.to_vec(),
        &VOLS.iter().map(|row| row.to_vec()).collect::<Vec<_>>(),
        VolConvention::Normal,
    )?;
    let hicp = Inflation::Piecewise(PiecewiseInflation::new(
        close,
        &nodes,
        "linear".parse()?,
        "ACT/365.FIXED".parse()?,
    )?);
    let market = MarketContext::new(close)
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?
        .with_hull_white(Currency::EUR, MEAN_REVERSION, SIGMA)
        .with_swaption_vols(Currency::EUR, surface)
        .with_inflation_curve(PRICE_INDEX, hicp);
    println!("market holds: {:?}", market.contents());
    let schedule = Schedule::from_dates(DATES.to_vec())?;
    assert_eq!(schedule.dates.len(), STEPS.len() + 1, "one period per step");
    Ok((market, schedule, template(CODE)?))
}

// --- 2. A swap whose fixed rate steps up ---------------------------------------
// The fixed leg takes one rate per period; the floating leg is plain EURIBOR
// 3M on the same dates. Each fixed coupon is notional x its own rate x its
// year fraction, so the fixed side is rebuilt step by step from the discount
// factors, and the swap is its two legs.
fn stepped_swap(
    market: &MarketContext,
    schedule: &Schedule,
    irs: &AnyTemplate,
) -> Result<(Leg, Leg, AnyInstrument, f64)> {
    let AnyTemplate::Vanilla(vanilla) = irs else {
        unreachable!("a fixed against IBOR swap template")
    };
    let mut strip = fixed_rate_leg(schedule, &terms(Direction::Pay), 0.0)
        .coupons()
        .to_vec();
    for (coupon, rate) in strip.iter_mut().zip(STEPS) {
        if let AnyCoupon::Fixed(c) = coupon {
            c.fixed_rate = rate;
        }
    }
    let fixed = Leg::new(strip, Direction::Pay);
    let floating = ibor_leg_on_index(
        schedule,
        &terms(Direction::Receive),
        &vanilla.float_index,
        1.0,
        0.0,
    );
    let stepped = irs.nonstandard_swap(
        &fixed,
        &floating,
        CollateralSpec::from(Currency::EUR),
        false,
        false,
    )?;
    let taus = numbers(
        &fixed.cashflow_records(market, &Currency::EUR.into())?,
        "year_fraction",
    );
    let mut by_hand = 0.0;
    for ((rate, tau), paid) in STEPS.iter().zip(&taus).zip(&schedule.dates[1..]) {
        by_hand -=
            NOTIONAL * rate * tau * market.discount_factor(Currency::EUR, Currency::EUR, *paid)?;
    }
    let value = stepped.npv(market)?;
    let (fixed_value, floating_value) = (
        fixed.npv_on(market, &Currency::EUR.into())?,
        floating.npv_on(market, &Currency::EUR.into())?,
    );
    println!("stepped swap {value:.2}: fixed {fixed_value:.2}, EURIBOR {floating_value:.2}");
    assert!(
        (fixed_value - by_hand).abs() < 1e-6,
        "the fixed side is its steps, discounted"
    );
    assert!(
        (value - (fixed_value + floating_value)).abs() < 1e-6,
        "the swap is its two legs"
    );
    Ok((fixed, floating, stepped, value))
}

// --- 3. The right to enter it --------------------------------------------------
// The holder may enter the swap at its start, or a year later into the four
// periods that remain. The lattice exercises on whichever date is worth more
// as rates turn out, so two dates are worth more than either alone, and a
// right is never worth less than nothing.
fn the_right_to_enter(
    market: &MarketContext,
    irs: &AnyTemplate,
    stepped: &AnyInstrument,
    value: f64,
) -> Result<()> {
    let (start, a_year_on) = (DATES[0], DATES[4]);
    let right = |dates: Vec<_>| -> Result<f64> {
        let rebates = vec![0.0; dates.len()];
        Ok(irs
            .nonstandard_swaption(stepped, dates, rebates, 0)?
            .npv(market)?)
    };
    let scheduled_callable_swap = |option: AnyInstrument| -> Result<AnyInstrument> {
        let AnyInstrument::BermudanSwaption(b) = option else {
            unreachable!()
        };
        let swap = helixrs::CallableSwap::scheduled(&b, helixrs::CallableBy::Holder)?;
        Ok(AnyInstrument::from(swap))
    };
    let option = irs.nonstandard_swaption(stepped, vec![start, a_year_on], vec![0.; 2], 0)?;
    let either = option.npv(market)?;
    let cancellable = scheduled_callable_swap(option)?.npv(market)?;
    assert!(cancellable >= value);
    println!("holder can cancel {cancellable:.2}");
    let first_only = right(vec![start])?;
    let second_only = right(vec![a_year_on])?;
    println!(
        "exercise on either date {either:.2}; first only {first_only:.2}; second only {second_only:.2}"
    );
    assert!(
        either >= first_only.max(second_only) && first_only.max(second_only) > 0.0,
        "a second date cannot hurt"
    );
    assert!(
        either > value,
        "the right is worth more than the obligation"
    );
    Ok(())
}

// --- 4. Two resets per payment -------------------------------------------------
// Group the eight quarterly EURIBOR periods in pairs: the same eight fixings,
// but four payments, each compounding its two resets. The grouped amount is
// N x ((1 + L1 t1)(1 + L2 t2) - 1), rebuilt here from the quarterly rows. The
// first reset of each pair is paid a quarter later than before, with interest
// at EURIBOR rather than €STR, so the swap is worth slightly more.
fn two_resets_per_payment(
    market: &MarketContext,
    irs: &AnyTemplate,
    fixed: &Leg,
    floating: &Leg,
    value: f64,
) -> Result<()> {
    let paired = floating.group_resets(2, ResetCompounding::SpreadExclusive)?;
    let grouped = irs.multiple_reset_swap(fixed, &paired, CollateralSpec::from(Currency::EUR))?;
    let quarterly = floating.cashflow_records(market, &Currency::EUR.into())?;
    let (rates, taus) = (
        numbers(&quarterly, "rate"),
        numbers(&quarterly, "year_fraction"),
    );
    let amounts = numbers(
        &paired.cashflow_records(market, &Currency::EUR.into())?,
        "amount",
    );
    for (i, amount) in amounts.iter().enumerate() {
        let growth: f64 = (2 * i..2 * i + 2)
            .map(|j| 1.0 + rates[j] * taus[j])
            .product();
        assert!(
            (amount - NOTIONAL * (growth - 1.0)).abs() < 1e-6,
            "a grouped coupon compounds its two resets"
        );
    }
    println!("{} grouped payments: {amounts:.2?}", amounts.len());
    let grouped_value = grouped.npv(market)?;
    println!("grouped swap {grouped_value:.2}; quarterly swap {value:.2}");
    assert_eq!(amounts.len() * 2, rates.len());
    assert!(
        grouped_value > value,
        "compounding at EURIBOR beats discounting at €STR"
    );
    Ok(())
}

// --- 5. Indexed coupons against EURIBOR ----------------------------------------
// The indexed leg pays a 0.60% real coupon scaled by the index, and at
// maturity the notional's growth with the index. Settling the growth only, or
// exchanging the full indexed principal against the full nominal one, is the
// same cash: the two notionals cancel on the last date.
fn indexed_coupons(
    market: &MarketContext,
    schedule: &Schedule,
    irs: &AnyTemplate,
    floating: &Leg,
) -> Result<()> {
    let real = cpi_leg(schedule, &terms(Direction::Pay));
    let indexed =
        irs.periodic_cpi_swap(&real, floating, CollateralSpec::from(Currency::EUR), true)?;
    let exchanged =
        irs.periodic_cpi_swap(&real, floating, CollateralSpec::from(Currency::EUR), false)?;
    let rows = indexed.cashflow_records(market)?;
    let kinds = rows["kind"].text().expect("text");
    let at = kinds
        .iter()
        .position(|kind| kind == "CpiRedemption")
        .expect("an indexed principal row");
    let uplift = numbers(&rows, "amount")[at];
    let indexed_value = indexed.npv(market)?;
    println!("indexed swap {indexed_value:.2}; index growth paid at maturity {uplift:.2}");
    assert!(
        (indexed_value - exchanged.npv(market)?).abs() < 1e-6,
        "the notionals cancel"
    );
    assert!(
        0.0 < uplift && uplift < NOTIONAL,
        "growth only: the uplift, not the principal"
    );
    Ok(())
}

// --- 6. A bullet and an amortising swap-rate note ------------------------------
// Both notes pay the five-year swap rate each quarter. The bullet repays its
// face on the last date; the amortising note repays an eighth on every payment
// date and pays its coupon on what is left. Either way the principal rows add
// up to the face, and the note is worth its rows.
fn swap_rate_notes(market: &MarketContext, schedule: &Schedule, irs: &AnyTemplate) -> Result<()> {
    let index = SwapIndex::new(CODE, "5Y".parse()?)?;
    // Quarterly coupons on the five-year EUR swap rate, on the full face.
    let swap_rate_leg = cms_leg(schedule, &terms(Direction::Receive), &index, 1.0, 0.0, 0.01);
    let mut reducing = swap_rate_leg.coupons().to_vec();
    let eighths_left = [8.0, 7.0, 6.0, 5.0, 4.0, 3.0, 2.0, 1.0];
    for (coupon, left) in reducing.iter_mut().zip(eighths_left) {
        if let AnyCoupon::Cms(c) = coupon {
            c.notional = NOTIONAL * left / 8.0;
        }
    }
    let bullet = irs.cms_rate_bond(&swap_rate_leg, CollateralSpec::from(Currency::EUR), 1.0)?;
    let amortising = irs.amortising_cms_rate_bond(
        &Leg::new(reducing, Direction::Receive),
        CollateralSpec::from(Currency::EUR),
    )?;
    for (name, note) in [("bullet", &bullet), ("amortising", &amortising)] {
        let table = note.cashflow_records(market)?;
        let kinds = table["kind"].text().expect("text");
        let (amounts, pvs) = (numbers(&table, "amount"), numbers(&table, "pv"));
        let of_kind = |wanted: &str| -> Vec<f64> {
            kinds
                .iter()
                .zip(&amounts)
                .filter(|(kind, _)| *kind == wanted)
                .map(|(_, amount)| *amount)
                .collect()
        };
        let repaid = of_kind("Redemption");
        let coupons: f64 = of_kind("Cms").iter().sum();
        let worth = note.npv(market)?;
        println!(
            "{name}: {} repayments, coupons {coupons:.2}, value {worth:.2}",
            repaid.len()
        );
        assert!(
            (repaid.iter().sum::<f64>() - NOTIONAL).abs() < 1e-6,
            "the principal rows repay the face"
        );
        assert!(
            (pvs.iter().sum::<f64>() - worth).abs() < 1e-6,
            "the note is worth its rows"
        );
    }
    assert!(
        amortising.npv(market)? < bullet.npv(market)?,
        "the swap rate is above the €STR curve, so principal left out longer earns more"
    );
    Ok(())
}

// --- 7. A float-float swap and a drawdown bond ---------------------------------
// Both contracts use every second date: four half-year periods. The swap
// receives the EURIBOR 3M leg of step 2 and pays EURIBOR 6M less 8bp. The
// recipe builds no 6M curve, so one is solved from the made-up 6M swap closes
// on the recipe's €STR curve and joined to the market. The swap is its two
// legs, and the 8bp is worth spread x notional x the sum of each period's year
// fraction x discount factor. The bond pays 3.50% on the face drawn so far: a
// quarter is out from the start, the holder pays out another quarter on each
// of the next three dates (a negative principal row), and the full face comes
// back on the last. The bond is those rows, discounted on €STR.
fn float_float_and_drawdown(
    market: MarketContext,
    irs: &AnyTemplate,
    floating: &Leg,
) -> Result<()> {
    let half = Schedule::from_dates(DATES.into_iter().step_by(2).collect())?;
    let market = with_six_month_curve(market)?;
    float_float_swap(&market, &half, floating)?;
    drawdown_bond(&market, &half, irs)
}

/// The market with a EURIBOR 6M projection solved from the made-up 6M swap
/// closes, one calibration instrument per quote, discounted on the recipe's €STR curve.
fn with_six_month_curve(market: MarketContext) -> Result<MarketContext> {
    let close = MARKET_DATE;
    let tenors = EURIBOR_6M_CLOSE
        .iter()
        .map(|(tenor, _)| tenor.parse::<Period>())
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let quotes: Vec<f64> = EURIBOR_6M_CLOSE.iter().map(|(_, quote)| *quote).collect();
    let calibration_instruments =
        par_calibration_instruments("EUR-EURIBOR-6M-IRS", close, &tenors, &quotes, 1.0)?;
    let (estr, _) = market
        .curve(&"discount(EUR)".parse()?)
        .expect("the recipe built the EUR discount curve");
    let six_month = calibrate_with_on(
        &helixrs::MarketContext::new(close),
        &calibration_instruments,
        &*estr,
        &helixrs::CalibrationOptions::default(),
    )?;
    Ok(market.with_projection("EUR-EURIBOR-6M", six_month.curve_value()))
}

/// Receive the EURIBOR 3M leg of step 2, pay EURIBOR 6M less 8bp.
fn float_float_swap(market: &MarketContext, half: &Schedule, floating: &Leg) -> Result<()> {
    let AnyTemplate::Vanilla(six) = template("EUR-EURIBOR-6M-IRS")? else {
        unreachable!("a fixed against IBOR swap template")
    };
    // Semiannual EURIBOR 6M plus `spread`, paid.
    let six_month_leg = |spread: f64| -> Result<Leg> {
        Ok(ibor_leg_on_index(
            half,
            &terms(Direction::Pay),
            &six.float_index,
            1.0,
            spread,
        ))
    };
    let other = six_month_leg(BASIS_SPREAD)?;
    let basis = template("EUR-EURIBOR-6M-3M-BASIS")?.float_float_swap(
        floating,
        &other,
        CollateralSpec::from(Currency::EUR),
        false,
        false,
    )?;
    let taus = numbers(
        &other.cashflow_records(market, &Currency::EUR.into())?,
        "year_fraction",
    );
    let mut annuity = 0.0;
    for (tau, paid) in taus.iter().zip(&half.dates[1..]) {
        annuity += NOTIONAL * tau * market.discount_factor(Currency::EUR, Currency::EUR, *paid)?;
    }
    let (basis_value, floating_value, other_value) = (
        basis.npv(market)?,
        floating.npv_on(market, &Currency::EUR.into())?,
        other.npv_on(market, &Currency::EUR.into())?,
    );
    let spread_value = other_value - six_month_leg(0.0)?.npv_on(market, &Currency::EUR.into())?;
    println!(
        "float-float swap {basis_value:.2}: EURIBOR quarterly {floating_value:.2}, \
         semiannual less spread {other_value:.2}; the spread is worth {spread_value:.2}"
    );
    assert!(
        (basis_value - (floating_value + other_value)).abs() < 1e-6,
        "the swap is its two legs"
    );
    assert!(
        (spread_value + BASIS_SPREAD * annuity).abs() < 1e-6,
        "paying a spread costs spread x annuity"
    );
    Ok(())
}

/// A 3.50% bond whose face is drawn a quarter at a time.
fn drawdown_bond(market: &MarketContext, half: &Schedule, irs: &AnyTemplate) -> Result<()> {
    let mut strip = fixed_rate_leg(half, &terms(Direction::Receive), BOND_COUPON)
        .coupons()
        .to_vec();
    let first_drawing = NOTIONAL / 4.0;
    for (coupon, quarters) in strip.iter_mut().zip([1.0, 2.0, 3.0, 4.0]) {
        if let AnyCoupon::Fixed(c) = coupon {
            c.notional = first_drawing * quarters;
        }
    }
    let bond = irs.generic_bond(
        &Leg::new(strip, Direction::Receive),
        CollateralSpec::from(Currency::EUR),
        None,
        None,
        0,
        0,
        None,
        0,
        false,
    )?;
    let table = bond.cashflow_records(market)?;
    let kinds = table["kind"].text().expect("text");
    let amounts = numbers(&table, "amount");
    let principal: Vec<f64> = kinds
        .iter()
        .zip(&amounts)
        .filter(|(kind, _)| *kind == "Redemption")
        .map(|(_, amount)| *amount)
        .collect();
    let paid_on = table["payment_date"].dates().expect("dates");
    let mut by_hand = 0.0;
    for (amount, paid) in amounts.iter().zip(paid_on) {
        let paid = paid.expect("every row has a payment date");
        by_hand += amount * market.discount_factor(Currency::EUR, Currency::EUR, paid)?;
    }
    let repaid = principal[principal.len() - 1];
    let worth = bond.npv(market)?;
    println!(
        "drawdown bond: {} later drawings, {repaid:.2} repaid, value {worth:.2}",
        principal.len() - 1
    );
    assert!(
        (repaid - NOTIONAL).abs() < f64::EPSILON,
        "the full face comes back on the last date"
    );
    assert!(
        (principal.iter().sum::<f64>() - first_drawing).abs() < 1e-6,
        "less the later drawings, the principal rows return the first drawing"
    );
    assert!(
        (by_hand - worth).abs() < 1e-6,
        "the bond is its rows, discounted"
    );
    Ok(())
}

fn main() -> Result<()> {
    let (market, schedule, irs) = mark_the_market()?;
    let (fixed, floating, stepped, value) = stepped_swap(&market, &schedule, &irs)?;
    the_right_to_enter(&market, &irs, &stepped, value)?;
    two_resets_per_payment(&market, &irs, &fixed, &floating, value)?;
    indexed_coupons(&market, &schedule, &irs, &floating)?;
    swap_rate_notes(&market, &schedule, &irs)?;
    float_float_and_drawdown(market, &irs, &floating)
}
