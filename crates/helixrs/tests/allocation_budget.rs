//! What a value-only valuation allocates, counted.
//!
//! The value-only path is the hot one: a book valuation walks it once per trade,
//! and a scenario grid walks it once per trade per scenario. The design's claim
//! about it is specific — the passive lift **borrows** stored parameters rather
//! than copying them, so a curve costs nothing per valuation — and a claim about
//! allocation is only worth making if something counts.
//!
//! This installs a counting allocator and measures. Two properties are asserted,
//! and the second is the one that would catch a regression:
//!
//! 1. A valuation's allocation count is **pinned**. Passive, it is zero: a
//!    leg's value is folded as the walk produces each coupon's amount and
//!    discount factor, so nothing is collected. A recording mode still builds
//!    the two vectors its one n-ary statement reads.
//! 2. It is **identical from one valuation to the next**. A lift that started
//!    copying curve parameters, or a cache that grew, would show up here as a
//!    count that moves — and a mean or a tolerance would hide exactly that.

use crate::common::alloc::allocations_during;
use crate::common::{d, usd};
use helixrs::Direction;
use helixrs::{
    AnyInstrument, CollateralSpec, Curve, DayCountFraction, DiscretizedAsset, FixedRateBond,
    FixingStore, FxRates, HullWhiteLattice, Period, PeriodUnit, PiecewiseDiscount, Priceable,
    PricingView, Schedule, TimeGrid, VanillaSwap, dirty_price,
};
use jiff::civil::Date;

use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg, ibor_leg};

use helixrs::statics::calendars::center;

use helixrs::{Book, MarketContext, Trade};
use std::sync::Arc;

fn fixture() -> (Curve, VanillaSwap, FixingStore, FxRates) {
    let reference = d(2026, 1, 1);
    let curve = Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            reference,
            &[
                (d(2027, 1, 1), 0.9700),
                (d(2029, 1, 1), 0.9000),
                (d(2031, 1, 1), 0.8400),
                (d(2036, 1, 1), 0.7000),
            ],
        )
        .expect("well formed"),
    );
    let sched = Schedule::builder(
        reference,
        d(2031, 1, 1),
        Period::new(1, PeriodUnit::Year),
        center("USNY").as_ref(),
    )
    .build()
    .expect("a schedule");
    let terms = |direction| LegTerms {
        notional: 10_000_000.0,
        day_count: DayCountFraction::Act360,
        currency: usd(),
        direction,
        payment: PaymentRule::none(),
    };
    let swap = VanillaSwap::new(
        fixed_rate_leg(&sched, &terms(Direction::Receive), 0.03),
        ibor_leg(&sched, &terms(Direction::Pay), "USD-SOFR", 1.0, 0.0),
        usd(),
        "USD-SOFR",
        CollateralSpec::Currency(usd()),
    );
    (curve, swap, FixingStore::new(), FxRates::new())
}

/// The count is the same every time. A steady-state valuation neither grows nor
/// leaks, and a lift that began copying what it should borrow would move it.
#[test]
fn the_value_only_path_allocates_the_same_amount_every_valuation() {
    let (curve, swap, fixings, fx) = fixture();

    // Warm anything lazily initialised — a calendar table, an allocator size
    // class — so the measurement is of the valuation and not of first use.
    // Eight rounds is not enough: the count settles from 13 to 8 over the first
    // half-dozen, which is warm-up rather than the valuation growing.
    for _ in 0..64 {
        let v = PricingView::<f64>::discounted_by(usd_key(), &curve, &fixings, &fx);
        let _ = swap.npv(&v).expect("prices");
    }

    let mut counts = Vec::new();
    for _ in 0..10 {
        let (npv, allocations) = allocations_during(|| {
            let v = PricingView::<f64>::discounted_by(usd_key(), &curve, &fixings, &fx);
            swap.npv(&v).expect("prices")
        });
        assert!(npv.is_finite());
        counts.push(allocations);
    }

    let first = counts[0];
    assert!(
        counts.iter().all(|c| *c == first),
        "a valuation's allocation count moved across repeats: {counts:?}"
    );
}

