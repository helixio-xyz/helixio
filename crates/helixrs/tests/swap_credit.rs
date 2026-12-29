//! Standalone bilateral CVA and DVA of one swap: the single-period case against
//! an integral of its payoff, the identities the report states, the sign of each
//! bump, and the requests it refuses.

use crate::common::{d, eur, usd};
use helixrs::analytics::swap_credit::LIMITATIONS;
use helixrs::{
    AnyCoupon, AnyInstrument, Book, CreditAdjustmentError, CreditAdjustmentRequest, CreditCurveId,
    Curve, DayCountFraction, ExposureProfile, FlatHazard, Leg, MarginAgreement, MarketContext,
    PricingError, RateVolSurface, Side, Survival, SwapCreditAdjustments, Trade, VolConvention,
    swap_builder_on_index, swap_credit_adjustments,
};
use jiff::civil::Date;

const RATE: f64 = 0.04;
const VOL: f64 = 0.01;
const OWN_HAZARD: f64 = 0.02;
const OTHER_HAZARD: f64 = 0.03;

/// Moves of the rate, the vol and the own and counterparty hazards for a size.
type Bump = fn(f64) -> [f64; 4];

fn today() -> Date {
    d(2026, 3, 2)
}

fn bank() -> CreditCurveId {
    "BANK/SeniorUnSec/XR14/USD".parse().unwrap()
}

fn client() -> CreditCurveId {
    "CLIENT/SeniorUnSec/XR14/USD".parse().unwrap()
}

fn years(from: Date, to: Date) -> f64 {
    f64::from((to - from).get_days()) / 365.0
}

fn curves(rate: f64) -> MarketContext {
    let curve = Curve::flat(today(), rate, DayCountFraction::Act365Fixed).unwrap();
    MarketContext::new(today())
        .with_discount(usd(), curve.clone())
        .with_projection("USD-SOFR", curve)
}

fn with_vol(market: MarketContext, vol: f64) -> MarketContext {
    let surface = RateVolSurface::new(
        vec![1.0, 5.0],
        vec![1.0, 5.0],
        &[vec![vol; 2], vec![vol; 2]],
        VolConvention::Normal,
    )
    .unwrap();
    market.with_swaption_vols(usd(), surface)
}

fn with_credit(market: MarketContext, name: CreditCurveId, hazard: f64) -> MarketContext {
    let curve = FlatHazard::new(today(), hazard, DayCountFraction::Act365Fixed).unwrap();
    market.with_credit_curve(name, Survival::FlatHazard(curve), Some(0.4))
}

fn market_at(rate: f64, vol: f64, own: f64, other: f64) -> MarketContext {
    let market = with_vol(curves(rate), vol);
    with_credit(with_credit(market, bank(), own), client(), other)
}

fn market() -> MarketContext {
    market_at(RATE, VOL, OWN_HAZARD, OTHER_HAZARD)
}

fn swap(start: Date, end: Date, rate: f64, side: Side) -> AnyInstrument {
    swap_builder_on_index(start, end, "USD-SOFR")
        .unwrap()
        .with_notional(10e6)
        .with_fixed_rate(rate)
        .with_side(side)
        .build()
        .unwrap()
}

fn five_year(rate: f64, side: Side) -> AnyInstrument {
    swap(d(2026, 3, 4), d(2031, 3, 4), rate, side)
}

fn request() -> CreditAdjustmentRequest<'static> {
    CreditAdjustmentRequest {
        reporting_party: bank(),
        counterparty: client(),
        own_recovery: None,
        counterparty_recovery: None,
        margin: None,
        netted_with: &[],
    }
}

fn report(market: &MarketContext, swap: &AnyInstrument) -> SwapCreditAdjustments {
    swap_credit_adjustments(market, swap, &request()).unwrap()
}

fn close(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual} against {expected}"
    );
}

