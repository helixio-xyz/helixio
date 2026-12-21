//! A bond's quote as a market input: held by identifier, the security spread
//! derived from it, and its passage through the source ports.
//!
//! The reference data and prices here are made up.

use crate::common::{d, usd};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use jiff::civil::Date;

use helixrs::statics::securities::{BondMeasure, CouponType, PriceBasis};
use helixrs::{
    AnyInstrument, BondQuoteMark, BondStatic, Book, CallableBond, CollateralSpec, Curve, CurveId,
    DataSource, DayCountFraction, Demand, FixedRateBond, Frequency, Gap, MarketContext, MarketData,
    MarketDataSource, MarketKey, PricingError, SecurityAnswer, SecurityAsk, SecurityFillError,
    SecuritySource, SnapshotError, SourceError, Trade, dirty_price, z_spread,
};

const UST: &str = "US0000000004";
const ALIAS: &str = "UST 4.5 2033";
const OTHER: &str = "US0000000005";

/// The tolerance a solved spread reprices its quote to.
const SOLVED: f64 = 1e-7;

fn as_of() -> Date {
    d(2026, 10, 2)
}

fn stat(id: &str) -> BondStatic {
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
    stat(UST).with_aliases([ALIAS])
}

fn bond() -> FixedRateBond {
    FixedRateBond::from_security(&ust()).expect("a valid static")
}

fn usd_key() -> CollateralSpec {
    CollateralSpec::Currency(usd())
}

fn flat(on: Date, rate: f64) -> Arc<Curve> {
    Arc::new(Curve::flat(on, rate, DayCountFraction::Act365Fixed).expect("a flat curve"))
}

/// An offline market as of `on` holding the USD discount curve and nothing
/// else.
fn curves_on(on: Date) -> MarketContext {
    MarketContext::new(on)
        .with_data_source(None)
        .with_discount(usd_key(), flat(on, 0.04))
}

/// [`curves_on`] today, holding the security as well.
fn market() -> MarketContext {
    curves_on(as_of())
        .with_securities([ust()])
        .expect("no conflict")
}

/// The bond as a trade reads it: its identifier declared as its spread key.
fn trade(id: &str) -> AnyInstrument {
    let bond = FixedRateBond::from_security(&stat(id)).expect("a valid static");
    AnyInstrument::Callable(Box::new(CallableBond::new(bond, Vec::new()).spread_by(id)))
}

fn book(ids: &[&str]) -> Book {
    Book::of(
        ids.iter()
            .enumerate()
            .map(|(i, id)| Trade::new(format!("B{i}"), trade(id), 1.0))
            .collect(),
    )
}

/// The flat spread `market` pins under `id`.
fn pinned(market: &MarketContext, id: &str) -> f64 {
    let (curve, _) = market
        .curve(&CurveId::SecuritySpread(id.to_owned()))
        .unwrap_or_else(|| panic!("no spread pinned under {id}"));
    match curve.as_ref() {
        Curve::FlatSpread(spread) => spread.spread(),
        other => panic!("the derived spread is flat, not {other:?}"),
    }
}

/// What is left to explain of `price` once the pinned spread is applied:
/// zero where the bond reprices to it.
fn residual(market: &MarketContext, price: f64, basis: PriceBasis) -> f64 {
    z_spread(&bond(), market, price, basis, Some(UST)).expect("solves")
}

// --- The quote as a market input ---------------------------------------------------

#[test]
fn a_clean_quote_is_bound_read_back_and_listed() {
    let quoted = market()
        .with_bond_quote(UST, 98.5, BondMeasure::CleanPrice)
        .expect("bound");
    assert_eq!(
        quoted.bond_quote(UST).expect("held"),
        (98.5, BondMeasure::CleanPrice)
    );
    assert_eq!(
        quoted.try_bond_quote(UST),
        Some((98.5, BondMeasure::CleanPrice))
    );
    let contents = quoted.contents();
    assert!(
        contents.contains(&("bond_quote", UST.to_owned())),
        "{contents:?}"
    );
    assert!(contents.contains(&("security-spread", UST.to_owned())));
    assert!(quoted.has(helixrs::MarketKind::BondQuote, UST));
    // The receiver's twin without the quote holds neither.
    assert!(!market().has(helixrs::MarketKind::BondQuote, UST));
    assert_eq!(market().try_bond_quote(UST), None);
    assert!(matches!(
        market().bond_quote(UST),
        Err(PricingError::MissingBondQuote { id }) if id == UST
    ));
}

