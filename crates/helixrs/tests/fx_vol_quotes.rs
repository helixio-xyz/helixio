//! FX vol surfaces through the data-source port: a demand names them by pair,
//! a source answers the numbers the interbank market quotes, and a fetch
//! dates, builds and pins the surface under the pair's FX vol template — as a
//! hand-built surface would be.

use crate::common::d;
use std::sync::Arc;

use helixrs::models::analytic::OptionKind;
use helixrs::{
    AnyInstrument, Book, CollateralSpec, CurrencyPair, Curve, DataSource, DayCountFraction,
    DeltaConvention, DeltaQuote, Demand, FxOption, FxRates, FxVolQuote, FxVolQuotes, FxVolSmile,
    FxVolSurface, Gap, MarketContext, MarketData, MarketDataSource, MarketKey, MarketKeyError,
    Period, PiecewiseDiscount, Scenario, Selector, Shift, SnapshotError, SourceError, Strike,
    Trade,
};
use jiff::civil::Date;

const NOTIONAL: f64 = 1_000_000.0;
const SPOT: f64 = 1.10;

fn as_of() -> Date {
    d(2026, 10, 15)
}

fn ccy(code: &str) -> helixrs::Currency {
    code.parse().expect("a currency")
}

fn eurusd() -> CurrencyPair {
    CurrencyPair::new(ccy("EUR"), ccy("USD"))
}

fn tenor(spelled: &str) -> Period {
    spelled.parse().expect("a tenor")
}

/// Synthetic `(tenor, ATM, 25RR, 25BF, 10RR, 10BF)` quotes in vol points.
const QUOTES: [(&str, f64, f64, f64, f64, f64); 3] = [
    ("1M", 6.0, -0.50, 0.20, -0.95, 0.70),
    ("3M", 6.20, -0.60, 0.22, -1.10, 0.75),
    ("6M", 6.40, -0.65, 0.24, -1.20, 0.85),
];

/// The template's expiries for the three tenors on 15 October 2026.
fn expiry_of(spelled: &str) -> Date {
    match spelled {
        "1M" => d(2026, 11, 17),
        "3M" => d(2027, 1, 14),
        "6M" => d(2027, 4, 15),
        other => panic!("no expiry for {other}"),
    }
}

/// Every quote of [`QUOTES`] as a source answers it, less those in `omit`.
fn answered(omit: &[(&str, FxVolQuote)]) -> FxVolQuotes {
    let mut entries = Vec::new();
    for (t, atm, rr25, bf25, rr10, bf10) in QUOTES {
        for (quote, value) in [
            (FxVolQuote::Atm, atm),
            (FxVolQuote::RiskReversal(25), rr25),
            (FxVolQuote::Butterfly(25), bf25),
            (FxVolQuote::RiskReversal(10), rr10),
            (FxVolQuote::Butterfly(10), bf10),
        ] {
            if !omit.iter().any(|(o, q)| *o == t && *q == quote) {
                entries.push((tenor(t), quote, value / 100.0));
            }
        }
    }
    FxVolQuotes {
        pair: eurusd(),
        observed: d(2026, 10, 14),
        entries,
    }
}

/// The same quotes built by hand into a surface at the template's dates:
/// the wings from ATM, RR and BF, independently of the fetch's own rule.
fn hand_built(with_ten_delta: bool) -> FxVolSurface {
    let smiles = QUOTES
        .iter()
        .map(|(t, atm, rr25, bf25, rr10, bf10)| {
            let (atm, rr25, bf25, rr10, bf10) = (
                atm / 100.0,
                rr25 / 100.0,
                bf25 / 100.0,
                rr10 / 100.0,
                bf10 / 100.0,
            );
            let mut nodes = vec![
                (DeltaQuote::Put(0.25), atm + bf25 - rr25 / 2.0),
                (DeltaQuote::Atm, atm),
                (DeltaQuote::Call(0.25), atm + bf25 + rr25 / 2.0),
            ];
            if with_ten_delta {
                nodes.push((DeltaQuote::Put(0.10), atm + bf10 - rr10 / 2.0));
                nodes.push((DeltaQuote::Call(0.10), atm + bf10 + rr10 / 2.0));
            }
            (expiry_of(t), FxVolSmile::new(&nodes).expect("well formed"))
        })
        .collect();
    FxVolSurface::new(eurusd(), DeltaConvention::Spot, as_of(), smiles)
        .expect("well formed")
        .with_day_count(DayCountFraction::Act365Fixed)
}