/// `E[max(x, 0)]` for `x` normal, by Simpson's rule on the payoff itself.
fn positive_part(mean: f64, deviation: f64) -> f64 {
    let lower = -mean / deviation;
    let (steps, width) = (4000_u32, 12.0);
    let h = width / f64::from(steps);
    let mut sum = 0.0;
    for i in 0..=steps {
        let z = lower + h * f64::from(i);
        let weight = match i {
            0 => 1.0,
            i if i == steps => 1.0,
            i if i % 2 == 1 => 4.0,
            _ => 2.0,
        };
        sum += weight * (mean + deviation * z) * (-0.5 * z * z).exp();
    }
    sum * h / 3.0 / (2.0 * std::f64::consts::PI).sqrt()
}

/// One forward period, every input of the option written out by hand: the par
/// rate and annuity off the flat curve, the payoff integrated numerically and
/// the default probabilities from constant hazards.
#[test]
fn a_single_period_matches_an_integral_of_its_payoff() {
    let (start, end) = (d(2027, 3, 4), d(2028, 3, 3));
    let strike = 0.043;
    let trade = swap(start, end, strike, Side::Payer);
    let pays = trade.final_payment_date().unwrap();
    let r = report(&market(), &trade);
    assert_eq!(r.intervals.len(), 2);

    let df = |date: Date| (-RATE * years(today(), date)).exp();
    let tau = f64::from((end - start).get_days()) / 360.0;
    let forward = (df(start) / df(end) - 1.0) / tau;
    let annuity = 10e6 * tau * df(pays);
    let deviation = VOL * years(today(), start).sqrt();
    let payer = annuity * positive_part(forward - strike, deviation);
    let receiver = annuity * positive_part(strike - forward, deviation);
    close(r.clean_npv, annuity * (forward - strike), 1e-5);

    let total = OWN_HAZARD + OTHER_HAZARD;
    let first =
        |a: Date, b: Date| (-total * years(today(), a)).exp() - (-total * years(today(), b)).exp();
    let (before, during) = (first(today(), start), first(start, pays));
    let owed = (-r.clean_npv).max(0.0);
    let (own, other) = (OWN_HAZARD / total, OTHER_HAZARD / total);

    let last = r.intervals[1];
    assert_eq!((last.start, last.end), (start, pays));
    close(last.positive_exposure, payer, 1e-4);
    close(last.negative_exposure, receiver, 1e-4);
    close(last.cva, 0.6 * other * during * payer, 1e-5);
    close(last.dva, 0.6 * own * during * receiver, 1e-5);
    close(r.cva(), last.cva, 1e-9);
    close(
        r.dva(),
        0.6 * own * (during * receiver + before * owed),
        1e-5,
    );
}

/// Rows sum to the totals and the totals to the adjusted value. Each later
/// row's exposures differ by the forward value of the swap left from there,
/// which holds only if each was discounted once.
#[test]
fn rows_reconcile_to_the_totals_and_to_the_remaining_swaps() {
    let (market, trade) = (market(), five_year(0.045, Side::Payer));
    let r = report(&market, &trade);
    assert_eq!(r.clean_npv, trade.npv(&market).unwrap());
    let cva: f64 = r.intervals.iter().map(|i| i.cva).sum();
    let dva: f64 = r.intervals.iter().map(|i| i.dva).sum();
    close(r.cva(), cva, 1e-9);
    close(r.dva(), dva, 1e-9);
    close(r.adjusted_npv(), r.clean_npv - cva + dva, 1e-9);
    assert!(cva > 0.0 && dva > 0.0);

    for pair in r.intervals.windows(2) {
        assert_eq!(pair[0].end, pair[1].start);
    }
    let AnyInstrument::Ois(whole) = &trade else {
        panic!("a SOFR swap is an overnight indexed swap")
    };
    // The first boundary is the start of the swap, two days after the trade.
    for row in &r.intervals[1..] {
        let mut left = whole.clone();
        for leg in [&mut left.fixed, &mut left.floating] {
            let coupons: Vec<AnyCoupon> = leg.coupons().to_vec();
            let kept = coupons
                .into_iter()
                .filter(|c| c.accrual_start() >= Some(row.start));
            *leg = Leg::new(kept.collect(), leg.direction());
        }
        let forward = AnyInstrument::Ois(left).npv(&market).unwrap();
        close(row.positive_exposure - row.negative_exposure, forward, 1e-5);
    }
}

