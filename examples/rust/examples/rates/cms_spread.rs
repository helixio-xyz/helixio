//! CMS spread coupons, a bet on the slope of the swap curve, in 6 steps — the
//! Rust twin of `examples/python/rates/cms_spread.py`, step for step on the
//! same verbs.
//!
//! What it is: a CMS spread coupon pays the difference of two constant-maturity
//! swap rates, here the 10Y rate less the 2Y rate, observed at the coupon's
//! fixing and paid at the end of its accrual period. It is a steepener: it pays
//! more when the curve is steep. Structured notes usually floor the coupon at
//! zero, which makes the holder long an option on the spread, and that option
//! is where the correlation between the two rates is priced.
//!
//! Convention: both rates are read on the EUR swap index of the sheet (annual
//! 30/360 fixed against quarterly EURIBOR 3M) and fix two TARGET days before
//! the accrual starts. Each rate is taken at its convexity-adjusted mean under
//! the linear terminal swap rate (TSR) model, with the at-the-money normal
//! swaption vol of its own tenor at the fixing; the two are joined by one
//! correlation, so on a normal surface the spread is normal (Bachelier). The
//! correlation is a contract number, or `Market`: the market's mark for the
//! pair of swap indices, read at the fixing.
//!
//! What it shows:
//!   1. one market from the EUR close, a swaption vol grid and a spread
//!      correlation by expiry;
//!   2. the spread coupon pays the difference of two CMS rates, not of two
//!      forward swap rates;
//!   3. a spread caplet is worth less the higher the correlation, between two
//!      limits set by the vols alone;
//!   4. a spread call less a spread put is the spread less the strike;
//!   5. a leg of spread coupons on a schedule, read coupon by coupon and worth
//!      its amounts discounted;
//!   6. gearing scales the spread, and a floor at zero adds a put on it to
//!      every coupon.
//!
//! Limitations: the spread option reads at-the-money vols only (no smile on
//! either rate) and one correlation per fixing; the lognormal case is not
//! shown.
//!
//! Market: `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) from the shared
//! market in `src/lib.rs`. The swaption vol grid, the correlation term
//! structure and the coupon terms below are made up for illustration, not a
//! market record.
//!
//! Run:  cargo run -p helixio-examples --example rates-cms_spread

use helixrs::Currency;
use helixrs::Result;
use jiff::civil::{Date, date};
use std::f64::consts::PI;
use std::sync::Arc;

use helixio_examples::{EUR_CLOSE, MARKET_DATE, quote_sheet};
use helixrs::{
    AnyCoupon, Calendar, CmsCoupon, CmsSpreadCorrelation, CmsSpreadCorrelationCurve, Collar,
    Direction, Leg, LegTerms, MarketContext, OptionKind, PaymentRule, Period, RateVolSurface,
    Schedule, SwapIndex, VolConvention, YieldCurve, calendar, cms_rate, cms_spread_coupon_rate,
    cms_spread_leg, cms_spread_option,
};

// Made-up data for illustration, not a market record: normal swaption vols by
// expiry (rows, years) and underlying swap tenor (columns, years).
const EXPIRIES: [f64; 4] = [0.5, 1.0, 2.0, 5.0];
const TENORS: [f64; 3] = [2.0, 10.0, 30.0];
const VOLS: [[f64; 3]; 4] = [
    [0.0072, 0.0069, 0.0064],
    [0.0075, 0.0071, 0.0066],
    [0.0078, 0.0073, 0.0068],
    [0.0080, 0.0075, 0.0070],
];
// Made-up correlation between the 10Y and 2Y swap rates, by option expiry in
// years: 0.90 at one year, falling to 0.75 at five.
const CORRELATION: [(f64, f64); 2] = [(1.0, 0.90), (5.0, 0.75)];
// Made-up terms: 10 million on the 10Y rate less the 2Y rate. The single
// coupon fixes Thursday 4 November 2027 and pays Tuesday 8 February 2028; the
// leg pays annually for four years from Monday 8 November 2027.
const INDEX: &str = "EUR-EURIBOR-3M-IRS";
const NOTIONAL: f64 = 10_000_000.0;
const FIXING: Date = date(2027, 11, 4);
const PAYMENT: Date = date(2028, 2, 8);
const LEG_START: Date = date(2027, 11, 8);
const LEG_END: Date = date(2031, 11, 8);
const REVERSION: f64 = 0.015;
const STRIKE: f64 = 0.0050;