fn flat(rate: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2033, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(as_of(), date);
            (date, (-rate * t).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(as_of(), &pillars).expect("flat"),
    ))
}

/// Curves and the spot, no surface.
fn market() -> MarketContext {
    MarketContext::new(as_of())
        .with_discount(CollateralSpec::Currency(ccy("USD")), flat(0.040))
        .with_discount(CollateralSpec::Currency(ccy("EUR")), flat(0.024))
        .with_fx_rates(FxRates::from_quotes(&[(eurusd(), SPOT)]).expect("well formed"))
}

fn option(base: &str, quote: &str, strike: f64) -> AnyInstrument {
    AnyInstrument::FxOption(FxOption::new(
        ccy(base),
        ccy(quote),
        NOTIONAL,
        OptionKind::Call,
        d(2027, 1, 14),
        d(2027, 1, 19),
        Strike::Absolute(strike),
    ))
}

fn book(instrument: AnyInstrument) -> Book {
    Book::new().with(Trade::new("OPT", instrument, 1.0))
}

fn value(market: &MarketContext, b: &Book) -> f64 {
    let lifted = market.lift::<f64>();
    b.npv_with(&market.view(&lifted).expect("layout"))
        .expect("values")
}

/// A desk answering the FX vol quotes it was given for every pair asked.
struct VolDesk {
    quotes: Option<FxVolQuotes>,
}

impl MarketDataSource for VolDesk {
    fn fetch(&self, demand: &Demand, _: Date) -> Result<MarketData, SourceError> {
        Ok(MarketData {
            fx_vols: self
                .quotes
                .iter()
                .filter(|q| demand.fx_vols.contains(&q.pair))
                .cloned()
                .collect(),
            ..MarketData::default()
        })
    }
}

fn sourced(quotes: Option<FxVolQuotes>) -> MarketContext {
    market().with_data_source(Some(DataSource::new(Arc::new(VolDesk { quotes }))))
}

// --- The demand ------------------------------------------------------------------

#[test]
fn an_eurusd_option_demands_its_surface_and_not_as_out_of_scope() {
    let demand = market()
        .demand(&book(option("EUR", "USD", 1.105)))
        .expect("a demand");
    assert_eq!(demand.fx_vols, vec![eurusd()]);
    assert!(
        !demand.out_of_scope.iter().any(|l| l.starts_with("fx-vol")),
        "{:?}",
        demand.out_of_scope
    );
    assert!(demand.asks());
}

#[test]
fn a_held_surface_is_not_demanded() {
    let held = market().with_fx_vols(hand_built(false));
    let demand = held
        .demand(&book(option("EUR", "USD", 1.105)))
        .expect("a demand");
    assert!(demand.fx_vols.is_empty());
    assert!(!demand.out_of_scope.iter().any(|l| l.starts_with("fx-vol")));
}

#[test]
fn a_pair_without_a_template_stays_out_of_scope() {
    let demand = market()
        .demand(&book(option("GBP", "USD", 1.30)))
        .expect("a demand");
    assert!(demand.fx_vols.is_empty());
    assert!(
        demand.out_of_scope.contains(&"fx-vol(GBP/USD)".to_owned()),
        "{:?}",
        demand.out_of_scope
    );
}

// --- Keys ------------------------------------------------------------------------

#[test]
fn an_fx_vol_key_reads_and_demands_the_surface() {
    let key = MarketKey::parse("fx_vol", "EUR/USD").expect("a key");
    assert_eq!(key, MarketKey::FxVol(eurusd()));
    assert_eq!((key.kind(), key.key()), ("fx_vol", "EUR/USD".to_owned()));
    let demand = market()
        .demand_of(&[("fx_vol", "EUR/USD")])
        .expect("a demand");
    assert_eq!(demand.fx_vols, vec![eurusd()]);
    assert!(MarketKey::KINDS.contains(&"fx_vol"));
}