/// The rows' default weights are those of the simulated exposure analytics,
/// fed the same exposures as already discounted amounts.
#[test]
fn default_weights_agree_with_the_exposure_profile() {
    let r = report(&market(), &five_year(0.045, Side::Payer));
    let times: Vec<f64> = r.intervals.iter().map(|i| years(today(), i.end)).collect();
    let paths = [
        r.intervals
            .iter()
            .map(|i| 2.0 * i.positive_exposure)
            .collect(),
        r.intervals
            .iter()
            .map(|i| -2.0 * i.negative_exposure)
            .collect(),
    ];
    let survival = |h: f64| -> Vec<f64> { times.iter().map(|t| (-h * t).exp()).collect() };
    let flat = vec![1.0; times.len()];
    let none = vec![0.0; times.len()];
    let profile = ExposureProfile::new(&times, &paths, None, 0.95).unwrap();
    let (other, own) = (survival(OTHER_HAZARD), survival(OWN_HAZARD));
    let expected = profile
        .adjustments(&flat, &other, &own, &none, 0.4, 0.4)
        .unwrap();
    close(r.cva(), expected.cva, 1e-7);
    close(r.dva(), expected.dva, 1e-7);
}

#[test]
fn no_default_or_full_recovery_removes_only_its_own_adjustment() {
    let trade = five_year(RATE, Side::Payer);
    let base = report(&market(), &trade);
    assert!(base.cva() > 0.0 && base.dva() > 0.0);

    let safe_client = report(&market_at(RATE, VOL, OWN_HAZARD, 0.0), &trade);
    assert_eq!(safe_client.cva(), 0.0);
    assert!(
        safe_client.dva() > base.dva(),
        "no first default to lose it to"
    );
    let safe_bank = report(&market_at(RATE, VOL, 0.0, OTHER_HAZARD), &trade);
    assert_eq!(safe_bank.dva(), 0.0);
    assert!(safe_bank.cva() > base.cva());

    let ask = |own, other| {
        let mut asked = request();
        (asked.own_recovery, asked.counterparty_recovery) = (own, other);
        swap_credit_adjustments(&market(), &trade, &asked).unwrap()
    };
    let no_loss = ask(None, Some(1.0));
    assert_eq!((no_loss.cva(), no_loss.dva()), (0.0, base.dva()));
    let no_gain = ask(Some(1.0), None);
    assert_eq!((no_gain.cva(), no_gain.dva()), (base.cva(), 0.0));
}

#[test]
fn a_matured_swap_has_no_future_exposure() {
    let trade = swap(d(2024, 2, 27), d(2026, 2, 27), 0.03, Side::Payer);
    let matured = MarketContext::new(d(2026, 3, 4));
    let day = d(2026, 3, 4);
    let curve = Curve::flat(day, RATE, DayCountFraction::Act365Fixed).unwrap();
    let hazard =
        || Survival::FlatHazard(FlatHazard::new(day, 0.02, DayCountFraction::Act365Fixed).unwrap());
    let matured = matured
        .with_discount(usd(), curve.clone())
        .with_projection("USD-SOFR", curve)
        .with_credit_curve(bank(), hazard(), Some(0.4))
        .with_credit_curve(client(), hazard(), Some(0.4));
    let r = report(&matured, &trade);
    assert!(r.intervals.is_empty());
    assert_eq!((r.clean_npv, r.adjusted_npv()), (0.0, 0.0));
}

#[test]
fn reversing_the_parties_exchanges_the_sides() {
    let market = market();
    let ours = report(&market, &five_year(0.045, Side::Payer));
    let theirs = swap_credit_adjustments(
        &market,
        &five_year(0.045, Side::Receiver),
        &request().reversed(),
    )
    .unwrap();
    close(theirs.clean_npv, -ours.clean_npv, 1e-9);
    close(theirs.adjusted_npv(), -ours.adjusted_npv(), 1e-9);
    assert_eq!(ours.intervals.len(), theirs.intervals.len());
    for (a, b) in ours.intervals.iter().zip(&theirs.intervals) {
        close(a.positive_exposure, b.negative_exposure, 1e-9);
        close(a.negative_exposure, b.positive_exposure, 1e-9);
        close(a.cva, b.dva, 1e-9);
        close(a.dva, b.cva, 1e-9);
    }
}