/// The 10Y and 2Y swap indices the spread is read on.
fn indices() -> Result<(SwapIndex, SwapIndex)> {
    Ok((
        SwapIndex::new(INDEX, "10Y".parse()?)?,
        SwapIndex::new(INDEX, "2Y".parse()?)?,
    ))
}

/// The option's life: ACT/365 years from the close to the fixing.
fn expiry() -> f64 {
    f64::from((FIXING - MARKET_DATE).get_days()) / 365.0
}

/// A call or put on the 10Y-less-2Y spread at `strike`, as a rate, the view
/// resolved with the pair's correlation declared so `Market` can read it.
fn spread_option(
    market: &MarketContext,
    (fixing, payment): (Date, Date),
    correlation: CmsSpreadCorrelation,
    strike: f64,
    kind: OptionKind,
) -> Result<f64> {
    let (ten, two) = indices()?;
    let (projection, a, b) = (ten.projection(), ten.code(), two.code());
    let factors = ten
        .risk_factors(&projection)
        .with_cms_spread_correlation(&a, &b);
    Ok(market.priced(&factors, |view| {
        cms_spread_option(
            &ten,
            &two,
            fixing,
            payment,
            REVERSION,
            correlation,
            strike,
            kind,
            view,
        )
    })?)
}

/// What a plain 10Y-less-2Y spread coupon pays, as a rate.
fn spread_rate(
    market: &MarketContext,
    (fixing, payment): (Date, Date),
    correlation: CmsSpreadCorrelation,
) -> Result<f64> {
    let (ten, two) = indices()?;
    let (projection, a, b) = (ten.projection(), ten.code(), two.code());
    let factors = ten
        .risk_factors(&projection)
        .with_cms_spread_correlation(&a, &b);
    Ok(market.priced(&factors, |view| {
        cms_spread_coupon_rate(
            &ten,
            &two,
            fixing,
            payment,
            REVERSION,
            correlation,
            1.0,
            0.0,
            None,
            view,
        )
    })?)
}

/// The leg's present value on `market`, discounted on EUR collateral.
fn npv(leg: &Leg, market: &MarketContext) -> Result<f64> {
    Ok(leg.npv_on(market, &Currency::EUR.into())?)
}

/// One coupon's row of a leg's cashflow table.
struct Row {
    fixes: Date,
    pays: Date,
    rate: f64,
    amount: f64,
}

/// The leg's cashflow records on `market`, one `Row` per coupon.
fn rows(leg: &Leg, market: &MarketContext) -> Result<Vec<Row>> {
    let table = leg.cashflow_records(market, &Currency::EUR.into())?;
    let (fixes, pays) = (
        table["fixing_date"].dates().expect("dates"),
        table["payment_date"].dates().expect("dates"),
    );
    let (rates, amounts) = (
        table["rate"].numbers().expect("numbers"),
        table["amount"].numbers().expect("numbers"),
    );
    Ok((0..rates.len())
        .map(|i| Row {
            fixes: fixes[i].expect("a fixing date"),
            pays: pays[i].expect("a payment date"),
            rate: rates[i],
            amount: amounts[i],
        })
        .collect())
}

