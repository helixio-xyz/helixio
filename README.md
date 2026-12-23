# Helixio

Open source · Apache 2.0

**Fixed income, differentiated.** AI-driven fixed income analytics. One pass turns market quotes into curves, prices and risk. Open source, in Python or Rust.

## Install

Helixio, Connect and Helixio AI install together from PyPI. Use Python 3.12 or later.

```sh
python -m pip install helixio helixio-connect helixio-ai
helixio-ai skills install
```

The second command adds the skills for Codex and Claude Code.

Helixio 0.2.0 ships a Windows x86-64 wheel. On Windows ARM64 with native Python, pip builds from source and needs Rust 1.100+ and MSVC build tools.

### Rust

There is no crates.io package. Build `helixrs` from the GitHub tag with Rust 1.100 or later.

```toml
[dependencies]
jiff = { version = "0.2.37", default-features = false, features = ["std"] }
helixrs = { git = "https://github.com/helixio-xyz/helixio", tag = "v0.2.0" }
```

## Quickstart

Ask your coding assistant in plain English, or write the Python yourself.

### LLM with Codex or Claude Code

> Price a 2Y2Y USD SOFR swap. Receive fixed on $10m. What are par and bucketed DV01? Show the carry and roll-down scenarios for the next month.

### Python

```python
from datetime import date
import helixio as hlx

day = date(2026, 9, 25)
code = "USD-SOFR-OIS"
quotes = {"1Y": 0.040, "2Y": 0.041, "3Y": 0.042,
          "5Y": 0.043, "10Y": 0.044, "30Y": 0.045}
instruments = hlx.calibration.par_calibration_instruments(
    code, day, quotes)
curve = hlx.calibration.curve(day, instruments).curve()
market = (hlx.MarketContext(day)
          .with_discount("USD", curve)
          .with_projection("USD-SOFR", curve))

swap = hlx.templates.get(code).vanilla_swap(
    day, "2Y2Y", fixed_rate=0.048, notional=100_000_000,
    side=hlx.products.Side.Receiver)
book = hlx.Book().add("SWAP-001", swap).attach_market(market)

print(book.report([hlx.risk.NPV, hlx.risk.rates.PAR_LADDER]))
```

The script receives 4.8% fixed on USD 100 million, on six synthetic quotes. NPV is USD 629,743.94. The 5Y quote has the largest sensitivity at −22,980.56 USD/bp. The same example is in Rust, in the [Docs](https://helixio.xyz/docs/).

- **Quotes.** From a vendor, your own market data API, or synthetic data offline.
- **Trades.** Your own terms or FpML, grouped into a book.
- **Value and risk.** AAD prices one trade or the whole book, with every sensitivity.

## Products and capabilities

58 products across seven asset classes. Some are experimental or not yet fully tested.

| Asset class | Products |
|---|---|
| Rates | Fixed-vs-IBOR, overnight indexed, basis, cross-currency, zero-coupon and CMS swaps, FRAs, rate futures, money markets, caps and floors, European and Bermudan swaptions, callable swaps |
| Bonds | Fixed-rate, callable, zero-coupon, floating-rate, inflation-linked, convertible and catastrophe bonds, mortgage pass-throughs, structured and repack notes, asset swaps, bond options, futures and future options |
| Financing | Repo, open and tri-party repo, securities loans, bond forwards, bond total return swaps, credit-linked and callable money markets, fees |
| Inflation | Zero-coupon and year-on-year swaps, caps and floors |
| Credit | Single-name and index CDS, CDS options, CDO tranches, nth-to-default baskets, credit-linked notes and swaps |
| FX | Forwards, swaps, vanilla and exotic options, straddles and strangles |
| Equity | Options and total return swaps |

- **Risk.** Every sensitivity with the price. AAD covers 15 risk axes, at the tenor of each quote.
- **Curves.** Bootstrap discount and projection curves from market quotes.
- **Books.** Import FpML, report risk, run scenarios and explain P&L.
- **Exposure.** Netting, collateral, haircuts and valuation adjustments.
- **Speed.** 20,000 swaps, NPV and DV01 by trade, in 29 ms. Median of 31 runs, Apple M4.
- **Languages.** One Rust engine. Python and Rust print the same figures.

The [examples index](examples/README.md) lists 116 paired examples covering 59 of the 59 instrument variants. Each pair uses the same synthetic inputs in Python and Rust.

## Roadmap

The first priorities are a shared trade lifecycle across all products and support for crypto perpetuals and options. These plans may change as development progresses.

- **Trade lifecycle.** Track amendments, partial unwinds, exercise and settlement on each trade. Reconstruct positions, cash flows and P&L as of any past date.
- **Crypto perpetuals and options.** Hold perpetuals and options in the same books as other trades, with valuation, risk and P&L explain.
- **AI-assisted termsheets.** Import a termsheet, review extracted terms against the source before booking, and generate or export a termsheet from a trade.
- **Counterparty risk and XVA.** Simulate exposure and collateral across netting agreements with a general-purpose Monte Carlo engine. Calculate how a proposed trade changes CVA and other valuation adjustments. The same engine will price path-dependent contracts, checked against analytical and finite-difference methods.
- **Portfolio risk.** Extend stress testing with value at risk, expected shortfall, hedge optimisation and margin and capital analytics.
- **Products.** Combine reusable legs and payoffs into structured trades. Expand coverage to commodity contracts, and volatility and correlation derivatives.

## Credits

These projects served as references during development and testing.
Helixio builds and runs independently of them.

| Project | How helixio uses it |
|---|---|
| [QuantLib](https://www.quantlib.org) | Primary reference for numerical validation. |
| [Open Source Risk Engine (ORE)](https://www.opensourcerisk.org) | A reference for scenarios and cross-currency swaps: the shift types, the FX spot shift and the term coupon reading follow its conventions. |
| [Strata](https://strata.opengamma.io) | A reference for schedules and coupons: the roll conventions, the index observation window, the stub rule and the compounding methods follow its reading. |
| [QuantLibAAD](https://github.com/auto-differentiation/QuantLibAAD) | A reference for adjoint algorithmic differentiation (AAD). |

Thanks also go to Luigi Ballabio, who maintains QuantLib and wrote
[A QuantLib Guide](https://www.quantlibguide.com/), which was read while
developing and testing helixio.

## Links

[helixio.xyz](https://helixio.xyz) · [Docs](https://helixio.xyz/docs/) · [Examples](examples/README.md) · [Contributing](CONTRIBUTING.md) · [License](LICENSE.md)

> [!WARNING]
> **Under active development.** Expect breaking API changes between releases. Verify results independently.
