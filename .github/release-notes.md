# Helixio

Open source · Apache 2.0

**Fixed income, differentiated.** AI-driven fixed income analytics. One pass turns market quotes into curves, prices and risk. Open source, in Python or Rust.

## Helixio 0.2.0

Helixio is a fixed-income pricing and risk library written in Rust, with
Python bindings. This is the first public release.

Pin the exact version and test it with your application before upgrading.
Even patch releases can change the Rust and Python APIs.

## Install

Python 3.12 or later:

```sh
pip install helixio==0.2.0
```

Wheels cover Linux, macOS and Windows. On another platform pip builds from
source and needs Rust 1.100 or later. Pandas and Polars are optional.

Rust users build from this tag. There is no crates.io package.

```toml
[dependencies]
jiff = { version = "0.2.37", default-features = false, features = ["std"] }
helixrs = { git = "https://github.com/helixio-xyz/helixio", tag = "v0.2.0" }
```

## Saved markets and books

Helixio 0.2.0 uses **format 26**. The reader checks both the helixrs version
and the serialization format. Keep the original trades, quotes, fixings and
conventions, and rebuild the market and book after an upgrade.

## Limitations

Open repos use the booked rate. Tri-party repos use the supplied collateral
basket. The examples use synthetic data.