// --- 1. Mark the market with swaption vols and a spread correlation -------------
// Curves from the sheet give the two forward swap rates. The swaption grid
// says how far each rate may move before the fixing. Neither says how the two
// move together: that is a third mark, a correlation pinned on the pair of
// swap indices and read, between its pillars, at each coupon's fixing.
fn mark_the_market() -> Result<(MarketContext, RateVolSurface, f64)> {
    let rows: Vec<Vec<f64>> = VOLS.iter().map(|row| row.to_vec()).collect();
    let surface = RateVolSurface::new(
        EXPIRIES.to_vec(),
        TENORS.to_vec(),
        &rows,
        VolConvention::Normal,
    )?;
    let curve = CmsSpreadCorrelationCurve::new(&CORRELATION)?;
    let (ten, two) = indices()?;
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?
        .with_swaption_vols(Currency::EUR, surface.clone())
        .with_cms_spread_correlation(ten.code(), two.code(), curve)?;
    let expiry = expiry();
    let rho_market = market
        .cms_spread_correlation(&two.code(), &ten.code())
        .expect("the pair's correlation")
        .correlation(expiry, None)?;
    println!("fixing in {expiry:.4} years; the market's correlation there is {rho_market:.4}");
    assert!((rho_market - (0.90 + (expiry - 1.0) / 4.0 * (0.75 - 0.90))).abs() < 1e-12);
    Ok((market, surface, rho_market))
}

// --- 2. Two CMS rates and their spread -----------------------------------------
// Each swap rate paid once, on a date that is not its own annuity's, is worth
// more than its forward: the convexity adjustment, larger for the 10Y rate
// than for the 2Y. A spread coupon with no option on it is linear in the two
// rates, so it pays the difference of the two adjusted rates, a little above
// the difference of the forwards, whatever the correlation.
fn two_rates(market: &MarketContext) -> Result<f64> {
    let (ten, two) = indices()?;
    let rate = |index: &SwapIndex| {
        let projection = index.projection();
        market.priced(&index.risk_factors(&projection), |view| {
            cms_rate(index, FIXING, PAYMENT, REVERSION, view)
        })
    };
    let (ten, two) = (rate(&ten)?, rate(&two)?);
    let spread = spread_rate(market, (FIXING, PAYMENT), 0.5.into())?;
    println!(
        "10Y: forward {:.6}%  CMS {:.6}%",
        ten.forward * 100.0,
        ten.rate * 100.0
    );
    println!(
        "2Y:  forward {:.6}%  CMS {:.6}%",
        two.forward * 100.0,
        two.rate * 100.0
    );
    println!(
        "spread coupon rate {:.6}%; forward spread {:.6}%",
        spread * 100.0,
        (ten.forward - two.forward) * 100.0
    );
    assert!((spread - (ten.rate - two.rate)).abs() < 1e-15);
    assert!(
        spread > ten.forward - two.forward,
        "the 10Y rate carries the larger adjustment"
    );
    Ok(spread)
}