#[test]
fn a_fetched_surface_s_contents_row_parses_back_to_its_key() {
    let fetched = sourced(Some(answered(&[])))
        .fetch_keys(&[("fx_vol", "EUR/USD")])
        .expect("fetches");
    let rows: Vec<(&str, String)> = fetched
        .contents()
        .into_iter()
        .filter(|(kind, _)| *kind == "fx_vol")
        .collect();
    assert_eq!(rows, vec![("fx_vol", "EUR/USD".to_owned())]);
    let parsed = MarketKey::parse("fx_vol", &rows[0].1).expect("parses");
    assert_eq!(
        (parsed.kind(), parsed.key()),
        ("fx_vol", "EUR/USD".to_owned())
    );
}

#[test]
fn an_fx_vol_key_for_a_pair_without_a_template_is_refused_before_the_source() {
    let refused = sourced(Some(answered(&[])))
        .fetch_keys(&[("fx_vol", "GBP/USD")])
        .expect_err("no template for GBP/USD");
    match refused {
        SnapshotError::Key(MarketKeyError::Malformed { kind, key, reason }) => {
            assert_eq!((kind, key.as_str()), ("fx_vol", "GBP/USD"));
            assert!(reason.contains("GBP/USD"), "{reason}");
        }
        other => panic!("expected a key refusal, got {other}"),
    }
}

// --- The build -------------------------------------------------------------------

#[test]
fn a_fetched_surface_is_the_hand_built_one_and_prices_alike() {
    let fetched = sourced(Some(answered(&[])))
        .fetch_keys(&[("fx_vol", "EUR/USD")])
        .expect("fetches");
    let surface = fetched.fx_vols(eurusd()).expect("pinned");
    let by_hand = hand_built(true);
    assert_eq!(surface.expiries(), by_hand.expiries());
    assert_eq!(surface.quotes(), by_hand.quotes());
    assert_eq!(surface.convention(), DeltaConvention::Spot);
    assert_eq!(surface.day_count(), DayCountFraction::Act365Fixed);
    for (a, b) in surface.parameters().iter().zip(by_hand.parameters()) {
        assert!((a - b).abs() < 1e-15, "{a} vs {b}");
    }
    // The same option on the two markets, and its vega to a parallel move.
    let held = market().with_fx_vols(by_hand);
    let b = book(option("EUR", "USD", 1.105));
    assert!((value(&fetched, &b) - value(&held, &b)).abs() < 1e-9);
    let bump = |m: &MarketContext| {
        let scenario = Scenario::new("vol").with(
            "fx_vol(EUR/USD)".parse::<Selector>().expect("a selector"),
            Shift::Parallel(0.0001),
        );
        value(&m.under(&scenario).expect("applies"), &b) - value(m, &b)
    };
    assert!((bump(&fetched) - bump(&held)).abs() < 1e-9);
}

#[test]
fn a_risk_reversal_shift_moves_a_fetched_surface_s_wings_apart() {
    let fetched = sourced(Some(answered(&[])))
        .fetch_keys(&[("fx_vol", "EUR/USD")])
        .expect("fetches");
    let moved = fetched
        .under(&Scenario::new("skew").with(
            "fx_rr(EUR/USD)".parse::<Selector>().expect("a selector"),
            Shift::Parallel(0.002),
        ))
        .expect("applies");
    let (before, after) = (
        fetched.fx_vols(eurusd()).expect("pinned"),
        moved.fx_vols(eurusd()).expect("pinned"),
    );
    for expiry in before.expiries() {
        let (b, a) = (
            before.smile(*expiry).expect("a smile"),
            after.smile(*expiry).expect("a smile"),
        );
        let at = |s: &FxVolSmile, q: DeltaQuote| {
            s.vols()[s.quotes().iter().position(|x| *x == q).expect("quoted")]
        };
        let spread = |s: &FxVolSmile| at(s, DeltaQuote::Call(0.25)) - at(s, DeltaQuote::Put(0.25));
        assert!((spread(a) - spread(b) - 0.002).abs() < 1e-15);
        assert_eq!(at(a, DeltaQuote::Atm), at(b, DeltaQuote::Atm));
    }
}

#[test]
fn a_book_fetch_fills_its_surface() {
    let b = book(option("EUR", "USD", 1.105));
    let fetched = sourced(Some(answered(&[]))).fetch(&b).expect("fetches");
    assert!(fetched.fx_vols(eurusd()).is_ok());
    let rows = &fetched.last_fetch().rows;
    let row = rows
        .iter()
        .find(|r| r.0 == "fx_vol")
        .expect("an fx_vol row");
    assert_eq!(
        (row.1.as_str(), row.2, row.3.as_str()),
        ("EUR/USD", "answered", "")
    );
}