/// And it is nothing. A passive leg folds its value as it walks, so a curve
/// that started copying its pillars, or a leg that collected its coupons
/// again, would break it.
#[test]
fn the_value_only_path_stays_within_its_budget() {
    // Two legs, each folded as walked: no column, no intermediate cashflow
    // vector, nothing per curve. It was four — two sized vectors per leg —
    // before the passive fold.
    const BUDGET: usize = 0;
    let (curve, swap, fixings, fx) = fixture();
    for _ in 0..64 {
        let v = PricingView::<f64>::discounted_by(usd_key(), &curve, &fixings, &fx);
        let _ = swap.npv(&v).expect("prices");
    }

    let (_, allocations) = allocations_during(|| {
        let v = PricingView::<f64>::discounted_by(usd_key(), &curve, &fixings, &fx);
        swap.npv(&v).expect("prices")
    });

    assert_eq!(
        allocations, BUDGET,
        "a value-only valuation allocated {allocations} times; the budget is \
         exactly {BUDGET}"
    );
}

/// The passive lift itself allocates **nothing**. This is the specific design
/// claim — `Cow::Borrowed` over the stored parameters — isolated from whatever
/// the legs above it do.
#[test]
fn lifting_a_curve_into_the_passive_mode_allocates_nothing() {
    let (curve, _, fixings, fx) = fixture();
    for _ in 0..64 {
        let _ = PricingView::<f64>::discounted_by(usd_key(), &curve, &fixings, &fx);
    }

    let ((), allocations) = allocations_during(|| {
        let v = PricingView::<f64>::discounted_by(usd_key(), &curve, &fixings, &fx);
        // Touch it, so the lift is not optimised away.
        std::hint::black_box(v.disc.storage());
    });
    assert_eq!(
        allocations, 0,
        "the passive lift allocated {allocations} times; it must borrow"
    );
}

/// A passive view borrows the same data without allocating.
#[test]
fn projecting_to_a_passive_view_allocates_nothing() {
    let (curve, _, fixings, fx) = fixture();
    let active = PricingView::<f64>::discounted_by(usd_key(), &curve, &fixings, &fx);
    for _ in 0..64 {
        let _ = active.passive();
    }

    let ((), allocations) = allocations_during(|| {
        let p = active.passive();
        std::hint::black_box(p.disc.storage());
    });
    assert_eq!(
        allocations, 0,
        "the projection allocated {allocations} times"
    );
}

// --- the store path -----------------------------------------------------------
//
// Everything above prices through `PricingView::discounted_by`, which never
// touches `MarketContext::lift`, `MarketContext::view`, or `MarketView::resolve`. A book
// valuation does, once per trade, and that is where a per-trade key or a
// parameter-count vector would hide from the tests above.

/// A book of `n` swaps, tenors cycling so no two adjacent trades share a
/// schedule, all on one index and one collateral currency.
fn book(n: usize) -> Book {
    let reference = d(2026, 1, 1);
    let terms = |direction| LegTerms {
        notional: 10_000_000.0,
        day_count: DayCountFraction::Act360,
        currency: usd(),
        direction,
        payment: PaymentRule::none(),
    };
    let trades = (0..n)
        .map(|i| {
            let years = 2 + i32::from(u8::try_from(i % 9).expect("below nine"));
            let sched = Schedule::builder(
                reference,
                d(2026 + years, 1, 1),
                Period::new(1, PeriodUnit::Year),
                center("USNY").as_ref(),
            )
            .build()
            .expect("a schedule");
            let swap = VanillaSwap::new(
                fixed_rate_leg(&sched, &terms(Direction::Receive), 0.03),
                ibor_leg(&sched, &terms(Direction::Pay), "USD-SOFR", 1.0, 0.0),
                usd(),
                "USD-SOFR",
                CollateralSpec::Currency(usd()),
            );
            Trade::new(format!("swap-{i}"), AnyInstrument::Vanilla(swap), 1.0)
        })
        .collect();
    Book::of(trades)
}

fn store_market() -> MarketContext {
    let (curve, _, _, _) = fixture();
    let curve = Arc::new(curve);
    MarketContext::new(d(2026, 1, 1))
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&curve))
        .with_projection("USD-SOFR", curve)
}

