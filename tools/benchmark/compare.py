"""Compare two builds of the curve and risk benchmark, or measure one.

    python tools/benchmark/compare.py BASE [NEW] [--rounds 5] [--workload NAME]

BASE and NEW are `curve_risk_benchmark` binaries. Each workload runs in a
process of its own on one core, the builds taking turns, so a slow spell of
the machine falls on both. Three things are reported per workload:

- instructions per call, counted by Valgrind where it is installed. The count
  hardly varies between runs, so it decides whether a change helped;
- the best wall time per call over all rounds, which decides whether the
  saving is one a user sees;
- whether every output bit is the same. The exit status is 1 if not.
"""

import argparse
import os
import re
import shutil
import statistics
import subprocess
import sys

# Calls counted under Valgrind: enough to swamp the variation in set-up.
COUNTED = {"solve-12": 40, "solve-40": 8, "solve-projection": 20, "solve-spline": 2}


def run(*command: str) -> subprocess.CompletedProcess:
    return subprocess.run(command, check=True, capture_output=True, text=True)


def instructions(binary: str, workload: str) -> float:
    """Instructions of one call: a run of several less a run of none."""
    calls = COUNTED.get(workload, 8)
    totals = []
    for count in (0, calls):
        log = run(
            "valgrind", "--tool=callgrind", "--callgrind-out-file=/dev/null",
            binary, workload, str(count),
        ).stderr
        totals.append(int(re.search(r"Collected : (\d+)", log).group(1)))
    return (totals[1] - totals[0]) / calls


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("base")
    parser.add_argument("new", nargs="?")
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--workload", action="append")
    options = parser.parse_args()
    builds = [os.path.abspath(b) for b in (options.base, options.new) if b]
    workloads = options.workload or run(builds[0], "--list").stdout.split()

    if hasattr(os, "sched_setaffinity"):
        # Inherited by every process started below. The risk pass then uses
        # one thread, so its time is work done and not cores available.
        os.sched_setaffinity(0, {max(os.sched_getaffinity(0))})
    else:
        print("no CPU affinity here: the risk workloads use every core")
    counted = shutil.which("valgrind") is not None
    if not counted:
        print("valgrind is not installed: no instruction counts")

    same = True
    print("workload | build | k instructions | best us | median us | output")
    for workload in workloads:
        best: list[list[float]] = [[] for _ in builds]
        middle: list[list[float]] = [[] for _ in builds]
        digests: list[set[str]] = [set() for _ in builds]
        for turn in range(options.rounds):
            order = range(len(builds)) if turn % 2 == 0 else reversed(range(len(builds)))
            for at in order:
                low, median, digest, _ = run(builds[at], workload).stdout.split()
                best[at].append(float(low))
                middle[at].append(float(median))
                digests[at].add(digest)
        counts = [instructions(b, workload) if counted else float("nan") for b in builds]
        for at, name in enumerate(("base", "new")[: len(builds)]):
            print(
                f"{workload} | {name} | {counts[at] / 1e3:,.0f} | {min(best[at]):,.1f}"
                f" | {statistics.median(middle[at]):,.1f} | {'/'.join(sorted(digests[at]))}"
            )
        if len(builds) == 2:
            identical = digests[0] == digests[1] and len(digests[0]) == 1
            same &= identical
            print(
                f"{workload} | change | {counts[1] / counts[0] - 1:+.1%}"
                f" | {min(best[1]) / min(best[0]) - 1:+.1%}"
                f" | {statistics.median(middle[1]) / statistics.median(middle[0]) - 1:+.1%}"
                f" | {'identical' if identical else 'DIFFERENT'}"
            )
    return 0 if same else 1


if __name__ == "__main__":
    sys.exit(main())