// --- 3. A spread caplet against correlation -------------------------------------
// A caplet struck at the spread itself pays only if the curve steepens. The
// spread's variance is s1^2 + s2^2 - 2 rho s1 s2: it falls in a straight line
// as rho rises, and an at-the-money Bachelier option is worth its standard
// deviation over sqrt(2 pi). At rho = -1 the rates move apart and the vols
// add; at rho = +1 they move together and only the difference of the vols is
// left, so the caplet is nearly, not exactly, worthless.
fn against_correlation(
    market: &MarketContext,
    surface: &RateVolSurface,
    spread: f64,
) -> Result<()> {
    const RHOS: [f64; 5] = [-1.0, 0.0, 0.5, 0.9, 1.0];
    let dates = (FIXING, PAYMENT);
    let mut caplets = Vec::new();
    for rho in RHOS {
        let caplet = spread_option(market, dates, rho.into(), spread, OptionKind::Call)?;
        println!(
            "rho {rho:+.1}: at-the-money spread caplet {:.4}bp",
            caplet * 1e4
        );
        caplets.push(caplet);
    }
    assert!(
        caplets.windows(2).all(|w| w[0] > w[1]),
        "more correlation, less spread vol"
    );
    let (low, high) = (caplets[0].powi(2), caplets[4].powi(2));
    for (rho, caplet) in RHOS.iter().zip(&caplets) {
        let line = f64::midpoint((1.0 - rho) * low, (1.0 + rho) * high);
        assert!(
            (caplet.powi(2) - line).abs() < 1e-15,
            "variance linear in rho"
        );
    }
    let expiry = expiry();
    let scale = (2.0 * PI / expiry).sqrt();
    let (vol_sum, vol_gap) = (caplets[0] * scale, caplets[4] * scale);
    let (vol_2y, vol_10y) = (f64::midpoint(vol_sum, vol_gap), (vol_sum - vol_gap) / 2.0);
    println!(
        "implied vols: {:.2}bp and {:.2}bp",
        vol_2y * 1e4,
        vol_10y * 1e4
    );
    let grid = surface.view::<f64>();
    assert!(
        (vol_2y - grid.vol(expiry, 2.0)).abs() < 1e-6,
        "the 2Y rate's vol"
    );
    assert!(
        (vol_10y - grid.vol(expiry, 10.0)).abs() < 1e-6,
        "the 10Y rate's vol"
    );
    Ok(())
}

// --- 4. Call less put is the spread less the strike -----------------------------
// A call pays max(S - K, 0) and a put max(K - S, 0) on the spread S, so their
// difference is S - K however the curve moves: parity, at any correlation.
// Here the correlation is the market's mark, which prices exactly as the
// number read off the curve in step 1.
fn parity(market: &MarketContext, spread: f64, rho_market: f64) -> Result<()> {
    let dates = (FIXING, PAYMENT);
    let on_market = CmsSpreadCorrelation::Market;
    let call = spread_option(market, dates, on_market, STRIKE, OptionKind::Call)?;
    let put = spread_option(market, dates, on_market, STRIKE, OptionKind::Put)?;
    println!(
        "K {:.2}%: call {:.6}%  put {:.6}%  call - put {:.6}%  spread - K {:.6}%",
        STRIKE * 100.0,
        call * 100.0,
        put * 100.0,
        (call - put) * 100.0,
        (spread - STRIKE) * 100.0
    );
    assert!(call > 0.0 && put > 0.0);
    assert!(((call - put) - (spread - STRIKE)).abs() < 1e-15);
    let by_number = spread_option(market, dates, rho_market.into(), STRIKE, OptionKind::Call)?;
    assert!(
        (call - by_number).abs() < 1e-15,
        "the market's mark is the curve read at the fixing"
    );
    Ok(())
}

// --- 5. The spread leg on a schedule --------------------------------------------
// Four annual coupons on ACT/360, each fixing two TARGET days before its
// period starts and paying at its end. Every row carries the rate step 2
// computes for its own fixing and payment dates; the leg is worth its amounts
// discounted on €STR.
fn the_leg(market: &MarketContext) -> Result<(Leg, Vec<Row>, f64, Date)> {
    let target: Arc<dyn Calendar> = calendar("EUTA")?;
    let schedule =
        Schedule::builder(LEG_START, LEG_END, "1Y".parse::<Period>()?, target.as_ref()).build()?;
    let ends = &schedule.dates[1..];
    let terms = LegTerms {
        notional: NOTIONAL,
        day_count: "ACT/360".parse()?,
        currency: Currency::EUR,
        direction: Direction::Receive,
        payment: PaymentRule::none(),
    };
    let (ten, two) = indices()?;
    let leg = cms_spread_leg(
        &schedule,
        &terms,
        &ten,
        &two,
        CmsSpreadCorrelation::Market,
        1.0,
        0.0,
        REVERSION,
    );
    let rows = rows(&leg, market)?;
    let (discount, _) = market
        .curve(&"discount(EUR)".parse()?)
        .expect("the EUR discount curve");
    let discount = discount.view::<f64>();
    let mut rebuilt = 0.0;
    for row in &rows {
        println!(
            "fixes {}  pays {}  rate {:.6}%  amount {:.2}",
            row.fixes,
            row.pays,
            row.rate * 100.0,
            row.amount
        );
        let alone = spread_rate(market, (row.fixes, row.pays), CmsSpreadCorrelation::Market)?;
        assert!((row.rate - alone).abs() < 1e-15);
        rebuilt += row.amount * discount.discount(row.pays)?;
    }
    let npv = npv(&leg, market)?;
    println!("{} coupons, leg npv {npv:.2}", ends.len());
    assert_eq!(rows[0].fixes, FIXING);
    assert!((npv - rebuilt).abs() < 1e-6);
    Ok((leg, rows, npv, ends[0]))
}

