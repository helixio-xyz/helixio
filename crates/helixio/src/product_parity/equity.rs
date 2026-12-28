use super::*;

use helixrs::instruments::financing::OvernightFunding;
use helixrs::statics::calendars::center;
use helixrs::{
    AccrualCompounding, BarrierKind, EquityOption, EquityTotalReturnSwap, FutureOptionVolSurface,
    ObservationConventions, Straddle, VolConvention,
};

use crate::products::{equity_option, equity_total_return_swap, straddle};
use crate::stores::PyFutureOptionVolSurface;

const NAME: &str = "ACME";

/// The equity swap's resets: the first period under way in April, the second
/// in August.
fn equity_resets() -> Vec<Date> {
    vec![d(2026, 1, 2), d(2026, 7, 2), d(2027, 1, 4)]
}

/// A SOFR print on every New York business day from December to the end of
/// August, each a little different so a print read on the wrong day shows.
fn sofr_prints() -> Vec<(&'static str, Date, f64)> {
    let calendar = center("USNY");
    let mut prints = Vec::new();
    let mut day = d(2025, 12, 1);
    let mut step = 0.0;
    while day <= d(2026, 8, 31) {
        if calendar.is_business_day(day) {
            prints.push(("USD-SOFR", day, 0.043 + 1e-5 * step));
            step += 1.0;
        }
        day += jiff::Span::new().days(1);
    }
    prints
}

/// The equity and FX markets as of `val`, carrying `prints` beside the SOFR
/// history, on both surfaces from the same numbers.
fn equity_markets(val: Date, prints: &[(&'static str, Date, f64)]) -> (PyMarket, CoreMarket) {
    let dates = [d(2028, 1, 1), d(2036, 1, 1)];
    let (expiries, strikes) = (
        vec![d(2026, 9, 18), d(2026, 12, 18), d(2027, 6, 18)],
        vec![80.0, 100.0, 120.0],
    );
    let vols = vec![
        vec![0.27, 0.22, 0.20],
        vec![0.26, 0.21, 0.195],
        vec![0.25, 0.205, 0.19],
    ];
    let py_equity_vols = PyFutureOptionVolSurface::new(
        val,
        expiries.clone(),
        strikes.clone(),
        vols.clone(),
        vc("lognormal"),
        dc(ACT365),
    )
    .expect("well formed");
    let core_equity_vols =
        FutureOptionVolSurface::new(val, expiries, strikes, &vols, VolConvention::Lognormal)
            .expect("well formed")
            .with_day_count(DayCountFraction::Act365Fixed);
    let fx_quotes = [
        (d(2026, 10, 1), 0.10, 0.02, 0.004),
        (d(2027, 4, 1), 0.105, 0.018, 0.005),
    ];
    let py_fx_vols = PyFxVolSurface::new(
        "EUR",
        "USD",
        val,
        fx_quotes
            .iter()
            .copied()
            .map(crate::stores::PySmileInput::Quotes)
            .collect(),
        dcv("forward"),
        dc(ACT365),
    )
    .expect("well formed");
    let core_fx_vols = FxVolSurface::new(
        CurrencyPair::new(eur(), usd()),
        DeltaConvention::Fwd,
        val,
        fx_quotes
            .iter()
            .map(|(e, a, r, b)| {
                (
                    *e,
                    FxVolSmile::from_quotes(*a, *r, *b).expect("well formed"),
                )
            })
            .collect(),
    )
    .expect("well formed");
    let mut observations = sofr_prints();
    observations.extend_from_slice(prints);

    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.04, &dates), None)
        .expect("a currency")
        .with_discount("EUR", &py_flat(val, 0.022, &dates), None)
        .expect("a currency")
        .with_fx_rates(vec![("EUR".to_owned(), "USD".to_owned(), 1.10)].into())
        .expect("well formed")
        .with_fx_vols(&py_fx_vols)
        .with_equity_spot(NAME, 105.0)
        .expect("a spot")
        .with_equity_vols(NAME, &py_equity_vols);
    let m = py_with_fixings(&m, &observations);

    let keyed: Vec<(helixrs::FixingKey, Date, f64)> = observations
        .iter()
        .map(|(key, date, value)| (helixrs::FixingKey::from(*key), *date, *value))
        .collect();
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.04, &dates)),
        )
        .with_discount(
            CollateralSpec::Currency(eur()),
            Arc::new(core_flat(val, 0.022, &dates)),
        )
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.10)]).expect("well formed"),
        )
        .with_fx_vols(core_fx_vols)
        .with_equity_spot(NAME, 105.0)
        .expect("a spot")
        .with_equity_vols(NAME, core_equity_vols)
        .with_fixings(FixingStore::from_observations_checked(&keyed).expect("well formed"));
    (m, c)
}

