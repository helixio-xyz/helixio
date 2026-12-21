use super::*;

use crate::products::{
    asset_swap, callable_bond, note_dirty_price, note_z_spread, repack_note, structured_note,
};
use crate::stores::PySpreadCurve;
use helixrs::{
    AssetSwap, AssetSwapKind, CrossCurrencyAssetSwap, Direction, Leg, RepackEngine, RepackNote,
    RepackRole, SigmaPin, StructuredNote,
};

// --- notes and packages -------------------------------------------------------------

/// The packages built on a bond or a leg — the cross-currency asset swap, the
/// repack note on an asset swap and the structured note on a composed leg —
/// built through the binding's constructors and straight through the core,
/// valued bit-identically on one market each. A cross-currency repack, whose
/// gap only `simulate_repack_gap` prices, is held to the core's contract.
#[test]
pub(super) fn notes_and_packages_match_the_core() {
    let val = d(2026, 1, 1);
    let dates = [d(2028, 1, 1), d(2033, 1, 1)];
    let six_months = Period::new(6, PeriodUnit::Month);
    let bullet = |currency: &str, coupon: f64, face: f64| {
        let bond = PyFixedRateBond::new(
            currency,
            val,
            d(2031, 1, 1),
            coupon,
            fq("Annual"),
            dc("30/360"),
            face,
        )
        .expect("well formed");
        let py = callable_bond(
            &bond,
            vec![],
            None,
            None,
            Vec::new(),
            crate::vocab::Named::parsed("bermudan"),
        )
        .expect("well specified");
        let core = CallableBond::new(
            FixedRateBond::bullet(
                currency.parse().expect("a currency"),
                val,
                d(2031, 1, 1),
                coupon,
                Frequency::Annual,
                DayCountFraction::Thirty360,
                face,
            )
            .expect("well formed"),
            vec![],
        );
        (py, core)
    };

    // The cross-currency asset swap: a EUR bullet against USD-SOFR at a
    // contract 1.10, settling after the valuation date, under both
    // conventions and from both sides.
    let fx_rate = 1.10;
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.04, &dates), None)
        .expect("a currency")
        .with_discount("EUR", &py_flat(val, 0.025, &dates), Some("USD"))
        .expect("currencies")
        .projecting("USD-SOFR", &py_flat(val, 0.035, &dates))
        .expect("a registered index")
        .with_fx_rates(vec![("EUR".to_owned(), "USD".to_owned(), 1.08)].into())
        .expect("well formed");
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.04, &dates)),
        )
        .with_discount(
            CollateralSpec::under_csa(eur(), usd()),
            Arc::new(core_flat(val, 0.025, &dates)),
        )
        .with_projection("USD-SOFR", Arc::new(core_flat(val, 0.035, &dates)))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.08)]).expect("well formed"),
        );
    let (eur_bullet, core_eur_bullet) = bullet("EUR", 0.03, 100.0);
    let start = val + jiff::Span::new().days(45);
    for (kind, sold) in [("par_par", false), ("proceeds", true)] {
        let py = asset_swap(
            &eur_bullet,
            start,
            "USD-SOFR",
            pd("6M"),
            1_000_000.0,
            99.0,
            0.0030,
            ask(kind),
            crate::vocab::Named::parsed(if sold { "short" } else { "long" }),
            Some(fx_rate),
        )
        .expect("well specified");
        let mut package = AssetSwap::new(
            core_eur_bullet.clone(),
            start,
            "USD-SOFR",
            six_months,
            1_000_000.0,
            99.0,
            0.0030,
        )
        .expect("well specified");
        if kind == "proceeds" {
            package = package.with_kind(AssetSwapKind::Proceeds);
        }
        if sold {
            package = package.with_position(helixrs::Position::Short);
        }
        let core = CrossCurrencyAssetSwap::new(package, usd(), fx_rate).expect("two currencies");
        assert_eq!(py_npv(&py, &m), core_npv(&core, &c), "{kind}");
        assert_eq!(py_par_spread(&py, &m), core_par_spread(&core, &c), "{kind}");
    }

    // The repack note: a deep-premium USD bullet asset-swapped by the SPV,
    // repacked on ACME, from both sides and under both gap engines.
    let notional = 1_000_000.0;
    let issuer = cid("ACME");
    let (usd_bullet, core_usd_bullet) = bullet("USD", 0.12, notional);
    let py_swap = asset_swap(
        &usd_bullet,
        val,
        "USD-SOFR",
        pd("6M"),
        notional,
        135.0,
        0.0020,
        ask("par_par"),
        crate::vocab::Named::parsed("long"),
        None,
    )
    .expect("well specified");
    let core_swap = AssetSwap::new(
        core_usd_bullet,
        val,
        "USD-SOFR",
        six_months,
        notional,
        135.0,
        0.0020,
    )
    .expect("well specified");
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.04, &dates), None)
        .expect("a currency")
        .projecting("USD-SOFR", &py_flat(val, 0.035, &dates))
        .expect("a registered index")
        .with_credit_curve(
            &issuer.to_string(),
            &PySurvivalCurve::flat_hazard(val, 0.03, dc(ACT365)).expect("well formed"),
            Some(0.40),
        )
        .expect("the curve is as of the market")
        .with_hull_white("USD", 0.03, crate::PyHullWhitePin::Flat(0.010))
        .expect("a currency")
        .with_credit_intensity(&issuer.to_string(), "USD", 0.10, 0.012, 0.30)
        .expect("well formed");
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.04, &dates)),
        )
        .with_projection("USD-SOFR", Arc::new(core_flat(val, 0.035, &dates)))
        .with_credit_curve(
            issuer.clone(),
            Arc::new(Survival::FlatHazard(
                FlatHazard::new(val, 0.03, DayCountFraction::Act365Fixed).expect("well formed"),
            )),
            Some(0.40),
        )
        .with_hull_white(usd(), 0.03, SigmaPin::Flat(0.010))
        .with_credit_intensity(&issuer, usd(), 0.10, 0.012, 0.30);
    for (role, core_role) in [
        ("swap_counterparty", RepackRole::SwapCounterparty),
        ("noteholder", RepackRole::Noteholder),
    ] {
        for (engine, core_engine) in [
            ("independent", RepackEngine::Independent),
            ("correlated", RepackEngine::Correlated),
        ] {
            let py = repack_note(
                &py_swap,
                &issuer.to_string(),
                notional,
                crate::vocab::Named::parsed(role),
                crate::vocab::Named::parsed(engine),
                None,
            )
            .expect("well specified");
            let core = RepackNote::new(core_swap.clone(), issuer.clone(), notional)
                .expect("well specified")
                .with_role(core_role)
                .with_engine(core_engine);
            let gap = resolved(&core, &c, |v| {
                helixrs::repack_gap(&core, v).expect("prices")
            });
            assert!(gap.charge > 0.0, "{role} {engine}: a gap to compare");
            assert_eq!(py_npv(&py, &m), core_npv(&core, &c), "{role} {engine}");
        }
    }

    // The cross-currency repack: the binding takes the core's
    // `RepackNote::cross_currency` path. Its npv refuses (the gap is
    // simulated), so the contract itself is what is compared.
    let py_cross_swap = asset_swap(
        &eur_bullet,
        val,
        "USD-SOFR",
        pd("6M"),
        1_000_000.0,
        99.0,
        0.0030,
        ask("par_par"),
        crate::vocab::Named::parsed("long"),
        Some(fx_rate),
    )
    .expect("well specified");
    let core_cross_swap = CrossCurrencyAssetSwap::new(
        AssetSwap::new(
            core_eur_bullet,
            val,
            "USD-SOFR",
            six_months,
            1_000_000.0,
            99.0,
            0.0030,
        )
        .expect("well specified"),
        usd(),
        fx_rate,
    )
    .expect("two currencies");
    let py = repack_note(
        &py_cross_swap,
        &issuer.to_string(),
        1_000_000.0,
        crate::vocab::Named::parsed("noteholder"),
        crate::vocab::Named::parsed("independent"),
        None,
    )
    .expect("well specified");
    let core = RepackNote::cross_currency(core_cross_swap, issuer.clone(), 1_000_000.0)
        .expect("well specified")
        .with_role(RepackRole::Noteholder)
        .with_engine(RepackEngine::Independent);
    assert_eq!(*py.inner, AnyInstrument::RepackNote(Box::new(core)));

    // The structured note: a leveraged EURIBOR floater, one reset already
    // fixed, tagged to ACME's credit and marked with its security spread.
    let val = d(2026, 1, 16);
    let curve_dates = [d(2032, 1, 1)];
    let face = 1_000_000.0;
    let Some(AnyIndex::Ibor(euribor)) = indices::lookup("EUR-EURIBOR-3M") else {
        panic!("a registered term index")
    };
    let strip: Vec<AnyCoupon> =
        FloatingRateNote::new(&euribor, d(2026, 1, 15), d(2031, 1, 15), 0.0025, face)
            .expect("a well-formed note")
            .coupons
            .coupons()
            .iter()
            .filter(|c| !matches!(c, AnyCoupon::Redemption(_)))
            .cloned()
            .map(|c| match c {
                AnyCoupon::Ibor(mut i) => {
                    i.gearing = 1.5;
                    AnyCoupon::Ibor(i)
                }
                other => other,
            })
            .collect();
    let leg = Leg::new(strip, Direction::Receive);
    let py = structured_note(
        &crate::legs::wrap(&leg, CollateralSpec::Currency(eur())),
        face,
        Some(&issuer.to_string()),
        Some("CORP1"),
    )
    .expect("well specified");
    let core = StructuredNote::new(&leg, face, CollateralSpec::Currency(eur()))
        .expect("well specified")
        .issued_by(issuer.clone())
        .spread_by("CORP1");
    let m = PyMarket::new(Some(val))
        .with_discount("EUR", &py_flat(val, 0.03, &curve_dates), None)
        .expect("a currency")
        .projecting("EUR-EURIBOR-3M", &py_flat(val, 0.031, &curve_dates))
        .expect("a registered index")
        .with_credit_curve(
            &issuer.to_string(),
            &PySurvivalCurve::flat_hazard(val, 0.015, dc(ACT365)).expect("well formed"),
            Some(0.40),
        )
        .expect("the curve is as of the market")
        .with_security_spread(
            "CORP1",
            &PySpreadCurve::flat(val, 0.005).expect("well formed"),
        )
        .expect("the curve is as of the market");
    let m = py_with_fixings(&m, &[("EUR-EURIBOR-3M", d(2026, 1, 13), 0.03)]);
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(eur()),
            Arc::new(core_flat(val, 0.03, &curve_dates)),
        )
        .with_projection(
            "EUR-EURIBOR-3M",
            Arc::new(core_flat(val, 0.031, &curve_dates)),
        )
        .with_credit_curve(
            issuer,
            Arc::new(Survival::FlatHazard(
                FlatHazard::new(val, 0.015, DayCountFraction::Act365Fixed).expect("well formed"),
            )),
            Some(0.40),
        )
        .with_security_spread(
            "CORP1",
            Arc::new(Curve::FlatSpread(
                FlatSpread::new(val, 0.005).expect("well formed"),
            )),
        )
        .with_fixings(
            FixingStore::from_observations(&[("EUR-EURIBOR-3M", d(2026, 1, 13), 0.03)])
                .expect("well formed"),
        );
    assert_eq!(py_npv(&py, &m), core_npv(&core, &c));
    let core_any = AnyInstrument::StructuredNote(Box::new(core));
    let dirty = gil(|py_| note_dirty_price(py_, &py, &m)).expect("prices");
    assert_eq!(
        dirty,
        helixrs::note_dirty_price(&core_any, &c).expect("prices")
    );
    assert_eq!(
        gil(|py_| note_z_spread(py_, &py, &m, 98.5)).expect("solves"),
        helixrs::note_z_spread(&core_any, &c, 98.5).expect("solves")
    );
}
