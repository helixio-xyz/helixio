# Helixio

Open source · Apache 2.0

**Fixed income, differentiated.** AI-driven fixed income analytics. One pass turns market quotes into curves, prices and risk. Open source, in Python or Rust.

## Helixio 0.2.2

This release explains intraday P&L and corrects P&L totals from 0.2.0. It
replaces 0.2.1, which has the same code. PyPI has wheels only for both.

**If you used `explain_pnl` across days or `carry_roll` in 0.2.0, rerun them.**
Both left out cash paid inside the window by products without a cashflow
table, such as callable bonds, caps, FX forwards and swaps, and options
reaching expiry. Values and risk were not affected.

- **Intraday P&L.** `risk.explain_intraday_pnl` explains perpetuals, spot
  holdings and listed options between two UTC times, from your own marks,
  fills and cash. See the [guide](https://helixio.xyz/docs/intraday-pnl/).
- **Listed options.** `products.ListedOption` expires at an exact time, with
  the move before expiry split by Greek and a cash settlement.
- **Refusals.** Where a settlement inside the window cannot be determined from
  the markets, `explain_pnl` and `carry_roll` now name the trade and stop.
- **Windows ARM64.** Wheels now cover it, alongside x86-64.

The [changelog](https://github.com/helixio-xyz/helixio/blob/main/CHANGELOG.md)
lists every fix.

Pin the exact version and test it with your application before upgrading.
Even patch releases can change the Rust and Python APIs.

## Install

Python 3.12 or later:

```sh
pip install helixio==0.2.2
```

Wheels cover Linux, macOS and Windows on x86-64 and ARM64. PyPI has no
source archive for this version. On another platform, install the archive attached
to this release, which needs Rust 1.100 or later. Without a version pin, pip there
falls back to 0.2.0, which has the P&L error above. Pandas and Polars are optional.

Rust users build from this tag. There is no crates.io package.

```toml
[dependencies]
jiff = { version = "0.2.37", default-features = false, features = ["std"] }
helixrs = { git = "https://github.com/helixio-xyz/helixio", tag = "v0.2.2" }
```

## Saved markets and books

Helixio 0.2.2 uses **format 26**. The reader checks both the helixrs version
and the serialization format. Keep the original trades, quotes, fixings and
conventions, and rebuild the market and book after an upgrade. State saved by 0.2.0 or 0.2.1 does not load.

## Limitations

Open repos use the booked rate. Tri-party repos use the supplied collateral
basket. The examples use synthetic data.