/// Allocations of one value-only book valuation through the store: lift, view,
/// and a resolve-plus-price per trade.
fn store_path_count(market: &MarketContext, book: &Book) -> usize {
    for _ in 0..16 {
        let lifted = market.lift::<f64>();
        let view = market.view(&lifted).expect("layout");
        let _ = book.npv_with(&view).expect("prices");
    }
    let (npv, allocations) = allocations_during(|| {
        let lifted = market.lift::<f64>();
        let view = market.view(&lifted).expect("layout");
        book.npv_with(&view).expect("prices")
    });
    assert!(npv.is_finite());
    allocations
}

/// The store path's count is exact and linear in the book: a fixed cost for
/// the lift, plus a per-cycle cost over the nine tenors `book` cycles through.
/// The per-trade cost is tenor-independent (`PER_CYCLE` is `9 × per_trade`)
/// and `FIXED` is the lift's one parameter vector.
#[test]
fn the_store_path_count_is_linear_in_the_book_and_pinned() {
    // The legs fold as they walk, so a trade allocates nothing — it was two
    // sized vectors per leg — and the pass pays one vector for the whole
    // lift. Resolution contributes nothing.
    const LEGS_PER_TRADE: usize = 2;
    const PER_LEG: usize = 0;
    const PER_CYCLE: usize = 9 * LEGS_PER_TRADE * PER_LEG;
    // The lift's one parameter vector, plus the book's table of resolved
    // views — one entry per distinct risk-factor key, and this book has one —
    // plus the routing map that finds a
    // resolved view by its key. The per-cycle term is what a regression would
    // move; the fixed term names what a pass legitimately allocates once.
    //
    // `Book::npv` builds a routing index for books whose key count makes the
    // linear probe expensive — 8.2% of per-trade valuation at sixteen distinct
    // keys, 97% at 256. The index is built only once the resolved ladder
    // passes its threshold, and **this book has one key**, so it is never
    // built and the table it would allocate is never allocated. Hence 2.
    //
    // An unconditional index would make this term 3. A book that does cross
    // the threshold pays one more fixed allocation, priced against the probe
    // it replaces.
    const DISTINCT_KEYS: usize = 1;
    const FIXED: usize = 1 + DISTINCT_KEYS;
    let market = store_market();
    // Whole cycles only: 10 and 100 of the nine-tenor pattern.
    let small = store_path_count(&market, &book(90));
    let large = store_path_count(&market, &book(900));

    assert_eq!(
        (large - small) % 90,
        0,
        "store-path counts are not linear in the book: {small} at 90, {large} at 900"
    );
    let per_cycle = (large - small) / 90;
    let fixed = small - 10 * per_cycle;

    assert_eq!(
        (per_cycle, fixed),
        (PER_CYCLE, FIXED),
        "store-path budget moved: {per_cycle} per nine-trade cycle + {fixed} fixed \
         (pinned {PER_CYCLE} + {FIXED})"
    );
}

/// A market carrying curve recipes costs the store path exactly what a market
/// without them costs.
///
/// A recipe says how a curve *would* be built. No valuation reads one, so
/// carrying them must not reach the counted path at all — and `MarketContext::spans()`,
/// which every lift variant passes through, sits inside the budget pinned above.
/// A reference-date probe inside `spans()` moves the fixed count from 2 to 14,
/// so the guard is written rather than assumed.
#[test]
fn recipes_do_not_move_the_store_path_count() {
    use helixrs::statics::recipes::CurveRecipes;

    use helixrs::statics::recipes::CurveRecipe;

    // A bare market carries the shipped base; an overlay adds a key of its own.
    let bare = store_market();
    let mut overlay = CurveRecipes::with_defaults();
    overlay
        .insert(
            helixrs::CollateralSpec::Currency("RON".parse().unwrap()),
            CurveRecipe::new("RON"),
        )
        .unwrap();
    let with_recipes = store_market().with_recipes(overlay);
    let book = book(90);

    assert_eq!(
        store_path_count(&bare, &book),
        store_path_count(&with_recipes, &book),
        "carrying recipes moved the store path's allocation count"
    );

    // The recipes are genuinely carried, so the equality above is a fact about
    // the counted path rather than about an empty field.
    assert!(
        !bare.recipe_keys().is_empty(),
        "a bare market carries the base"
    );
    assert_eq!(
        with_recipes.recipe_keys().len(),
        bare.recipe_keys().len() + 1
    );
}