/// The saved form carries the quote, and the spread it implies with it.
#[cfg(feature = "serde")]
#[test]
fn a_saved_market_keeps_its_quote_and_the_spread_it_implies() {
    let quoted = market()
        .with_bond_quote(ALIAS, 98.5, BondMeasure::CleanPrice)
        .expect("bound");
    let bytes = helixrs::persist::to_bytes(&quoted).expect("a market saves");
    let back: MarketContext = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    assert_eq!(back, quoted);
    assert_eq!(
        back.bond_quote(UST).expect("held"),
        (98.5, BondMeasure::CleanPrice)
    );
    assert_eq!(back.try_bond_quote(ALIAS), quoted.try_bond_quote(ALIAS));
    assert_eq!(back.contents(), quoted.contents());
    assert!(back.has(helixrs::MarketKind::SecuritySpread, UST));
    // A market without the quote is another market: the quote is compared.
    assert_ne!(back, market());
}

#[test]
fn a_quote_for_an_unknown_security_is_refused_naming_it() {
    let refused = curves_on(as_of()).with_bond_quote(UST, 98.5, BondMeasure::CleanPrice);
    assert!(
        matches!(&refused, Err(PricingError::MissingSecurity { id }) if id == UST),
        "{refused:?}"
    );
}

#[test]
fn a_quote_bound_by_an_alias_lands_on_the_security() {
    let quoted = market()
        .with_bond_quote(ALIAS, 98.5, BondMeasure::CleanPrice)
        .expect("bound");
    assert_eq!(
        quoted.try_bond_quote(UST),
        Some((98.5, BondMeasure::CleanPrice))
    );
    assert_eq!(quoted.try_bond_quote(ALIAS), quoted.try_bond_quote(UST));
    assert!(quoted.has(helixrs::MarketKind::BondQuote, ALIAS));
    let rows: Vec<String> = quoted
        .contents()
        .into_iter()
        .filter(|(kind, _)| *kind == "bond_quote")
        .map(|(_, key)| key)
        .collect();
    assert_eq!(
        rows,
        [UST.to_owned()],
        "one quote row, under the identifier"
    );
    // The spread is under the identifier too, where a bond reads it.
    assert!(quoted.has(helixrs::MarketKind::SecuritySpread, UST));
    assert!(!quoted.has(helixrs::MarketKind::SecuritySpread, ALIAS));
}

#[test]
fn a_quote_without_its_discount_curve_is_refused_naming_the_curve() {
    let no_curve = MarketContext::new(as_of())
        .with_data_source(None)
        .with_securities([ust()])
        .expect("no conflict");
    let refused = no_curve
        .clone()
        .with_bond_quote(UST, 98.5, BondMeasure::CleanPrice);
    let err = refused.expect_err("no curve to solve over");
    assert!(matches!(err, PricingError::MissingCurve { .. }), "{err:?}");
    assert!(err.to_string().contains("discount(USD)"), "{err}");
    // A spread needs no curve: it is pinned as it is.
    no_curve
        .with_bond_quote(UST, 0.0125, BondMeasure::Spread)
        .expect("a spread is not solved");
}

#[test]
fn an_undated_market_holds_no_quote() {
    let undated = MarketContext::undated()
        .with_data_source(None)
        .with_securities([ust()])
        .expect("no conflict");
    assert!(matches!(
        undated.with_bond_quote(UST, 0.0125, BondMeasure::Spread),
        Err(PricingError::Undated)
    ));
}

// --- The spread a quote determines -------------------------------------------------

