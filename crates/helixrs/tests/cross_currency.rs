//! The cross-currency swap, verified: the no-basis identity, the reference
//! fixture's basis ladder and fair spread at full precision, the resetting
//! variant's value and notionals, affinity in the spread in both modes, the
//! seam's typed refusal, risk on every declared input, and cross-mode
//! identity.
//!
//! # The reference fixture
//!
//! At full precision: valuation 2026-01-01, annual 2026→2031 on a
//! weekends-only calendar, pay USD 100M against receive EUR 90M at 0.90 (EUR
//! per USD), USD discount and projection flat 4.00%, EUR discount 2.50%
//! (under USD collateral) and projection 2.80%, EURUSD 1/0.9. Values at
//! receive spreads 0 / −15 / −30 / −45 bp: **1,430,626.9695033224 /
//! 724,356.4099838469 / 18,085.850464377552 / −688,184.7090550959** USD; fair
//! basis **−0.0030384113075802356**; resetting value
//! **1,389,678.6845260495**.
//!
//! # Oracle
//!
//! The figures this file calls recorded or reference figures are Helixio's own
//! values, pinned to detect regressions.

use crate::common::pricing::{every_mode, npv, with_view};
use crate::common::{d, eur, usd};
use std::sync::Arc;

use helixrs::{
    AnyCoupon, AnyInstrument, Book, CurveId, Direction, IborCoupon, MarketInputId, Trade,
};
use helixrs::{
    CurrencyPair, DayCountFraction, FxRates, Period, PeriodUnit, Schedule, StubPeriodType,
};
use jiff::civil::Date;

use helixrs::cashflows::legs::{LegTerms, PaymentRule};

use helixrs::Leg;

use helixrs::WeekendsOnly;

use helixrs::{
    CollateralSpec, CrossCurrencyLeg, CrossCurrencySwap, Curve, MarketContext, PiecewiseDiscount,
    Priceable, PricingError, PricingRiskFactors,
};

const USD_NOTIONAL: f64 = 100_000_000.0;
const EUR_NOTIONAL: f64 = 90_000_000.0;
const FX_SPOT: f64 = 0.90;
/// EUR discounted under the swap's USD CSA.
const EUR_UNDER_USD: &str = "EUR-CSA-USD";

fn valuation() -> Date {
    d(2026, 1, 1)
}
fn maturity() -> Date {
    d(2031, 1, 1)
}

fn flat(z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), maturity()]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("flat"))
}

fn schedule() -> Schedule {
    Schedule::builder(
        valuation(),
        maturity(),
        Period::new(1, PeriodUnit::Year),
        &WeekendsOnly,
    )
    .with_stub(StubPeriodType::ShortFinal)
    .build()
    .expect("a schedule")
}

/// A cross-currency leg's rate-bearing coupons, its principal exchanges aside.
fn accruing(leg: &CrossCurrencyLeg) -> Vec<&AnyCoupon> {
    leg.coupons
        .coupons()
        .iter()
        .filter(|c| !matches!(c, AnyCoupon::Redemption(_)))
        .collect()
}

fn leg(
    currency: helixrs::Currency,
    collateral: CollateralSpec,
    index: &str,
    notional: f64,
    spread: f64,
) -> CrossCurrencyLeg {
    let terms = LegTerms {
        notional,
        day_count: DayCountFraction::Act360,
        currency,
        direction: Direction::Receive,
        payment: PaymentRule::none(),
    };
    CrossCurrencyLeg::new(
        projected_leg(&schedule(), &terms, index, spread),
        currency,
        collateral,
        Some(index.to_owned()),
        notional,
        spread,
    )
}

/// An IBOR-style leg whose every period projects — the fixture's legs carry
/// no fixings, and its first period starts on the valuation date.
fn projected_leg(schedule: &Schedule, terms: &LegTerms, index: &str, spread: f64) -> Leg {
    let coupons = schedule
        .dates
        .windows(2)
        .map(|w| {
            AnyCoupon::Ibor(IborCoupon {
                accrual_start: w[0],
                accrual_end: w[1],
                payment_date: w[1],
                notional: terms.notional,
                gearing: 1.0,
                spread,
                index: index.to_owned(),
                fixing_date: None,
                accrual_start_ordinal: helixrs::dates::ordinal(w[0]),
                accrual_end_ordinal: helixrs::dates::ordinal(w[1]),
                day_count: terms.day_count,
                accrual: terms.day_count.year_fraction(w[0], w[1]),
                payment_ordinal: helixrs::dates::ordinal(w[1]),
                currency: terms.currency,
                fixing_window: None,
                interpolation: None,
                payoff: None,
            })
        })
        .collect();
    Leg::new(coupons, terms.direction)
}

fn eur_collateral() -> CollateralSpec {
    CollateralSpec::Named(EUR_UNDER_USD.to_owned())
}

fn swap(recv_spread: f64) -> CrossCurrencySwap {
    CrossCurrencySwap::new(
        leg(
            usd(),
            CollateralSpec::Currency(usd()),
            "USD-SOFR",
            USD_NOTIONAL,
            0.0,
        ),
        leg(
            eur(),
            eur_collateral(),
            "EUR-ESTR",
            EUR_NOTIONAL,
            recv_spread,
        ),
        FX_SPOT,
    )
}

fn market(usd_disc: f64, usd_proj: f64, eur_disc: f64, eur_proj: f64) -> MarketContext {
    let pair = CurrencyPair::new(eur(), usd());
    let m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(flat(usd_disc)))
        .with_discount(eur_collateral(), Arc::new(flat(eur_disc)))
        .with_projection("USD-SOFR", Arc::new(flat(usd_proj)))
        .with_projection("EUR-ESTR", Arc::new(flat(eur_proj)))
        .with_fx_rates(FxRates::from_quotes(&[(pair, 1.0 / FX_SPOT)]).expect("well formed"));
    quoted_so_that_today_is(m, pair, &flat(eur_disc), &flat(usd_disc), 1.0 / FX_SPOT)
}

