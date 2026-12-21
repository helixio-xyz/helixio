//! A bond on a market by identifier: what it lacks fetched in two steps, and
//! the readings taken from it equal to the core functions they wrap.
//!
//! The reference data, curves and prices here are made up.

use crate::common::d;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use jiff::civil::Date;

use helixrs::statics::securities::{
    BondMeasure, CallKind, CallPrice, Callability as StaticCall, CouponType,
};
use helixrs::{
    BondQuoteMark, BondStatic, CollateralSpec, Curve, CurveRecipe, CurveRecipes, DataSource,
    DayCountFraction, Demand, FixedRateBond, Frequency, Gap, Locator, MarketBondError,
    MarketContext, MarketData, MarketDataSource, Period, SecurityAnswer, SecurityAsk,
    SecurityFillError, SecuritySource, SnapshotError, SourceError, StripQuotes, YieldBasis,
    clean_price, convexity, dv01, macaulay_duration, modified_duration,
};

const UST: &str = "US0000000004";
const TICKER: &str = "UST 4.5 2033";
const BUND: &str = "DE0000000003";
const CALLED: &str = "US0000CALL01";
const PAR_CALL: (i32, u32, u32) = (2033, 8, 15);
const LADDERED: &str = "US0000LADR01";

fn as_of() -> Date {
    d(2026, 10, 2)
}

fn usd_bond(id: &str) -> BondStatic {
    BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: id.into(),
        currency: helixrs::Currency::USD,
        coupon_rate: 0.045,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2023, 11, 15),
        maturity: d(2033, 11, 15),
    })
}

fn ust() -> BondStatic {
    usd_bond(UST).with_aliases([TICKER])
}

fn bund() -> BondStatic {
    BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: BUND.into(),
        currency: helixrs::Currency::EUR,
        coupon_rate: 0.026,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::Annual,
        face_amount: 100.0,
        issue: d(2023, 8, 15),
        maturity: d(2033, 8, 15),
    })
}

/// The UST's terms under another identifier, with a par call three months
/// before maturity.
fn called() -> BondStatic {
    let mut stat = usd_bond(CALLED);
    let (y, m, day) = PAR_CALL;
    stat.call_put_schedule = vec![StaticCall {
        kind: CallKind::Call,
        date: d(y, m, day),
        price: CallPrice::Clean(100.0),
    }];
    stat
}

fn recipes() -> CurveRecipes {
    let swaps = |currency: &str, ois: &str, index: &str| {
        CurveRecipe::new(currency)
            .with_par_swaps(ois)
            .unwrap()
            .with_telescoping(index)
    };
    let mut recipes = CurveRecipes::with_defaults();
    recipes
        .insert("USD".parse().unwrap(), swaps("USD", "USD-SOFR-OIS", "SOFR"))
        .unwrap();
    // 6M EURIBOR projects off its own swap strip: the EUR reference swap.
    recipes
        .insert(
            "EUR".parse().unwrap(),
            swaps("EUR", "EUR-ESTR-OIS", "ESTR")
                .with_own_strip("EUR-EURIBOR-6M", "EUR-EURIBOR-6M-IRS")
                .unwrap()
                .with_own_strip("EUR-EURIBOR-3M", "EUR-EURIBOR-3M-IRS")
                .unwrap(),
        )
        .unwrap();
    recipes
}

fn strip(template: &str, level: f64) -> StripQuotes {
    StripQuotes {
        template: template.to_owned(),
        observed: as_of(),
        entries: ["1Y", "2Y", "3Y", "5Y", "10Y", "30Y"]
            .iter()
            .map(|t| (Locator::Tenor(t.parse::<Period>().unwrap()), level))
            .collect(),
        convexity: Vec::new(),
    }
}

