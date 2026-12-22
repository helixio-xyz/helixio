# Swap book benchmark

The speed figure in the [project README](../../README.md) comes from
[`swaps.py`](swaps.py). Run it against an installed release build:

```sh
python -m pip install helixio
python tools/benchmark/swaps.py
```

| | |
|---|---|
| Workload | 20,000 overnight USD SOFR swaps, 1 to 30 years, fixed rates 2.5% to 5%, half payer and half receiver, on one curve of nine synthetic quotes |
| Timed | `Book.report_by_trade` for NPV and DV01, wall clock, all cores |
| Not timed | Building the swaps, calibrating the curve and one warm-up call |
| Statistic | Median of 31 runs |
| Build | Release profile: fat LTO, one codegen unit |

Measured on 22 December 2026, on an Apple M4 with 10 cores and 32 GB, macOS 27.0.1,
Python 3.13.16, on battery. Nine runs of the script, three on this checkout alone
and six alternating it with the 0.2.0 wheel from PyPI, gave medians from 32.3 to
34.6 ms, with no difference between the two builds. The README states the middle
one, 34 ms.

Update the README, this page and the website together when the figure changes.