/// Re-quotes `pair` so that the quote, settling on its spot date and carried
/// through `base` and `quote`, converts today at `today`: the hand formulas
/// below then read `FX_SPOT` as today's rate.
fn quoted_so_that_today_is(
    m: MarketContext,
    pair: CurrencyPair,
    base: &Curve,
    quote: &Curve,
    today: f64,
) -> MarketContext {
    use helixrs::YieldCurve;
    let settle = m.fx_settlement(pair).expect("dated");
    let (b, q) = (base.view::<f64>(), quote.view::<f64>());
    let quoted = today * b.discount(settle).expect("df") / q.discount(settle).expect("df");
    m.with_fx_rates(FxRates::from_quotes(&[(pair, quoted)]).expect("well formed"))
}

fn fixture_market() -> MarketContext {
    market(0.0400, 0.0400, 0.0250, 0.0280)
}

// --- the identity ---------------------------------------------------------------

#[test]
fn no_basis_is_worth_exactly_zero() {
    for (usd, eur) in [(0.0400, 0.0250), (0.0100, 0.0900), (0.0700, 0.0050)] {
        let value = npv(&swap(0.0), &market(usd, usd, eur, eur));
        assert!(
            value.abs() < 1e-9 * USD_NOTIONAL,
            "USD {usd} / EUR {eur}: {value}"
        );
    }
}

// --- the fixture -----------------------------------------------------------------

#[test]
fn the_basis_ladder_and_fair_spread_reproduce() {
    let m = fixture_market();
    for (spread, reference) in [
        (0.0000, 1_430_626.969_503_322_4),
        (-0.0015, 724_356.409_983_846_9),
        (-0.0030, 18_085.850_464_377_552),
        (-0.0045, -688_184.709_055_095_9),
    ] {
        // Valued in EUR, the quoted leg's currency; the references are USD.
        let value = npv(&swap(spread), &m) / FX_SPOT;
        assert!(
            (value - reference).abs() < 1e-5,
            "spread {spread}: {value} vs {reference}"
        );
    }
    let fair = with_view(&swap(0.0), &m, |v| swap(0.0).par_spread(v).expect("prices"));
    assert!(
        (fair + 0.003_038_411_307_580_235_6).abs() < 1e-14,
        "fair {fair}"
    );
}

#[test]
fn the_resetting_swap_reproduces() {
    let m = fixture_market();
    let resetting = swap(0.0).with_mtm_resetting(Direction::Receive);
    // In USD, as the reference: the swap values in EUR, its quoted leg's.
    let value = npv(&resetting, &m) / FX_SPOT;
    assert!(
        (value - 1_389_678.684_526_049_5).abs() < 1e-5,
        "MtM {value}"
    );
    let notionals = with_view(&resetting, &m, |v| {
        resetting
            .reset_notionals(v)
            .expect("prices")
            .expect("resets")
    });
    let rates = [
        0.9,
        0.886_600_745_642_756_4,
        0.873_329_196_761_768_1,
        0.860_362_375_565_359_1,
        0.847_553_248_554_689_5,
    ];
    assert_eq!(notionals.len(), rates.len());
    for (n, rate) in notionals.iter().zip(rates) {
        assert!(
            (n / USD_NOTIONAL - rate).abs() < 1e-14,
            "{} vs {rate}",
            n / USD_NOTIONAL
        );
    }
    // The reset costs the receiver of a strengthening-USD notional.
    assert!((value - npv(&swap(0.0), &m) / FX_SPOT + 40_948.28).abs() < 1e-2);
}

/// The resets after the first are set off the market's spot, not the deal's:
/// the first notional stays struck, each later one moves with spot. A later
/// reset does not read the inception spot.
#[test]
fn the_resets_follow_the_markets_spot() {
    let resetting = swap(0.0).with_mtm_resetting(Direction::Receive);
    let notionals = |m: &MarketContext| {
        with_view(&resetting, m, |v| {
            resetting
                .reset_notionals(v)
                .expect("prices")
                .expect("resets")
        })
    };
    let at_deal = notionals(&fixture_market());
    let moved_spot = 0.80;
    let moved = notionals(&quoted_so_that_today_is(
        fixture_market(),
        CurrencyPair::new(eur(), usd()),
        &flat(0.0250),
        &flat(0.0400),
        1.0 / moved_spot,
    ));
    assert_eq!(moved[0], at_deal[0], "the first notional is struck");
    for (later, deal) in moved.iter().zip(&at_deal).skip(1) {
        assert!(
            (later / deal - moved_spot / FX_SPOT).abs() < 1e-14,
            "{later} vs {deal}"
        );
    }
}