/// Resolution itself — a projection index and a **named** collateral, the two
/// keys a resolution could re-own per trade — allocates nothing.
#[test]
fn resolving_a_trade_allocates_nothing() {
    use helixrs::PricingRiskFactors;

    let (curve, _, _, _) = fixture();
    let curve = Arc::new(curve);
    let csa = CollateralSpec::Named("CSA-ACME-2026".to_owned());
    let market = MarketContext::new(d(2026, 1, 1))
        .with_discount(csa.clone(), Arc::clone(&curve))
        .with_projection("USD-SOFR", curve);
    let (_, swap, _, _) = fixture();
    let swap = VanillaSwap::new(
        swap.fixed.clone(),
        swap.floating.clone(),
        usd(),
        "USD-SOFR",
        csa,
    );
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let factors = swap.risk_factors().expect("declares");
    for _ in 0..16 {
        let _ = view.resolve(&factors).expect("resolves");
    }

    let (resolved, allocations) = allocations_during(|| view.resolve(&factors));
    std::hint::black_box(resolved.expect("resolves").disc.storage());
    assert_eq!(
        allocations, 0,
        "resolving a trade allocated {allocations} times; keys must be borrowed"
    );
}

/// Reading the declaration off a resolved view allocates nothing either.
///
/// The view carries the key it was resolved for. Every field of that key is a
/// borrow or a `Copy` scalar, so the clone resolution makes is a memcpy — which
/// is what lets the book's table hold one column instead of two without paying
/// for it.
#[test]
fn carrying_the_declaration_allocates_nothing() {
    use helixrs::PricingRiskFactors;

    let (curve, _, _, _) = fixture();
    let curve = Arc::new(curve);
    let csa = CollateralSpec::Named("CSA-ACME-2026".to_owned());
    let market = MarketContext::new(d(2026, 1, 1))
        .with_discount(csa.clone(), Arc::clone(&curve))
        .with_projection("USD-SOFR", curve);
    let (_, swap, _, _) = fixture();
    let swap = VanillaSwap::new(
        swap.fixed.clone(),
        swap.floating.clone(),
        usd(),
        "USD-SOFR",
        csa,
    );
    let factors = swap.risk_factors().expect("declares");
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");

    for _ in 0..16 {
        let _ = view.resolve(&factors).expect("resolves");
    }
    let (out, allocations) = allocations_during(|| {
        let resolved = view.resolve(&factors).expect("resolves");
        // The declaration is read inside the counted block, not merely carried.
        resolved.factors.discount.clone()
    });
    std::hint::black_box(out);
    assert_eq!(
        allocations, 1,
        "reading a view's declaration allocated {allocations} times; the one is \
         the explicit clone of the key in this probe, not resolution's own"
    );
}

/// A **declared security spread** costs exactly one allocation, and that one is
/// the composition link.
///
/// Resolution allocates nothing for keys, parameter counts
/// or span lookups, and the test above holds it to zero — but that trade
/// declares no spread, so the spread path is not in its fixture. A spread
/// composes onto the discount curve as `ResolvedCurve { spread:
/// Option<Box<ResolvedCurve>>, .. }`: a **link**, not a merge, so each side
/// keeps its own storage and its own slice of the lifted parameter vector and
/// the adjoint separates the rate axis from the security-spread axis without
/// either curve being told about the other. One `Box` is what that costs.
///
/// Asserted as a difference against the same trade without its declared spread,
/// so the claim is about the composition and not about whatever else the
/// resolution of a bond happens to do.
#[test]
fn a_declared_security_spread_costs_one_composition_link() {
    use helixrs::PricingRiskFactors;

    let (curve, _, _, _) = fixture();
    let curve = Arc::new(curve);
    let csa = CollateralSpec::Named("CSA-ACME-2026".to_owned());
    let market = MarketContext::new(d(2026, 1, 1))
        .with_discount(csa.clone(), Arc::clone(&curve))
        .with_projection("USD-SOFR", Arc::clone(&curve))
        .with_security_spread("ACME-SR-2031", curve);
    let (_, swap, _, _) = fixture();
    let swap = VanillaSwap::new(
        swap.fixed.clone(),
        swap.floating.clone(),
        usd(),
        "USD-SOFR",
        csa,
    );
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");

    let bare = swap.risk_factors().expect("declares");
    let spread = swap
        .risk_factors()
        .expect("declares")
        .spread_by("ACME-SR-2031");
    for _ in 0..16 {
        let _ = view.resolve(&bare).expect("resolves");
        let _ = view.resolve(&spread).expect("resolves");
    }

    let (resolved, without) = allocations_during(|| view.resolve(&bare));
    std::hint::black_box(resolved.expect("resolves").disc.storage());
    let (resolved, with) = allocations_during(|| view.resolve(&spread));
    std::hint::black_box(resolved.expect("resolves").disc.storage());

    assert_eq!(
        without, 0,
        "the unspread resolution allocated {without} times"
    );
    assert_eq!(
        with, 1,
        "a composed spread allocated {with} times; the link is one Box and \
         nothing else about resolution may allocate"
    );
}

