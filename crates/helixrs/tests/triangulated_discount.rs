//! A cross-collateral key read through a hub
//! currency as `D(collateral) · D(currency under via) / D(collateral under
//! via)`, composed at resolution from three keys the market holds.

use crate::common::d;
use std::sync::Arc;

use helixrs::{CollateralSpec, Currency, Curve, DayCountFraction, MarketContext};
use jiff::civil::Date;

fn valuation() -> Date {
    d(2026, 10, 19)
}
fn ccy(code: &str) -> Currency {
    code.parse().expect("a currency")
}
fn flat(zero: f64) -> Arc<Curve> {
    Arc::new(Curve::flat(valuation(), zero, DayCountFraction::Act365Fixed).expect("finite"))
}

/// EUR own at 4%, TRY under USD at 30%, EUR under USD at 3.8%.
fn sources() -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(ccy("EUR")), flat(0.04))
        .with_discount(
            CollateralSpec::under_csa(ccy("TRY"), ccy("USD")),
            flat(0.30),
        )
        .with_discount(
            CollateralSpec::under_csa(ccy("EUR"), ccy("USD")),
            flat(0.038),
        )
}

#[test]
fn a_hub_that_is_the_collateral_currency_is_refused() {
    let refused = sources()
        .with_discount_via(ccy("TRY"), ccy("EUR"), ccy("EUR"))
        .expect_err("a degenerate hub");
    let message = refused.to_string();
    assert!(
        message.contains("TRY-CSA-EUR") && message.contains("EUR"),
        "{message}"
    );
    for via in ["USD", "TRY"] {
        assert!(
            sources()
                .with_discount_via(ccy("TRY"), ccy(via), ccy("EUR"))
                .is_ok(),
            "via {via}"
        );
    }
}

fn try_under_eur() -> MarketContext {
    sources()
        .with_discount_via(ccy("TRY"), ccy("USD"), ccy("EUR"))
        .expect("a third-currency hub")
}

fn df(market: &MarketContext, currency: &str, collateral: &str, date: Date) -> f64 {
    market
        .discount_factor(ccy(currency), ccy(collateral), date)
        .expect("resolves")
}

#[test]
fn the_derived_key_is_the_ratio_of_its_three_sources() {
    let m = try_under_eur();
    for date in [
        d(2026, 10, 20),
        d(2027, 10, 19),
        d(2031, 10, 18),
        d(2046, 10, 14),
    ] {
        let expected =
            df(&m, "EUR", "EUR", date) * df(&m, "TRY", "USD", date) / df(&m, "EUR", "USD", date);
        let got = df(&m, "TRY", "EUR", date);
        assert!(
            (got - expected).abs() < 1e-14,
            "{date}: {got} vs {expected}"
        );
    }
}

#[test]
fn re_pinning_a_source_moves_the_derived_key() {
    let date = d(2031, 10, 18);
    let before = df(&try_under_eur(), "TRY", "EUR", date);
    let moved = try_under_eur().with_discount(
        CollateralSpec::under_csa(ccy("EUR"), ccy("USD")),
        flat(0.035),
    );
    let after = df(&moved, "TRY", "EUR", date);
    let expected = df(&moved, "EUR", "EUR", date) * df(&moved, "TRY", "USD", date)
        / df(&moved, "EUR", "USD", date);
    assert!((after - before).abs() > 1e-4, "{before} vs {after}");
    assert!((after - expected).abs() < 1e-14, "{after} vs {expected}");
}

#[test]
fn a_missing_source_is_named() {
    let m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(ccy("EUR")), flat(0.04))
        .with_discount(
            CollateralSpec::under_csa(ccy("TRY"), ccy("USD")),
            flat(0.30),
        )
        .with_discount_via(ccy("TRY"), ccy("USD"), ccy("EUR"))
        .expect("declared before its sources");
    let refused = m
        .discount_factor(ccy("TRY"), ccy("EUR"), d(2027, 10, 19))
        .expect_err("EUR under USD is absent");
    assert!(refused.to_string().contains("EUR-CSA-USD"), "{refused}");
}