/// Ahead of its start a resetting swap's first notional is the base notional
/// at the market's forward to the start date, as each later reset is at the
/// forward to its own: `N · S_today · DF_base(t_0)/DF_var(t_0)` with `S_today`
/// the quote carried back from its settlement date. The deal's rate is the
/// rate as exchanged, which an unstarted swap has not done yet, so it does
/// not enter; carried to the start as if it were today's rate it counted the
/// quote's settlement days twice.
#[test]
fn ahead_of_its_start_the_first_notional_is_the_forward_to_the_start() {
    let at = d(2025, 12, 1);
    let (usd_z, eur_z) = (0.04, 0.025);
    let df = |z: f64, to: Date| (-z * DayCountFraction::Act365Fixed.year_fraction(at, to)).exp();
    let flat_at = |z: f64| {
        Arc::new(Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(at, &[(maturity(), df(z, maturity()))])
                .expect("flat"),
        ))
    };
    let m = MarketContext::new(at)
        .with_discount(CollateralSpec::Currency(usd()), flat_at(usd_z))
        .with_discount(eur_collateral(), flat_at(eur_z))
        .with_projection("USD-SOFR", flat_at(usd_z))
        .with_projection("EUR-ESTR", flat_at(0.028))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.0 / FX_SPOT)])
                .expect("well formed"),
        );
    let resetting = swap(0.0).with_mtm_resetting(Direction::Receive);
    let notionals = with_view(&resetting, &m, |v| {
        resetting
            .reset_notionals(v)
            .expect("prices")
            .expect("resets")
    });
    let start = valuation();
    let settle = m
        .fx_settlement(CurrencyPair::new(eur(), usd()))
        .expect("dated");
    let today_eur_per_usd = FX_SPOT * df(eur_z, settle) / df(usd_z, settle);
    let expected = USD_NOTIONAL * today_eur_per_usd * df(usd_z, start) / df(eur_z, start);
    assert!(
        (notionals[0] / expected - 1.0).abs() < 1e-14,
        "{} vs {expected}",
        notionals[0]
    );
    // A month of carry at a 1.5% rate differential: far from the flat strike,
    // so the check above cannot pass by the carry rounding to nothing.
    assert!((notionals[0] / (USD_NOTIONAL * FX_SPOT) - 1.0).abs() > 1e-4);
    // The deal's rate does not enter before the start: an off-market deal
    // rate leaves the first notional where the market's forward puts it.
    let mut off_market = swap(0.0);
    off_market.fx_spot = FX_SPOT * 1.05;
    let off_market = off_market.with_mtm_resetting(Direction::Receive);
    let moved = with_view(&off_market, &m, |v| {
        off_market
            .reset_notionals(v)
            .expect("prices")
            .expect("resets")
    });
    assert_eq!(
        moved[0], notionals[0],
        "the deal's rate is not read ahead of the start"
    );
}

/// A swap valued after a reset it has passed is refused by name: that reset's
/// rate is a fixing it carries no key for. It does not fail reading a curve
/// before its reference date.
#[test]
fn a_seasoned_resetting_swap_names_its_past_reset() {
    let at = d(2027, 6, 1);
    let flat_at = |z: f64| {
        let pillars = [(maturity(), (-z * 3.6_f64).exp())];
        Arc::new(Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(at, &pillars).expect("flat"),
        ))
    };
    let m = MarketContext::new(at)
        .with_discount(CollateralSpec::Currency(usd()), flat_at(0.04))
        .with_discount(eur_collateral(), flat_at(0.025))
        .with_projection("USD-SOFR", flat_at(0.04))
        .with_projection("EUR-ESTR", flat_at(0.028))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.0 / FX_SPOT)])
                .expect("well formed"),
        );
    let resetting = swap(0.0).with_mtm_resetting(Direction::Receive);
    let err = with_view(&resetting, &m, |v| resetting.npv(v).expect_err("seasoned"));
    assert!(
        matches!(err, PricingError::SeasonedReset { reset, .. } if reset <= at),
        "{err}"
    );
}

#[test]
fn affine_in_the_spread_and_worthless_at_par_in_both_modes() {
    let m = fixture_market();
    for resetting in [false, true] {
        let build = |s: f64| {
            let base = swap(s);
            if resetting {
                base.with_mtm_resetting(Direction::Receive)
            } else {
                base
            }
        };
        let at = |s: f64| npv(&build(s), &m);
        let (lo, mid, hi) = (at(0.0), at(-0.0015), at(-0.0030));
        assert!(
            (hi - 2.0 * mid + lo).abs() < 1e-9 * lo.abs(),
            "resetting={resetting}: {}",
            hi - 2.0 * mid + lo
        );
        let probe = build(-0.0010);
        let fair = with_view(&probe, &m, |v| probe.par_spread(v).expect("prices"));
        assert!(
            at(fair).abs() < 1e-6 * USD_NOTIONAL * 1e-3,
            "resetting={resetting}: at par {}",
            at(fair)
        );
    }
}

// --- the seam and risk ---------------------------------------------------------------

#[test]
fn a_missing_receive_currency_curve_names_its_key() {
    let m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(flat(0.04)))
        .with_projection("USD-SOFR", Arc::new(flat(0.04)))
        .with_projection("EUR-ESTR", Arc::new(flat(0.028)))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.0 / FX_SPOT)])
                .expect("well formed"),
        );
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let Err(err) = view.resolve(&swap(0.0).risk_factors().expect("declares")) else {
        panic!("a market without the EUR-under-USD curve must not resolve")
    };
    match err {
        PricingError::MissingCurve { key, .. } => assert!(key.contains(EUR_UNDER_USD), "{key}"),
        other => panic!("wrong error: {other}"),
    }
}

#[test]
fn every_declared_input_carries_risk() {
    let m = fixture_market();
    let book = Book::new()
        .with(Trade::new(
            "XCCY-001",
            AnyInstrument::CrossCurrency(Box::new(swap(0.0))),
            1.0,
        ))
        .reporting_in(usd());
    let (value, risk) = book.risk_on(&m).expect("values and risks");
    // The book reports in USD; the swap values in EUR.
    assert!((value - npv(&swap(0.0), &m) / FX_SPOT).abs() < 1e-6);
    let rows = |pred: &dyn Fn(&MarketInputId) -> bool| {
        risk.entries()
            .iter()
            .filter(|e| pred(&e.id) && e.value != 0.0)
            .count()
    };
    let usd_disc = CollateralSpec::Currency(usd());
    let eur_disc = eur_collateral();
    assert!(
        rows(
            &|id| matches!(id, MarketInputId::CurveNode { curve: CurveId::Discount(c), .. } if *c == usd_disc)
        ) > 0,
        "USD discount rows"
    );
    assert!(
        rows(
            &|id| matches!(id, MarketInputId::CurveNode { curve: CurveId::Discount(c), .. } if *c == eur_disc)
        ) > 0,
        "EUR discount rows"
    );
    assert!(
        rows(
            &|id| matches!(id, MarketInputId::CurveNode { curve: CurveId::Projection(p), .. } if p == "USD-SOFR")
        ) > 0,
        "USD projection rows"
    );
    assert!(
        rows(
            &|id| matches!(id, MarketInputId::CurveNode { curve: CurveId::Projection(p), .. } if p == "EUR-ESTR")
        ) > 0,
        "EUR projection rows"
    );
    assert!(
        rows(&|id| matches!(id, MarketInputId::FxSpot { .. })) > 0,
        "spot row"
    );
}