#[test]
fn a_bond_reprices_to_its_clean_and_to_its_dirty_quote() {
    let clean = market()
        .with_bond_quote(UST, 98.5, BondMeasure::CleanPrice)
        .expect("bound");
    assert!(residual(&clean, 98.5, PriceBasis::Clean).abs() < SOLVED);
    // The same bond at the same price, said dirty: the accrued apart.
    let settlement = bond().settlement_date(as_of());
    let dirty_value = 98.5 + bond().accrued(settlement);
    let dirty = market()
        .with_bond_quote(UST, dirty_value, BondMeasure::DirtyPrice)
        .expect("bound");
    assert!(residual(&dirty, dirty_value, PriceBasis::Dirty).abs() < SOLVED);
    assert!((pinned(&clean, UST) - pinned(&dirty, UST)).abs() < SOLVED);
    // A bond below the curve's own price carries a positive spread.
    let rich = market()
        .with_bond_quote(UST, 110.0, BondMeasure::CleanPrice)
        .expect("bound");
    assert!(pinned(&clean, UST) > pinned(&rich, UST));
}

#[test]
fn a_yield_quote_and_the_clean_price_it_implies_pin_the_same_spread() {
    let yielded = 0.047;
    let settlement = bond().settlement_date(as_of());
    let convention = ust().yield_convention.basis(bond().frequency);
    let dirty = dirty_price(&bond(), yielded, settlement, convention);
    let clean = dirty - bond().accrued(settlement);
    // The conversion is the bond's own: the yield comes back from the price.
    let back =
        helixrs::yield_from_dirty_price(&bond(), dirty, settlement, convention).expect("a yield");
    assert!((back - yielded).abs() < 1e-10, "{back}");

    let by_yield = market()
        .with_bond_quote(UST, yielded, BondMeasure::Yield)
        .expect("bound");
    let by_price = market()
        .with_bond_quote(UST, clean, BondMeasure::CleanPrice)
        .expect("bound");
    assert!((pinned(&by_yield, UST) - pinned(&by_price, UST)).abs() < SOLVED);
    assert_eq!(
        by_yield.try_bond_quote(UST),
        Some((yielded, BondMeasure::Yield)),
        "the market holds what was observed, not what it was converted to"
    );
}

#[test]
fn a_spread_quote_is_pinned_directly() {
    let quoted = market()
        .with_bond_quote(UST, 0.0125, BondMeasure::Spread)
        .expect("bound");
    assert_eq!(pinned(&quoted, UST), 0.0125);
}

#[test]
fn rebuilding_the_discount_curve_solves_the_spread_again() {
    let quoted = market()
        .with_bond_quote(UST, 98.5, BondMeasure::CleanPrice)
        .expect("bound");
    let before = pinned(&quoted, UST);
    let moved = quoted.with_discount(usd_key(), flat(as_of(), 0.05));
    let after = pinned(&moved, UST);
    assert!((after - before).abs() > 1e-4, "{before} against {after}");
    assert!(residual(&moved, 98.5, PriceBasis::Clean).abs() < SOLVED);
    assert_eq!(
        moved.try_bond_quote(UST),
        Some((98.5, BondMeasure::CleanPrice))
    );
    // A spread quoted as a spread is the observation itself: it does not move.
    let spread = market()
        .with_bond_quote(UST, 0.0125, BondMeasure::Spread)
        .expect("bound")
        .with_discount(usd_key(), flat(as_of(), 0.05));
    assert_eq!(pinned(&spread, UST), 0.0125);
}

#[test]
fn a_quote_belongs_to_its_date() {
    let quoted = market()
        .with_bond_quote(UST, 98.5, BondMeasure::CleanPrice)
        .expect("bound");
    let later = quoted.clone().on(d(2026, 10, 5));
    assert_eq!(later.try_bond_quote(UST), None);
    assert!(
        later.has(helixrs::MarketKind::Security, UST),
        "the security is held at every date"
    );
    assert_eq!(
        later.on(as_of()).try_bond_quote(UST),
        Some((98.5, BondMeasure::CleanPrice))
    );
    assert_ne!(quoted, market(), "a held quote is state");
}

