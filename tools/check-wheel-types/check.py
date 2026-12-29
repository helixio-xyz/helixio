"""Exercise the installed wheel from a temporary client project."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent


def check(wheel: Path, client: Path) -> None:
    if client.is_relative_to(HERE.parents[1]):
        raise SystemExit("Set TMPDIR to a directory outside the checkout")
    env = os.environ.copy()
    for name in ("PYTHONPATH", "MYPYPATH", "VIRTUAL_ENV"):
        env.pop(name, None)

    def run(*args, **options):
        return subprocess.run(args, cwd=client, env=env, **options)

    python = client / "venv" / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
    run("uv", "venv", "--python", sys.executable, "venv", check=True)
    run("uv", "pip", "install", "--python", python, "mypy==1.18.2", check=True)
    run("uv", "pip", "install", "--python", python, "--no-index", wheel, check=True)
    for fixture in ("valid.py", "invalid.py"):
        shutil.copyfile(HERE / fixture, client / fixture)
    shutil.copytree(HERE / "clients", client / "clients", ignore=shutil.ignore_patterns("__pycache__"))
    clients = ["valid.py", *sorted(p.relative_to(client).as_posix() for p in client.glob("clients/*.py"))]
    if len(clients) < 2:
        raise SystemExit("No typed clients were found in clients")

    for name in clients:
        run(python, "-I", name, check=True)
    checker = (python, "-I", "-m", "mypy", "--strict")
    run(*checker, *clients, check=True)
    result = run(*checker, "--output", "json", "invalid.py", capture_output=True, text=True)
    diagnostics = [json.loads(line) for line in result.stdout.splitlines()]
    expected = 'Argument 1 to "MarketContext" has incompatible type "int"; expected "date | str | None"'
    if not (
        result.returncode == 1
        and len(diagnostics) == 1
        and diagnostics[0]["file"] == "invalid.py"
        and diagnostics[0]["code"] == "arg-type"
        and diagnostics[0]["message"] == expected
    ):
        raise SystemExit(f"Expected one invalid date diagnostic. Got {result.stdout}{result.stderr}")
    print("Verified that mypy rejects an integer valuation date")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("wheel", type=Path)
    wheel = parser.parse_args().wheel.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="helixio-client-") as directory:
        check(wheel, Path(directory).resolve())