#[test]
fn the_swap_values_identically_in_every_mode() {
    let m = fixture_market();
    for (name, product) in [
        ("constant", swap(-0.001)),
        (
            "resetting",
            swap(-0.001).with_mtm_resetting(Direction::Receive),
        ),
    ] {
        let (a, b, c) = every_mode(&product, &m);
        assert_eq!(a, b, "{name}: passive vs forward");
        assert_eq!(a, c, "{name}: passive vs reverse");
    }
}

// --- the template constructor ------------------------------------------------------

mod from_template {
    //! `CrossCurrencySwap::from_template`: the registry's conventions become
    //! legs, the CSA key has one spelling, the FX rate has one convention,
    //! and the shapes the product does not build are refused by name.

    use super::*;
    use helixrs::instruments::Product;
    use helixrs::statics::templates::xccy::{
        cnh_usd_ccs_q, dkk_usd_cibor_sofr_basis_q, eur_usd_estr_sofr_basis_q, try_usd_ccs,
        usd_brl_simple_zero,
    };

    const FX_RATE: f64 = 1.0 / FX_SPOT; // USD per EUR

    fn effective() -> Date {
        d(2026, 1, 6)
    }
    fn termination() -> Date {
        d(2030, 6, 6)
    }

    fn templated(spread: f64) -> CrossCurrencySwap {
        CrossCurrencySwap::from_template(
            &eur_usd_estr_sofr_basis_q(),
            effective(),
            termination(),
            EUR_NOTIONAL,
            FX_RATE,
            spread,
        )
        .expect("a floating-floating template")
    }

    #[test]
    fn the_template_builds_the_basis_swap_structure() {
        let s = templated(0.0);
        // The quoted (EUR) leg is received, discounted under the USD CSA.
        assert_eq!(s.recv.currency, eur());
        assert_eq!(s.recv.index.as_deref(), Some("EUR-ESTR"));
        assert_eq!(s.recv.collateral, eur_collateral());
        assert_eq!(s.recv.notional, EUR_NOTIONAL);
        // The USD leg is paid on notional × fx_rate under its own currency.
        assert_eq!(s.pay.currency, usd());
        assert_eq!(s.pay.index.as_deref(), Some("USD-SOFR"));
        assert_eq!(s.pay.collateral, CollateralSpec::Currency(usd()));
        assert!(
            (s.pay.notional - USD_NOTIONAL).abs() < 1e-6,
            "{}",
            s.pay.notional
        );
        assert!((s.fx_spot - FX_SPOT).abs() < 1e-15);
        assert_eq!(s.spread_leg, Direction::Receive);
        // The USD notional resets: the template's FX index varies USD.
        assert_eq!(s.resetting_leg, Some(Direction::Pay));
        // Quarterly legs over four and a half years, both on the joint calendar.
        let n = accruing(&s.recv).len();
        assert!((17..=19).contains(&n), "{n} coupons");
        assert_eq!(accruing(&s.pay).len(), n);
        assert_eq!(s.recv.coupons.direction(), Direction::Receive);
        assert_eq!(s.pay.coupons.direction(), Direction::Receive);
        // The instrument knows its last payment.
        let last = AnyInstrument::CrossCurrency(Box::new(s)).final_payment_date();
        assert!(last.is_some_and(|date| date >= termination()), "{last:?}");
    }

    /// The template legs pay two business days after accrual, so each side
    /// is a par floater up to the lag's carry — a few basis points of a
    /// coupon, not of the notional — rather than exactly par as the fixture's
    /// lag-free legs are.
    #[test]
    fn without_a_basis_the_template_swap_is_worthless_up_to_the_payment_lag() {
        for (usd_z, eur_z) in [(0.04, 0.025), (0.01, 0.06)] {
            let m = market(usd_z, usd_z, eur_z, eur_z);
            let value = npv(&templated(0.0), &m);
            // The carry: each coupon (≈ N·z per year) discounted two business
            // days (≤ four calendar days) late at z, over the swap's life.
            let z = usd_z.max(eur_z);
            let carry = USD_NOTIONAL * z * z * (4.0 / 365.0) * 4.5;
            assert!(value.abs() < carry, "{value} vs the lag's carry {carry}");
            // And below what one basis point of spread is worth.
            let one_bp = (npv(&templated(0.0001), &m) - value).abs();
            assert!(value.abs() < one_bp, "{value} vs 1bp {one_bp}");
        }
    }

    #[test]
    fn the_template_swap_is_affine_in_the_spread_and_worthless_at_par() {
        let m = fixture_market();
        let at = |s: f64| npv(&templated(s), &m);
        let (lo, mid, hi) = (at(-0.003), at(-0.0015), at(0.0));
        assert!((hi - 2.0 * mid + lo).abs() < 1e-6, "{lo} {mid} {hi}");
        assert!(hi > mid && mid > lo, "receiving more spread is worth more");
        let s = templated(0.0);
        let fair = with_view(&s, &m, |v| s.par_spread(v).expect("prices"));
        assert!(at(fair).abs() < 1e-6 * USD_NOTIONAL, "{}", at(fair));
        assert!(fair < 0.0, "the fixture's EUR basis is negative: {fair}");
    }