// --- What is left out ------------------------------------------------------------

#[test]
fn a_tenor_without_its_butterfly_is_left_out_and_reported() {
    let fetched = sourced(Some(answered(&[("6M", FxVolQuote::Butterfly(25))])))
        .fetch_keys(&[("fx_vol", "EUR/USD")])
        .expect("fetches");
    let surface = fetched.fx_vols(eurusd()).expect("pinned");
    assert_eq!(surface.expiries(), &[expiry_of("1M"), expiry_of("3M")]);
    let row = fetched
        .last_fetch()
        .rows
        .iter()
        .find(|r| r.0 == "fx_vol")
        .expect("an fx_vol row")
        .clone();
    assert_eq!(row.2, "answered");
    assert!(row.3.contains("6M left out: no 25BF"), "{}", row.3);
}

#[test]
fn a_missing_ten_delta_quote_drops_the_ten_delta_wings_everywhere() {
    let fetched = sourced(Some(answered(&[("1M", FxVolQuote::RiskReversal(10))])))
        .fetch_keys(&[("fx_vol", "EUR/USD")])
        .expect("fetches");
    let surface = fetched.fx_vols(eurusd()).expect("pinned");
    assert_eq!(
        surface.quotes(),
        &[
            DeltaQuote::Put(0.25),
            DeltaQuote::Atm,
            DeltaQuote::Call(0.25)
        ]
    );
    assert_eq!(surface.expiries().len(), 3);
    let reason = fetched
        .last_fetch()
        .rows
        .iter()
        .find(|r| r.0 == "fx_vol")
        .expect("an fx_vol row")
        .3
        .clone();
    assert!(reason.contains("10-delta wings left out: 1M"), "{reason}");
}

#[test]
fn atm_alone_is_a_gap() {
    let omit: Vec<(&str, FxVolQuote)> = QUOTES
        .iter()
        .flat_map(|(t, ..)| {
            [
                (*t, FxVolQuote::RiskReversal(25)),
                (*t, FxVolQuote::Butterfly(25)),
                (*t, FxVolQuote::RiskReversal(10)),
                (*t, FxVolQuote::Butterfly(10)),
            ]
        })
        .collect();
    let refused = sourced(Some(answered(&omit)))
        .fetch_keys(&[("fx_vol", "EUR/USD")])
        .expect_err("no complete tenor");
    match refused {
        SnapshotError::Gaps(gaps) => assert_eq!(gaps, vec![Gap::FxVol("EUR/USD".to_owned())]),
        other => panic!("expected a gap, got {other}"),
    }
}

#[test]
fn no_answer_is_a_gap_named_by_the_pair() {
    let refused = sourced(None)
        .fetch(&book(option("EUR", "USD", 1.105)))
        .expect_err("nothing answered");
    match refused {
        SnapshotError::Gaps(gaps) => {
            assert_eq!(gaps, vec![Gap::FxVol("EUR/USD".to_owned())]);
            assert_eq!(gaps[0].to_string(), "fx_vol EUR/USD");
        }
        other => panic!("expected a gap, got {other}"),
    }
}

#[test]
fn a_tenor_beyond_the_template_is_refused_by_name() {
    let mut quotes = answered(&[]);
    quotes.entries.push((tenor("2Y"), FxVolQuote::Atm, 0.07));
    let refused = sourced(Some(quotes))
        .fetch_keys(&[("fx_vol", "EUR/USD")])
        .expect_err("2Y is beyond the template");
    let message = refused.to_string();
    assert!(
        message.contains("EUR/USD") && message.contains("2Y"),
        "{message}"
    );
}

// --- An option under one collateral, and the spot in a book's demand -------------

fn under_usd(option: AnyInstrument) -> AnyInstrument {
    let AnyInstrument::FxOption(o) = option else {
        panic!("an option")
    };
    AnyInstrument::FxOption(o.with_collateral(
        CollateralSpec::under_csa(ccy("EUR"), ccy("USD")),
        CollateralSpec::Currency(ccy("USD")),
    ))
}

