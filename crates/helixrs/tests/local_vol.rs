//! Dupire local volatility: the flat surface reads back its volatility, the
//! calendar and butterfly failures are reported where they are, and the
//! surface refuses the questions it cannot answer. Every surface is synthetic.

use helixrs::{
    DeltaConvention, ListedVolError, ListedVolSlice, ListedVolSurface, LocalVolError,
    LocalVolIssue, OptionQuoteConvention, SviParameters, local_vol, local_vol_regions,
};
use jiff::{SignedDuration, Timestamp};

const HOUR: f64 = 1.0 / (365.0 * 24.0);

fn at(hours: f64) -> Timestamp {
    let start: Timestamp = "2026-12-28T08:00:00Z".parse().unwrap();
    start + SignedDuration::from_secs_f64(hours * 3600.0)
}

fn slice(hours: f64, forward: f64, svi: SviParameters) -> ListedVolSlice {
    ListedVolSlice {
        expiry: at(hours),
        time: at(0.0),
        forward,
        discount: 1.0,
        quote_convention: OptionQuoteConvention::Vol,
        svi,
    }
}

fn surface(slices: Vec<ListedVolSlice>) -> ListedVolSurface {
    ListedVolSurface::new("BTC", "USDC", DeltaConvention::Fwd, slices).unwrap()
}

/// A grid of log-moneyness, from -1 to 1 in steps of 0.05.
fn grid() -> Vec<f64> {
    (-20..=20).map(|i| 0.05 * f64::from(i)).collect()
}

#[test]
fn a_flat_surface_reads_back_its_volatility() {
    // Total variance flat in log-moneyness: each expiry is vol 0.5 from now.
    let sigma = 0.5;
    let flat =
        |hours: f64| SviParameters::new(sigma * sigma * hours * HOUR, 0.0, 0.0, 0.0, 1.0).unwrap();
    let surf = surface(vec![
        slice(168.0, 100_000.0, flat(168.0)),
        slice(336.0, 100_200.0, flat(336.0)),
        slice(720.0, 101_000.0, flat(720.0)),
    ]);
    for hours in [200.0, 336.0, 500.0, 900.0] {
        for strike in [70_000.0, 100_000.0, 130_000.0] {
            let v = local_vol(&surf, at(hours), strike).unwrap();
            assert!(
                (v - sigma).abs() < 1e-9,
                "local vol {v} at {hours}h, strike {strike}"
            );
        }
    }
    assert_eq!(local_vol_regions(&surf, &grid()).unwrap(), []);
}

#[test]
fn a_calendar_fall_is_reported_between_the_expiries() {
    // Vol 0.9 for 168 hours, then 0.5 for 336: total variance falls with time
    // near the money.
    let smile = |vol: f64, hours: f64| {
        let w = vol * vol * hours * HOUR;
        SviParameters::new(w, 0.0, 0.0, 0.0, 1.0).unwrap()
    };
    let surf = surface(vec![
        slice(168.0, 100_000.0, smile(0.90, 168.0)),
        slice(336.0, 100_000.0, smile(0.50, 336.0)),
    ]);
    let regions = local_vol_regions(&surf, &grid()).unwrap();
    assert!(!regions.is_empty());
    assert!(
        regions
            .iter()
            .all(|r| r.issue == LocalVolIssue::CalendarFall)
    );
    assert!(regions.iter().all(|r| r.amount < 0.0));
    // At the listed expiry the fall on its left is not averaged away by the
    // rising slope on its right: the at-the-money point is still reported.
    let at_expiry = regions
        .iter()
        .find(|r| r.expiry == at(336.0) && r.log_moneyness == 0.0)
        .expect("the 336h expiry reports its left-hand fall at the money");
    assert!(at_expiry.amount < -0.2, "{at_expiry:?}");
    // Inside the fall, the local vol is refused with the same region.
    let inside = local_vol(&surf, at(250.0), 100_000.0).unwrap_err();
    assert!(matches!(
        inside,
        LocalVolError::Invalid(r) if r.issue == LocalVolIssue::CalendarFall
    ));
    // Before the first expiry the surface's own smile is sound.
    assert!(local_vol(&surf, at(100.0), 100_000.0).is_ok());
}

#[test]
fn a_butterfly_failure_is_reported_where_the_arbitrage_check_finds_it() {
    // The same Vogt smile that the arbitrage check flags (see listed_vol.rs).
    let vogt = SviParameters::new(-0.0410, 0.1331, 0.3060, 0.3586, 0.4153).unwrap();
    let surf = surface(vec![slice(8_760.0, 100.0, vogt)]);
    let arbitrage = surf.arbitrage();
    assert_eq!(arbitrage.len(), 1, "{arbitrage:?}");
    let found = arbitrage[0].log_moneyness;

    let regions = local_vol_regions(&surf, &grid()).unwrap();
    assert!(!regions.is_empty());
    assert!(
        regions
            .iter()
            .all(|r| r.issue == LocalVolIssue::NonPositiveDenominator && r.amount <= 0.0)
    );
    let nearest = regions
        .iter()
        .map(|r| (r.log_moneyness - found).abs())
        .fold(f64::INFINITY, f64::min);
    assert!(
        nearest <= 0.1,
        "failure at {found}, nearest region {nearest} away"
    );
}

#[test]
fn the_surface_refuses_strikes_and_expiries_it_cannot_answer() {
    let flat = SviParameters::new(0.04, 0.0, 0.0, 0.0, 1.0).unwrap();
    let surf = surface(vec![slice(168.0, 100_000.0, flat)]);
    assert!(matches!(
        local_vol(&surf, at(168.0), -1.0),
        Err(LocalVolError::Surface(ListedVolError::InvalidNumber { .. }))
    ));
    assert!(matches!(
        local_vol(&surf, at(0.0), 100_000.0),
        Err(LocalVolError::Surface(ListedVolError::Expired { .. }))
    ));
}