/// Striking at the contractual coupon matters: the par swap's adjustments, the
/// ATM approximation, miss both sides of an off-market one.
#[test]
fn an_off_market_swap_differs_from_the_at_the_money_approximation() {
    let market = market();
    let par = five_year(RATE, Side::Payer).par_rate(&market).unwrap();
    let atm = report(&market, &five_year(par, Side::Payer));
    let rich = report(&market, &five_year(par - 0.01, Side::Payer));
    let cheap = report(&market, &five_year(par + 0.01, Side::Payer));
    assert!(rich.cva() > 1.5 * atm.cva() && cheap.cva() < 0.7 * atm.cva());
    assert!(rich.dva() < 0.7 * atm.dva() && cheap.dva() > 1.5 * atm.dva());
}

/// On flat inputs each bump has one sign, and halves with its size.
#[test]
fn curve_volatility_and_credit_bumps_move_as_they_should() {
    let trade = five_year(RATE, Side::Payer);
    let at = |rate: f64, vol: f64, own: f64, other: f64| {
        let r = report(
            &market_at(
                RATE + rate,
                VOL + vol,
                OWN_HAZARD + own,
                OTHER_HAZARD + other,
            ),
            &trade,
        );
        (r.cva(), r.dva())
    };
    let slope = |bump: Bump, size: f64| {
        let [a, b, c, e] = bump(size);
        let up = at(a, b, c, e);
        let down = at(-a, -b, -c, -e);
        (
            (up.0 - down.0) / (2.0 * size),
            (up.1 - down.1) / (2.0 * size),
        )
    };
    let checks: [(Bump, f64, f64); 4] = [
        // A payer gains as rates rise, so more is owed to it and less by it.
        (|x| [x, 0.0, 0.0, 0.0], 1.0, -1.0),
        // Both sides are options.
        (|x| [0.0, x, 0.0, 0.0], 1.0, 1.0),
        // The likelier one party's default, the less often the other's is first.
        (|x| [0.0, 0.0, x, 0.0], -1.0, 1.0),
        (|x| [0.0, 0.0, 0.0, x], 1.0, -1.0),
    ];
    for (bump, cva, dva) in checks {
        let whole = slope(bump, 1e-4);
        let half = slope(bump, 5e-5);
        assert!(whole.0 * cva > 0.0 && whole.1 * dva > 0.0, "{whole:?}");
        close(half.0 / whole.0, 1.0, 1e-3);
        close(half.1 / whole.1, 1.0, 1e-3);
    }
}

/// A seasoned swap: the reset under way is known, so it is in the first row at
/// today's clean value and moves nothing after it.
#[test]
fn a_known_reset_enters_the_first_interval_only() {
    let start = d(2025, 9, 4);
    let trade = swap_builder_on_index(start, d(2029, 9, 4), "EUR-EURIBOR-6M")
        .unwrap()
        .with_notional(10e6)
        .with_fixed_rate(0.03)
        .with_side(Side::Payer)
        .build()
        .unwrap();
    let AnyInstrument::Vanilla(vanilla) = &trade else {
        panic!("a EURIBOR swap is a vanilla swap")
    };
    let reset = vanilla.floating.coupons()[0].fixing_date().unwrap();
    let base = {
        let curve = Curve::flat(today(), 0.03, DayCountFraction::Act365Fixed).unwrap();
        let surface = RateVolSurface::new(
            vec![1.0, 5.0],
            vec![1.0, 5.0],
            &[vec![VOL; 2], vec![VOL; 2]],
            VolConvention::Normal,
        )
        .unwrap();
        let market = MarketContext::new(today())
            .with_discount(eur(), curve.clone())
            .with_projection("EUR-EURIBOR-6M", curve)
            .with_swaption_vols(eur(), surface);
        with_credit(
            with_credit(market, bank(), OWN_HAZARD),
            client(),
            OTHER_HAZARD,
        )
    };
    let fixed_at = |rate: f64| {
        let print = [("EUR-EURIBOR-6M", reset, rate)];
        base.clone()
            .with_fixings(helixrs::FixingStore::from_observations(&print).unwrap())
    };
    let missing = swap_credit_adjustments(&base, &trade, &request()).unwrap_err();
    assert!(missing.to_string().contains("EUR-EURIBOR-6M"), "{missing}");

    let low = report(&fixed_at(0.03), &trade);
    let high = report(&fixed_at(0.06), &trade);
    assert!(high.clean_npv > low.clean_npv + 1e5);
    assert_eq!(high.intervals[0].positive_exposure, high.clean_npv);
    assert_eq!(high.intervals[1..], low.intervals[1..]);
}