#[test]
fn a_chained_source_is_refused_naming_both_keys() {
    let m = try_under_eur()
        .with_discount_via(ccy("EUR"), ccy("GBP"), ccy("USD"))
        .expect("a third-currency hub");
    let refused = m
        .discount_factor(ccy("TRY"), ccy("EUR"), d(2027, 10, 19))
        .expect_err("EUR under USD is itself triangulated");
    let message = refused.to_string();
    assert!(
        message.contains("TRY-CSA-EUR")
            && message.contains("EUR-CSA-USD")
            && message.contains("one hop"),
        "{message}"
    );
}

#[test]
fn the_derived_key_reads_lists_and_refuses_like_a_declaration() {
    use helixrs::CurveId;
    let m = try_under_eur();
    let key = CollateralSpec::under_csa(ccy("TRY"), ccy("EUR"));
    let id = CurveId::Discount(key.clone());
    // Read back: the hub, and nothing for a key pinned as a curve.
    assert_eq!(m.discount_via(ccy("TRY"), ccy("EUR")), Some(ccy("USD")));
    assert_eq!(m.discount_via(ccy("EUR"), ccy("USD")), None);
    // No stored curve; asking names the reader that serves it.
    assert!(m.curve(&id).is_none());
    let refused = m.missing_curve(&id).to_string();
    assert!(
        refused.contains("TRY-CSA-EUR") && refused.contains("discount_factor"),
        "{refused}"
    );
    // Listed once, as an addressable discount row.
    let rows: Vec<_> = m
        .contents()
        .into_iter()
        .filter(|(_, k)| *k == key.to_string())
        .collect();
    assert_eq!(rows, vec![("discount", "TRY-CSA-EUR".to_owned())]);
    // The listing plus the hub declares it again.
    let rebuilt = sources()
        .with_discount_via(
            ccy("TRY"),
            m.discount_via(ccy("TRY"), ccy("EUR")).expect("a hub"),
            ccy("EUR"),
        )
        .expect("a third-currency hub");
    assert_eq!(rebuilt, m);
}

mod risk {
    use super::*;
    use helixrs::statics::templates::xccy::{CsaSpec, try_usd_ccs};
    use helixrs::{
        AnyInstrument, CrossCurrencySwap, CurrencyPair, CurveId, FxRates, MarketInputId,
        PiecewiseDiscount,
    };

    const USDTRY: f64 = 49.49;