/// A desk publishing the USD and EUR OIS strips, their overnight fixings and
/// a clean price per bond; it counts its calls and keeps every demand.
struct Desk {
    prices: Vec<(&'static str, f64)>,
    withheld: Vec<&'static str>,
    calls: AtomicUsize,
    demands: Mutex<Vec<Demand>>,
}

impl Desk {
    fn pricing(prices: &[(&'static str, f64)]) -> Arc<Self> {
        Arc::new(Desk {
            prices: prices.to_vec(),
            withheld: Vec::new(),
            calls: AtomicUsize::new(0),
            demands: Mutex::new(Vec::new()),
        })
    }

    /// A desk pricing `prices` that does not publish the strip of `template`.
    fn withholding(prices: &[(&'static str, f64)], template: &'static str) -> Arc<Self> {
        Arc::new(Desk {
            prices: prices.to_vec(),
            withheld: vec![template],
            calls: AtomicUsize::new(0),
            demands: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn demands(&self) -> Vec<Demand> {
        self.demands.lock().unwrap().clone()
    }
}

impl MarketDataSource for Desk {
    fn fetch(&self, demand: &Demand, _: Date) -> Result<MarketData, SourceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.demands.lock().unwrap().push(demand.clone());
        let strips = [
            strip("USD-SOFR-OIS", 0.04),
            strip("EUR-ESTR-OIS", 0.022),
            strip("EUR-EURIBOR-6M-IRS", 0.025),
            strip("EUR-EURIBOR-3M-IRS", 0.024),
        ]
        .into_iter()
        .filter(|s| !self.withheld.contains(&s.template.as_str()))
        .filter(|s| demand.strips.iter().any(|k| k.template == s.template))
        .collect();
        Ok(MarketData {
            strips,
            fixings: demand
                .fixings
                .iter()
                .map(|(series, day)| (series.clone(), *day, 0.04))
                .collect(),
            bond_quotes: self
                .prices
                .iter()
                .filter(|(id, _)| demand.bond_quotes.iter().any(|q| q == id))
                .map(|(id, value)| BondQuoteMark {
                    id: (*id).to_owned(),
                    value: *value,
                    measure: BondMeasure::CleanPrice,
                    observed: as_of(),
                })
                .collect(),
            ..MarketData::default()
        })
    }
}

/// A security master over a list of statics, answering by any identifier and
/// keeping every ask.
struct Master {
    holds: Vec<BondStatic>,
    asked: Mutex<Vec<SecurityAsk>>,
}

impl Master {
    fn holding(holds: Vec<BondStatic>) -> Arc<Self> {
        Arc::new(Master {
            holds,
            asked: Mutex::new(Vec::new()),
        })
    }

    fn asks(&self) -> Vec<SecurityAsk> {
        self.asked.lock().unwrap().clone()
    }
}

impl SecuritySource for Master {
    fn securities(&self, ask: &SecurityAsk) -> Result<SecurityAnswer, SourceError> {
        self.asked.lock().unwrap().push(ask.clone());
        let securities = ask
            .ids
            .iter()
            .filter_map(|id| {
                self.holds
                    .iter()
                    .find(|s| s.is_known_as(id))
                    .map(|s| (id.clone(), s.clone()))
            })
            .collect();
        Ok(SecurityAnswer {
            securities,
            bond_quotes: Vec::new(),
        })
    }
}

/// A market at the test date with the shipped recipes and `desk` and `master`
/// as its source, holding nothing.
fn sourced(desk: &Arc<Desk>, master: &Arc<Master>) -> MarketContext {
    MarketContext::new(as_of())
        .with_recipes(recipes())
        .with_data_source(Some(
            DataSource::new(desk.clone()).with_securities(master.clone()),
        ))
}

/// An offline market holding a flat USD curve, the given statics and their
/// clean quotes.
fn held(stats: Vec<BondStatic>, quotes: &[(&str, f64)]) -> MarketContext {
    let curve = Arc::new(Curve::flat(as_of(), 0.04, DayCountFraction::Act365Fixed).unwrap());
    let mut market = MarketContext::new(as_of())
        .with_data_source(None)
        .with_discount(
            CollateralSpec::Currency("USD".parse().unwrap()),
            curve.clone(),
        )
        .with_projection("USD-SOFR", curve)
        .with_securities(stats)
        .unwrap();
    for (id, value) in quotes {
        market = market
            .with_bond_quote(id, *value, BondMeasure::CleanPrice)
            .unwrap();
    }
    market
}

fn basis(stat: &BondStatic) -> YieldBasis {
    stat.quoted_yield_basis()
}

// --- Resolving a bond ----------------------------------------------------------

#[test]
fn a_held_bond_is_resolved_without_a_source_call() {
    let desk = Desk::pricing(&[]);
    let master = Master::holding(vec![ust()]);
    let market = held(vec![ust()], &[(UST, 98.5)]).with_data_source(Some(
        DataSource::new(desk.clone()).with_securities(master.clone()),
    ));
    let bond = market.bond(TICKER).expect("held");
    assert_eq!(bond.identifier(), UST);
    assert_eq!(bond.spec(), &ust());
    assert_eq!(desk.calls(), 0);
    assert!(master.asks().is_empty());
}

#[test]
fn an_undated_market_is_refused() {
    let refused = MarketContext::undated().bond(UST).expect_err("undated");
    assert!(matches!(refused, MarketBondError::Undated));
    assert!(refused.to_string().contains("dated market"), "{refused}");
}

#[test]
fn an_identifier_alone_yields_a_priced_bond() {
    let desk = Desk::pricing(&[(UST, 98.5)]);
    let master = Master::holding(vec![ust()]);
    let market = sourced(&desk, &master);
    let bond = market.bond(TICKER).expect("fetched");

    let built = bond.market();
    assert!(built.has(helixrs::MarketKind::Security, UST));
    assert!(built.has(helixrs::MarketKind::Discount, "USD"));
    assert!(built.has(helixrs::MarketKind::BondQuote, UST));
    assert!(built.has(helixrs::MarketKind::SecuritySpread, UST));
    assert_eq!(
        master.asks(),
        [SecurityAsk {
            ids: vec![TICKER.to_owned()],
            // The statics are asked with no quotes, and still with the
            // market's date: a name that moves is read on that day.
            quotes_as_of: None,
            names_as_of: Some(as_of()),
        }]
    );
    assert_eq!(market.as_of(), Some(as_of()));
    assert_eq!(desk.calls(), 1, "the curve and the quote in one fetch");
    let demand = &desk.demands()[0];
    assert!(demand.strips.iter().any(|k| k.template == "USD-SOFR-OIS"));
    assert_eq!(demand.bond_quotes, [UST.to_owned()]);

    assert!(
        !market.has(helixrs::MarketKind::Security, UST),
        "the receiver is unchanged"
    );
    assert!(!market.has(helixrs::MarketKind::Discount, "USD"));
    assert!((bond.clean() - 98.5).abs() < 1e-7);
}

#[test]
fn a_held_curve_is_not_fetched_again() {
    let desk = Desk::pricing(&[(UST, 98.5)]);
    let master = Master::holding(vec![ust()]);
    let market = held(vec![ust()], &[]).with_data_source(Some(
        DataSource::new(desk.clone()).with_securities(master.clone()),
    ));
    market.bond(UST).expect("fetched");
    assert_eq!(desk.calls(), 1);
    let demand = &desk.demands()[0];
    assert!(demand.strips.is_empty(), "{:?}", demand.strips);
    assert_eq!(demand.bond_quotes, [UST.to_owned()]);
    assert!(master.asks().is_empty());
}

#[test]
fn an_unanswered_identifier_is_a_named_gap() {
    let desk = Desk::pricing(&[]);
    let master = Master::holding(vec![]);
    let refused = sourced(&desk, &master).bond(UST).expect_err("unanswered");
    match refused {
        MarketBondError::Fetch(SnapshotError::Securities(SecurityFillError::Unanswered(ids))) => {
            assert_eq!(ids, [UST.to_owned()]);
        }
        other => panic!("expected an unanswered security, got {other:?}"),
    }
    assert_eq!(desk.calls(), 0);
}

#[test]
fn an_unanswered_price_is_a_named_gap() {
    let desk = Desk::pricing(&[]);
    let master = Master::holding(vec![ust()]);
    let refused = sourced(&desk, &master).bond(UST).expect_err("no price");
    match refused {
        MarketBondError::Fetch(SnapshotError::Gaps(gaps)) => {
            assert!(gaps.contains(&Gap::BondQuote(UST.to_owned())), "{gaps:?}");
        }
        other => panic!("expected a bond-quote gap, got {other:?}"),
    }
}

#[test]
fn two_currencies_cost_two_source_calls() {
    let desk = Desk::pricing(&[(UST, 98.5), (BUND, 97.0)]);
    let master = Master::holding(vec![ust(), bund()]);
    let bonds = sourced(&desk, &master)
        .bonds(&[UST, BUND])
        .expect("fetched");
    let ids: Vec<&str> = bonds.iter().map(helixrs::MarketBond::identifier).collect();
    assert_eq!(ids, [UST, BUND]);
    assert_eq!(master.asks().len(), 1);
    assert_eq!(desk.calls(), 1);
    let demand = &desk.demands()[0];
    for template in ["USD-SOFR-OIS", "EUR-ESTR-OIS"] {
        assert!(
            demand.strips.iter().any(|k| k.template == template),
            "{template}"
        );
    }
    let mut quoted = demand.bond_quotes.clone();
    quoted.sort();
    assert_eq!(quoted, [BUND.to_owned(), UST.to_owned()]);
}

#[test]
fn every_gap_is_named_together() {
    let desk = Desk::pricing(&[]);
    let master = Master::holding(vec![ust()]);
    let refused = sourced(&desk, &master)
        .bonds(&[UST, BUND, CALLED])
        .expect_err("two unanswered");
    match refused {
        MarketBondError::Fetch(SnapshotError::Securities(SecurityFillError::Unanswered(ids))) => {
            assert_eq!(ids, [BUND.to_owned(), CALLED.to_owned()]);
        }
        other => panic!("expected two unanswered securities, got {other:?}"),
    }
}

// --- The readings --------------------------------------------------------------

#[test]
fn dirty_is_clean_plus_accrued() {
    let bond = held(vec![ust()], &[(UST, 98.5)]).bond(UST).unwrap();
    assert_eq!(bond.settlement(), bond.bond().settlement_date(as_of()));
    assert!((bond.clean() - 98.5).abs() < 1e-7);
    let accrued = bond.bond().accrued(bond.settlement());
    assert!((bond.accrued() - accrued).abs() < 1e-12);
    assert!((bond.dirty() - (98.5 + accrued)).abs() < 1e-7);
}

#[test]
fn a_yield_quote_gives_the_same_price() {
    let on_clean = held(vec![ust()], &[(UST, 98.5)]).bond(UST).unwrap();
    let y = on_clean.yield_to_maturity().unwrap();
    let on_yield = held(vec![ust()], &[])
        .with_bond_quote(UST, y, BondMeasure::Yield)
        .unwrap()
        .bond(UST)
        .unwrap();
    assert!((on_yield.clean() - on_clean.clean()).abs() < 1e-7);
    assert!((on_yield.dirty() - on_clean.dirty()).abs() < 1e-7);
}

#[test]
fn the_yield_reprices_the_bond() {
    let bond = held(vec![ust()], &[(UST, 98.5)]).bond(UST).unwrap();
    let y = bond.yield_to_maturity().unwrap();
    let repriced = clean_price(bond.bond(), y, bond.settlement(), basis(&ust()));
    assert!((repriced - bond.clean()).abs() < 1e-7);
}

#[test]
fn the_z_spread_is_the_derived_spread() {
    let market = held(vec![ust()], &[(UST, 98.5)]);
    let bond = market.bond(UST).unwrap();
    let pinned = helixrs::z_spread(
        bond.bond(),
        &held(vec![ust()], &[]),
        98.5,
        helixrs::statics::securities::PriceBasis::Clean,
        None,
    )
    .unwrap();
    assert!((bond.z_spread().unwrap() - pinned).abs() < 1e-9);
}

#[test]
fn the_risk_readings_equal_the_bonds_own() {
    let bond = held(vec![ust()], &[(UST, 98.5)]).bond(UST).unwrap();
    let (y, s, b) = (
        bond.yield_to_maturity().unwrap(),
        bond.settlement(),
        basis(&ust()),
    );
    let fixed = bond.bond();
    assert_eq!(bond.dv01().unwrap(), dv01(fixed, y, s, b));
    assert_eq!(
        bond.modified_duration().unwrap(),
        modified_duration(fixed, y, s, b)
    );
    assert_eq!(
        bond.macaulay_duration().unwrap(),
        macaulay_duration(fixed, y, s, b)
    );
    assert_eq!(bond.convexity().unwrap(), convexity(fixed, y, s, b));
}

// --- The par call --------------------------------------------------------------

#[test]
fn a_premium_bond_is_worst_to_its_call() {
    let bond = held(vec![called()], &[(CALLED, 103.0)])
        .bond(CALLED)
        .unwrap();
    let (y, m, day) = PAR_CALL;
    assert_eq!(bond.call_date(), Some(d(y, m, day)));
    let to_call = bond.yield_to_call().unwrap();
    assert!(to_call < bond.yield_to_maturity().unwrap());
    assert_eq!(bond.yield_to_worst().unwrap(), (d(y, m, day), to_call));
}

#[test]
fn a_discount_bond_is_worst_to_maturity() {
    let bond = held(vec![called()], &[(CALLED, 95.0)])
        .bond(CALLED)
        .unwrap();
    let (date, worst) = bond.yield_to_worst().unwrap();
    assert_eq!(date, d(2033, 11, 15));
    assert!((worst - bond.yield_to_maturity().unwrap()).abs() < 1e-9);
}

#[test]
fn a_premium_callable_is_quoted_to_its_call() {
    let bond = held(vec![called()], &[(CALLED, 103.0)])
        .bond(CALLED)
        .unwrap();
    let (_, worst) = bond.yield_to_worst().unwrap();
    assert_eq!(bond.quoted_yield().unwrap(), worst);
    assert!(bond.quoted_yield().unwrap() < bond.yield_to_maturity().unwrap());
}

#[test]
fn a_bullet_is_quoted_to_maturity() {
    let bond = held(vec![ust()], &[(UST, 98.5)]).bond(UST).unwrap();
    assert_eq!(
        bond.quoted_yield().unwrap(),
        bond.yield_to_maturity().unwrap()
    );
}

/// The UST's terms with a ladder of calls: at 102 five years out, 101 the
/// year after, then par from two years before maturity.
fn laddered() -> BondStatic {
    let mut stat = usd_bond(LADDERED);
    stat.call_put_schedule = [
        (d(2028, 11, 15), 102.0),
        (d(2029, 11, 15), 101.0),
        (d(2031, 11, 15), 100.0),
    ]
    .into_iter()
    .map(|(date, price)| StaticCall {
        kind: CallKind::Call,
        date,
        price: CallPrice::Clean(price),
    })
    .collect();
    stat
}

#[test]
fn a_ladder_is_quoted_to_its_worst_calibration_instrument() {
    let bond = held(vec![laddered()], &[(LADDERED, 106.0)])
        .bond(LADDERED)
        .unwrap();
    assert_eq!(bond.call_date(), Some(d(2028, 11, 15)));
    let (date, worst) = bond.yield_to_worst().unwrap();
    assert!(
        date < d(2033, 11, 15),
        "a premium ladder is worst to a call"
    );
    assert_eq!(bond.quoted_yield().unwrap(), worst);
    assert!(worst < bond.yield_to_maturity().unwrap());
}

#[test]
fn a_discount_ladder_is_quoted_to_maturity() {
    let bond = held(vec![laddered()], &[(LADDERED, 92.0)])
        .bond(LADDERED)
        .unwrap();
    let (date, worst) = bond.yield_to_worst().unwrap();
    assert_eq!(date, d(2033, 11, 15));
    assert!((bond.quoted_yield().unwrap() - bond.yield_to_maturity().unwrap()).abs() < 1e-9);
    assert_eq!(bond.quoted_yield().unwrap(), worst);
}

#[test]
fn a_bullet_has_no_call() {
    let bond = held(vec![ust()], &[(UST, 98.5)]).bond(UST).unwrap();
    assert_eq!(bond.call_date(), None);
    assert_eq!(
        bond.yield_to_worst().unwrap(),
        (d(2033, 11, 15), bond.yield_to_maturity().unwrap())
    );
    let refused = bond.yield_to_call().expect_err("no call");
    assert!(matches!(refused, MarketBondError::NoCall { .. }));
    assert!(refused.to_string().contains(UST), "{refused}");
}

#[test]
fn calls_do_not_move_the_price_or_the_spread() {
    let market = held(
        vec![usd_bond(UST), called()],
        &[(UST, 103.0), (CALLED, 103.0)],
    );
    let bullet = market.bond(UST).unwrap();
    let callable = market.bond(CALLED).unwrap();
    assert!((bullet.clean() - callable.clean()).abs() < 1e-9);
    assert!(
        (bullet.yield_to_maturity().unwrap() - callable.yield_to_maturity().unwrap()).abs() < 1e-12
    );
    assert!((bullet.z_spread().unwrap() - callable.z_spread().unwrap()).abs() < 1e-12);
    assert!((bullet.dv01().unwrap() - callable.dv01().unwrap()).abs() < 1e-12);
}

// --- A sinking fund ------------------------------------------------------------

const SINKER: &str = "US0000SINK01";

/// The UST's terms having sunk 25 of each 100 original face in May 2025.
fn sunk() -> BondStatic {
    usd_bond(SINKER).with_sinking(vec![helixrs::SinkingPayment::new(d(2025, 5, 15), 25.0)])
}

#[test]
fn a_sinkers_price_is_per_100_of_the_face_alive() {
    let bond = held(vec![sunk()], &[(SINKER, 98.5)]).bond(SINKER).unwrap();
    assert!(
        (bond.clean() - 98.5).abs() < 1e-7,
        "quoted on the face alive"
    );
    let fixed = FixedRateBond::from_security(&sunk()).unwrap();
    let alive = fixed.outstanding_fraction(bond.settlement());
    assert!((alive - 0.75).abs() < 1e-15);
    assert!((bond.accrued() * alive - fixed.accrued(bond.settlement())).abs() < 1e-12);
    let y = bond.yield_to_maturity().unwrap();
    let repriced = clean_price(&fixed, y, bond.settlement(), basis(&sunk()));
    assert!(
        (repriced - 98.5 * alive).abs() < 1e-7,
        "priced per original face"
    );
}

#[test]
fn a_sinker_and_a_bullet_at_the_same_yield_quote_close() {
    let market = held(vec![ust(), sunk()], &[(UST, 98.5)]);
    let bullet = market.bond(UST).unwrap();
    let y = bullet.yield_to_maturity().unwrap();
    let fixed = FixedRateBond::from_security(&sunk()).unwrap();
    let clean = fixed
        .per_current_face(
            clean_price(&fixed, y, bullet.settlement(), basis(&sunk())),
            bullet.settlement(),
        )
        .unwrap();
    let sinker = market
        .with_bond_quote(SINKER, clean, BondMeasure::CleanPrice)
        .unwrap()
        .bond(SINKER)
        .unwrap();
    assert!((sinker.yield_to_maturity().unwrap() - y).abs() < 1e-9);
}

/// The table states dirty on the basis of clean and accrued, per 100 of the
/// face alive. A bullet cannot tell the bases apart; a sinker can.
#[test]
fn a_sinkers_table_row_adds_up_on_the_face_alive() {
    let bond = held(vec![sunk()], &[(SINKER, 98.5)]).bond(SINKER).unwrap();
    let table = bond.readings().unwrap();
    let number = |name: &str| match table.column(name).unwrap() {
        helixrs::Column::Number(values) => values[0],
        other => panic!("{name} is numbers, not {other:?}"),
    };
    let (clean, dirty, accrued) = (number("clean"), number("dirty"), number("accrued"));
    assert!((clean - 98.5).abs() < 1e-7);
    assert!(accrued > 0.0);
    assert!((dirty - clean - accrued).abs() < 1e-12);
    assert_eq!(dirty, bond.dirty());
}

// --- What-if and the table -------------------------------------------------------

#[test]
fn a_what_if_price_moves_the_readings() {
    let bond = held(vec![ust()], &[(UST, 98.5)]).bond(UST).unwrap();
    let lower = bond.with_price(97.5).unwrap();
    assert!((lower.clean() - 97.5).abs() < 1e-7);
    assert!(lower.yield_to_maturity().unwrap() > bond.yield_to_maturity().unwrap());
    assert!(lower.z_spread().unwrap() > bond.z_spread().unwrap());
    assert!(
        (bond.clean() - 98.5).abs() < 1e-7,
        "the original is unchanged"
    );
    assert_eq!(
        bond.market().try_bond_quote(UST),
        Some((98.5, BondMeasure::CleanPrice))
    );
}

#[test]
fn a_table_of_two_bonds() {
    let market = held(vec![ust(), called()], &[(UST, 98.5), (CALLED, 103.0)]);
    let bonds = market.bonds(&[UST, CALLED]).unwrap();
    let table = helixrs::market::market_bond::readings(&bonds).unwrap();
    assert_eq!(table.len(), 2);
    let columns: Vec<&str> = table.columns().collect();
    assert_eq!(
        columns,
        [
            "id",
            "as_of",
            "settlement",
            "clean",
            "dirty",
            "accrued",
            "yield",
            "yield_to_maturity",
            "z_spread",
            "dv01",
            "modified_duration",
            "macaulay_duration",
            "convexity",
            "call_date",
            "yield_to_call",
            "worst_date",
            "yield_to_worst",
            "i_spread",
            "asset_swap_spread",
        ]
    );
    let (y, m, day) = PAR_CALL;
    match table.column("call_date").unwrap() {
        helixrs::Column::Date(dates) => assert_eq!(dates, &[None, Some(d(y, m, day))]),
        other => panic!("call_date is dates, not {other:?}"),
    }
    match table.column("yield_to_call").unwrap() {
        helixrs::Column::Number(values) => {
            assert!(values[0].is_nan());
            assert!(values[1].is_finite());
        }
        other => panic!("yield_to_call is numbers, not {other:?}"),
    }
    let single = bonds[1].readings().unwrap();
    assert_eq!(single.len(), 1);
}

#[test]
fn readings_for_a_spec_with_a_put_ignore_the_put() {
    let mut stat = usd_bond(UST);
    stat.call_put_schedule = vec![StaticCall {
        kind: CallKind::Put,
        date: d(2030, 11, 15),
        price: CallPrice::Clean(100.0),
    }];
    let bond = held(vec![stat], &[(UST, 98.5)]).bond(UST).unwrap();
    assert_eq!(bond.call_date(), None);
    let _ = FixedRateBond::from_security(bond.spec()).unwrap();
}

// --- Reference swaps -------------------------------------------------------------

/// The spot date of `code`'s swap for a trade on the test date.
fn spot_of(code: &str) -> Date {
    match helixrs::template(code).unwrap() {
        helixrs::AnyTemplate::Ois(t) => t.effective_date(as_of()),
        helixrs::AnyTemplate::Vanilla(t) => t.effective_date(as_of()),
        _ => panic!("{code} is not a swap template"),
    }
}

/// The par rate of `code`'s swap from `start` to `end`, priced on `market`.
fn par_rate_between(market: &MarketContext, code: &str, start: Date, end: Date) -> f64 {
    let template = helixrs::template(code).unwrap();
    let index = helixrs::swap_index_code(&template).unwrap();
    helixrs::swap_builder_on_template(start, end, &template, &index)
        .unwrap()
        .with_notional(1.0)
        .with_fixed_rate(0.0)
        .build()
        .unwrap()
        .par_rate(market)
        .unwrap()
}

#[test]
fn both_reference_templates_build_a_par_swap_to_an_odd_maturity() {
    let desk = Desk::pricing(&[]);
    let master = Master::holding(Vec::new());
    let market = sourced(&desk, &master)
        .fetch_keys(&[
            ("discount", "USD"),
            ("discount", "EUR"),
            ("projection", "EUR-EURIBOR-6M"),
        ])
        .unwrap();
    let (start, end) = (d(2026, 10, 6), d(2031, 3, 13));
    let usd = par_rate_between(&market, "USD-SOFR-OIS", start, end);
    let eur = par_rate_between(&market, "EUR-EURIBOR-6M-IRS", start, end);
    // Flat strips reprice to their own level, give or take the stub.
    assert!((usd - 0.04).abs() < 5e-4, "{usd}");
    assert!((eur - 0.025).abs() < 5e-4, "{eur}");
}

// --- Swap spreads ----------------------------------------------------------------

const GILT: &str = "GB0000000003";

fn gilt() -> BondStatic {
    BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: GILT.into(),
        currency: helixrs::Currency::GBP,
        coupon_rate: 0.04,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2023, 10, 22),
        maturity: d(2033, 10, 22),
    })
}

#[test]
fn the_reference_projection_is_fetched_with_the_curve() {
    let desk = Desk::pricing(&[(BUND, 97.0)]);
    let master = Master::holding(vec![bund()]);
    let bond = sourced(&desk, &master).bond(BUND).expect("fetched");
    assert_eq!(desk.calls(), 1, "curves, projection and quote in one fetch");
    let demand = &desk.demands()[0];
    for template in ["EUR-ESTR-OIS", "EUR-EURIBOR-6M-IRS"] {
        assert!(
            demand.strips.iter().any(|k| k.template == template),
            "{template}: {:?}",
            demand.strips
        );
    }
    assert_eq!(demand.bond_quotes, [BUND.to_owned()]);
    assert!(
        bond.market()
            .has(helixrs::MarketKind::Projection, "EUR-EURIBOR-6M")
    );
}

#[test]
fn a_held_projection_is_not_fetched_again() {
    let desk = Desk::pricing(&[(BUND, 97.0)]);
    let master = Master::holding(vec![bund()]);
    let market = sourced(&desk, &master)
        .fetch_keys(&[("discount", "EUR"), ("projection", "EUR-EURIBOR-6M")])
        .unwrap();
    let before = desk.calls();
    market.bond(BUND).expect("fetched");
    assert_eq!(desk.calls(), before + 1);
    let demand = desk.demands().last().unwrap().clone();
    assert!(demand.strips.is_empty(), "{:?}", demand.strips);
    assert_eq!(demand.bond_quotes, [BUND.to_owned()]);
}

#[test]
fn a_currency_with_no_reference_swap_fetches_no_projection() {
    let curve = Arc::new(Curve::flat(as_of(), 0.04, DayCountFraction::Act365Fixed).unwrap());
    let desk = Desk::pricing(&[(GILT, 99.0)]);
    let market = MarketContext::new(as_of())
        .with_discount(CollateralSpec::Currency("GBP".parse().unwrap()), curve)
        .with_securities(vec![gilt()])
        .unwrap()
        .with_data_source(Some(DataSource::new(desk.clone())));
    let bond = market.bond(GILT).expect("fetched");
    assert_eq!(desk.calls(), 1);
    assert!(desk.demands()[0].strips.is_empty());
    assert!(bond.yield_to_maturity().unwrap().is_finite());
    assert!(bond.z_spread().unwrap().is_finite());
    match bond.i_spread(None) {
        Err(e @ MarketBondError::NoReferenceSwap { .. }) => {
            assert!(e.to_string().contains("GBP"), "{e}");
        }
        other => panic!("expected no reference swap, got {other:?}"),
    }
    assert!(matches!(
        bond.asset_swap_spread(None),
        Err(MarketBondError::NoReferenceSwap { .. })
    ));
}

#[test]
fn an_unanswered_projection_is_a_named_gap() {
    let desk = Desk::withholding(&[(BUND, 97.0)], "EUR-EURIBOR-6M-IRS");
    let master = Master::holding(vec![bund()]);
    match sourced(&desk, &master).bond(BUND).expect_err("no 6M strip") {
        MarketBondError::Fetch(SnapshotError::Gaps(gaps)) => {
            assert!(
                gaps.iter()
                    .any(|g| g.to_string().contains("EUR-EURIBOR-6M")),
                "{gaps:?}"
            );
        }
        other => panic!("expected a projection gap, got {other:?}"),
    }
}

#[test]
fn the_i_spread_is_the_yield_over_the_par_swap_rate_on_the_yields_compounding() {
    // The Treasury's yield compounds semi-annually and the SOFR OIS pays
    // annually, so its par rate is restated semi-annually; the Bund and its
    // EURIBOR swap are both annual, so its rate is taken as quoted.
    // Each case states the yield's compounding periods a year; both swaps pay
    // annually, so the par rate `r` restates to `n * ((1 + r)^(1/n) - 1)`.
    for (stat, price, template, per_year) in [
        (ust(), 98.5, "USD-SOFR-OIS", 2.0),
        (bund(), 97.0, "EUR-EURIBOR-6M-IRS", 1.0),
    ] {
        let on_yield_basis = |r: f64| per_year * ((1.0 + r).powf(1.0 / per_year) - 1.0);
        let id = stat.instrument_id.clone();
        let desk = Desk::pricing(&[(UST, 98.5), (BUND, 97.0)]);
        let master = Master::holding(vec![stat]);
        let bond = sourced(&desk, &master).bond(&id).unwrap();
        let par = par_rate_between(
            bond.market(),
            template,
            spot_of(template),
            bond.bond().maturity(),
        );
        let expected = bond.yield_to_maturity().unwrap() - on_yield_basis(par);
        let read = bond.i_spread(None).unwrap();
        assert!(
            (read - expected).abs() < 1e-12,
            "{id}: {read} vs {expected}"
        );
        let _ = price;
    }
}

#[test]
fn a_cheaper_price_widens_the_i_spread_by_the_yields_rise() {
    let bond = held(vec![ust()], &[(UST, 98.5)]).bond(UST).unwrap();
    let cheaper = bond.with_price(97.5).unwrap();
    let rise = cheaper.yield_to_maturity().unwrap() - bond.yield_to_maturity().unwrap();
    let widening = cheaper.i_spread(None).unwrap() - bond.i_spread(None).unwrap();
    assert!(rise > 0.0);
    assert!((widening - rise).abs() < 1e-12, "{widening} vs {rise}");
}

#[test]
fn a_named_template_overrides_the_reference() {
    let desk = Desk::pricing(&[(BUND, 97.0)]);
    let master = Master::holding(vec![bund()]);
    let market = sourced(&desk, &master)
        .fetch_keys(&[("projection", "EUR-EURIBOR-3M")])
        .unwrap();
    let bond = market.bond(BUND).unwrap();
    let end = bond.bond().maturity();
    let six = par_rate_between(
        bond.market(),
        "EUR-EURIBOR-6M-IRS",
        spot_of("EUR-EURIBOR-6M-IRS"),
        end,
    );
    let three = par_rate_between(
        bond.market(),
        "EUR-EURIBOR-3M-IRS",
        spot_of("EUR-EURIBOR-3M-IRS"),
        end,
    );
    let default = bond.i_spread(None).unwrap();
    let named = bond.i_spread(Some("EUR-EURIBOR-3M-IRS")).unwrap();
    assert!(((named - default) - (six - three)).abs() < 1e-12);
    assert!((six - three).abs() > 1e-5, "the strips differ");
}

#[test]
fn an_unknown_template_is_refused_by_name() {
    let bond = held(vec![ust()], &[(UST, 98.5)]).bond(UST).unwrap();
    for read in [
        bond.i_spread(Some("USD-NOPE-IRS")),
        bond.asset_swap_spread(Some("USD-NOPE-IRS")),
    ] {
        match read {
            Err(e @ MarketBondError::UnknownTemplate { .. }) => {
                assert!(e.to_string().contains("USD-NOPE-IRS"), "{e}");
            }
            other => panic!("expected an unknown template, got {other:?}"),
        }
    }
}

#[test]
fn the_asset_swap_spread_zeroes_the_package() {
    for (stat, price) in [(ust(), 98.5), (bund(), 97.0)] {
        let id = stat.instrument_id.clone();
        let desk = Desk::pricing(&[(UST, 98.5), (BUND, 97.0)]);
        let master = Master::holding(vec![stat]);
        let bond = sourced(&desk, &master).bond(&id).unwrap();
        let spread = bond.asset_swap_spread(None).unwrap();
        let (index, period, template) = if id == UST {
            ("USD-SOFR", "1Y", "USD-SOFR-OIS")
        } else {
            ("EUR-EURIBOR-6M", "6M", "EUR-EURIBOR-6M-IRS")
        };
        let spot = spot_of(template);
        let package = helixrs::AssetSwap::new(
            helixrs::CallableBond::new(bond.bond().clone(), Vec::new()),
            spot,
            index,
            period.parse::<Period>().unwrap(),
            100.0,
            bond.clean() + bond.bond().accrued(spot),
            spread,
        )
        .unwrap();
        let value = helixrs::AnyInstrument::AssetSwap(Box::new(package))
            .npv(bond.market())
            .unwrap();
        assert!(value.abs() < 1e-8, "{id} at {price}: {value}");
    }
}

#[test]
fn a_usd_bond_near_par_has_an_asset_swap_spread_near_its_z_spread() {
    let bond = held(vec![ust()], &[(UST, 100.0)]).bond(UST).unwrap();
    let asw = bond.asset_swap_spread(None).unwrap();
    let z = bond.z_spread().unwrap();
    assert!((asw - z).abs() < 1e-4, "asw {asw} vs z {z}");
}

#[test]
fn a_par_call_bond_reads_its_bullets_swap_spreads() {
    let market = held(vec![ust(), called()], &[(UST, 103.0), (CALLED, 103.0)]);
    let bullet = market.bond(UST).unwrap();
    let called = market.bond(CALLED).unwrap();
    let (a, b) = (
        bullet.asset_swap_spread(None).unwrap(),
        called.asset_swap_spread(None).unwrap(),
    );
    assert!((a - b).abs() < 1e-12, "{a} vs {b}");
    let (a, b) = (
        bullet.i_spread(None).unwrap(),
        called.i_spread(None).unwrap(),
    );
    assert!((a - b).abs() < 1e-12, "{a} vs {b}");
}

#[test]
fn a_bond_with_no_reference_swap_in_a_table() {
    let curve = Arc::new(Curve::flat(as_of(), 0.04, DayCountFraction::Act365Fixed).unwrap());
    let market = held(vec![ust(), gilt()], &[(UST, 98.5)])
        .with_discount(CollateralSpec::Currency("GBP".parse().unwrap()), curve)
        .with_bond_quote(GILT, 99.0, BondMeasure::CleanPrice)
        .unwrap();
    let bonds = market.bonds(&[UST, GILT]).unwrap();
    let table = helixrs::market::market_bond::readings(&bonds).unwrap();
    assert_eq!(table.len(), 2);
    for column in ["i_spread", "asset_swap_spread"] {
        match table.column(column).unwrap() {
            helixrs::Column::Number(values) => {
                assert!(values[0].is_finite(), "{column}");
                assert!(values[1].is_nan(), "{column}");
            }
            other => panic!("{column} is numbers, not {other:?}"),
        }
    }
}

// --- A bond with a switch to floating --------------------------------------------

const SWITCHED: &str = "US0000BANK29";
const TO_SWITCH: &str = "US0000BANK28";

fn switch_date() -> Date {
    d(2032, 11, 15)
}

/// A bank fixed-to-floating bond: the UST's terms, switching onto SOFR a
/// year before maturity.
fn switched() -> BondStatic {
    usd_bond(SWITCHED).with_switch(helixrs::FloatSwitch::new(switch_date(), "USD-SOFR", 0.0128))
}

/// The same fixed terms maturing on the switch date, with no switch.
fn to_switch() -> BondStatic {
    let mut stat = usd_bond(TO_SWITCH);
    stat.maturity = switch_date();
    stat
}

fn switched_pair(price: f64) -> (helixrs::MarketBond, helixrs::MarketBond) {
    let market = held(
        vec![switched(), to_switch()],
        &[(SWITCHED, price), (TO_SWITCH, price)],
    );
    (
        market.bond(SWITCHED).unwrap(),
        market.bond(TO_SWITCH).unwrap(),
    )
}

#[test]
fn the_yield_of_a_bond_with_a_switch_is_the_yield_to_the_switch() {
    let (bond, bullet) = switched_pair(101.0);
    let y = bond.yield_to_maturity().unwrap();
    assert_eq!(y, bond.yield_to_call().unwrap());
    assert!((y - bullet.yield_to_maturity().unwrap()).abs() < 1e-12);
}

#[test]
fn the_call_date_of_a_bond_with_a_switch_is_the_switch() {
    let (bond, _) = switched_pair(101.0);
    assert_eq!(bond.call_date(), Some(switch_date()));
    let (date, worst) = bond.yield_to_worst().unwrap();
    assert_eq!(date, switch_date());
    assert_eq!(worst, bond.yield_to_maturity().unwrap());
}

#[test]
fn every_reading_of_a_bond_with_a_switch_is_the_bullets_to_the_switch() {
    let (bond, bullet) = switched_pair(98.5);
    let pairs = [
        (bond.clean(), bullet.clean()),
        (bond.dirty(), bullet.dirty()),
        (bond.accrued(), bullet.accrued()),
        (bond.z_spread().unwrap(), bullet.z_spread().unwrap()),
        (bond.dv01().unwrap(), bullet.dv01().unwrap()),
        (
            bond.modified_duration().unwrap(),
            bullet.modified_duration().unwrap(),
        ),
        (
            bond.macaulay_duration().unwrap(),
            bullet.macaulay_duration().unwrap(),
        ),
        (bond.convexity().unwrap(), bullet.convexity().unwrap()),
        (bond.i_spread(None).unwrap(), bullet.i_spread(None).unwrap()),
        (
            bond.asset_swap_spread(None).unwrap(),
            bullet.asset_swap_spread(None).unwrap(),
        ),
    ];
    for (i, (ours, theirs)) in pairs.into_iter().enumerate() {
        assert!(
            (ours - theirs).abs() < 1e-10,
            "reading {i}: {ours} vs {theirs}"
        );
    }
}

#[test]
fn the_specification_keeps_the_real_maturity() {
    let (bond, _) = switched_pair(101.0);
    assert_eq!(bond.spec().maturity, d(2033, 11, 15));
    assert_eq!(bond.spec().switch.as_ref().unwrap().date, switch_date());
    assert_eq!(bond.bond().maturity(), switch_date());
}

#[test]
fn a_table_row_of_a_bond_with_a_switch_reads_to_the_switch() {
    let market = held(vec![ust(), switched()], &[(UST, 98.5), (SWITCHED, 101.0)]);
    let bonds = market.bonds(&[UST, SWITCHED]).unwrap();
    let table = helixrs::market::market_bond::readings(&bonds).unwrap();
    let dates = |name: &str| match table.column(name).unwrap() {
        helixrs::Column::Date(values) => values.clone(),
        other => panic!("{name} is dates, not {other:?}"),
    };
    let numbers = |name: &str| match table.column(name).unwrap() {
        helixrs::Column::Number(values) => values.clone(),
        other => panic!("{name} is numbers, not {other:?}"),
    };
    assert_eq!(dates("call_date"), [None, Some(switch_date())]);
    assert_eq!(dates("worst_date")[1], Some(switch_date()));
    let (y, to_call, worst) = (
        numbers("yield")[1],
        numbers("yield_to_call")[1],
        numbers("yield_to_worst")[1],
    );
    assert!(y == to_call && to_call == worst, "{y} {to_call} {worst}");
    assert!(
        numbers("yield_to_call")[0].is_nan(),
        "the bullet has no call"
    );
}

// --- A calculation type's quote method -----------------------------------------

const BILL: &str = "EG0000BILL01";

/// A zero-coupon bill booked under calc type 990, interest at maturity.
fn bill() -> BondStatic {
    let mut stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: BILL.into(),
        currency: helixrs::Currency::USD,
        coupon_rate: 0.0,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::Act365Fixed,
        payment_frequency: Frequency::Annual,
        face_amount: 100.0,
        issue: d(2026, 4, 14),
        maturity: d(2027, 4, 13),
    });
    stat.calc_method = Some(990);
    stat
}

#[test]
fn a_bills_handle_reads_its_simple_yield() {
    let handle = held(vec![bill()], &[(BILL, 95.0)]).bond(BILL).unwrap();
    let days = f64::from((d(2027, 4, 13) - handle.settlement()).get_days());
    let simple = (100.0 / 95.0 - 1.0) * 365.0 / days;
    let ytm = handle.yield_to_maturity().unwrap();
    assert!((ytm - simple).abs() < 1e-10, "{ytm} against {simple}");
    assert!((handle.quoted_yield().unwrap() - simple).abs() < 1e-10);
    // The risk readings stay on the compound basis they differentiate on.
    let compound = helixrs::yield_from_dirty_price(
        handle.bond(),
        handle.dirty(),
        handle.settlement(),
        basis(&bill()),
    )
    .unwrap();
    let expected = dv01(handle.bond(), compound, handle.settlement(), basis(&bill()));
    assert!((handle.dv01().unwrap() - expected).abs() < 1e-12);
}

#[test]
fn a_bills_yield_quote_gives_the_same_price() {
    let on_clean = held(vec![bill()], &[(BILL, 95.0)]).bond(BILL).unwrap();
    let y = on_clean.yield_to_maturity().unwrap();
    let on_yield = held(vec![bill()], &[])
        .with_bond_quote(BILL, y, BondMeasure::Yield)
        .unwrap()
        .bond(BILL)
        .unwrap();
    assert!(
        (on_yield.clean() - 95.0).abs() < 1e-9,
        "{}",
        on_yield.clean()
    );
}

// --- Inflation-linked bonds ---------------------------------------------------------

const TIPS: &str = "TEST-TIPS";

fn tips() -> BondStatic {
    BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: TIPS.into(),
        currency: helixrs::Currency::USD,
        coupon_rate: 0.02,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2024, 1, 1),
        maturity: d(2040, 1, 1),
    })
    .with_linker(helixrs::LinkerTerms::new(
        "US-CPI-U",
        200.0,
        3,
        helixrs::statics::indices::price::IndexInterpolation::Interpolated,
        true,
    ))
}

