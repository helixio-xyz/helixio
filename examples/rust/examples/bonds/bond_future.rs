//! A Treasury note future at the 2 November 2026 close: factors, basket, CTD —
//! the Rust twin of `examples/python/bonds/bond_future.py`, step for step on
//! the same verbs.
//!
//! What it is: a bond future is a forward on a basket. The short delivers any
//! one of a list of notes at the end of the contract month and is paid the
//! futures price times that note's conversion factor, plus its accrued. The
//! factor puts notes with different coupons and maturities on one scale, but
//! not a perfect one, so one note is always cheapest to deliver (CTD), and the
//! future trades off that note's forward price.
//!
//! Convention: CME 10-year note contract, $100,000 face per contract, prices
//! per 100. The CME conversion factor is the price of $1 of the note at a 6%
//! yield, on its life from the first day of the delivery month, rounded down to
//! whole quarters for the 10-year contract (to whole months for the 2-, 3- and
//! 5-year). Gross basis is the spot clean price less futures x factor, net
//! basis the forward clean price less it. The implied repo is the financing
//! rate that turns spot cash into the invoice at delivery, quoted on the
//! money-market basis (ACT/360 in dollars). The position is margined daily, so
//! its value is undiscounted.
//!
//! What it shows:
//!   1. CME conversion factors, against the exchange's own formula;
//!   2. the basket: gross basis, net basis, and the cheapest to deliver;
//!   3. the implied repo, rebuilt from the spot and the invoice;
//!   4. a futures position: worth the move from its traded price;
//!   5. Eurex and ICE gilt factors from their exchanges' formulas;
//!   6. the implied repo restated on another day count.
//!
//! Limitations: `BondFuturePosition` is partial. Exchange calendars are not
//! modelled (the delivery dates are stated, not derived), and the Euro-BTP and
//! CONF (CHF) factor formulas have no published factor that pins them, so this
//! example shows the CME, Eurex EUR and ICE gilt factors only.
//!
//! Market: `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared
//! market in `src/lib.rs`. The three deliverable notes, the general-collateral
//! repo rate, the futures quote, the Bund-style and gilt-style bonds are
//! made-up data for illustration, not a market record; no real security is
//! named.
//!
//! Run:  cargo run -p helixio-examples --example bonds-bond_future

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, BondFuture, BondFutureAnalysis, BondFuturePosition, CmeMaturityRounding,
    CollateralSpec, Compounding, Currency, Curve, DayCountFraction, Deliverable,
    DeliverableAnalysis, FixedRateBond, FlatForward, Frequency, MarketContext, PriceBasis,
    RateConvention, YieldQuoteConvention, cme_conversion_factor, eurex_conversion_factor,
    forward_price, ice_gilt_conversion_factor,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: a March 2027 10-year
// note contract, three fictional deliverable notes paying semiannually on
// ACT/ACT ICMA, a flat 3.85% general-collateral repo rate and a 112.50 quote.
const DELIVERY_MONTH: Date = date(2027, 3, 1);
const DELIVERY: Date = date(2027, 3, 31); // last delivery day, stated: no exchange calendar
const NOTES: [(&str, Date, Date, f64); 3] = [
    // (key, issue, maturity, coupon)
    ("A", date(2023, 11, 15), date(2033, 11, 15), 0.04125),
    ("B", date(2024, 8, 15), date(2034, 8, 15), 0.03625),
    ("C", date(2025, 5, 15), date(2035, 5, 15), 0.04375),
];
const GC_REPO: f64 = 0.0385;
const QUOTED: f64 = 112.50;
const CONTRACTS: f64 = 25.0;
const CONTRACT_SIZE: f64 = 100_000.0;

/// Whole days from `from` to `to`, as a float.
fn days(from: Date, to: Date) -> f64 {
    f64::from((to - from).get_days())
}

/// The semiannual coupon dates of a note in (after, until], stepped back from maturity.
fn coupon_dates(maturity: Date, after: Date, until: Date) -> Vec<Date> {
    let mut dates: Vec<Date> = (0..200)
        .map(|k| maturity - jiff::Span::new().months(6 * k))
        .take_while(|paid| *paid > after)
        .filter(|paid| *paid <= until)
        .collect();
    dates.sort();
    dates
}