    #[test]
    fn reversed_is_the_mirror() {
        let m = fixture_market();
        let s = templated(-0.0015);
        let r = s.clone().reversed();
        assert_eq!(r.pay.currency, eur());
        assert_eq!(r.recv.currency, usd());
        assert_eq!(r.spread_leg, Direction::Pay);
        assert_eq!(r.resetting_leg, Some(Direction::Receive));
        assert!((r.fx_spot - FX_RATE).abs() < 1e-15);
        let (a, b) = (npv(&s, &m), npv(&r, &m));
        // Both in EUR, the quoted leg's currency, whichever side is paid.
        assert!((a + b).abs() < 1e-6 * a.abs().max(1.0), "{a} vs {b}");
    }

    #[test]
    fn fx_rate_is_other_per_quoted_whatever_the_pair_quotes() {
        // DKK–USD is quoted on the DKK leg; the market says USDDKK ≈ 6.9,
        // the constructor takes USD per DKK.
        let s = CrossCurrencySwap::from_template(
            &dkk_usd_cibor_sofr_basis_q(),
            effective(),
            termination(),
            100_000_000.0,
            1.0 / 6.9,
            0.0,
        )
        .expect("a floating-floating template");
        assert_eq!(
            s.recv.currency,
            "DKK".parse::<helixrs::Currency>().expect("a currency")
        );
        assert_eq!(s.recv.index.as_deref(), Some("DKK-CIBOR-3M"));
        assert_eq!(
            s.recv.collateral,
            CollateralSpec::Named("DKK-CSA-USD".to_owned())
        );
        assert!((s.pay.notional - 100_000_000.0 / 6.9).abs() < 1e-6);
        assert_eq!(s.resetting_leg, Some(Direction::Pay));
    }

    #[test]
    fn a_zero_coupon_template_builds_and_a_fixed_leg_builds() {
        let build =
            |t| CrossCurrencySwap::from_template(&t, effective(), termination(), 1.0, 5.4, 0.05);
        let brl = build(usd_brl_simple_zero()).expect("a zero-coupon template builds");
        // The quoted leg is USD fixed; the BRL CDI leg pays once and converts.
        assert_eq!(brl.recv.currency.code(), "USD");
        assert_eq!(brl.recv.fixed_rate(), Some(0.05));
        assert_eq!(brl.pay.currency.code(), "BRL");
        assert_eq!(brl.pay.index.as_deref(), Some("BRL-CDI"));
        for side in [&brl.recv, &brl.pay] {
            let accruing = accruing(side);
            assert_eq!(accruing.len(), 1, "one coupon over the life");
            assert_eq!(side.coupons.exchanges().len(), 1, "a final exchange alone");
            assert_eq!(side.coupons.payment_dates().len(), 2);
        }
        assert!(brl.recv.coupons.non_deliverable().is_none());
        let nd = brl
            .pay
            .coupons
            .non_deliverable()
            .expect("BRL settles in USD");
        assert_eq!(nd.fx_index, "FX-USDBRL".into());
        assert_eq!(nd.settlement.code(), "USD");
        assert_eq!(brl.currency().code(), "USD");
        let cnh = build(cnh_usd_ccs_q()).expect("a fixed-float template builds");
        assert!(cnh.recv.is_fixed());
        assert_eq!(cnh.recv.fixed_rate(), Some(0.05));
    }

    // --- the fixed-float swap -------------------------------------------------------

    const TRY_RATE: f64 = 0.35;
    const USDTRY: f64 = 41.0;

    fn try_swap(rate: f64) -> CrossCurrencySwap {
        // The quoted leg is TRY fixed; `fx_rate` is USD per TRY.
        CrossCurrencySwap::from_template(
            &try_usd_ccs(),
            effective(),
            termination(),
            100_000_000.0,
            1.0 / USDTRY,
            rate,
        )
        .expect("the fixed-float template builds")
    }

    fn try_market() -> MarketContext {
        let pair = CurrencyPair::new("TRY".parse().unwrap(), usd());
        let m = MarketContext::new(valuation())
            .with_discount(CollateralSpec::Currency(usd()), Arc::new(flat(0.04)))
            .with_discount(
                CollateralSpec::Named("TRY-CSA-USD".to_owned()),
                Arc::new(flat(0.33)),
            )
            .with_projection("USD-SOFR", Arc::new(flat(0.04)))
            .with_fx_rates(FxRates::from_quotes(&[(pair, 1.0 / USDTRY)]).expect("well formed"));
        quoted_so_that_today_is(m, pair, &flat(0.33), &flat(0.04), 1.0 / USDTRY)
    }

    #[test]
    fn the_fixed_float_swap_on_its_template() {
        let s = try_swap(TRY_RATE);
        assert_eq!(s.recv.currency, "TRY".parse::<helixrs::Currency>().unwrap());
        assert!(s.recv.is_fixed());
        assert_eq!(s.recv.index, None);
        assert_eq!(s.recv.fixed_rate(), Some(TRY_RATE));
        assert_eq!(
            s.recv.collateral,
            CollateralSpec::Named("TRY-CSA-USD".to_owned())
        );
        assert_eq!(s.pay.index.as_deref(), Some("USD-SOFR"));
        assert_eq!(s.pay.collateral, CollateralSpec::Currency(usd()));
        assert!((s.pay.notional - 100_000_000.0 / USDTRY).abs() < 1e-6);
        assert_eq!(s.resetting_leg, None);
        // Annual ACT/360 fixed coupons at the rate, every one.
        for coupon in accruing(&s.recv) {
            assert_eq!(coupon.contract_rate(), Some(TRY_RATE));
        }
        // The principal is in the leg: paid out at the start, taken back at the end.
        let exchanges = s.recv.coupons.exchanges();
        assert_eq!(exchanges.len(), 2);
        assert!((exchanges[0].1 + s.recv.notional).abs() < 1e-9);
        assert!((exchanges[1].1 - s.recv.notional).abs() < 1e-9);
        // The declared risk factors carry one projection, the USD leg's.
        let factors = s.risk_factors().expect("declares");
        assert_eq!(factors.projection, Some("USD-SOFR"));
        assert_eq!(factors.second_projection, None);
        assert_eq!(
            factors.foreign_discount,
            Some(&CollateralSpec::Named("TRY-CSA-USD".to_owned()))
        );
    }

