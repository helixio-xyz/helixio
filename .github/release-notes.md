# Helixio

Open source · Apache 2.0

**Fixed income, differentiated.** AI-driven fixed income analytics. One pass turns market quotes into curves, prices and risk. Open source, in Python or Rust.

## Helixio 0.3.0

This release is faster, and adds margin, perpetuals, option packages and listed
volatility surfaces.

- **Faster curves and risk.** SOFR curve solves take about 30% less time than in
  0.2.3, and net present value on one core about 40% less. Par ladders and risk by
  trade are faster too. On our benchmark every result matches 0.2.3 to the last bit.
- **Margin.** `risk.standard_margin` and `risk.portfolio_margin` give initial and
  maintenance margin under rules you state. `risk.liquidation_boundary` and
  `risk.partial_closeout` show where an account is breached and what restores it.
- **Perpetuals.** Inverse and quanto contracts, mark prices and a P&L split into
  trading, funding, fees and borrowing.
- **Options.** `products.OptionPackage`, `vols.calibrate_listed_vols`, delta-hedge
  replay, baskets and BTC and ETH options through settlement.
- **Rates and credit.** Exercise probabilities for Bermudan swaptions and callable
  swaps, and CVA and DVA of one uncollateralised swap.

Margin and perpetual results use the rules, prices and events you supply.

## Before you upgrade

- **Missing index prints are refused.** A product that reads a published inflation
  print your fixings lack now raises `MissingMarketInputError`. It used to return
  a price.
- **Saved state does not load.** Rebuild markets and books saved by 0.2.3.
- **Last digits of some risk can change.** This affects books with callable bonds,
  Bermudans, callable swaps or loans, lattice convertibles or finite-pool tranches.
  Their values do not change.
- **Rust.** `OvernightCoupon` has a new public field, `whole`, and
  `PerpetualLedger::contract` returns a `PerpetualContract`.

**Upgrading from 0.2.0?** Rerun `explain_pnl` across days and `carry_roll`. Both
left out cash paid inside the window by some products.

The [changelog](https://github.com/helixio-xyz/helixio/blob/main/CHANGELOG.md)
lists every change.

Pin the exact version and test it with your application before upgrading.
Any release can change the Rust and Python APIs.

## Install

Python 3.12 or later:

```sh
pip install helixio==0.3.0
```

Wheels cover Linux, macOS and Windows on x86-64 and ARM64. On another
platform, install the source archive attached to this release, which needs Rust
1.100 or later. Always pin the version there: without a pin, pip can fall back to
0.2.0, which has the P&L error above. Pandas and Polars are optional.

Rust users build from this tag. There is no crates.io package.

```toml
[dependencies]
jiff = { version = "0.2.37", default-features = false, features = ["std"] }
helixrs = { git = "https://github.com/helixio-xyz/helixio", tag = "v0.3.0" }
```

## Saved markets and books

Helixio 0.3.0 uses **format 27**. The reader checks both the helixrs version
and the serialization format. Keep the original trades, quotes, fixings and
conventions, and rebuild the market and book after an upgrade. State saved by an earlier version does not load.

## Limitations

Open repos use the booked rate. Tri-party repos use the supplied collateral
basket. The examples use synthetic data.
