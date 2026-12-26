# Helixio

Open source · Apache 2.0

**Fixed income, differentiated.** AI-driven fixed income analytics. One pass turns market quotes into curves, prices and risk. Open source, in Python or Rust.

## Helixio 0.2.3

This release adds funding and a cash ledger for linear perpetuals. Prices, risk
and P&L from 0.2.2 do not change.

- **Funding.** `risk.FundingPolicy` turns a premium into an hourly rate under
  rules you state. `risk.accrue_funding` and `risk.periodic_funding` turn rates
  and position sizes into signed payments.
- **Perpetual ledger.** `risk.PerpetualLedger` replays trades, transfers,
  settlements, liquidations, cash movements and fees into cash, accrued funding
  and size. It does not calculate margin.
- **Your own data.** Rates, prices and events come from you. The payments have
  not been compared with an exchange's settlement records.

**Upgrading from 0.2.0?** Rerun `explain_pnl` across days and `carry_roll`. Both
left out cash paid inside the window by some products.

The [changelog](https://github.com/helixio-xyz/helixio/blob/main/CHANGELOG.md)
lists every fix.

Pin the exact version and test it with your application before upgrading.
Even patch releases can change the Rust and Python APIs.

## Install

Python 3.12 or later:

```sh
pip install helixio==0.2.3
```

Wheels cover Linux, macOS and Windows on x86-64 and ARM64. On another
platform, install the source archive attached to this release, which needs Rust
1.100 or later. Always pin the version there: without a pin, pip can fall back to
0.2.0, which has the P&L error above. Pandas and Polars are optional.

Rust users build from this tag. There is no crates.io package.

```toml
[dependencies]
jiff = { version = "0.2.37", default-features = false, features = ["std"] }
helixrs = { git = "https://github.com/helixio-xyz/helixio", tag = "v0.2.3" }
```

## Saved markets and books

Helixio 0.2.3 uses **format 26**. The reader checks both the helixrs version
and the serialization format. Keep the original trades, quotes, fixings and
conventions, and rebuild the market and book after an upgrade. State saved by an earlier version does not load.

## Limitations

Open repos use the booked rate. Tri-party repos use the supplied collateral
basket. The examples use synthetic data.