/// The equity family: the option (European, American, and knock-in and
/// knock-out with and without a rebate), the total return swap (fixed, term
/// and overnight-compounded or averaged funding, payer and receiver, with
/// dividends, in its first period and in a later one off the reset's print),
/// and the straddle and strangle on FX options, its value and its implied
/// vol, against the core on the same spot, vols, dividends and prints.
#[test]
pub(super) fn equity_products_match_the_core() {
    let dividends = [
        ("DIV-ACME", d(2026, 2, 13), 0.75),
        ("DIV-ACME", d(2026, 4, 1), 0.5),
        ("DIV-ACME", d(2026, 8, 14), 0.8),
    ];
    let (m, c) = equity_markets(d(2026, 4, 2), &dividends);

    let bond = helixrs::FixedRateBond::bullet(
        usd(),
        d(2025, 12, 18),
        d(2026, 12, 18),
        0.04,
        helixrs::Frequency::SemiAnnual,
        helixrs::DayCountFraction::Thirty360,
        100.0,
    )
    .unwrap();
    let py_bond = crate::stores::PyFixedRateBond {
        inner: bond.clone(),
    };
    let convertible = crate::products::convertible_bond(&py_bond, NAME, 1.0).unwrap();
    let start = d(2026, 4, 2);
    let lattice = crate::products::lattice_convertible(
        &py_bond,
        NAME,
        1.,
        start,
        0.,
        0.01,
        128,
        vec![],
        vec![],
        Some(vec![(0.3, 0.008), (1., 0.017)]),
        105.,
        0.6,
    )
    .unwrap();
    let core_lattice = helixrs::ConvertibleBond::new(bond.clone(), NAME, 1.)
        .unwrap()
        .lattice(start, 0., 0.01, 128, vec![])
        .unwrap()
        .with_convertible_terms(vec![(0.3, 0.008), (1., 0.017)], 105., 0.6)
        .unwrap();
    assert_eq!(py_npv(&lattice, &m), core_npv(&core_lattice, &c));
    let expiry = d(2026, 7, 1);
    let digital =
        crate::products::fx_digital("EUR", "USD", 1_000., okd("call"), expiry, 1.11).unwrap();
    let core_digital = helixrs::FxExotic::new(
        eur(),
        usd(),
        1_000.,
        OptionKind::Call,
        expiry,
        1.11,
        helixrs::FxPayoff::Digital,
    )
    .unwrap();
    assert_eq!(py_npv(&digital, &m), core_npv(&core_digital, &c));
    let cat = crate::products::catastrophe_bond(&py_bond, 0.05, 0.6).unwrap();
    assert_eq!(
        py_npv(&convertible, &m),
        core_npv(
            &helixrs::ConvertibleBond::new(bond.clone(), NAME, 1.0).unwrap(),
            &c
        )
    );
    assert_eq!(
        py_npv(&cat, &m),
        core_npv(&helixrs::CatastropheBond::new(bond, 0.05, 0.6).unwrap(), &c)
    );

    let asset = helixrs::BasketAsset {
        name: NAME.into(),
        currency: usd(),
        weight: 2.,
        volatility: 0.2,
        yield_rate: 0.01,
    };
    let expiry = d(2026, 12, 18);
    let py = crate::products::basket_option(
        vec![crate::products::PyBasketAsset(asset.clone())],
        "USD",
        expiry,
        okd("call"),
        200.,
        "basket",
        vec![vec![1.]],
        None,
    )
    .unwrap();
    let core = helixrs::BasketOption::new(
        helixrs::BasketTerms {
            currency: usd(),
            expiry,
            kind: OptionKind::Call,
            strike: 200.,
            payoff: helixrs::BasketPayoff::Basket,
        },
        vec![asset],
        &[vec![1.]],
    )
    .unwrap();
    assert_eq!(py_npv(&py, &m), core_npv(&core, &c));

    // --- the option ---
    for (kind, core_kind, strike, quantity) in [
        ("call", OptionKind::Call, 100.0, 1_000.0),
        ("put", OptionKind::Put, 110.0, -500.0),
        ("call", OptionKind::Call, 92.5, 250.0),
    ] {
        for exercise in ["european", "american"] {
            let py = equity_option(
                NAME,
                "USD",
                strike,
                d(2026, 12, 18),
                okd(kind),
                quantity,
                None,
                None,
                0.0,
                crate::vocab::Named::parsed(exercise),
                0.0,
                vec![],
                200,
            )
            .expect("well specified");
            let mut core =
                EquityOption::new(NAME, usd(), core_kind, strike, d(2026, 12, 18), quantity)
                    .expect("well formed");
            if exercise == "american" {
                core = core.american().expect("no barrier");
            }
            assert_eq!(
                py_npv(&py, &m),
                core_npv(&core, &c),
                "{exercise} {kind} {strike}"
            );
        }
    }
    // Every barrier kind, with and without a rebate, either side of spot.
    for (barrier_kind, core_barrier, level) in [
        ("down_out", BarrierKind::DownOut, 90.0),
        ("down_in", BarrierKind::DownIn, 90.0),
        ("up_out", BarrierKind::UpOut, 125.0),
        ("up_in", BarrierKind::UpIn, 125.0),
    ] {
        for (kind, core_kind) in [("call", OptionKind::Call), ("put", OptionKind::Put)] {
            for rebate in [0.0, 1.5] {
                let py = equity_option(
                    NAME,
                    "USD",
                    102.0,
                    d(2026, 12, 18),
                    okd(kind),
                    300.0,
                    Some(level),
                    Some(crate::vocab::Named::parsed(barrier_kind)),
                    rebate,
                    crate::vocab::Named::parsed("european"),
                    0.0,
                    vec![],
                    200,
                )
                .expect("well specified");
                let core = EquityOption::new(NAME, usd(), core_kind, 102.0, d(2026, 12, 18), 300.0)
                    .expect("well formed")
                    .with_barrier(core_barrier, level, rebate)
                    .expect("well formed");
                assert_eq!(
                    py_npv(&py, &m),
                    core_npv(&core, &c),
                    "{barrier_kind} {kind} {rebate}"
                );
            }
        }
    }

    // --- the total return swap ---
    let core_swap = || {
        EquityTotalReturnSwap::new(NAME, usd(), 1_000.0, 100.0, equity_resets())
            .expect("well formed")
    };
    // Fixed funding, 85% of the dividends.
    let fixed = equity_total_return_swap(
        NAME,
        "USD",
        1_000.0,
        100.0,
        equity_resets(),
        crate::vocab::Named::parsed("receiver"),
        None,
        None,
        None,
        None,
        Some(0.005),
        0.85,
        None,
        0,
    )
    .expect("well specified");
    let mut core_fixed = core_swap().with_dividend_payout(0.85).expect("a ratio");
    core_fixed.funding_margin = 0.005;
    core_fixed.funding_gearing = 0.0;
    assert_eq!(py_npv(&fixed, &m), core_npv(&core_fixed, &c));

    // Term funding off the period start's print, geared, on a stated
    // notional, the return paid.
    let term = equity_total_return_swap(
        NAME,
        "USD",
        1_000.0,
        100.0,
        equity_resets(),
        crate::vocab::Named::parsed("payer"),
        Some(0.002),
        Some("USD-SOFR".to_owned()),
        Some(1.1),
        Some(98_000.0),
        None,
        1.0,
        None,
        0,
    )
    .expect("well specified");
    let mut core_term = core_swap()
        .with_side(helixrs::TotalReturnSide::Payer)
        .with_dividend_payout(1.0)
        .expect("a ratio");
    core_term.funding_margin = 0.002;
    core_term.funding_gearing = 1.1;
    core_term.funding_index = Some("USD-SOFR".to_owned());
    core_term.funding_notional = Some(98_000.0);
    assert_eq!(py_npv(&term, &m), core_npv(&core_term, &c));

    // Overnight funding, compounded and averaged, two days back.
    let overnight = |accumulation: &str, core_accumulation: AccrualCompounding| {
        let py = equity_total_return_swap(
            NAME,
            "USD",
            1_000.0,
            100.0,
            equity_resets(),
            crate::vocab::Named::parsed("receiver"),
            Some(0.001),
            Some("USD-SOFR".to_owned()),
            None,
            None,
            None,
            0.9,
            Some(ac(accumulation)),
            2,
        )
        .expect("well specified");
        let Some(AnyIndex::Overnight(sofr)) = indices::lookup("USD-SOFR") else {
            panic!("SOFR is an overnight index");
        };
        let core = core_swap()
            .with_dividend_payout(0.9)
            .expect("a ratio")
            .with_overnight_funding(
                "USD-SOFR",
                0.001,
                OvernightFunding {
                    accumulation: core_accumulation,
                    conventions: ObservationConventions {
                        lookback: 2,
                        ..ObservationConventions::default()
                    },
                    calendar: sofr.fixing_calendar.name().to_string(),
                    index_day_count: sofr.day_count,
                },
            )
            .expect("well formed");
        (py, core)
    };
    let compounded = overnight("Compounded", AccrualCompounding::Compounded);
    let averaged = overnight("Simple", AccrualCompounding::Simple);
    for (py, core) in [&compounded, &averaged] {
        assert_eq!(py_npv(py, &m), core_npv(core, &c));
    }
    assert_ne!(py_npv(&compounded.0, &m), py_npv(&averaged.0, &m));

    // A later period, starting from the reset's print.
    let mut later = dividends.to_vec();
    later.push(("EQ-ACME", d(2026, 7, 2), 103.0));
    let (m_later, c_later) = equity_markets(d(2026, 8, 31), &later);
    assert_eq!(py_npv(&fixed, &m_later), core_npv(&core_fixed, &c_later));
    assert_eq!(py_npv(&term, &m_later), core_npv(&core_term, &c_later));
    for (py, core) in [&compounded, &averaged] {
        assert_eq!(py_npv(py, &m_later), core_npv(core, &c_later));
    }

    // --- the straddle, on FX options ---
    let fx = |kind: &str, strike: Option<f64>, delta: Option<f64>| {
        fx_option(
            "EUR",
            "USD",
            1_000_000.0,
            okd(kind),
            d(2026, 12, 1),
            d(2026, 12, 3),
            strike,
            delta,
            None,
            None,
            None,
            None,
            crate::vocab::Named::parsed("european"),
            None,
        )
        .expect("well specified")
    };
    let core_fx = |kind: OptionKind, strike: Strike| {
        AnyInstrument::FxOption(FxOption::new(
            eur(),
            usd(),
            1_000_000.0,
            kind,
            d(2026, 12, 1),
            d(2026, 12, 3),
            strike,
        ))
    };
    let cases = [
        (
            straddle(&fx("call", Some(1.11), None), &fx("put", Some(1.11), None))
                .expect("one pair"),
            Straddle::new(
                core_fx(OptionKind::Call, Strike::Absolute(1.11)),
                core_fx(OptionKind::Put, Strike::Absolute(1.11)),
            )
            .expect("one pair"),
        ),
        (
            straddle(&fx("put", None, Some(0.25)), &fx("call", Some(1.15), None))
                .expect("one pair"),
            Straddle::new(
                core_fx(OptionKind::Put, Strike::AtDelta(0.25)),
                core_fx(OptionKind::Call, Strike::Absolute(1.15)),
            )
            .expect("one pair"),
        ),
    ];
    for (py, core) in &cases {
        assert_eq!(py_npv(py, &m), core_npv(core, &c));
        let any = AnyInstrument::Straddle(Box::new(core.clone()));
        for premium in [None, Some(60_000.0)] {
            assert_eq!(
                gil(|py_| py.implied_vol(py_, &m, premium, 1e-7, 4., 1e-8, 100)).expect("solves"),
                any.implied_vol(&c, premium).expect("solves"),
                "{premium:?}"
            );
        }
    }
}
