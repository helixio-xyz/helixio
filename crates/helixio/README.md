# helixio

Python bindings for `helixrs`, a fixed-income pricing and risk library written
in Rust. The canonical import is:

```python
import helixio as hlx
```

Backward compatibility is not
guaranteed. Names, signatures and module paths may change even in patch
releases. Pin the exact version and test your code before upgrading.

Conventions accept named values or strings. For example,
`hlx.dates.BusinessDayConvention.members()` lists the available values and
`hlx.dates.BusinessDayConvention.parse("MODFOLLOWING")` selects Modified Following.

## Install

Python 3.12+ is required. Helixio has no required Python dependencies.

Install the pinned release from PyPI:

```sh
pip install helixio==0.2.2
pip install "helixio[polars]==0.2.2"
```

PyPI has wheels only for 0.2.2. On a platform without a wheel, install the source
archive from the [GitHub release](https://github.com/helixio-xyz/helixio/releases/tag/v0.2.2)
with a Rust toolchain (1.100 or later) on the path.

Install the `polars` or `pandas` extra to use `Records.to_polars()` or
`Records.to_pandas()`, respectively.

## Saved state

Python pickles of markets and books and Rust saved state require both the
same helixrs version and the same serialization format. Version 0.2.2 uses
format 26, which stores convertible spread schedules and exercise terms. Rebuild older
snapshots from the original inputs. The reader rejects a mismatch and reports both identifiers.

Use the same build on every worker. Keep the original trades, market inputs
and conventions so you can rebuild state after an upgrade. If you only have
saved state, load it with the original build to recover the inputs first.

## Quickstart

Build a SOFR curve from six synthetic quotes and price a two-year swap
starting two years after spot. The expected present value is USD 629,743.94.

```python
import datetime
import helixio as hlx

valuation = datetime.date(2026, 9, 25)
quotes = {"1Y": 0.0400, "2Y": 0.0410, "3Y": 0.0420,
          "5Y": 0.0430, "10Y": 0.0440, "30Y": 0.0450}
calibration_instruments = hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", valuation, quotes)
curve = hlx.calibration.curve(valuation, calibration_instruments).curve()
market = (
    hlx.MarketContext(valuation)
    .with_discount("USD", curve)
    .with_projection("USD-SOFR", curve)
)

swap = hlx.templates.get("USD-SOFR-OIS").vanilla_swap(
    valuation, "2Y2Y", fixed_rate=0.048, notional=100_000_000, side=hlx.products.Side.Receiver,
)
book = hlx.Book().add("SWAP-001", swap).attach_market(market)

book.npv()
print(book.report([hlx.risk.NPV, hlx.risk.rates.PAR_LADDER]))
hlx.risk.catalogue()        # every preset by asset class, and how it is computed
```

Export a `Records` table with `to_dict`, `to_rows`, `to_polars`, `to_pandas`
or `to_csv`. The package includes type stubs and a `py.typed` marker.

## Documentation

- [Docs](https://helixio.xyz/docs/)
- [Python and Rust examples](../../examples/README.md)
- [Building and testing locally](../../CONTRIBUTING.md#build-a-checkout)

## License

Helixio uses the [Apache License 2.0](LICENSE.md) (`Apache-2.0`).
See [NOTICE.txt](NOTICE.txt) for copyright and attribution.
The wheel and source distribution include the license, copyright notice
and notices for the calendar sources and Rust dependencies.
