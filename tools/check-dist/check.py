"""Install one built distribution file into a clean environment and use it.

    python tools/check-dist/check.py dist/helixio-*.whl
    python tools/check-dist/check.py dist/helixio-*.tar.gz --extras

Takes the file that will be published, a wheel or the source archive, and
installs that file and no other under the interpreter running this script.
Everything runs outside the checkout, so the sources here cannot stand in for
what the file lacks.
"""

import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[2]

USE = """
import math, pickle, sys
from importlib.metadata import version
import helixio as hlx

expected = sys.argv[1]
assert hlx.__version__ == version("helixio") == expected, (hlx.__version__, version("helixio"), expected)
curve = hlx.curves.DiscountCurve.flat("2026-01-02", 0.03)
assert math.isclose(curve.discount("2027-01-02"), math.exp(-0.03), rel_tol=1e-13)

# Calibrate, price and take risk, then exercise nested shared handles.
tenors = ["1Y", "2Y", "3Y", "5Y", "10Y", "30Y"]
market = hlx.MarketContext("2026-01-02").with_recipe_quotes(
    "USD", {"USD-SOFR-OIS": dict.fromkeys(tenors, 0.03)}
)
swap = hlx.templates.get("USD-SOFR-OIS").swap("2026-01-02").with_maturity("5Y").with_notional(1e6).at_par(market)
book = hlx.Book([("SWAP", swap, 1.0)], market=market)
assert abs(book.npv()) < 1e-3, book.npv()
assert book.report([hlx.risk.rates.DV01]).where(measure="DV01").one("value") != 0.0
assert pickle.loads(pickle.dumps(market)) == market
print("helixio", expected, "installs and prices on Python", sys.version.split()[0])
"""

CONVERT = """
from importlib.util import find_spec
import sys
import helixio as hlx

extra = sys.argv[1]
other = "polars" if extra == "pandas" else "pandas"
assert find_spec(other) is None, f"{other} came with {extra}"
frame = getattr(hlx.Records({"value": [1.0, 2.0]}), "to_" + extra)()
assert frame["value"].to_list() == [1.0, 2.0]
print(extra, "conversion passed")
"""


def workspace_version() -> str:
    manifest = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    return manifest["workspace"]["package"]["version"]


def pinned_toolchain() -> str:
    pin = tomllib.loads((ROOT / "rust-toolchain.toml").read_text(encoding="utf-8"))
    return pin["toolchain"]["channel"]


def check(dist: Path, expected: str, extras: bool, work: Path) -> None:
    if work.is_relative_to(ROOT):
        raise SystemExit("Set TMPDIR to a directory outside the checkout")
    env = {k: v for k, v in os.environ.items() if k not in ("PYTHONPATH", "VIRTUAL_ENV")}
    # A source archive compiles here, out of reach of the checkout's pin.
    env["RUSTUP_TOOLCHAIN"] = pinned_toolchain()

    def run(*args: object) -> None:
        subprocess.run([str(a) for a in args], cwd=work, env=env, check=True)

    def environment(name: str) -> Path:
        run(sys.executable, "-m", "venv", name)
        return work / name / ("Scripts/python.exe" if os.name == "nt" else "bin/python")

    # A wheel has no required dependency, so it installs without an index. A
    # source archive fetches its build backend and crates.
    offline = ["--no-index"] if dist.suffix == ".whl" else []
    python = environment("clean")
    run(python, "-m", "pip", "install", "--no-cache-dir", *offline, dist)
    run(python, "-I", "-c", USE, expected)
    if extras:
        for extra in ("pandas", "polars"):
            python = environment(extra)
            run(python, "-m", "pip", "install", f"{dist}[{extra}]")
            run(python, "-I", "-c", CONVERT, extra)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("dist", type=Path, help="one .whl or .tar.gz")
    parser.add_argument("--extras", action="store_true", help="also check each dataframe extra on its own")
    options = parser.parse_args()
    dist = options.dist.resolve(strict=True)
    if not dist.name.endswith((".whl", ".tar.gz")):
        parser.error(f"{dist.name} is neither a wheel nor a source archive")
    print(hashlib.sha256(dist.read_bytes()).hexdigest(), dist.name, flush=True)
    with tempfile.TemporaryDirectory(prefix="helixio-dist-") as directory:
        check(dist, workspace_version(), options.extras, Path(directory).resolve())