fn with_cpi(market: MarketContext, prints: &[(Date, f64)]) -> MarketContext {
    let rows: Vec<(&str, Date, f64)> = prints.iter().map(|&(m, v)| ("US-CPI-U", m, v)).collect();
    market.with_fixings(helixrs::FixingStore::from_observations(&rows).expect("well formed"))
}

#[test]
fn a_linkers_handle_reads_its_index_ratio_from_the_markets_prints() {
    // Settling 2 October 2026: three months back is July (210.0), the
    // next August (213.1), one day of thirty-one into the month.
    let market = with_cpi(
        held(vec![tips()], &[(TIPS, 90.0)]),
        &[(d(2026, 7, 1), 210.0), (d(2026, 8, 1), 213.1)],
    );
    let handle = market.bond(TIPS).unwrap();
    let reference = 210.0 + (1.0 / 31.0) * (213.1 - 210.0);
    let ratio = handle.index_ratio().unwrap();
    assert!((ratio - reference / 200.0).abs() < 1e-12, "{ratio}");
    assert!((handle.nominal_dirty().unwrap() - handle.dirty() * ratio).abs() < 1e-12);
    assert!((handle.nominal_accrued().unwrap() - handle.accrued() * ratio).abs() < 1e-12);
}

#[test]
fn a_linker_with_a_missing_print_is_a_named_gap() {
    // The handle fetches the August print the market lacks; with no source to
    // answer it, the gap names the series and the month.
    let market = with_cpi(
        held(vec![tips()], &[(TIPS, 90.0)]),
        &[(d(2026, 7, 1), 210.0)],
    );
    let err = market.bond(TIPS).unwrap_err().to_string();
    assert!(
        err.contains("US-CPI-U") && err.contains("2026-08-01"),
        "{err}"
    );
}

#[test]
fn a_nominal_bond_has_no_index_ratio() {
    let handle = held(vec![ust()], &[(UST, 98.5)]).bond(UST).unwrap();
    assert!(matches!(
        handle.index_ratio(),
        Err(MarketBondError::NotLinked { .. })
    ));
}