    /// A piecewise curve at `zero` on yearly pillars, so its sources carry
    /// node parameters a bump can move one at a time.
    fn pillared(zero: f64) -> Arc<Curve> {
        let pillars: Vec<(Date, f64)> = (2027..=2033)
            .map(|y| {
                let date = d(y, 10, 19);
                let tau = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
                (date, (-zero * tau).exp())
            })
            .collect();
        Arc::new(Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("curve"),
        ))
    }

    /// Everything but TRY under EUR, which each test supplies its own way.
    fn base() -> MarketContext {
        MarketContext::new(valuation())
            .with_discount(CollateralSpec::Currency(ccy("EUR")), pillared(0.04))
            .with_discount(
                CollateralSpec::under_csa(ccy("TRY"), ccy("USD")),
                pillared(0.30),
            )
            .with_discount(
                CollateralSpec::under_csa(ccy("EUR"), ccy("USD")),
                pillared(0.038),
            )
            .with_discount(
                CollateralSpec::under_csa(ccy("USD"), ccy("EUR")),
                pillared(0.032),
            )
            .with_projection("USD-SOFR", pillared(0.03))
            .with_fx_rates(
                FxRates::from_quotes(&[(CurrencyPair::new(ccy("TRY"), ccy("USD")), 1.0 / USDTRY)])
                    .expect("well formed"),
            )
    }

    fn derived() -> MarketContext {
        base()
            .with_discount_via(ccy("TRY"), ccy("USD"), ccy("EUR"))
            .expect("a third-currency hub")
    }

    fn swap() -> AnyInstrument {
        let template = try_usd_ccs().with_csa(CsaSpec::eur_estr());
        let s = CrossCurrencySwap::from_template(
            &template,
            d(2026, 10, 21),
            d(2031, 10, 21),
            1e7,
            1.0 / USDTRY,
            0.35,
        )
        .expect("the fixed-float template builds");
        AnyInstrument::CrossCurrency(Box::new(s))
    }

    fn book() -> helixrs::Book {
        helixrs::Book::new().with(helixrs::Trade::new("TRY-EUR", swap(), 1.0))
    }

    #[test]
    fn a_trade_on_the_derived_key_prices_as_on_the_same_factors_pinned() {
        let m = derived();
        let grid: Vec<(Date, f64)> = (1..=(d(2033, 1, 1) - valuation()).get_days())
            .map(|n| {
                let date = valuation() + jiff::Span::new().days(n);
                (date, df(&m, "TRY", "EUR", date))
            })
            .collect();
        let pinned = base().with_discount(
            CollateralSpec::under_csa(ccy("TRY"), ccy("EUR")),
            Arc::new(Curve::Piecewise(
                PiecewiseDiscount::from_discount_factors(valuation(), &grid).expect("curve"),
            )),
        );
        let on = |market: &MarketContext| {
            helixrs::npv(market, std::slice::from_ref(&swap())).expect("prices")
        };
        let (a, b) = (on(&m), on(&pinned));
        assert!((a - b).abs() <= 1e-8 * a.abs(), "{a} vs {b}");
    }

    #[test]
    fn risk_lands_on_the_sources_and_matches_bumping() {
        const H: f64 = 1e-6;
        let m = derived();
        let (value, risk) = book().risk_on(&m).expect("risks");
        let derived_key = CurveId::Discount(CollateralSpec::under_csa(ccy("TRY"), ccy("EUR")));
        assert!(
            risk.entries()
                .iter()
                .all(|e| e.id.curve() != Some(&derived_key)),
            "a row names the derived key"
        );
        let moved = |key: CollateralSpec| {
            risk.entries().iter().any(|e| {
                e.value != 0.0
                    && matches!(&e.id, MarketInputId::CurveNode { curve: CurveId::Discount(c), .. } if *c == key)
            })
        };
        assert!(moved(CollateralSpec::Currency(ccy("EUR"))), "EUR rows");
        assert!(
            moved(CollateralSpec::under_csa(ccy("TRY"), ccy("USD"))),
            "TRY-CSA-USD rows"
        );
        assert!(
            moved(CollateralSpec::under_csa(ccy("EUR"), ccy("USD"))),
            "EUR-CSA-USD rows"
        );

        let lifted = m.lift::<f64>();
        let ids = m.view(&lifted).expect("layout").input_ids();
        let product = swap();
        let bumped = |index: usize, bump: f64| {
            let mut lifted = m.lift::<f64>();
            lifted.parameters_mut()[index] += bump;
            m.view(&lifted)
                .expect("layout")
                .npv(&product)
                .expect("prices")
        };
        for (index, id) in ids.iter().enumerate() {
            let adjoint = risk.get(id).unwrap_or(0.0);
            let fd = (bumped(index, H) - bumped(index, -H)) / (2.0 * H);
            assert!(
                (adjoint - fd).abs() / fd.abs().max(1.0) < 1e-5,
                "{id}: adjoint {adjoint:e} against a central difference of {fd:e} (value {value})"
            );
        }
    }
}

mod scenarios {
    use super::*;
    use helixrs::{CurveId, RiskAxis, Scenario, Selector, Shift};

    fn named(currency: &str, collateral: &str) -> CurveId {
        CurveId::Discount(CollateralSpec::under_csa(ccy(currency), ccy(collateral)))
    }