/// A short first period is a stub under way or still to come. Its boundary is
/// a real accrual date, and what is left after it is regular.
#[test]
fn a_front_stub_keeps_its_own_dates() {
    let trade = swap(d(2026, 3, 4), d(2028, 9, 5), RATE, Side::Payer);
    let AnyInstrument::Ois(ois) = &trade else {
        panic!("a SOFR swap is an overnight indexed swap")
    };
    let starts: Vec<Date> = ois
        .fixed
        .coupons()
        .iter()
        .filter_map(AnyCoupon::accrual_start)
        .collect();
    assert_eq!(starts.len(), 3, "two whole years and a stub");
    let r = report(&market(), &trade);
    let rows: Vec<Date> = r.intervals[1..].iter().map(|i| i.start).collect();
    assert_eq!(rows, starts);
}

#[test]
fn a_secured_or_netted_request_never_reaches_the_unsecured_model() {
    let (market, trade) = (market(), five_year(RATE, Side::Payer));
    let margin = MarginAgreement::default();
    let mut secured = request();
    secured.margin = Some(&margin);
    assert_eq!(
        swap_credit_adjustments(&market, &trade, &secured),
        Err(CreditAdjustmentError::Margined)
    );
    let others = [five_year(0.03, Side::Receiver)];
    let mut netted = request();
    netted.netted_with = &others;
    assert_eq!(
        swap_credit_adjustments(&market, &trade, &netted),
        Err(CreditAdjustmentError::Netted)
    );
    // The euro CSA is on the trade, so the request need not mention it.
    let under_csa = swap_builder_on_index(d(2026, 3, 4), d(2031, 3, 4), "USD-SOFR")
        .unwrap()
        .with_fixed_rate(RATE)
        .with_csa(eur())
        .build()
        .unwrap();
    assert!(matches!(
        swap_credit_adjustments(&market, &under_csa, &request()),
        Err(CreditAdjustmentError::CrossCurrencyCollateral { collateral }) if collateral == "USD-CSA-EUR"
    ));
}

#[test]
fn a_missing_input_is_named() {
    let trade = five_year(RATE, Side::Payer);
    let missing = |market: &MarketContext| {
        let refused = swap_credit_adjustments(market, &trade, &request()).unwrap_err();
        let CreditAdjustmentError::Pricing(pricing) = refused else {
            panic!("expected a missing input, got {refused}")
        };
        pricing.missing_input().expect("a missing input")
    };
    let both = |m| with_credit(with_credit(m, bank(), 0.02), client(), 0.03);
    let (kind, key) = missing(&both(curves(RATE)));
    assert_eq!((kind, key.as_str()), ("swaption_vol", "USD"));
    let one = with_credit(with_vol(curves(RATE), VOL), bank(), 0.02);
    assert_eq!(missing(&one).1, client().to_string());
    let bare = both(with_vol(MarketContext::new(today()), VOL));
    assert_eq!(missing(&bare).1, "USD");
    let curve = FlatHazard::new(today(), 0.03, DayCountFraction::Act365Fixed).unwrap();
    let unstated = market().with_credit_curve(client(), Survival::FlatHazard(curve), None);
    assert_eq!(missing(&unstated), ("recovery", client().to_string()));
}

