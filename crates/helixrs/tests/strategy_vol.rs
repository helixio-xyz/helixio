//! A book of options quotes one volatility: the flat vol under which its legs,
//! priced by their own formulas, sum to a premium — the book's own value by
//! default. A straddle at one strike returns the surface's vol at that strike
//! exactly; a strangle returns the one vol between its wings that reprices
//! the pair; a book that is not one strategy refuses.

use crate::common::{d, eur, usd};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::models::analytic::OptionKind;
use helixrs::statics::conventions::Side;
use helixrs::{
    AnyInstrument, Book, CollateralSpec, CurrencyPair, Curve, DayCountFraction, DeltaConvention,
    EuropeanSwaption, FxForward, FxOption, FxRates, FxVolSmile, FxVolSurface, MarketContext,
    PiecewiseDiscount, Priceable, PricingError, PricingRiskFactors, RateVolSurface, Strike,
    SwaptionEngine, SwaptionUnderlying, Trade, VolConvention, hull_white_mean_reversion_label,
    hull_white_sigma_label, swap_builder_on_index,
};

fn pair() -> CurrencyPair {
    CurrencyPair::new(eur(), usd())
}

const NOTIONAL: f64 = 1_000_000.0;
const SPOT: f64 = 1.10;

fn valuation() -> Date {
    d(2026, 1, 1)
}
fn expiry() -> Date {
    d(2026, 7, 1)
}
fn delivery() -> Date {
    d(2026, 7, 6)
}

fn flat(z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2033, 1, 1), d(2041, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("flat"))
}

fn surface(atm: f64, rr: f64, bf: f64) -> FxVolSurface {
    FxVolSurface::new(
        pair(),
        DeltaConvention::Fwd,
        valuation(),
        vec![
            (
                expiry(),
                FxVolSmile::from_quotes(atm, rr, bf).expect("well formed"),
            ),
            (
                d(2027, 1, 1),
                FxVolSmile::from_quotes(atm, rr, bf).expect("well formed"),
            ),
        ],
    )
    .expect("well formed")
}

fn fx_market(vols: FxVolSurface) -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(flat(0.045)))
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(flat(0.025)))
        .with_fx_rates(FxRates::from_quotes(&[(pair(), SPOT)]).expect("well formed"))
        .with_fx_vols(vols)
}

fn option(kind: OptionKind, strike: f64) -> FxOption {
    FxOption::new(
        eur(),
        usd(),
        NOTIONAL,
        kind,
        expiry(),
        delivery(),
        Strike::Absolute(strike),
    )
}

/// The vol the surface reads at the option's strike, and its value.
fn read(o: &FxOption, m: &MarketContext) -> (f64, f64) {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&o.risk_factors().expect("declares"))
        .expect("resolves");
    let vol = o.diagnostics(&resolved).expect("reads").vol;
    (vol, o.npv(&resolved).expect("prices"))
}

fn book(legs: Vec<(&str, AnyInstrument)>) -> Book {
    legs.into_iter()
        .fold(Book::new(), |b, (id, i)| b.with(Trade::new(id, i, 1.0)))
}

fn priced_flat(legs: &[&FxOption], m: &MarketContext, vol: f64) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    legs.iter()
        .map(|o| {
            let resolved = view
                .resolve(&o.risk_factors().expect("declares"))
                .expect("resolves");
            o.npv_at_vol(&resolved, vol).expect("prices")
        })
        .sum()
}

// --- FX ----------------------------------------------------------------------

#[test]
fn a_straddle_quotes_the_surface_vol_at_its_strike() {
    let m = fx_market(surface(0.10, 0.02, 0.004));
    let (call, put) = (
        option(OptionKind::Call, 1.13),
        option(OptionKind::Put, 1.13),
    );
    let (at_strike, _) = read(&call, &m);
    assert!(
        (at_strike - 0.10).abs() > 1e-3,
        "the smile must move the strike off ATM"
    );
    let b = book(vec![
        ("C", AnyInstrument::FxOption(call.clone())),
        ("P", AnyInstrument::FxOption(put.clone())),
    ]);
    let vol = b.implied_vol_on(&m, None).expect("one strategy");
    assert!(
        (vol - at_strike).abs() < 1e-9,
        "straddle vol {vol} is not the surface's {at_strike} at the strike"
    );
    // The default premium is the book's own value.
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let npv = b.npv_with(&view).expect("values");
    let stated = b.implied_vol_on(&m, Some(npv)).expect("one strategy");
    assert!((stated - vol).abs() < 1e-12);
}