#[test]
fn an_option_under_usd_collateral_demands_eur_under_usd() {
    let empty = MarketContext::new(as_of());
    let own = empty
        .demand(&book(option("EUR", "USD", 1.105)))
        .expect("a demand");
    let keys = |d: &Demand| d.keys.iter().map(ToString::to_string).collect::<Vec<_>>();
    assert_eq!(keys(&own), vec!["EUR", "USD"]);
    let option = under_usd(option("EUR", "USD", 1.105));
    let under = empty.demand(&book(option.clone())).expect("a demand");
    assert!(
        keys(&under).contains(&"EUR-CSA-USD".to_owned()),
        "{:?}",
        keys(&under)
    );
    assert!(keys(&under).contains(&"USD".to_owned()));
    // The option's own curves. EUR's own curve may be demanded too, as a
    // peer of the EUR-CSA-USD recipe's basis segment, not by the option.
    let AnyInstrument::FxOption(o) = &option else {
        unreachable!()
    };
    assert_eq!(
        (
            o.base_collateral.to_string(),
            o.quote_collateral.to_string()
        ),
        ("EUR-CSA-USD".to_owned(), "USD".to_owned())
    );
}

#[test]
fn an_fx_product_demands_its_spot_unless_held() {
    let forward = AnyInstrument::FxForward(helixrs::FxForward::new(
        ccy("EUR"),
        ccy("USD"),
        NOTIONAL,
        1.10,
        d(2027, 1, 19),
    ));
    let bare = MarketContext::new(as_of())
        .with_discount(CollateralSpec::Currency(ccy("USD")), flat(0.040))
        .with_discount(CollateralSpec::Currency(ccy("EUR")), flat(0.024));
    let demand = bare.demand(&book(forward.clone())).expect("a demand");
    assert_eq!(demand.fx, vec![eurusd()]);
    let held = bare.with_fx_rates(
        FxRates::from_quotes(&[(eurusd().inverse(), 1.0 / SPOT)]).expect("well formed"),
    );
    assert!(held.demand(&book(forward)).expect("a demand").fx.is_empty());
}

/// A desk answering the spot and the surface.
struct SpotAndVols;

impl MarketDataSource for SpotAndVols {
    fn fetch(&self, demand: &Demand, _: Date) -> Result<MarketData, SourceError> {
        Ok(MarketData {
            fx: demand
                .fx
                .iter()
                .filter(|p| **p == eurusd())
                .map(|p| helixrs::FxSpot {
                    pair: *p,
                    rate: SPOT,
                    observed: d(2026, 10, 14),
                })
                .collect(),
            fx_vols: vec![answered(&[])],
            ..MarketData::default()
        })
    }
}

#[test]
fn an_option_fetched_for_its_book_alone_values() {
    let bare = MarketContext::new(as_of())
        .with_discount(CollateralSpec::Currency(ccy("USD")), flat(0.040))
        .with_discount(CollateralSpec::Currency(ccy("EUR")), flat(0.024))
        .with_data_source(Some(DataSource::new(Arc::new(SpotAndVols))));
    let b = book(option("EUR", "USD", 1.105));
    let fetched = bare.fetch(&b).expect("fetches");
    assert!(value(&fetched, &b) > 0.0);
}

// --- Saved state -------------------------------------------------------------------

#[cfg(feature = "serde")]
#[test]
fn a_fetched_surface_and_its_quotes_survive_a_save_and_load() {
    let built = sourced(Some(answered(&[])))
        .fetch_keys(&[("fx_vol", "EUR/USD")])
        .expect("fetches")
        .with_data_source(None);
    let bytes = helixrs::persist::to_bytes(&built).expect("a market saves");
    let back: MarketContext = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    assert_eq!(
        back.fetched().expect("the record").fx_vols,
        vec![answered(&[])]
    );
    assert_eq!(
        back.fx_vols(eurusd()).expect("pinned"),
        built.fx_vols(eurusd()).expect("pinned")
    );
}

#[test]
fn quotes_from_the_future_are_refused() {
    let mut quotes = answered(&[]);
    quotes.observed = d(2026, 10, 16);
    let refused = sourced(Some(quotes))
        .fetch_keys(&[("fx_vol", "EUR/USD")])
        .expect_err("stamped after the market");
    assert!(
        matches!(refused, SnapshotError::FromTheFuture { .. }),
        "{refused}"
    );
}
