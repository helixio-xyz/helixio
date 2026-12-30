//! The Rust twin of examples/python/workflows/price_settlement_window.py.
//! Run: cargo run -p helixio-examples --example workflows-price_settlement_window
use helixrs::{
    CryptoOption, CryptoOptionLedger, DeltaConvention, IntradayFixing, IntradayFixings,
    ListedOption, ListedOptionTerms, ListedVolSlice, ListedVolSurface, OptionKind,
    OptionQuoteConvention, SettlementWindow, SviParameters,
};
use jiff::{SignedDuration, Timestamp};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // --- 1. Contract and observations ---
    let expiry: Timestamp = "2026-12-25T08:00:00Z".parse()?;
    let age = SignedDuration::from_mins(15);
    let start = expiry - age - age;
    let listed = ListedOption::new(ListedOptionTerms {
        underlying: "ETH".into(),
        quote: "USDC".into(),
        expiry,
        strike: 2000.,
        kind: OptionKind::Call,
        multiplier: 1.,
    })?;
    let option = CryptoOption::new(listed, start, "ETH/USD".into(), "USDC".into(), "USDC")?;
    let surface = ListedVolSurface::new(
        "ETH",
        "USDC",
        DeltaConvention::Fwd,
        vec![ListedVolSlice {
            time: start,
            expiry,
            forward: 2002.,
            discount: 1.,
            quote_convention: OptionQuoteConvention::Vol,
            svi: SviParameters::new(1. / 17520., 0., 0., 0., 1.)?,
        }],
    )?;
    let fixing = |time, value| IntradayFixing {
        series: "ETH/USD".into(),
        source: "synthetic".into(),
        effective_at: time,
        published_at: time,
        revision: 1,
        value,
        confidence: None,
    };
    let spot = IntradayFixings::new(vec![fixing(start, 1998.), fixing(start + age, 2010.)])?;
    let official = IntradayFixings::new(vec![fixing(expiry, 2005.)])?;

    // --- 2. Halfway ---
    let window = SettlementWindow::default();
    let mid = window.value(&option, start + age, &spot, age, Some(&surface), None)?;
    println!(
        "Reference {:.2}  Mark {:.2}  Fair {:.2}",
        mid.venue_reference, mid.venue_mark, mid.fair_value
    );

    // --- 3. Payment ---
    let end = window.value(&option, expiry, &spot, age, None, Some(&official))?;
    let mut ledger = CryptoOptionLedger::new(option);
    ledger.fill("buy", start, 1., 3., 0.)?;
    ledger.settle("expiry", expiry, -1., end.official)?;
    println!(
        "TWAP {:.2}  Official {:.2}  P&L {:.2}",
        end.running_average.unwrap(),
        end.official.unwrap(),
        ledger.cash("USDC")
    );
    Ok(())
}