#[test]
fn a_strangle_quotes_a_vol_between_its_wings_that_reprices_the_pair() {
    let m = fx_market(surface(0.10, 0.02, 0.004));
    let (put, call) = (
        option(OptionKind::Put, 1.05),
        option(OptionKind::Call, 1.16),
    );
    let (put_vol, put_npv) = read(&put, &m);
    let (call_vol, call_npv) = read(&call, &m);
    assert!((put_vol - call_vol).abs() > 1e-3, "the wings must differ");
    let b = book(vec![
        ("P", AnyInstrument::FxOption(put.clone())),
        ("C", AnyInstrument::FxOption(call.clone())),
    ]);
    let vol = b.implied_vol_on(&m, None).expect("one strategy");
    let (lo, hi) = (put_vol.min(call_vol), put_vol.max(call_vol));
    assert!(lo < vol && vol < hi, "{vol} is not between {lo} and {hi}");
    let flat = priced_flat(&[&put, &call], &m, vol);
    let premium = put_npv + call_npv;
    assert!(
        ((flat - premium) / premium).abs() < 1e-9,
        "flat at {vol}: {flat} vs the pair's {premium}"
    );
}

#[test]
fn a_stated_premium_implies_its_own_vol() {
    let m = fx_market(surface(0.10, 0.0, 0.0));
    let (call, put) = (
        option(OptionKind::Call, 1.10),
        option(OptionKind::Put, 1.10),
    );
    let (_, call_npv) = read(&call, &m);
    let (_, put_npv) = read(&put, &m);
    let b = book(vec![
        ("C", AnyInstrument::FxOption(call.clone())),
        ("P", AnyInstrument::FxOption(put.clone())),
    ]);
    let premium = 1.25 * (call_npv + put_npv);
    let vol = b.implied_vol_on(&m, Some(premium)).expect("reachable");
    assert!(vol > 0.10, "a richer premium is a higher vol, got {vol}");
    let flat = priced_flat(&[&call, &put], &m, vol);
    assert!(((flat - premium) / premium).abs() < 1e-9);
    // Quantity scales the legs: two straddles at twice the premium is the same vol.
    let doubled = book(vec![
        ("C", AnyInstrument::FxOption(call.clone())),
        ("P", AnyInstrument::FxOption(put.clone())),
    ])
    .with(Trade::new("C2", AnyInstrument::FxOption(call.clone()), 1.0))
    .with(Trade::new("P2", AnyInstrument::FxOption(put.clone()), 1.0));
    let again = doubled
        .implied_vol_on(&m, Some(2.0 * premium))
        .expect("reachable");
    assert!((again - vol).abs() < 1e-10);
}

#[test]
fn a_book_that_is_not_one_strategy_refuses() {
    let m = fx_market(surface(0.10, 0.0, 0.0));
    let call = option(OptionKind::Call, 1.10);
    let unsupported = |e: &PricingError| matches!(e, PricingError::UnsupportedForProduct { .. });

    let empty = Book::new()
        .implied_vol_on(&m, None)
        .expect_err("nothing to quote");
    assert!(unsupported(&empty), "{empty}");

    let forward = FxForward::new(eur(), usd(), NOTIONAL, 1.10, delivery());
    let mixed = book(vec![
        ("C", AnyInstrument::FxOption(call.clone())),
        ("F", AnyInstrument::FxForward(forward)),
    ])
    .implied_vol_on(&m, None)
    .expect_err("a forward is not an option");
    assert!(unsupported(&mixed), "{mixed}");

    let zero = book(vec![("C", AnyInstrument::FxOption(call.clone()))])
        .implied_vol_on(&m, Some(0.0))
        .expect_err("no vol prices to nothing");
    assert!(unsupported(&zero), "{zero}");

    let unreachable = book(vec![("C", AnyInstrument::FxOption(call))])
        .implied_vol_on(&m, Some(1e12))
        .expect_err("beyond the bracket");
    assert!(
        matches!(unreachable, PricingError::UnbracketedSolve { .. }),
        "{unreachable}"
    );
}

// --- Swaptions -----------------------------------------------------------------

const SWAP_NOTIONAL: f64 = 10_000_000.0;

fn swaption_expiry() -> Date {
    d(2027, 1, 5)
}
fn termination() -> Date {
    d(2032, 1, 5)
}