/// Each unsupported contract is refused with its reason.
#[test]
fn an_unsupported_swap_names_what_is_not_supported() {
    let market = market();
    let refuse = |change: &dyn Fn(&mut Vec<AnyCoupon>, &mut Vec<AnyCoupon>), wanted: &str| {
        let AnyInstrument::Ois(mut ois) = five_year(RATE, Side::Payer) else {
            panic!("a SOFR swap is an overnight indexed swap")
        };
        let mut fixed = ois.fixed.coupons().to_vec();
        let mut floating = ois.floating.coupons().to_vec();
        change(&mut fixed, &mut floating);
        ois.fixed = Leg::new(fixed, ois.fixed.direction());
        ois.floating = Leg::new(floating, ois.floating.direction());
        let error = swap_credit_adjustments(&market, &AnyInstrument::Ois(ois), &request())
            .expect_err(wanted);
        assert!(
            matches!(error, CreditAdjustmentError::UnsupportedSchedule { .. }),
            "{error}"
        );
        assert!(error.to_string().contains(wanted), "{error}");
    };
    refuse(
        &|fixed, _| {
            if let AnyCoupon::Fixed(c) = &mut fixed[2] {
                c.fixed_rate = 0.05;
            }
        },
        "not one finite rate",
    );
    refuse(
        &|fixed, _| {
            if let AnyCoupon::Fixed(c) = &mut fixed[3] {
                c.notional = 5e6;
            }
        },
        "notional is not one positive amount",
    );
    refuse(
        &|_, floating| {
            if let AnyCoupon::Overnight(c) = &mut floating[1] {
                c.gearing = 2.0;
            }
        },
        "geared",
    );
    refuse(
        &|_, floating| {
            if let AnyCoupon::Overnight(c) = &mut floating[1] {
                c.observation_floor = Some(0.0);
            }
        },
        "carries an option",
    );
    refuse(
        &|fixed, _| {
            fixed.remove(2);
        },
        "do not follow on",
    );
    refuse(
        &|_, floating| {
            let next = floating.remove(2);
            if let (AnyCoupon::Overnight(a), AnyCoupon::Overnight(b)) = (&mut floating[1], next) {
                a.accrual_end = b.accrual_end;
                a.payment_date = b.payment_date;
            }
        },
        "runs across a fixed-leg boundary",
    );
    refuse(
        &|fixed, _| {
            if let AnyCoupon::Fixed(c) = &mut fixed[0] {
                c.payment_date = d(2028, 6, 1);
            }
        },
        "paid after the next fixed-leg boundary",
    );
    refuse(
        &|_, floating| {
            floating.pop();
        },
        "do not start and end together",
    );
}

#[test]
fn bad_parties_and_products_are_refused() {
    let (market, trade) = (market(), five_year(RATE, Side::Payer));
    let mut same = request();
    same.counterparty = bank();
    assert!(matches!(
        swap_credit_adjustments(&market, &trade, &same),
        Err(CreditAdjustmentError::SameParty { .. })
    ));
    for bad in [-0.1, 1.1, f64::NAN] {
        let mut asked = request();
        asked.own_recovery = Some(bad);
        assert!(matches!(
            swap_credit_adjustments(&market, &trade, &asked),
            Err(CreditAdjustmentError::Recovery { credit, .. }) if credit == bank()
        ));
    }
    let fee = helixrs::Fee::new(usd(), today(), 1.0);
    assert!(matches!(
        swap_credit_adjustments(&market, &AnyInstrument::Fee(Box::new(fee)), &request()),
        Err(CreditAdjustmentError::NotAVanillaSwap { .. })
    ));
    let undated = swap_credit_adjustments(&MarketContext::undated(), &trade, &request());
    assert_eq!(
        undated,
        Err(CreditAdjustmentError::Pricing(PricingError::Undated))
    );
}

#[test]
fn the_clean_book_value_is_unchanged_by_a_report() {
    let (market, trade) = (market(), five_year(0.045, Side::Payer));
    let book = Book::new().with(Trade::new("swap", trade.clone(), 1.0));
    let before = book.npv_on(&market).unwrap();
    let r = report(&market, &trade);
    assert_eq!(book.npv_on(&market).unwrap(), before);
    assert_eq!(r.clean_npv, before);
    assert_ne!(r.adjusted_npv(), before);
    assert!(LIMITATIONS.iter().any(|l| l.contains("Simultaneous")));
    assert!(LIMITATIONS.iter().any(|l| l.contains("First-to-default")));
}