/// The deliverable notes, keyed, each at its CME factor.
fn deliverables() -> Result<Vec<Deliverable>> {
    NOTES
        .iter()
        .map(|&(key, issue, maturity, coupon)| {
            let bond = FixedRateBond::bullet(
                Currency::USD,
                issue,
                maturity,
                coupon,
                Frequency::SemiAnnual,
                DayCountFraction::ActActIcma,
                100.0,
            )?;
            let factor = cme_conversion_factor(
                coupon,
                maturity,
                DELIVERY_MONTH,
                CmeMaturityRounding::Quarter,
            );
            Ok(Deliverable {
                key: key.to_owned(),
                bond,
                conversion_factor: factor,
                repo_group: None,
            })
        })
        .collect()
}

/// The future on the basket, its implied repo on `repo_day_count`.
fn future_on(basket: &[Deliverable], repo_day_count: DayCountFraction) -> Result<BondFuture> {
    let keys = basket
        .iter()
        .map(|d| (d.key.clone(), d.conversion_factor))
        .collect();
    Ok(BondFuture::new(DELIVERY, keys)?.with_repo_day_count(repo_day_count))
}

/// The basket analysed at the quote: Python's `bonds.future_analysis`.
fn future_analysis(
    future: &BondFuture,
    market: &MarketContext,
    basket: &[Deliverable],
) -> Result<BondFutureAnalysis> {
    Ok(future.analyze_resolved(market, basket, QUOTED)?)
}

// --- 1. CME conversion factors ------------------------------------------------
// The factor is what $1 of the note would be worth if every Treasury yielded
// 6%, measured from the first day of the delivery month with the remaining
// life rounded down to whole quarters. Below a 6% coupon a note prices under
// par at 6%, so its factor is below one. The exchange publishes the formula,
// so it is written out here and the library's factor must equal it.
fn conversion_factors(basket: &[Deliverable]) {
    let month_start = DELIVERY_MONTH;
    for d in basket {
        let (coupon, maturity, factor) = (d.bond.coupon, d.bond.maturity(), d.conversion_factor);
        let months = i32::from(maturity.year() - month_start.year()) * 12
            + i32::from(maturity.month())
            - i32::from(month_start.month())
            - i32::from(maturity.day() < month_start.day());
        let (n, mut z) = (months / 12, months % 12);
        z -= z % 3; // quarter rounding
        let v = f64::from(if z < 7 { z } else { z - 6 });
        let a = 1.03_f64.powf(-v / 6.0);
        let b = coupon / 2.0 * (6.0 - v) / 6.0;
        let c = 1.03_f64.powi(-(if z < 7 { 2 * n } else { 2 * n + 1 }));
        let dd = coupon / 0.06 * (1.0 - c);
        let by_formula = ((a * (coupon / 2.0 + c + dd) - b) * 1e4 + 0.5).floor() / 1e4;
        let month =
            cme_conversion_factor(coupon, maturity, month_start, CmeMaturityRounding::Month);
        println!(
            "note {}  {:.3}%  {maturity}  factor {factor:.4}  (month-rounded {month:.4})",
            d.key,
            coupon * 100.0
        );
        assert!(
            (factor - by_formula).abs() < 1e-12,
            "CME's published formula"
        );
        assert!(
            0.0 < factor && factor < 1.0,
            "a coupon under 6% prices under par at 6%"
        );
        // Month rounding keeps more of the life; below 6% more life means a lower price.
        assert!(month <= factor);
    }
}

