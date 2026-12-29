//! CVA and DVA of one uncollateralised SOFR swap, in five steps — the Rust twin
//! of `examples/python/collateral/swap_credit_adjustments.py`, step for step.
//!
//! What it is: a clean value assumes both parties pay. Without collateral, a
//! swap worth something to the bank is lost in part if the client defaults, and
//! the other way round. CVA is the expected loss on the client's default and
//! DVA the expected gain on the bank's own. Adjusted is clean - CVA + DVA.
//!
//! Convention: at each fixed-leg boundary the exposure is a payer or receiver
//! swaption on the swap left, struck at the swap's own rate. Until the first
//! boundary it is today's clean value. Whoever defaults first closes the trade.
//! Defaults are independent of rates, nothing is netted and no margin is held.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`. The vols, hazard rates, recoveries and trade terms are made-up
//! data for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example collateral-swap_credit_adjustments

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::{
    AnyInstrument, CreditAdjustmentRequest, CreditCurveId, Currency, DayCountFraction, FlatHazard,
    MarginAgreement, MarketContext, RateVolSurface, Result, Side, Survival, Termination,
    VolConvention, swap_credit_adjustments, template,
};

const NOTIONAL: f64 = 10e6;
const RATE: f64 = 0.0300;

/// A five-year SOFR swap at `rate`.
fn swap(rate: f64, side: Side) -> Result<AnyInstrument> {
    Ok(template("USD-SOFR-OIS")?
        .swap(MARKET_DATE)?
        .with_maturity("5Y".parse::<Termination>()?)?
        .with_notional(NOTIONAL)
        .with_fixed_rate(rate)
        .with_side(side)
        .build()?)
}

/// `amount` to the cent with thousands separators, as Python prints `,.2f`.
fn money(amount: f64) -> String {
    let text = format!("{:.2}", amount.abs());
    let (whole, cents) = text.split_once('.').expect("two decimals");
    let mut grouped = String::new();
    for (i, digit) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let sign = if amount < 0.0 { "-" } else { "" };
    format!("{sign}{grouped}.{cents}")
}

fn main() -> Result<()> {
    let bank: CreditCurveId = "BANK/SeniorUnSec/XR14/USD".parse()?;
    let client: CreditCurveId = "CLIENT/SeniorUnSec/XR14/USD".parse()?;

    // --- 1. Mark the market ------------------------------------------------------
    // Each credit curve is pinned with the recovery its hazard rate assumes. The
    // client is the weaker credit: a 3% yearly default intensity against 1%.
    let hazard = |rate: f64| -> Result<Survival> {
        let curve = FlatHazard::new(MARKET_DATE, rate, DayCountFraction::Act365Fixed)?;
        Ok(Survival::FlatHazard(curve))
    };
    let vols = RateVolSurface::new(
        vec![1.0, 5.0],
        vec![1.0, 5.0],
        &[vec![0.0110, 0.0101], vec![0.0104, 0.0100]],
        VolConvention::Normal,
    )?;
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_swaption_vols(Currency::USD, vols)
        .with_credit_curve(bank.clone(), hazard(0.01)?, Some(0.4))
        .with_credit_curve(client.clone(), hazard(0.03)?, Some(0.4));

    // --- 2. Report the adjustments -------------------------------------------------
    // The swap cannot say whether it is secured or netted, so the request does.
    let trade = swap(RATE, Side::Payer)?;
    let request = CreditAdjustmentRequest {
        reporting_party: bank,
        counterparty: client,
        own_recovery: None,
        counterparty_recovery: None,
        margin: None,
        netted_with: &[],
    };
    let report = swap_credit_adjustments(&market, &trade, &request)?;
    println!("start       end         client owes    bank owes        CVA        DVA");
    for row in &report.intervals {
        println!(
            "{}  {}  {:>11}  {:>11}  {:>9}  {:>9}",
            row.start,
            row.end,
            money(row.positive_exposure),
            money(row.negative_exposure),
            money(row.cva),
            money(row.dva)
        );
    }

    // --- 3. Reconcile --------------------------------------------------------------
    println!(
        "clean {}  CVA {}  DVA {}  adjusted {}",
        money(report.clean_npv),
        money(report.cva()),
        money(report.dva()),
        money(report.adjusted_npv())
    );
    let rows = report.records();
    let total = |key: &str| -> f64 {
        let column = rows.column(key).and_then(|c| c.numbers());
        column.expect("a numeric column").iter().sum()
    };
    assert!((total("cva") - report.cva()).abs() < 1e-6);
    assert!((total("dva") - report.dva()).abs() < 1e-6);
    let adjusted = report.clean_npv - report.cva() + report.dva();
    assert!((adjusted - report.adjusted_npv()).abs() < 1e-6);
    assert_eq!(
        report.clean_npv.to_bits(),
        trade.npv(&market)?.to_bits(),
        "the clean value is the swap's own"
    );

    // --- 4. The contractual rate matters ---------------------------------------------
    // A par swap is worth nothing to either party today. This one pays less than
    // par, so the client owes more and the par swap understates its CVA.
    let par = trade.par_rate(&market)?;
    let at_par = swap_credit_adjustments(&market, &swap(par, Side::Payer)?, &request)?;
    println!(
        "at par {:.4}%: CVA {}  DVA {}",
        par * 100.0,
        money(at_par.cva()),
        money(at_par.dva())
    );
    assert!(at_par.cva() < report.cva() && at_par.dva() > report.dva());

    // --- 5. The other side, and a margined request -----------------------------------
    let theirs =
        swap_credit_adjustments(&market, &swap(RATE, Side::Receiver)?, &request.reversed())?;
    println!(
        "client: clean {}  CVA {}  DVA {}",
        money(theirs.clean_npv),
        money(theirs.cva()),
        money(theirs.dva())
    );
    assert!((theirs.cva() - report.dva()).abs() < 1e-6);
    assert!((theirs.dva() - report.cva()).abs() < 1e-6);
    let margin = MarginAgreement::default();
    let margined = CreditAdjustmentRequest {
        margin: Some(&margin),
        ..request
    };
    match swap_credit_adjustments(&market, &trade, &margined) {
        Err(refused) => println!("margined: {refused}"),
        Ok(_) => panic!("a margined swap needs a margin model"),
    }
    Ok(())
}