    #[test]
    fn the_fair_rate_zeroes_the_fixed_float_swap() {
        let m = try_market();
        let s = try_swap(TRY_RATE);
        let fair = with_view(&s, &m, |v| s.par_rate(v).expect("a fair rate"));
        assert!(fair > 0.0 && fair < 1.0, "{fair}");
        let struck = s
            .restruck_at_rate(fair)
            .expect("a fixed quoted leg restrikes at a rate");
        let value = npv_of(&struck, &m);
        assert!(value.abs() < 1e-6 * 100_000_000.0, "{value}");
        // The value is affine in the rate.
        let (lo, hi) = (
            npv_of(&any(try_swap(0.30)), &m),
            npv_of(&any(try_swap(0.40)), &m),
        );
        let mid = npv_of(&any(try_swap(0.35)), &m);
        assert!((mid - f64::midpoint(lo, hi)).abs() < 1e-6 * 100_000_000.0);
        // A spread is not what this leg quotes.
        assert!(s.restruck_at_spread(0.001).is_none());
        let refused = with_view(&s, &m, |v| s.par_spread(v).expect_err("a fixed quoted leg"));
        assert!(refused.to_string().contains("fixed"), "{refused}");
        // And the floating-floating swap still refuses a rate.
        let basis = templated(-0.0015);
        assert!(basis.restruck_at_rate(0.03).is_none());
        let refused = with_view(&basis, &fixture_market(), |v| {
            basis.par_rate(v).expect_err("floats")
        });
        assert!(refused.to_string().contains("floating"), "{refused}");
    }

    #[test]
    fn the_fixed_float_swap_values_identically_in_every_mode_and_risks_no_try_projection() {
        let m = try_market();
        let s = try_swap(TRY_RATE);
        let (a, b, c) = every_mode(&s, &m);
        assert_eq!(a, b);
        assert_eq!(a, c);
        let book = helixrs::Book::new().with(helixrs::Trade::new(
            "TRY",
            AnyInstrument::CrossCurrency(Box::new(s)),
            1.0,
        ));
        let (_, risk) = book.risk_on(&m).expect("risks");
        let curves: std::collections::BTreeSet<String> = risk
            .entries()
            .iter()
            .filter_map(|e| e.id.curve().map(ToString::to_string))
            .collect();
        assert!(curves.contains("discount(TRY-CSA-USD)"), "{curves:?}");
        assert!(curves.contains("discount(USD)"), "{curves:?}");
        assert!(curves.contains("projection(USD-SOFR)"), "{curves:?}");
        assert!(
            !curves.iter().any(|c| c.contains("projection(TRY")),
            "{curves:?}"
        );
    }

    fn npv_of(instrument: &AnyInstrument, m: &MarketContext) -> f64 {
        helixrs::npv(m, std::slice::from_ref(instrument)).expect("prices")
    }

    fn any(swap: CrossCurrencySwap) -> AnyInstrument {
        AnyInstrument::CrossCurrency(Box::new(swap))
    }

    /// The fixed side from first principles. No outside figure pins a fixed-float
    /// cross-currency swap, so the reference here is the
    /// arithmetic: the TRY coupons `N·K·τ·DF_TRY|USD(pay)` plus the notional
    /// exchanges on the cross discount, converted at spot, less the USD leg
    /// valued as the library already values an overnight leg under its own
    /// collateral — the floating path the basis-swap fixtures cover.
    /// The principal is in the leg: each compiled leg holds its notional paid
    /// out on the effective date and taken back at termination, its annuity
    /// is the coupons' alone, and the swap is its legs' values converted.
    #[test]
    fn the_principal_is_in_the_leg() {
        let m = try_market();
        let s = try_swap(TRY_RATE);
        for side in [&s.recv, &s.pay] {
            let exchanges = side.coupons.exchanges();
            let (first, last) = (accruing(side)[0], *accruing(side).last().unwrap());
            assert_eq!(
                exchanges,
                vec![
                    (first.accrual_start().unwrap(), -side.notional),
                    (last.accrual_end().unwrap(), side.notional),
                ]
            );
        }
        let (legs, coupons_only) = with_view(&s, &m, |v| {
            let leg_npv = |leg: &CrossCurrencyLeg, disc: &dyn helixrs::YieldCurve<f64>| {
                let fwd = leg.index.as_deref().map_or(disc, |_| &v.disc as _);
                leg.coupons
                    .npv(disc, &helixrs::cashflows::legs::OneCurve(fwd), &v.fixings)
                    .unwrap()
            };
            let foreign = v.foreign.as_ref().expect("the TRY curve");
            let usd_per_try = 1.0 / USDTRY;
            let legs = leg_npv(&s.recv, foreign) * usd_per_try - leg_npv(&s.pay, &v.disc);
            let bpv = s.recv.coupons.bpv(foreign).unwrap();
            let bare = s
                .recv
                .coupons
                .clone()
                .without_exchanges()
                .bpv(foreign)
                .unwrap();
            (legs, (bpv, bare))
        });
        assert_eq!(coupons_only.0.to_bits(), coupons_only.1.to_bits());
        // In TRY, the quoted leg's currency; `legs` is in USD.
        let value = npv_of(&any(s), &m) / USDTRY;
        assert!((value - legs).abs() < 1e-6, "{value} vs {legs}");
    }