// --- 2. The basket and the cheapest to deliver --------------------------------
// Each note is priced spot off the SOFR discount curve and carried to the
// delivery day on the general-collateral repo curve. Gross basis compares the
// spot price with the invoice; net basis compares the forward, so it strips
// out the carry (coupon income less financing). The short picks the note with
// the smallest net basis, which is the one whose financing rate implied by
// the futures price is the highest: buying it and delivering it earns the most.
// The future's fair price is that note's forward over its factor.
fn basket_and_ctd(market: &MarketContext, basket: &[Deliverable]) -> Result<BondFutureAnalysis> {
    let analysis = future_analysis(
        &future_on(basket, DayCountFraction::Act360)?,
        market,
        basket,
    )?;
    println!("key  factor  gross basis  net basis  implied repo  coupons");
    for row in &analysis.rows {
        println!(
            "{}    {:.4}  {:11.6}  {:9.6}  {:11.6}%  {:.4}",
            row.key,
            row.conversion_factor,
            row.basis,
            row.net_basis,
            row.implied_repo * 100.0,
            row.interim_coupons
        );
    }
    let ctd = analysis
        .rows
        .iter()
        .min_by(|a, b| a.net_basis.total_cmp(&b.net_basis))
        .expect("a non-empty basket");
    println!("cheapest to deliver   {}", analysis.ctd);
    println!(
        "theoretical price     {:.6} against {QUOTED:.2} quoted",
        analysis.theoretical_price
    );
    for (d, row) in basket.iter().zip(&analysis.rows) {
        let spot = forward_price(&d.bond, market, MARKET_DATE, PriceBasis::Clean, None)?;
        let forward = forward_price(&d.bond, market, DELIVERY, PriceBasis::Clean, Some("USD"))?;
        assert!(
            (row.basis - (spot - QUOTED * row.conversion_factor)).abs() < 1e-12,
            "spot against the invoice"
        );
        assert!(
            (row.net_basis - (forward - QUOTED * row.conversion_factor)).abs() < 1e-12,
            "forward against the invoice"
        );
    }
    assert_eq!(analysis.ctd, ctd.key, "the smallest net basis");
    let highest = analysis
        .rows
        .iter()
        .map(|row| row.implied_repo)
        .fold(f64::NEG_INFINITY, f64::max);
    assert_eq!(ctd.implied_repo, highest, "the highest implied repo");
    assert!((analysis.theoretical_price - ctd.forward_clean / ctd.conversion_factor).abs() < 1e-12);
    Ok(analysis)
}

// --- 3. The implied repo, rebuilt ---------------------------------------------
// Buy the note today for its dirty price, receive any coupon before delivery
// (reinvested to delivery at the same rate), deliver it for futures x factor
// plus accrued. The implied repo r solves
//     spot_dirty x (1 + r tau) = invoice + coupons + r x coupon carry,
// with tau the money-market year fraction to delivery. Comparing it with the
// repo rate the desk can actually finance at says whether the basis is rich.
fn implied_repo(
    market: &MarketContext,
    d: &Deliverable,
    row: &DeliverableAnalysis,
    days_in_year: f64,
) -> Result<f64> {
    let (today, delivery) = (MARKET_DATE, DELIVERY);
    let spot_dirty = forward_price(&d.bond, market, today, PriceBasis::Dirty, None)?;
    let invoice = QUOTED * row.conversion_factor + d.bond.accrued(delivery);
    let tau = days(today, delivery) / days_in_year;
    let coupon = 100.0 * d.bond.coupon / 2.0;
    let paid = coupon_dates(d.bond.maturity(), today, delivery);
    let coupons: f64 = paid.iter().map(|_| coupon).sum();
    let carry: f64 = paid
        .iter()
        .map(|day| coupon * days(*day, delivery) / days_in_year)
        .sum();
    assert!(
        (row.interim_coupons - coupons).abs() < 1e-12,
        "the coupons paid before delivery"
    );
    Ok((invoice + coupons - spot_dirty) / (spot_dirty * tau - carry))
}

fn implied_repo_rebuilt(
    market: &MarketContext,
    basket: &[Deliverable],
    analysis: &BondFutureAnalysis,
) -> Result<()> {
    for (d, row) in basket.iter().zip(&analysis.rows) {
        let rebuilt = implied_repo(market, d, row, 360.0)?;
        println!(
            "note {}  implied repo {:.6}%  rebuilt {:.6}%  GC {:.2}%",
            row.key,
            row.implied_repo * 100.0,
            rebuilt * 100.0,
            GC_REPO * 100.0
        );
        assert!((row.implied_repo - rebuilt).abs() < 1e-12);
    }
    Ok(())
}

// --- 4. A futures position ---------------------------------------------------
// Twenty-five contracts bought at the quote. A future is margined every day,
// so nothing is discounted: the position is worth contracts x size/100 x
// (model price - traded price). One point is $1,000 per contract. Selling
// reverses it, and the value moves one for one against the traded price.
fn position(market: &MarketContext, basket: &[Deliverable], theoretical: f64) -> Result<()> {
    let at = |traded: f64| {
        BondFuturePosition::from_deliverables(
            DELIVERY,
            basket.to_vec(),
            CONTRACTS,
            CONTRACT_SIZE,
            traded,
        )
    };
    let long = AnyInstrument::from(at(QUOTED));
    let short = AnyInstrument::from(at(QUOTED).with_position(helixrs::Position::Short));
    let (long_value, short_value) = (long.npv(market)?, short.npv(market)?);
    println!("25 long at {QUOTED:.2}      {long_value:.2}");
    println!("25 short at {QUOTED:.2}     {short_value:.2}");
    assert!((long_value - (theoretical - QUOTED) * CONTRACTS * CONTRACT_SIZE / 100.0).abs() < 1e-6);
    assert!(
        (short_value + long_value).abs() < 1e-6,
        "short is minus long"
    );
    let higher = AnyInstrument::from(at(QUOTED + 0.5)).npv(market)?;
    assert!(
        ((long_value - higher) - 0.5 * CONTRACTS * 1_000.0).abs() < 1e-6,
        "half a point is $500 a contract"
    );
    Ok(())
}