/// And it does not move between repeats.
#[test]
fn the_store_path_count_is_repeat_stable() {
    let market = store_market();
    let book = book(100);
    let first = store_path_count(&market, &book);
    for _ in 0..5 {
        let again = store_path_count(&market, &book);
        assert_eq!(again, first, "store-path count moved across repeats");
    }
}

// --- the warm tape --------------------------------------------------------------

/// Steady-state risk through the convenience entry reuses a
/// tape. The first pass on a thread grows it; every later pass allocates the
/// same, smaller amount — the risk vector and its labels, never tape storage.
#[test]
fn repeated_risk_allocates_no_tape() {
    let market = store_market();
    let book = book(50);
    let (_, first) = allocations_during(|| book.risk_on(&market).expect("risks"));
    let (_, second) = allocations_during(|| book.risk_on(&market).expect("risks"));
    let (_, third) = allocations_during(|| book.risk_on(&market).expect("risks"));
    assert!(
        second < first,
        "the second pass ({second}) should allocate less than the first ({first}): \
         the tape was not reused"
    );
    assert_eq!(second, third, "steady-state risk allocation moved");
}

/// And a thread-local tape is per thread: two threads risking two books at
/// once each get the vector they would have got alone.
#[test]
fn concurrent_risk_on_two_threads_is_independent() {
    let market = store_market();
    let (a, b) = (book(20), book(35));
    let (alone_a, alone_b) = (
        a.risk_on(&market).expect("risks"),
        b.risk_on(&market).expect("risks"),
    );
    let (together_a, together_b) = std::thread::scope(|s| {
        let ra = s.spawn(|| a.risk_on(&market).expect("risks"));
        let rb = s.spawn(|| b.risk_on(&market).expect("risks"));
        (ra.join().expect("thread a"), rb.join().expect("thread b"))
    });
    assert_eq!(alone_a.0, together_a.0);
    assert_eq!(alone_b.0, together_b.0);
    assert_eq!(alone_a.1.entries(), together_a.1.entries());
    assert_eq!(alone_b.1.entries(), together_b.1.entries());
}

// --- survival queries ----------------------------------------------------------

/// An ISDA survival query allocates nothing — the
/// per-segment year fractions are fixed at construction, so a query is a
/// segment locate plus one fused prefix sum, on any pillar count.
#[test]
fn a_survival_query_allocates_nothing() {
    use helixrs::Survival;
    use helixrs::curves::survival::{IsdaSurvival, SurvivalProbability};

    let reference = d(2026, 1, 1);
    for pillars in [4_usize, 40] {
        let segments: Vec<(Date, f64)> = (1..=pillars)
            .map(|i| {
                let i = u8::try_from(i).expect("a short ladder");
                (d(2026 + i32::from(i), 1, 1), 0.01 + 0.0002 * f64::from(i))
            })
            .collect();
        let curve = Survival::Isda(
            IsdaSurvival::new(reference, &segments, DayCountFraction::Act365Fixed)
                .expect("well formed"),
        );
        let view = curve.view::<f64>();
        let dates: Vec<Date> = (1..=100)
            .map(|m| reference + jiff::Span::new().days(37 * m))
            .collect();
        for date in &dates {
            let _ = view.survival_probability(*date).expect("in range");
        }
        let (sum, allocations) = allocations_during(|| {
            dates
                .iter()
                .map(|date| view.survival_probability(*date).expect("in range"))
                .sum::<f64>()
        });
        assert!(sum.is_finite());
        assert_eq!(
            allocations, 0,
            "{pillars}-pillar survival queries allocated {allocations} times"
        );
    }
}