// --- The demand --------------------------------------------------------------------

#[test]
fn a_bond_with_a_held_security_demands_its_quote() {
    let demand = market().demand(&book(&[UST])).expect("a demand");
    assert_eq!(demand.bond_quotes, [UST.to_owned()]);
    assert!(demand.asks());
    assert!(demand.unresolved.is_empty(), "{:?}", demand.unresolved);
    assert!(demand.strips.is_empty(), "the curve is held");
}

#[test]
fn a_pinned_spread_is_not_demanded() {
    let quoted = market()
        .with_bond_quote(UST, 98.5, BondMeasure::CleanPrice)
        .expect("bound");
    let demand = quoted.demand(&book(&[UST])).expect("a demand");
    assert!(demand.bond_quotes.is_empty(), "{:?}", demand.bond_quotes);
    assert!(!demand.asks());

    // A spread pinned by hand removes the demand as well.
    let by_hand = market().with_security_spread(
        UST,
        Arc::new(Curve::FlatSpread(
            helixrs::FlatSpread::new(as_of(), 0.01).expect("well formed"),
        )),
    );
    let demand = by_hand.demand(&book(&[UST])).expect("a demand");
    assert!(demand.bond_quotes.is_empty() && demand.unresolved.is_empty());
}

#[test]
fn a_spread_key_with_no_security_is_unresolved_naming_it() {
    let demand = curves_on(as_of()).demand(&book(&[UST])).expect("a demand");
    assert!(demand.bond_quotes.is_empty());
    let unresolved = demand
        .unresolved
        .iter()
        .find(|u| u.curve == CurveId::SecuritySpread(UST.to_owned()))
        .unwrap_or_else(|| panic!("{:?}", demand.unresolved));
    assert!(unresolved.reason.contains(UST), "{}", unresolved.reason);
}

// --- The ports ---------------------------------------------------------------------

/// A market-data source that publishes bond quotes and nothing else, counts
/// its calls and keeps every demand and date it was asked.
#[derive(Default)]
struct Prices {
    quotes: Vec<BondQuoteMark>,
    calls: AtomicUsize,
    asked: Mutex<Vec<(Demand, Date)>>,
}

