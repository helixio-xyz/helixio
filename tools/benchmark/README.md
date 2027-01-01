# Swap book benchmark

[`swaps.py`](swaps.py) times NPV and DV01 by trade on a synthetic swap book. The
speed figure in the [project README](../../README.md) was measured separately, before
this script existed. Run the script against an installed release build:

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
34.6 ms, with no difference between the two builds.

# Curve and risk benchmark

[`curve_risk_benchmark.rs`](../../crates/helixrs/examples/curve_risk_benchmark.rs) times
the curve solve and the reverse pass behind risk. [`compare.py`](compare.py) runs
two builds of it against each other, to decide whether a change is worth keeping:

```sh
cargo build --locked --release -p helixrs --example curve_risk_benchmark
cp target/release/examples/curve_risk_benchmark /tmp/base
# make the change, build again, then
python tools/benchmark/compare.py /tmp/base target/release/examples/curve_risk_benchmark
```

| Workload | One call |
|---|---|
| `solve-12` | Calibrate a SOFR curve to 12 swap quotes |
| `solve-40` | The same with 40 quotes |
| `solve-projection` | Calibrate a EURIBOR curve against a fixed €STR curve |
| `solve-spline` | `solve-12` with a smooth interpolation, where every pillar moves the whole curve |
| `ladder-12`, `ladder-40` | Par ladder of a swap book on each SOFR curve |
| `by-trade` | NPV and DV01 of each trade in the book |
| `npv` | NPV alone, which shows what the risk adds |

All inputs are synthetic. Each workload runs in its own process on one core, the
two builds taking turns, so the time is work done and not cores available.

Keep a change when all of these hold:

1. Every output bit is the same. `compare.py` exits with 1 if not. A change that
   moves last bits is a change to results, and is argued separately.
2. Instructions per call fall by 3% or more on a workload the change is meant for.
3. No other workload takes over 1% more instructions.
4. Wall time agrees in direction. It decides nothing alone.

The thresholds come from comparing a build with itself on a shared cloud machine
(Intel Xeon 2.1 GHz, 4 cores). Instructions moved by 0.1%, or 0.4% on
`solve-projection`. Best wall time moved by under 3%, and once by 9%. Counting
instructions needs Valgrind. Without it, raise `--rounds`.
