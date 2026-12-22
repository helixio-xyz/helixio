"""Time NPV and DV01 by trade on a book of 20,000 USD SOFR swaps.

    python tools/benchmark/swaps.py

Needs only an installed release build of helixio. The book, its curve and
every quote are synthetic and the same on each run. Building them is not
timed; the timed call is `Book.report_by_trade`, on all cores, which returns
both readings for every trade as one table.
"""

import argparse
import os
import platform
import statistics
import subprocess
import time

import helixio as hlx

AS_OF = "2026-01-02"
QUOTES = {
    "1Y": 0.0372, "2Y": 0.0362, "3Y": 0.0361, "5Y": 0.0368, "7Y": 0.0377,
    "10Y": 0.0389, "15Y": 0.0402, "20Y": 0.0407, "30Y": 0.0405,
}


def book(size: int) -> hlx.Book:
    """`size` overnight swaps: 1 to 30 years, fixed rates 2.5% to 5%, half paid."""
    market = hlx.MarketContext(AS_OF).with_recipe_quotes("USD", {"USD-SOFR-OIS": QUOTES})
    template = hlx.templates.get("USD-SOFR-OIS")
    trades = []
    for n in range(size):
        swap = (
            template.swap(AS_OF)
            .with_maturity(f"{1 + n % 30}Y")
            .with_notional(1e6 * (1 + n % 50))
            .with_fixed_rate(0.025 + 0.0001 * (n % 251))
            .with_side("payer" if n % 2 else "receiver")
            .build()
        )
        trades.append((f"SWAP-{n}", swap, 1.0))
    return hlx.Book(trades, market=market)


def processor() -> str:
    if platform.system() == "Darwin":
        return subprocess.run(
            ["sysctl", "-n", "machdep.cpu.brand_string"], capture_output=True, text=True, check=True
        ).stdout.strip()
    if platform.system() == "Linux":
        with open("/proc/cpuinfo", encoding="utf-8") as lines:
            for line in lines:
                if line.startswith("model name"):
                    return line.split(":", 1)[1].strip()
    return platform.processor() or platform.machine()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--trades", type=int, default=20_000)
    parser.add_argument("--runs", type=int, default=31)
    options = parser.parse_args()
    held = book(options.trades)
    measures = ["npv", hlx.risk.rates.DV01]
    # Once untimed, so that no run pays for first-use set-up. It must report
    # both readings of every trade and agree with the book's own totals.
    table = held.report_by_trade(measures).to_dict()
    assert len(set(table["trade"])) == options.trades
    npv = sum(v for m, v in zip(table["measure"], table["value"]) if m.lower() == "npv")
    assert abs(npv - held.npv()) < 1e-6 * options.trades * 1e3, (npv, held.npv())

    seconds = []
    for _ in range(options.runs):
        start = time.perf_counter()
        held.report_by_trade(measures)
        seconds.append(time.perf_counter() - start)
    low, _, high = statistics.quantiles(seconds, n=4)
    print(f"helixio {hlx.__version__}, Python {platform.python_version()}, {platform.platform()}")
    print(f"{processor()}, {os.cpu_count()} cores")
    print(
        f"{options.trades:,} swaps, NPV and DV01 by trade: median {statistics.median(seconds) * 1e3:.1f} ms"
        f" of {options.runs} runs (quartiles {low * 1e3:.1f} to {high * 1e3:.1f}, best {min(seconds) * 1e3:.1f})"
    )


if __name__ == "__main__":
    main()