// --- 5. Eurex and ICE gilt factors -------------------------------------------
// Eurex prices an annual euro government bond at the contract's 6% notional
// coupon from the delivery day (the 10th of the month); ICE's Long Gilt
// factor is the gilt's clean price per unit nominal at a 4% gilt yield on the
// first day of the delivery month. Both are the bond's own price at the
// contract's notional yield, so a higher coupon on the same dates gives a
// higher factor, and the gilt's factor is its gilt-convention price / 100.
fn other_exchanges() -> Result<()> {
    let eurex_delivery = date(2027, 3, 10);
    let bund = |coupon: f64| {
        eurex_conversion_factor(
            coupon,
            date(2036, 2, 15),
            eurex_delivery,
            date(2026, 2, 15),
            date(2027, 2, 15),
            0.06,
        )
    };
    let (bund_low, bund_high) = (bund(0.0260), bund(0.0310));
    let gilt = FixedRateBond::bullet(
        Currency::GBP,
        date(2024, 1, 22),
        date(2045, 7, 22),
        0.0450,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )?;
    let ice = ice_gilt_conversion_factor(&gilt, DELIVERY_MONTH, 0.04);
    let at_four = gilt.price(
        0.04,
        DELIVERY_MONTH,
        PriceBasis::Clean,
        YieldQuoteConvention::UkGilt,
        None,
    );
    println!("Eurex, 2.60% 2036        {bund_low:.6}");
    println!("Eurex, 3.10% 2036        {bund_high:.6}");
    println!("ICE, 4.50% 2045 gilt     {ice:.7}  (clean at 4%: {at_four:.6})");
    assert!(
        bund_low < bund_high && bund_high < 1.0,
        "a higher coupon, a higher factor; both under 6%"
    );
    assert!(
        (ice - at_four / 100.0).abs() < 5e-8,
        "the gilt's clean price at 4%, rounded to 7dp"
    );
    assert!(ice > 1.0, "a coupon above the 4% notional prices above par");
    Ok(())
}

// --- 6. The implied repo on another day count ---------------------------------
// The implied repo is quoted on the currency's money-market basis unless the
// contract says otherwise. Restated on ACT/365 Fixed it is the same trade with
// a longer year, so the rate is higher; the rebuild of step 3 on a 365-day
// year gives it exactly.
fn another_day_count(
    market: &MarketContext,
    basket: &[Deliverable],
    analysis: &BondFutureAnalysis,
) -> Result<()> {
    let on_365 = future_analysis(
        &future_on(basket, DayCountFraction::Act365Fixed)?,
        market,
        basket,
    )?;
    for ((d, row), other) in basket.iter().zip(&analysis.rows).zip(&on_365.rows) {
        println!(
            "note {}  ACT/360 {:.6}%  ACT/365F {:.6}%",
            row.key,
            row.implied_repo * 100.0,
            other.implied_repo * 100.0
        );
        assert!((other.implied_repo - implied_repo(market, d, other, 365.0)?).abs() < 1e-12);
        assert_eq!(
            other.implied_repo > row.implied_repo,
            row.implied_repo > 0.0
        );
    }
    Ok(())
}

fn main() -> Result<()> {
    let usd = CollateralSpec::from(Currency::USD);
    let today = MARKET_DATE;
    let repo = FlatForward::new(
        today,
        GC_REPO,
        RateConvention::new(
            DayCountFraction::Act365Fixed,
            Compounding::Continuous,
            Frequency::Annual,
        ),
    )?;
    let market = MarketContext::new(today)
        .with_recipe_quotes(&usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_repo_curve("USD", Curve::Flat(repo));
    let basket = deliverables()?;
    conversion_factors(&basket);
    let analysis = basket_and_ctd(&market, &basket)?;
    implied_repo_rebuilt(&market, &basket, &analysis)?;
    position(&market, &basket, analysis.theoretical_price)?;
    other_exchanges()?;
    another_day_count(&market, &basket, &analysis)
}