// --- 6. Gearing and a floor at zero ---------------------------------------------
// Gearing multiplies the spread before a margin is added: twice the spread
// plus 10bp. A floor at zero is what a note holder usually gets: the coupon
// cannot go negative if the curve inverts, so each coupon is the plain spread
// plus a put on it struck at zero, dearer the later the fixing. That put is
// short correlation: mark the pair at a flat 0.95 and the floor is worth less.
fn gearing_and_floor(
    market: &MarketContext,
    leg: &Leg,
    plain: &[Row],
    npv_plain: f64,
    first_end: Date,
) -> Result<()> {
    // One spread coupon over the leg's first period, geared and with a margin.
    let (ten, two) = indices()?;
    let coupon = CmsCoupon::on_spread(
        &ten,
        &two,
        CmsSpreadCorrelation::Market,
        LEG_START,
        first_end,
        first_end,
        NOTIONAL,
        2.0,
        0.0010,
        "ACT/360".parse()?,
        REVERSION,
    );
    let geared = Leg::new(vec![AnyCoupon::Cms(coupon)], Direction::Receive);
    let geared_rate = rows(&geared, market)?[0].rate;
    println!("2 x spread + 10bp: {:.6}%", geared_rate * 100.0);
    assert!((geared_rate - (2.0 * plain[0].rate + 0.0010)).abs() < 1e-15);
    let floored = leg.clone().with_collar(Collar::new(None, Some(0.0))?);
    for (row, plain) in rows(&floored, market)?.iter().zip(plain) {
        let floorlet = spread_option(
            market,
            (row.fixes, row.pays),
            CmsSpreadCorrelation::Market,
            0.0,
            OptionKind::Put,
        )?;
        println!(
            "fixes {}  floored rate {:.6}%  floorlet {:.4}bp",
            row.fixes,
            row.rate * 100.0,
            floorlet * 1e4
        );
        assert!((row.rate - (plain.rate + floorlet)).abs() < 1e-15);
    }
    let floor_value = npv(&floored, market)? - npv_plain;
    let (ten, two) = indices()?;
    let tighter = market
        .clone()
        .with_cms_spread_correlation(ten.code(), two.code(), 0.95)?;
    let plain_tighter = npv(leg, &tighter)?;
    let floor_tighter = npv(&floored, &tighter)? - plain_tighter;
    println!("the floor is worth {floor_value:.2}; at correlation 0.95, {floor_tighter:.2}");
    assert!(floor_value > floor_tighter && floor_tighter > 0.0);
    assert!(
        (plain_tighter - npv_plain).abs() < 1e-6,
        "the plain leg does not read the correlation"
    );
    Ok(())
}

fn main() -> Result<()> {
    let (market, surface, rho_market) = mark_the_market()?;
    let spread = two_rates(&market)?;
    against_correlation(&market, &surface, spread)?;
    parity(&market, spread, rho_market)?;
    let (leg, rows, npv, first_end) = the_leg(&market)?;
    gearing_and_floor(&market, &leg, &rows, npv, first_end)
}