    #[test]
    fn the_fixed_side_is_the_arithmetic() {
        use helixrs::YieldCurve;
        let m = try_market();
        let s = try_swap(TRY_RATE);
        let cross = flat(0.33);
        let cross_view = cross.view::<f64>();
        let mut fixed_side = 0.0;
        for coupon in accruing(&s.recv) {
            fixed_side += coupon.notional()
                * TRY_RATE
                * coupon.year_fraction()
                * cross_view.discount(coupon.payment_date()).unwrap();
        }
        let first = accruing(&s.recv)[0];
        let last = *accruing(&s.recv).last().unwrap();
        // The notionals move at the accrual boundaries, not the payment dates.
        fixed_side += s.recv.notional
            * (cross_view.discount(last.accrual_end().unwrap()).unwrap()
                - cross_view.discount(first.accrual_start().unwrap()).unwrap());
        let usd_side = with_view(&s, &m, |v| {
            let coupons = s
                .pay
                .coupons
                .coupons_npv(
                    &v.disc,
                    &helixrs::cashflows::legs::OneCurve(&v.disc),
                    &v.fixings,
                )
                .unwrap();
            let usd_view = flat(0.04);
            let usd_view = usd_view.view::<f64>();
            coupons
                + s.pay.notional
                    * (usd_view
                        .discount(accruing(&s.pay).last().unwrap().accrual_end().unwrap())
                        .unwrap()
                        - usd_view
                            .discount(accruing(&s.pay)[0].accrual_start().unwrap())
                            .unwrap())
        });
        let by_hand = fixed_side / USDTRY - usd_side;
        let value = npv_of(&any(s.clone()), &m) / USDTRY;
        assert!(
            (value - by_hand).abs() < 1e-6 * s.recv.notional / USDTRY,
            "pricer {value} vs arithmetic {by_hand}"
        );
    }

    #[test]
    fn the_template_swap_values_identically_in_every_mode() {
        let (a, b, c) = every_mode(&templated(-0.0015), &fixture_market());
        assert_eq!(a, b);
        assert_eq!(a, c);
    }
}

/// On its maturity date the last coupons and the final exchange are both paid,
/// so both are settled: the swap is worth nothing more, even with spot moved so
/// the two final exchanges no longer offset.
#[test]
fn on_its_maturity_date_the_final_exchange_is_settled_with_the_coupons() {
    let at = maturity();
    let flat_at = |z: f64| {
        let pillars = [(d(2033, 1, 1), (-z * 2.0_f64).exp())];
        Arc::new(Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(at, &pillars).expect("flat"),
        ))
    };
    let market = MarketContext::new(at)
        .with_discount(CollateralSpec::Currency(usd()), flat_at(0.04))
        .with_discount(eur_collateral(), flat_at(0.025))
        .with_projection("USD-SOFR", flat_at(0.04))
        .with_projection("EUR-ESTR", flat_at(0.028))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 0.9 / FX_SPOT)])
                .expect("well formed"),
        );
    let s = swap(0.0);
    assert!(s.recv.coupons.exchanges().iter().any(|(d, _)| *d == at));
    assert_eq!(npv(&s, &market), 0.0);
}

/// An end-only swap settles its final exchange on maturity like any other,
/// with spot away from the deal: its one exchange is listed first, and used
/// to be counted as if it were the initial one — the FX gain on the whole
/// notional for one day.
#[test]
fn an_end_only_swap_settles_its_final_exchange_on_its_maturity_date() {
    let at = maturity();
    let flat_at = |z: f64| {
        let pillars = [(d(2033, 1, 1), (-z * 2.0_f64).exp())];
        Arc::new(Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(at, &pillars).expect("flat"),
        ))
    };
    let market = MarketContext::new(at)
        .with_discount(CollateralSpec::Currency(usd()), flat_at(0.04))
        .with_discount(eur_collateral(), flat_at(0.025))
        .with_projection("USD-SOFR", flat_at(0.04))
        .with_projection("EUR-ESTR", flat_at(0.028))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.25)]).expect("well formed"),
        );
    let s = swap(0.0);
    let end_only = CrossCurrencySwap::new(
        s.pay.clone().without_initial_exchange(),
        s.recv.clone().without_initial_exchange(),
        FX_SPOT,
    );
    assert_eq!(npv(&end_only, &market), 0.0);
}

/// A deliverable swap values in its quoted leg's currency whichever side the
/// holder pays, so a trade and its reverse report alike and sum to zero.
#[test]
fn both_sides_of_one_trade_value_in_the_quoted_currency() {
    use helixrs::instruments::Product;
    let m = fixture_market();
    let s = swap(-0.0015);
    let r = s.clone().reversed();
    assert_eq!(s.currency(), eur());
    assert_eq!(r.currency(), eur());
    let (a, b) = (npv(&s, &m), npv(&r, &m));
    assert!(a.abs() > 1.0, "a non-trivial value: {a}");
    assert!((a + b).abs() < 1e-10 * EUR_NOTIONAL, "{a} vs {b}");
}