impl Prices {
    fn of(quotes: &[(&str, f64, Date)]) -> Arc<Self> {
        Arc::new(Prices {
            quotes: quotes
                .iter()
                .map(|(id, value, observed)| BondQuoteMark {
                    id: (*id).to_owned(),
                    value: *value,
                    measure: BondMeasure::CleanPrice,
                    observed: *observed,
                })
                .collect(),
            ..Prices::default()
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl MarketDataSource for Prices {
    fn fetch(&self, demand: &Demand, on: Date) -> Result<MarketData, SourceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.asked
            .lock()
            .expect("no poisoned test lock")
            .push((demand.clone(), on));
        Ok(MarketData {
            bond_quotes: self
                .quotes
                .iter()
                .filter(|q| demand.bond_quotes.contains(&q.id))
                .cloned()
                .collect(),
            ..MarketData::default()
        })
    }
}

/// A security source over a list of statics, optionally answering one clean
/// price for each beside it, and keeping every ask.
#[derive(Default)]
struct Master {
    holds: Vec<BondStatic>,
    price: Option<f64>,
    asked: Mutex<Vec<SecurityAsk>>,
}

impl Master {
    fn holding(ids: &[&str], price: Option<f64>) -> Arc<Self> {
        Arc::new(Master {
            holds: ids.iter().map(|id| stat(id)).collect(),
            price,
            asked: Mutex::new(Vec::new()),
        })
    }

    fn asks(&self) -> Vec<SecurityAsk> {
        self.asked.lock().expect("no poisoned test lock").clone()
    }
}

impl SecuritySource for Master {
    fn securities(&self, ask: &SecurityAsk) -> Result<SecurityAnswer, SourceError> {
        self.asked
            .lock()
            .expect("no poisoned test lock")
            .push(ask.clone());
        let securities: Vec<(String, BondStatic)> = self
            .holds
            .iter()
            .filter(|s| ask.ids.contains(&s.instrument_id))
            .map(|s| (s.instrument_id.clone(), s.clone()))
            .collect();
        let bond_quotes = match (self.price, ask.quotes_as_of) {
            (Some(value), Some(observed)) => securities
                .iter()
                .map(|(id, _)| BondQuoteMark {
                    id: id.clone(),
                    value,
                    measure: BondMeasure::CleanPrice,
                    observed,
                })
                .collect(),
            _ => Vec::new(),
        };
        Ok(SecurityAnswer {
            securities,
            bond_quotes,
        })
    }
}

fn sourced(market: MarketContext, prices: &Arc<Prices>) -> MarketContext {
    market.with_data_source(Some(DataSource::new(prices.clone())))
}

#[test]
fn a_fetched_quote_reprices_the_bond() {
    let prices = Prices::of(&[(UST, 98.5, as_of())]);
    let mut trades = book(&[UST]).attach_market(sourced(market(), &prices));
    trades.fetch_market_data(as_of()).expect("fetched");
    assert_eq!(prices.calls(), 1);
    let built = trades.market_context().expect("the book's market");
    assert_eq!(
        built.try_bond_quote(UST),
        Some((98.5, BondMeasure::CleanPrice))
    );
    assert!(residual(built, 98.5, PriceBasis::Clean).abs() < SOLVED);
    let value = trades.npv(as_of()).expect("values");
    assert!(value.is_finite() && value > 0.0, "{value}");
    assert!(
        trades.last_fetch().rows.contains(&(
            "bond_quote",
            UST.to_owned(),
            "answered",
            String::new()
        )),
        "{:?}",
        trades.last_fetch().rows
    );
    // The market's own fetch builds the same market and keeps its own report.
    let by_market = sourced(market(), &prices)
        .fetch(&book(&[UST]))
        .expect("fetched");
    assert_eq!(by_market.contents(), built.contents());
    assert_eq!(by_market.last_fetch(), trades.last_fetch());
}

#[test]
fn a_quote_answered_under_an_alias_is_the_securitys() {
    let demand = market().demand(&book(&[UST])).expect("a demand");
    let data = MarketData {
        bond_quotes: vec![BondQuoteMark {
            id: ALIAS.to_owned(),
            value: 98.5,
            measure: BondMeasure::CleanPrice,
            observed: as_of(),
        }],
        ..MarketData::default()
    };
    let built = market().with_market_data(&demand, &data).expect("built");
    assert_eq!(
        built.try_bond_quote(UST),
        Some((98.5, BondMeasure::CleanPrice))
    );
}

#[test]
fn a_missing_quote_is_a_gap_under_its_own_family() {
    let prices = Prices::of(&[]);
    let mut trades = book(&[UST]).attach_market(sourced(market(), &prices));
    let err = trades.fetch_market_data(as_of()).expect_err("a gap");
    assert!(
        matches!(&err, SnapshotError::Gaps(gaps) if gaps == &vec![Gap::BondQuote(UST.to_owned())]),
        "{err}"
    );
    assert!(err.to_string().contains("bond_quote US0000000004"), "{err}");
    assert!(
        trades.last_fetch().rows.contains(&(
            "bond_quote",
            UST.to_owned(),
            "missing",
            String::new()
        )),
        "{:?}",
        trades.last_fetch().rows
    );
    assert_eq!(
        trades.market_context().expect("kept").try_bond_quote(UST),
        None
    );
}

#[test]
fn a_quote_from_the_future_is_refused_naming_it_and_both_dates() {
    let prices = Prices::of(&[(UST, 98.5, d(2026, 10, 5))]);
    let err = sourced(market(), &prices)
        .fetch(&book(&[UST]))
        .expect_err("stamped ahead");
    assert!(matches!(err, SnapshotError::FromTheFuture { .. }), "{err}");
    let message = err.to_string();
    for part in ["bond_quote US0000000004", "2026-10-05", "2026-10-02"] {
        assert!(message.contains(part), "{part} missing from {message}");
    }
}

// --- The keys ----------------------------------------------------------------------

#[test]
fn the_two_new_kinds_parse_back_from_the_listing() {
    let quoted = market()
        .with_bond_quote(UST, 98.5, BondMeasure::CleanPrice)
        .expect("bound");
    for kind in ["security", "bond_quote"] {
        assert!(MarketKey::KINDS.contains(&kind));
        let key = quoted
            .contents()
            .into_iter()
            .find(|(k, _)| *k == kind)
            .unwrap_or_else(|| panic!("no {kind} row"))
            .1;
        let parsed = MarketKey::parse(kind, &key).expect("a key");
        assert_eq!((parsed.kind(), parsed.key()), (kind, key));
    }
    // A held quote, or a spread pinned by hand, is not asked for.
    assert!(
        quoted
            .demand_of(&[("bond_quote", UST), ("security", UST)])
            .expect("a demand")
            .bond_quotes
            .is_empty()
    );
    assert_eq!(
        market()
            .demand_of(&[("bond_quote", ALIAS)])
            .expect("a demand")
            .bond_quotes,
        [UST.to_owned()]
    );
}

#[test]
fn a_quote_key_fetches_its_security_first() {
    let prices = Prices::of(&[(UST, 98.5, as_of())]);
    let master = Master::holding(&[UST], None);
    let receiver = curves_on(as_of()).with_data_source(Some(
        DataSource::new(prices.clone()).with_securities(master.clone()),
    ));
    let built = receiver
        .fetch_keys(&[("bond_quote", UST)])
        .expect("fetched");
    assert!(built.has(helixrs::MarketKind::Security, UST));
    assert!(built.has(helixrs::MarketKind::Discount, "USD"));
    assert_eq!(
        built.try_bond_quote(UST),
        Some((98.5, BondMeasure::CleanPrice))
    );
    assert!(built.has(helixrs::MarketKind::SecuritySpread, UST));
    assert_eq!(prices.calls(), 1);
    assert_eq!(
        master.asks(),
        [SecurityAsk {
            ids: vec![UST.to_owned()],
            quotes_as_of: None,
            names_as_of: receiver.as_of(),
        }]
    );
    assert!(receiver.as_of().is_some(), "a dated market states its date");
    assert!(
        !receiver.has(helixrs::MarketKind::Security, UST),
        "the receiver is unchanged"
    );

    // A security key alone fetches the static and asks no price.
    let prices = Prices::of(&[]);
    let statics = curves_on(as_of())
        .with_data_source(Some(
            DataSource::new(prices.clone()).with_securities(master.clone()),
        ))
        .fetch_keys(&[("security", UST)])
        .expect("fetched");
    assert!(statics.has(helixrs::MarketKind::Security, UST));
    assert_eq!(prices.calls(), 0);
}

#[test]
fn a_security_the_source_cannot_serve_stops_the_fetch() {
    let prices = Prices::of(&[(UST, 98.5, as_of())]);
    let master = Master::holding(&[], None);
    let err = curves_on(as_of())
        .with_data_source(Some(
            DataSource::new(prices.clone()).with_securities(master),
        ))
        .fetch_keys(&[("bond_quote", UST)])
        .expect_err("no security");
    assert!(
        matches!(
            &err,
            SnapshotError::Securities(SecurityFillError::Unanswered(ids)) if ids == &vec![UST.to_owned()]
        ),
        "{err}"
    );
    assert!(err.to_string().contains(UST), "{err}");
    assert_eq!(prices.calls(), 0);

    // With no security port at all, the identifier is unanswered the same way.
    let err = sourced(curves_on(as_of()), &prices)
        .fetch_keys(&[("security", UST)])
        .expect_err("no port");
    assert!(matches!(err, SnapshotError::Securities(_)), "{err}");
    assert_eq!(prices.calls(), 0);
}

// --- Filling securities also fetches their quotes ----------------------------------

#[test]
fn static_and_quote_arrive_from_one_source_call() {
    let prices = Prices::of(&[]);
    let master = Master::holding(&[UST], Some(98.5));
    let filled = sourced(curves_on(as_of()), &prices)
        .with_securities_from(&[UST], master.as_ref(), true)
        .expect("filled");
    assert!(filled.has(helixrs::MarketKind::Security, UST));
    assert_eq!(
        filled.try_bond_quote(UST),
        Some((98.5, BondMeasure::CleanPrice))
    );
    assert!(filled.has(helixrs::MarketKind::SecuritySpread, UST));
    assert_eq!(master.asks().len(), 1);
    assert_eq!(prices.calls(), 0, "the market-data port is not called");
    assert_eq!(
        filled.last_fetch().rows,
        [("bond_quote", UST.to_owned(), "answered", String::new())]
    );
}

#[test]
fn a_source_answering_only_statics_still_yields_quotes() {
    let prices = Prices::of(&[(UST, 98.5, as_of())]);
    let master = Master::holding(&[UST], None);
    let filled = sourced(curves_on(as_of()), &prices)
        .with_securities_from(&[UST], master.as_ref(), true)
        .expect("filled");
    assert_eq!(
        filled.try_bond_quote(UST),
        Some((98.5, BondMeasure::CleanPrice))
    );
    assert!(filled.has(helixrs::MarketKind::SecuritySpread, UST));
    assert_eq!((master.asks().len(), prices.calls()), (1, 1));
    let asked = prices.asked.lock().expect("no poisoned test lock");
    assert_eq!(asked[0].0.bond_quotes, [UST.to_owned()]);
    assert!(asked[0].0.strips.is_empty(), "no curve is fetched");
}

#[test]
fn the_quote_is_for_the_markets_date() {
    let past = d(2026, 9, 1);
    let prices = Prices::of(&[(UST, 97.25, past)]);
    let master = Master::holding(&[UST], None);
    let filled = sourced(curves_on(past), &prices)
        .with_securities_from(&[UST], master.as_ref(), true)
        .expect("filled");
    assert_eq!(
        master.asks(),
        [SecurityAsk {
            ids: vec![UST.to_owned()],
            quotes_as_of: Some(past),
            names_as_of: Some(past),
        }]
    );
    let asked = prices.asked.lock().expect("no poisoned test lock");
    assert_eq!((asked[0].0.as_of, asked[0].1), (past, past));
    assert_eq!(
        filled.try_bond_quote(UST),
        Some((97.25, BondMeasure::CleanPrice))
    );
}

#[test]
fn quotes_are_declined() {
    let prices = Prices::of(&[(UST, 98.5, as_of())]);
    let master = Master::holding(&[UST], Some(98.5));
    let filled = sourced(curves_on(as_of()), &prices)
        .with_securities_from(&[UST], master.as_ref(), false)
        .expect("filled");
    assert!(filled.has(helixrs::MarketKind::Security, UST));
    assert_eq!(filled.try_bond_quote(UST), None);
    assert_eq!(master.asks()[0].quotes_as_of, None);
    assert_eq!(prices.calls(), 0);
    assert!(filled.last_fetch().rows.is_empty());
}

#[test]
fn an_undated_market_fills_statics_only() {
    let prices = Prices::of(&[(UST, 98.5, as_of())]);
    let master = Master::holding(&[UST], Some(98.5));
    let filled = MarketContext::undated()
        .with_data_source(Some(DataSource::new(prices.clone())))
        .with_securities_from(&[UST], master.as_ref(), true)
        .expect("filled");
    assert!(filled.has(helixrs::MarketKind::Security, UST));
    assert_eq!(master.asks()[0].quotes_as_of, None);
    assert_eq!(prices.calls(), 0);
}

#[test]
fn an_unanswered_quote_does_not_lose_the_static() {
    let prices = Prices::of(&[(UST, 98.5, as_of())]);
    let master = Master::holding(&[UST, OTHER], None);
    let filled = sourced(curves_on(as_of()), &prices)
        .with_securities_from(&[UST, OTHER], master.as_ref(), true)
        .expect("the statics are its purpose");
    assert!(
        filled.has(helixrs::MarketKind::Security, UST)
            && filled.has(helixrs::MarketKind::Security, OTHER)
    );
    assert!(filled.has(helixrs::MarketKind::BondQuote, UST));
    assert_eq!(filled.try_bond_quote(OTHER), None);
    assert_eq!(
        filled.last_fetch().rows,
        [
            ("bond_quote", UST.to_owned(), "answered", String::new()),
            (
                "bond_quote",
                OTHER.to_owned(),
                "missing",
                "not answered".to_owned()
            ),
        ]
    );
    assert_eq!(prices.calls(), 1, "one call for every quote left over");

    // Asked again, only the quote still wanting is asked for.
    let again = filled
        .with_securities_from(&[UST, OTHER], master.as_ref(), true)
        .expect("filled");
    assert_eq!(master.asks().len(), 1, "both statics are held");
    let asked = prices.asked.lock().expect("no poisoned test lock");
    assert_eq!(asked[1].0.bond_quotes, [OTHER.to_owned()]);
    assert_eq!(again.last_fetch().rows.len(), 1);
}

#[test]
fn a_quote_without_its_discount_curve_is_reported() {
    let prices = Prices::of(&[(UST, 98.5, as_of())]);
    let master = Master::holding(&[UST], None);
    let no_curve = MarketContext::new(as_of()).with_data_source(Some(DataSource::new(prices)));
    let filled = no_curve
        .with_securities_from(&[UST], master.as_ref(), true)
        .expect("the static is held");
    assert!(filled.has(helixrs::MarketKind::Security, UST));
    assert_eq!(filled.try_bond_quote(UST), None);
    assert!(
        !filled.has(helixrs::MarketKind::Discount, "USD"),
        "no curve is fetched"
    );
    let rows = &filled.last_fetch().rows;
    assert_eq!(rows.len(), 1);
    let (family, key, status, reason) = &rows[0];
    assert_eq!(
        (*family, key.as_str(), *status),
        ("bond_quote", UST, "unbound")
    );
    assert!(reason.contains("discount(USD)"), "{reason}");
}

/// Pinning the discount curve again solves every held quote over the new
/// curve: each spread is the one that quote solves to when bound alone on a
/// market already holding that curve, to the bit, and a quote on another
/// measure keeps its place among them.
#[test]
fn a_repin_solves_each_held_quote_as_binding_it_alone_does() {
    let ids: Vec<String> = (0..40).map(|i| format!("US00000000{i:02}")).collect();
    let quote = |i: usize| {
        let step = f64::from(u32::try_from(i).expect("small"));
        match i % 3 {
            0 => (97.0 + 0.2 * step, BondMeasure::CleanPrice),
            1 => (98.5 + 0.1 * step, BondMeasure::DirtyPrice),
            _ => (0.04 + 0.0002 * step, BondMeasure::Yield),
        }
    };
    let held = ids.iter().enumerate().fold(
        curves_on(as_of())
            .with_securities(ids.iter().map(|id| stat(id)))
            .expect("no conflict"),
        |market, (i, id)| {
            let (value, measure) = quote(i);
            market.with_bond_quote(id, value, measure).expect("solves")
        },
    );
    let moved = held.with_discount(usd_key(), flat(as_of(), 0.047));
    for (i, id) in ids.iter().enumerate() {
        let (value, measure) = quote(i);
        let alone = MarketContext::new(as_of())
            .with_data_source(None)
            .with_discount(usd_key(), flat(as_of(), 0.047))
            .with_securities([stat(id)])
            .expect("no conflict")
            .with_bond_quote(id, value, measure)
            .expect("solves");
        assert_eq!(
            pinned(&moved, id).to_bits(),
            pinned(&alone, id).to_bits(),
            "{id}"
        );
    }
}