    #[test]
    fn a_shock_naming_the_derived_key_is_refused_naming_its_sources() {
        let m = try_under_eur();
        for selector in [
            Selector::Curve(named("TRY", "EUR")),
            Selector::RateQuotes {
                curve: named("TRY", "EUR"),
            },
        ] {
            let refused = m
                .under(&Scenario::new("up").with(selector, Shift::Parallel(0.01)))
                .expect_err("nothing to move");
            let message = refused.to_string();
            for source in [
                "discount(EUR)",
                "discount(TRY-CSA-USD)",
                "discount(EUR-CSA-USD)",
            ] {
                assert!(message.contains(source), "{message}");
            }
        }
    }

    #[test]
    fn a_source_shock_moves_the_derived_key_through_the_ratio() {
        let m = try_under_eur();
        let shocked = m
            .under(
                &Scenario::new("up")
                    .with(Selector::Curve(named("EUR", "USD")), Shift::Parallel(0.01)),
            )
            .expect("a source shifts");
        for date in [d(2027, 10, 19), d(2031, 10, 18)] {
            let expected = df(&shocked, "EUR", "EUR", date) * df(&shocked, "TRY", "USD", date)
                / df(&shocked, "EUR", "USD", date);
            let got = df(&shocked, "TRY", "EUR", date);
            assert!(
                (got - expected).abs() < 1e-14,
                "{date}: {got} vs {expected}"
            );
            assert!(
                (got - df(&m, "TRY", "EUR", date)).abs() > 1e-6,
                "{date}: did not move"
            );
        }
        // A whole-axis rate shock moves every source, and the derived key with them.
        let all = m.under(
            &Scenario::new("all").with(Selector::Axis(RiskAxis::Rate), Shift::Parallel(0.01)),
        );
        assert!(all.is_ok(), "{all:?}");
    }
}

#[test]
fn declaring_the_ratio_clears_a_misdated_curve_it_replaces() {
    let stale =
        Arc::new(Curve::flat(d(2026, 10, 1), 0.31, DayCountFraction::Act365Fixed).expect("finite"));
    let misdated =
        sources().with_discount(CollateralSpec::under_csa(ccy("TRY"), ccy("EUR")), stale);
    assert!(
        misdated
            .discount_factor(ccy("TRY"), ccy("EUR"), d(2027, 10, 19))
            .is_err(),
        "a curve dated off the market is refused"
    );
    let replaced = misdated
        .with_discount_via(ccy("TRY"), ccy("USD"), ccy("EUR"))
        .expect("a third-currency hub");
    let date = d(2027, 10, 19);
    assert_eq!(
        df(&replaced, "TRY", "EUR", date),
        df(&try_under_eur(), "TRY", "EUR", date),
        "the ratio replaces the stale curve and its mismatch"
    );
}

/// The collateral switch: a hub equal to the cash-flow currency reads one
/// direction of a pair off the curve solved for the other.
mod switch {
    use super::*;
    use helixrs::{AnyInstrument, CurveId, MarketInputId, PiecewiseDiscount, Termination};

