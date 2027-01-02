//! Reading price probabilities from an option chain, in five steps — the Rust
//! twin of `examples/python/workflows/read_price_probabilities.py`, step for step.
//!
//! What it is: a desk has one expiry's bids and asks on a share, and no forward.
//! It cleans the quotes, infers the forward, fits a smile and asks how likely the
//! share is to end below or above a price.
//!
//! Convention: quotes are premiums per share. Expiries are UTC times and a year
//! is 365 days. Probabilities are those option prices imply, under the forward
//! measure. They carry a risk premium and are not a forecast.
//!
//! What it shows:
//!   1. raw quotes to a chain, with the forward from calls and puts at one strike;
//!   2. a smile with no negative density;
//!   3. the chance of ending below, above and between prices, and quantiles;
//!   4. the moments of the price;
//!   5. the data of a smile chart and a probability chart.
//!
//! Limitations: the early-exercise premium of an American option is not removed.
//!
//! Market: made-up data for illustration.
//!
//! Run:  cargo run -p helixio-examples --example workflows-read_price_probabilities

use helixrs::{
    Column, DeltaConvention, ListedVolSpec, MarketOptionQuote, OptionKind, QuoteRules,
    QuoteWeighting, Records, calibrate_listed_vols, prepare_option_chain,
};
use jiff::{SignedDuration, Timestamp};

/// Strike, call bid and ask, put bid and ask. The 260 call is crossed.
const QUOTES: [[f64; 5]; 11] = [
    [200.0, 53.40, 53.80, 1.16, 1.20],
    [210.0, 44.20, 44.60, 1.80, 1.86],
    [220.0, 35.45, 35.75, 2.88, 2.94],
    [230.0, 27.35, 27.55, 4.62, 4.70],
    [240.0, 20.15, 20.30, 7.30, 7.40],
    [250.0, 14.10, 14.20, 11.15, 11.25],
    [260.0, 9.50, 9.30, 16.35, 16.50],
    [270.0, 5.82, 5.90, 22.65, 22.90],
    [280.0, 3.48, 3.54, 30.15, 30.50],
    [290.0, 2.00, 2.06, 38.55, 38.95],
    [300.0, 1.12, 1.16, 47.55, 48.05],
];

/// The first number of a table's column.
fn number(table: &Records, column: &str) -> f64 {
    table.column(column).and_then(Column::numbers).unwrap()[0]
}

/// The first text of a table's column.
fn text<'a>(table: &'a Records, column: &str) -> &'a str {
    &table.column(column).and_then(Column::text).unwrap()[0]
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // --- 1. The chain ------------------------------------------------------------
    let now: Timestamp = "2026-12-28T21:00:00Z".parse()?;
    let expiry = now + SignedDuration::from_hours(24 * 81);
    let quotes: Vec<MarketOptionQuote> = QUOTES
        .iter()
        .flat_map(|&[strike, call_bid, call_ask, put_bid, put_ask]| {
            [
                (OptionKind::Call, call_bid, call_ask),
                (OptionKind::Put, put_bid, put_ask),
            ]
            .map(|(kind, bid, ask)| MarketOptionQuote {
                strike,
                kind,
                bid: Some(bid),
                ask: Some(ask),
                last: None,
                volume: None,
                time: None,
            })
        })
        .collect();
    let rules = QuoteRules {
        weighting: QuoteWeighting::Spread,
        ..QuoteRules::default()
    };
    let ready = prepare_option_chain(expiry, now, None, 0.991, &quotes, &rules)?;
    let found = ready.implied_forward.expect("no forward was given");
    println!(
        "forward {:.2} from {} strikes, between {:.2} and {:.2}",
        found.forward, found.strikes, found.low, found.high
    );
    let rejected = ready.rejected_records();
    println!(
        "rejected {:.0} {}: {}",
        number(&rejected, "strike"),
        text(&rejected, "kind"),
        text(&rejected, "reason")
    );

    // --- 2. The smile ------------------------------------------------------------
    let spec = ListedVolSpec {
        butterfly_free: true,
        ..ListedVolSpec::default()
    };
    let fit = calibrate_listed_vols("SYN", "USD", DeltaConvention::Fwd, &[ready.chain], &spec)?;
    let price = fit.svi.distribution(expiry)?;
    println!(
        "RMS error {:.2} vol points",
        number(&fit.parameters(), "rms_error") * 100.0
    );
    println!("negative probability {:.4}", price.negative_probability());

    // --- 3. Probabilities --------------------------------------------------------
    for level in [200.0, 230.0, 250.0, 280.0] {
        println!(
            "{level:.0}: {:.1}% below, {:.1}% above",
            100.0 * price.probability_below(level),
            100.0 * price.probability_above(level)
        );
    }
    println!(
        "between 230 and 280: {:.1}%",
        100.0 * price.probability_between(230.0, 280.0)
    );
    let (low, middle, high) = (
        price.quantile(0.05)?,
        price.quantile(0.5)?,
        price.quantile(0.95)?,
    );
    println!("5% {low:.1}, median {middle:.1}, 95% {high:.1}");

    // --- 4. Moments --------------------------------------------------------------
    let moments = price.moments();
    println!(
        "mean {:.2}, standard deviation {:.1}, skewness {:.2}",
        moments.mean,
        moments.variance.sqrt(),
        moments.skewness
    );

    // --- 5. Chart data -----------------------------------------------------------
    let (smile, chances) = (
        fit.svi.vol_records(None, &[expiry])?,
        price.records(&price.prices(201, 0.001)?),
    );
    for (name, table) in [("smile", smile), ("probabilities", chances)] {
        let columns: Vec<_> = table.columns().collect();
        println!("{name}: {} rows of {}", table.len(), columns.join(", "));
    }
    assert!((price.probability_below(middle) - 0.5).abs() < 1e-12);
    Ok(())
}