/// Per leg: each in its own currency, in the swap's and in a P&L currency,
/// each column summing to the swap's value in that currency.
#[test]
fn a_resetting_swap_reports_its_value_by_leg() {
    let m = fixture_market();
    let resetting = swap(0.0).with_mtm_resetting(Direction::Receive);
    let total_eur = npv(&resetting, &m);
    let usd_per_eur = 1.0 / FX_SPOT;
    let rows = AnyInstrument::CrossCurrency(Box::new(resetting))
        .leg_npvs(&m, Some(usd()))
        .expect("by leg");
    let text = |name: &str| {
        rows.column(name)
            .and_then(|c| c.text())
            .expect(name)
            .to_vec()
    };
    let num = |name: &str| {
        rows.column(name)
            .and_then(|c| c.numbers())
            .expect(name)
            .to_vec()
    };
    assert_eq!(text("side"), ["pay", "receive"]);
    assert_eq!(text("ccy"), ["USD", "EUR"]);
    assert_eq!(text("npv_ccy"), ["EUR", "EUR"]);
    assert_eq!(text("pnl_ccy"), ["USD", "USD"]);
    let (local, in_eur, in_usd) = (num("npv_local"), num("npv"), num("npv_pnl"));
    // The resetting USD leg at par on a flat curve is worth nothing.
    assert!(local[0].abs() < 1e-6 && local[1] > 0.0, "{local:?}");
    let tol = 1e-10 * EUR_NOTIONAL;
    assert!(
        (in_eur.iter().sum::<f64>() - total_eur).abs() < tol,
        "{in_eur:?} vs {total_eur}"
    );
    assert!(
        (in_usd.iter().sum::<f64>() - total_eur * usd_per_eur).abs() < tol,
        "{in_usd:?} vs {}",
        total_eur * usd_per_eur
    );
    assert!(
        (local[0] - in_usd[0]).abs() < tol,
        "the USD leg is already in USD"
    );
    assert!(
        (local[1] - in_eur[1]).abs() < tol,
        "the EUR leg is already in EUR"
    );
}

#[test]
fn only_a_cross_currency_swap_reports_by_leg() {
    let m = fixture_market();
    let fwd = helixrs::FxForward::new(eur(), usd(), 1.0e6, 1.1, d(2027, 1, 4))
        .with_collateral(eur_collateral(), CollateralSpec::Currency(usd()));
    let err = AnyInstrument::FxForward(fwd)
        .leg_npvs(&m, None)
        .expect_err("not a cross-currency swap");
    assert!(err.to_string().contains("leg_npvs"), "{err}");
}

/// One row per trade, in its own currency and in the book's P&L currency;
/// the P&L column sums to the book's value, and a mixed book without a
/// reporting currency is refused as its value is.
#[test]
fn a_book_reports_each_trade_in_both_currencies() {
    let m = fixture_market();
    let fwd = helixrs::FxForward::new(eur(), usd(), 1.0e6, 1.1, d(2027, 1, 4))
        .with_collateral(eur_collateral(), CollateralSpec::Currency(usd()));
    let mixed = Book::new()
        .with(Trade::new(
            "XCCY",
            AnyInstrument::CrossCurrency(Box::new(swap(-0.0015))),
            2.0,
        ))
        .with(Trade::new("FWD", AnyInstrument::FxForward(fwd), 1.0));
    assert!(matches!(
        mixed.npv_by_trade_on(&m),
        Err(PricingError::MixedCurrencyBook { .. })
    ));
    let book = mixed.reporting_in(usd());
    let rows = book.npv_by_trade_on(&m).expect("by trade");
    let text = |name: &str| {
        rows.column(name)
            .and_then(|c| c.text())
            .expect(name)
            .to_vec()
    };
    let num = |name: &str| {
        rows.column(name)
            .and_then(|c| c.numbers())
            .expect(name)
            .to_vec()
    };
    assert_eq!(text("trade"), ["XCCY", "FWD"]);
    assert_eq!(text("npv_ccy"), ["EUR", "USD"]);
    assert_eq!(text("pnl_ccy"), ["USD", "USD"]);
    let (local, pnl) = (num("npv_local"), num("npv_pnl"));
    assert!(
        (local[0] - 2.0 * npv(&swap(-0.0015), &m)).abs() < 1e-6,
        "quantity applies"
    );
    assert!(
        (pnl[0] - local[0] / FX_SPOT).abs() < 1e-6,
        "EUR converts at spot"
    );
    assert_eq!(local[1], pnl[1]);
    let total = book.npv_on(&m).expect("values");
    assert!(
        (pnl.iter().sum::<f64>() - total).abs() <= 1e-10 * total.abs(),
        "{pnl:?} vs {total}"
    );
}

/// No date given, a book values at its market's own date.
#[test]
fn a_book_values_at_its_markets_date_when_given_none() {
    let book = Book::new()
        .with(Trade::new(
            "XCCY",
            AnyInstrument::CrossCurrency(Box::new(swap(-0.0015))),
            1.0,
        ))
        .attach_market(fixture_market());
    let dated = book.npv(valuation()).expect("values");
    assert_eq!(book.npv(None).expect("values").to_bits(), dated.to_bits());
    assert_eq!(book.risk(None).expect("risks").0.to_bits(), dated.to_bits());
    let undated = Book::new()
        .with(Trade::new(
            "XCCY",
            AnyInstrument::CrossCurrency(Box::new(swap(-0.0015))),
            1.0,
        ))
        .attach_market(MarketContext::undated());
    assert!(matches!(undated.npv(None), Err(PricingError::Undated)));
}

#[test]
fn principal_exchanges_do_not_consume_reset_notionals() {
    // Each reset period is a par loan when projected and discounted
    // on the same curve, including the first and last coupons.
    let m = market(0.04, 0.04, 0.025, 0.025);
    for side in [Direction::Pay, Direction::Receive] {
        let par = swap(0.0).with_mtm_resetting(side);
        assert!(npv(&par, &m).abs() < 1e-6);
        let struck = swap(0.002).with_mtm_resetting(side);
        let fair = with_view(&struck, &m, |v| struck.par_spread(v).expect("spread"));
        assert!(fair.abs() < 1e-12, "fair spread {fair}");
    }
}