// --- the yield solve ----------------------------------------------------------

/// A yield solve builds its flows once. Its allocation count equals the flow
/// builder's own, however many Newton steps it takes — a solver that rebuilt
/// the flows per step would show up as a multiple.
#[test]
fn the_yield_solve_builds_its_flows_once() {
    use helixrs::instruments::bonds::yield_solve;
    use helixrs::{Frequency, YieldBasis};

    let bond = FixedRateBond::bullet(
        usd(),
        d(2026, 1, 1),
        d(2036, 1, 1),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed");
    let comp = YieldBasis::compounded(bond.frequency);
    let dirty: f64 = dirty_price(&bond, 0.0625, d(2026, 1, 1), comp);
    for _ in 0..8 {
        let _ = yield_solve(&bond, dirty, d(2026, 1, 1), comp);
    }

    let (_, flows_alone) = allocations_during(|| bond.timed_flows_per_100(d(2026, 1, 1), None));
    let (solved, solve) = allocations_during(|| yield_solve(&bond, dirty, d(2026, 1, 1), comp));
    let solved = solved.expect("within range");
    assert!(solved.iterations > 1, "a one-step solve proves nothing");
    assert_eq!(
        solve, flows_alone,
        "the solve allocated {solve} times over {} steps; the flows alone cost {flows_alone}",
        solved.iterations
    );
}

/// A bond's passive curve value allocates nothing of its own: the discounted flows are
/// summed as the bond walks them, with no list of the flows, their amounts
/// or their discount factors built first.
#[test]
fn a_passive_bond_curve_value_allocates_nothing() {
    use helixrs::instruments::bonds::curve_npv;
    use helixrs::{Frequency, YieldCurve};

    let (curve, _, fixings, fx) = fixture();
    let view = PricingView::<f64>::discounted_by(usd_key(), &curve, &fixings, &fx);
    let bond = FixedRateBond::bullet(
        usd(),
        d(2026, 1, 1),
        d(2036, 1, 1),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed");
    let cut = view.disc.reference_date();
    for _ in 0..8 {
        let _ = curve_npv(&bond, &view.disc, cut);
    }
    let (value, allocations) = allocations_during(|| curve_npv(&bond, &view.disc, cut));
    assert!(value.expect("prices") > 0.0);
    // Measured against the same call past maturity, which walks no flow:
    // what a debug build's staleness check costs is in both, and nothing
    // per flow or per list may be on top of it.
    let (_, none_left) = allocations_during(|| curve_npv(&bond, &view.disc, d(2037, 1, 1)));
    assert_eq!(
        allocations, none_left,
        "a passive bond value allocated {allocations} times; walking no flow costs {none_left}"
    );
}

// --- the passive lattice ------------------------------------------------------

/// A unit terminal payoff: the simplest asset a lattice can roll back.
struct UnitPayoff {
    last: usize,
}

impl DiscretizedAsset<f64> for UnitPayoff {
    fn last_step(&self) -> usize {
        self.last
    }
    fn adjust_values(&self, step: usize, _: &HullWhiteLattice<f64>, values: &mut [f64]) {
        if step == self.last {
            values.fill(1.0);
        }
    }
}

/// Allocations of a passive geometry build, fit, and one rollback on a
/// uniform grid of `steps` steps over two years. The grid itself is built
/// outside the count: it is contract data, and the claim is about the fit.
fn lattice_count(steps: u32) -> usize {
    let (curve, _, fixings, fx) = fixture();
    let view = PricingView::<f64>::discounted_by(usd_key(), &curve, &fixings, &fx);
    let grid = || TimeGrid::build(d(2026, 1, 1), d(2028, 1, 1), steps / 2).expect("a grid");
    let build = |grid: TimeGrid| {
        let lattice = HullWhiteLattice::build(
            helixrs::HullWhiteParameters::flat(0.03, 0.012),
            grid,
            &view.disc,
        )
        .expect("fits");
        let asset = UnitPayoff {
            last: lattice.grid().n_steps(),
        };
        lattice.rollback(&asset, 0.0)
    };
    for _ in 0..8 {
        let _ = build(grid());
    }
    let g = grid();
    let (df, allocations) = allocations_during(|| build(g));
    assert!(df.is_finite());
    allocations
}

/// The fit's allocation count does not grow with the steps: the geometry's
/// fixed set of vectors plus the fit's two swap buffers, whatever the grid.
#[test]
fn the_passive_lattice_allocation_is_step_independent() {
    // dx, hw, branch_off, branch, qpow, alpha, the fit's two buffers, and the
    // rollback's two buffers.
    const PINNED: usize = 10;
    let short = lattice_count(100);
    let long = lattice_count(500);
    assert_eq!(
        short, long,
        "passive lattice allocation grows with the grid: {short} at 100 steps, {long} at 500"
    );
    assert_eq!(
        short, PINNED,
        "passive lattice allocation moved: {short} (pinned {PINNED})"
    );
}

// --- swap construction ------------------------------------------------------

/// Constructing a swap from an index code allocates a bounded, pinned amount.
///
/// `swap_builder_on_index` resolves the template once and passes it with
/// its index code to `swap_builder_on_template`. Reading currency and day
/// count from the template avoids a second registry lookup for every calibration instrument.
fn construction_count(index: &str) -> usize {
    let effective = d(2026, 1, 6);
    let termination = d(2031, 1, 6);
    // Warm the registries' `OnceLock`s: their one-time build is not what this
    // measures, and it would otherwise land on whichever test ran first.
    let _ = helixrs::swap_builder_on_index(effective, termination, index).expect("registered");
    let (builder, allocations) = allocations_during(|| {
        helixrs::swap_builder_on_index(effective, termination, index).expect("registered")
    });
    assert_eq!(builder.currency(), usd());
    allocations
}

#[test]
fn swap_construction_from_an_index_stays_within_its_budget() {
    // Pin the exact allocation count to detect an extra registry lookup.
    const PINNED: usize = 13;
    let count = construction_count("USD-SOFR");
    let repeat = construction_count("USD-SOFR");
    assert_eq!(
        count, repeat,
        "swap construction allocation is not repeat-stable: {count} then {repeat}"
    );
    assert_eq!(
        count, PINNED,
        "swap construction allocation moved: {count} (pinned {PINNED}) — a second \
         registry walk on the ladder's hot construction path would look like this"
    );
}

/// The collateral key a directly-built pricing view declares. `'static` because
/// the view borrows it.
fn usd_key() -> &'static helixrs::CollateralSpec {
    static KEY: std::sync::OnceLock<helixrs::CollateralSpec> = std::sync::OnceLock::new();
    KEY.get_or_init(|| "USD".parse().expect("total"))
}

/// Allocations of one parse of `delta:rate:par:ladder` into a [`Measure`].
fn measure_parse_count() -> usize {
    allocations_during(|| {
        std::hint::black_box("delta:rate:par:ladder")
            .parse::<helixrs::Measure>()
            .expect("a measure")
    })
    .1
}

/// A measure owns nothing, so the budget names only the parse's own working
/// set: the segment list `Measure::from_str` splits into. A trailing `ladder`
/// tried as a scale first is probed through `Scale::recognize`, which builds
/// no error (it was one more when the probe parsed). A vocabulary comparison
/// contributes nothing; it was 26 more when each one normalised both
/// spellings into fresh strings.
const MEASURE_PARSE_BUDGET: usize = 1;

#[test]
fn a_measure_parse_is_held_to_its_budget() {
    let _ = measure_parse_count();
    let counts: Vec<usize> = (0..10).map(|_| measure_parse_count()).collect();
    assert!(
        counts.iter().all(|&c| c == counts[0]),
        "repeat-stable: {counts:?}"
    );
    assert_eq!(counts[0], MEASURE_PARSE_BUDGET, "the segment list");
}