    fn pillared(zero: f64) -> Arc<Curve> {
        let pillars: Vec<(Date, f64)> = (2027..=2033)
            .map(|y| {
                let date = d(y, 10, 19);
                let tau = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
                (date, (-zero * tau).exp())
            })
            .collect();
        Arc::new(Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("curve"),
        ))
    }

    /// EUR and USD own, EUR under USD, and USD under EUR declared via USD.
    fn market(eur_under_usd: f64) -> MarketContext {
        MarketContext::new(valuation())
            .with_discount(CollateralSpec::Currency(ccy("EUR")), pillared(0.024))
            .with_discount(CollateralSpec::Currency(ccy("USD")), pillared(0.038))
            .with_projection("USD-SOFR", pillared(0.038))
            .with_discount(
                CollateralSpec::under_csa(ccy("EUR"), ccy("USD")),
                pillared(eur_under_usd),
            )
            .with_discount_via(ccy("USD"), ccy("USD"), ccy("EUR"))
            .expect("the switch hub is not degenerate")
    }

    fn dates() -> Vec<Date> {
        // Inside the first pillar, on a pillar, between two, and beyond the last.
        vec![
            d(2026, 12, 4),
            d(2028, 10, 19),
            d(2030, 4, 2),
            d(2040, 1, 15),
        ]
    }

    #[test]
    fn the_switch_is_the_ratio_of_the_two_own_curves_and_the_peer() {
        let m = market(0.0225);
        assert_eq!(m.discount_via(ccy("USD"), ccy("EUR")), Some(ccy("USD")));
        for date in dates() {
            let expected = df(&m, "EUR", "EUR", date) * df(&m, "USD", "USD", date)
                / df(&m, "EUR", "USD", date);
            let got = df(&m, "USD", "EUR", date);
            assert!(
                (got - expected).abs() < 1e-14,
                "{date}: {got} vs {expected}"
            );
        }
    }

    #[test]
    fn re_pinning_the_peer_moves_the_switch() {
        let (before, after) = (market(0.0225), market(0.0205));
        for date in dates() {
            assert!(
                (df(&before, "USD", "EUR", date) - df(&after, "USD", "EUR", date)).abs() > 1e-6,
                "{date}: did not move"
            );
        }
    }

    fn swap() -> AnyInstrument {
        let sofr = helixrs::template("USD-SOFR-OIS").expect("registered");
        sofr.swap(valuation())
            .expect("a draft")
            .with_maturity("5Y".parse::<Termination>().expect("a tenor"))
            .expect("a maturity")
            .with_notional(1e7)
            .with_fixed_rate(0.040)
            .with_csa(ccy("EUR"))
            .build()
            .expect("builds")
    }

    #[test]
    fn risk_on_the_switch_lands_on_its_sources_and_matches_bumping() {
        const H: f64 = 1e-6;
        let m = market(0.0225);
        let book = helixrs::Book::new().with(helixrs::Trade::new("USD-EUR", swap(), 1.0));
        let (value, risk) = book.risk_on(&m).expect("risks");
        let derived = CurveId::Discount(CollateralSpec::under_csa(ccy("USD"), ccy("EUR")));
        assert!(
            risk.entries()
                .iter()
                .all(|e| e.id.curve() != Some(&derived)),
            "a row names the derived key"
        );
        let moved = |key: CollateralSpec| {
            risk.entries().iter().any(|e| {
                e.value != 0.0
                    && matches!(&e.id, MarketInputId::CurveNode { curve: CurveId::Discount(c), .. } if *c == key)
            })
        };
        assert!(moved(CollateralSpec::Currency(ccy("EUR"))), "EUR rows");
        assert!(moved(CollateralSpec::Currency(ccy("USD"))), "USD rows");
        assert!(
            moved(CollateralSpec::under_csa(ccy("EUR"), ccy("USD"))),
            "EUR-CSA-USD rows"
        );
        let lifted = m.lift::<f64>();
        let ids = m.view(&lifted).expect("layout").input_ids();
        let product = swap();
        let bumped = |index: usize, bump: f64| {
            let mut lifted = m.lift::<f64>();
            lifted.parameters_mut()[index] += bump;
            m.view(&lifted)
                .expect("layout")
                .npv(&product)
                .expect("prices")
        };
        for (index, id) in ids.iter().enumerate() {
            let adjoint = risk.get(id).unwrap_or(0.0);
            let fd = (bumped(index, H) - bumped(index, -H)) / (2.0 * H);
            assert!(
                (adjoint - fd).abs() / fd.abs().max(1.0) < 1e-5,
                "{id}: adjoint {adjoint:e} against a central difference of {fd:e} (value {value})"
            );
        }
    }
}