fn rate_surface(convention: VolConvention) -> RateVolSurface {
    let scale = match convention {
        VolConvention::Normal => 1.0,
        VolConvention::Lognormal => 30.0,
    };
    RateVolSurface::new(
        vec![1.0, 2.0, 3.0, 5.0],
        vec![2.0, 5.0, 10.0],
        &[
            vec![0.0090 * scale, 0.0100 * scale, 0.0110 * scale],
            vec![0.0095 * scale, 0.0105 * scale, 0.0115 * scale],
            vec![0.0100 * scale, 0.0110 * scale, 0.0120 * scale],
            vec![0.0105 * scale, 0.0115 * scale, 0.0125 * scale],
        ],
        convention,
    )
    .expect("well formed")
}

fn rate_market(convention: VolConvention) -> MarketContext {
    let c = Arc::new(flat(0.03));
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&c))
        .with_projection("USD-SOFR", c)
        .with_swaption_vols(usd(), rate_surface(convention))
}

fn underlying(rate: f64) -> SwaptionUnderlying {
    let built = swap_builder_on_index(swaption_expiry(), termination(), "USD-SOFR")
        .expect("a registered index")
        .with_notional(SWAP_NOTIONAL)
        .with_fixed_rate(rate)
        .with_side(helixrs::Side::Payer)
        .build()
        .expect("well specified");
    match built {
        AnyInstrument::Ois(s) => SwaptionUnderlying::Ois(s),
        other => panic!("expected an OIS, got {}", other.product_name()),
    }
}

fn swaption(strike: f64, kind: Side) -> EuropeanSwaption {
    EuropeanSwaption::new(underlying(strike), swaption_expiry(), strike, kind).expect("well formed")
}

#[test]
fn a_swaption_straddle_quotes_the_surface_vol_under_either_convention() {
    for convention in [VolConvention::Normal, VolConvention::Lognormal] {
        let m = rate_market(convention);
        let probe = swaption(0.03, Side::Payer);
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&probe.risk_factors().expect("declares"))
            .expect("resolves");
        let forward = probe.par_rate(&resolved).expect("a forward swap rate");
        let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), swaption_expiry());
        let expected = resolved
            .swaption_vol
            .as_ref()
            .expect("a surface")
            .grid()
            .expect("a grid")
            .vol(t, probe.underlying.tenor_years());

        let b = book(vec![
            (
                "PAY",
                AnyInstrument::EuropeanSwaption(Box::new(swaption(forward, Side::Payer))),
            ),
            (
                "REC",
                AnyInstrument::EuropeanSwaption(Box::new(swaption(forward, Side::Receiver))),
            ),
        ]);
        let vol = b.implied_vol_on(&m, None).expect("one strategy");
        assert!(
            (vol - expected).abs() < 1e-9,
            "{convention:?}: straddle vol {vol} is not the surface's {expected}"
        );
    }
}

#[test]
fn a_hull_white_swaption_states_no_flat_vol() {
    // Pinned parameters, so the market resolves and the refusal is the quote's.
    let m = rate_market(VolConvention::Normal)
        .with_pinned_input(hull_white_mean_reversion_label(usd()), 0.03)
        .with_pinned_input(hull_white_sigma_label(usd()), 0.01);
    let hw = swaption(0.03, Side::Payer).with_engine(SwaptionEngine::HullWhite);
    let err = book(vec![("HW", AnyInstrument::EuropeanSwaption(Box::new(hw)))])
        .implied_vol_on(&m, None)
        .expect_err("no flat vol under Hull-White");
    assert!(
        matches!(err, PricingError::UnsupportedForProduct { .. }),
        "{err}"
    );
    // Two currencies' strategies do not mix either.
    let fx = fx_market(surface(0.10, 0.0, 0.0))
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(flat(0.03)))
        .with_projection("USD-SOFR", Arc::new(flat(0.03)))
        .with_swaption_vols(usd(), rate_surface(VolConvention::Normal));
    let err = book(vec![
        ("C", AnyInstrument::FxOption(option(OptionKind::Call, 1.10))),
        (
            "PAY",
            AnyInstrument::EuropeanSwaption(Box::new(swaption(0.03, Side::Payer))),
        ),
    ])
    .implied_vol_on(&fx, None)
    .expect_err("an FX option and a swaption are two strategies");
    assert!(
        matches!(err, PricingError::UnsupportedForProduct { .. }),
        "{err}"
    );
}
