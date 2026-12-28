"""Check that two pull requests which each add a feature merge without a hand edit.

In a temporary repository made from this checkout, uncommitted files included:

1. two branches each add one paired example, one changelog entry and one public
   name through every shared list (probe.py);
2. the first is merged, then the result is merged into the second;
3. the result holds every line of both, once, and its lists still parse.

This takes seconds. With --full, the check list in CONTRIBUTING.md ("Run the
checks") and the wheel type check then run on the result, from an environment
with the development requirements. That is a full build and takes minutes.
"""

import argparse
import ast
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import itertools
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib

ROOT = Path(__file__).resolve().parents[2]
PROBES = ("merge_probe_one", "merge_probe_two")
if (ROOT / f"changelog.d/{PROBES[0]}.md").exists():  # this is a merge that --full is checking
    PROBES = ("merge_probe_six", "merge_probe_ten")

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import probe  # noqa: E402


def git(repo: Path, *args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
    # The caller's own Git settings must not decide the result.
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env |= {"GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
    identity = ("-c", "user.name=merge check", "-c", "user.email=merge-check@example.invalid")
    run = subprocess.run(["git", *identity, *args], cwd=repo, env=env, capture_output=True, text=True)
    if check and run.returncode:
        raise SystemExit(f"git {' '.join(args)} failed:\n{run.stdout}{run.stderr}")
    return run


def copy_checkout(repo: Path) -> None:
    """The checkout's files, without its history: CI clones are shallow."""
    listed = subprocess.run(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        cwd=ROOT, capture_output=True, text=True, check=True,
    ).stdout.split("\0")
    for name in filter(None, listed):
        if (ROOT / name).is_file():
            (repo / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / name, repo / name)
    git(repo, "init", "-q", "-b", "main")
    git(repo, "add", "-A")
    git(repo, "commit", "-qm", "base")


def files(repo: Path, commit: str) -> dict[str, Counter[str]]:
    """Each file that differs from the base -> how often it has each line."""
    names = git(repo, "diff", "--name-only", "base", commit).stdout.split()
    return {name: Counter(git(repo, "show", f"{commit}:{name}", check=False).stdout.splitlines()) for name in names}


def merge(repo: Path, first: str, second: str, style: str) -> list[str]:
    """Merge `first`, then the result into `second`. What went wrong, if anything."""
    git(repo, "config", "merge.conflictStyle", style)
    git(repo, "checkout", "-qB", "main", "base")
    git(repo, "merge", "-q", "--no-ff", "-m", "first", first)
    git(repo, "checkout", "-qB", "result", second)
    merged = git(repo, "merge", "--no-ff", "-m", "second", "main", check=False)
    if merged.returncode:
        problems = [line for line in merged.stdout.splitlines() if line.startswith("CONFLICT")]
        git(repo, "merge", "--abort", check=False)
        return problems or [merged.stdout + merged.stderr]
    one, two, result = files(repo, first), files(repo, second), files(repo, "result")
    problems = []
    for name in sorted(one.keys() | two.keys() | result.keys()):
        base = Counter(git(repo, "show", f"base:{name}", check=False).stdout.splitlines())
        expected = base + sum((side[name] - base for side in (one, two) if name in side), Counter())
        if result.get(name) != expected:
            lost, extra = expected - result.get(name, Counter()), result.get(name, Counter()) - expected
            problems.append(f"{name}: lines lost {sorted(lost)}, lines not asked for {sorted(extra)}")
    return problems


def check_lists(repo: Path) -> None:
    """The merged changelog and lists, read by what reads them."""
    shown = subprocess.run(
        [sys.executable, repo / "tools/changelog/changelog.py", "show"], capture_output=True, text=True)
    if shown.returncode:
        raise SystemExit(shown.stderr)
    headings = Counter(re.findall(r"^### .+$", shown.stdout, re.M))
    if headings["### Added"] != 1 or headings["### Changed"] != 1 or max(headings.values()) != 1:
        raise SystemExit(f"the changelog repeats or lacks a heading: {dict(headings)}")
    for name in PROBES:
        for entry in (f"risk.{name}_value` prices it.", f"products.{name.title().replace('_', '')}` refuses"):
            if shown.stdout.count(entry) != 1:
                raise SystemExit(f"the changelog has {entry!r} {shown.stdout.count(entry)} times")
    for path in git(repo, "diff", "--name-only", "base", "result").stdout.split():
        text = (repo / path).read_text(encoding="utf-8")
        if path.endswith((".py", ".pyi")):
            ast.parse(text, path)
        elif path.endswith(".toml"):
            tomllib.loads(text)
    if shutil.which("cargo"):
        run = subprocess.run(["cargo", "fmt", "--all", "--check"], cwd=repo, capture_output=True, text=True)
        if run.returncode:
            raise SystemExit(f"cargo fmt --all --check fails on the merge:\n{run.stdout}{run.stderr}")


def documented_checks(repo: Path) -> tuple[str, list[str]]:
    """The environment line and the commands under "Run the checks"."""
    text = (repo / "CONTRIBUTING.md").read_text(encoding="utf-8")
    block = text.split("## Run the checks", 1)[1].split("```sh\n", 1)[1].split("```", 1)[0]
    export, *commands = block.strip().splitlines()
    if not export.startswith("export ") or not any("pytest" in c for c in commands):
        raise SystemExit("CONTRIBUTING.md: the check list moved")
    return export, commands


def full_checks(repo: Path, logs: Path) -> list[str]:
    """Run every documented check on the merge. The names of those that fail.

    The Rust commands and the Python ones run side by side, each in a build
    folder of its own under target/, which later runs reuse."""
    export, commands = documented_checks(repo)
    rust = [c for c in commands if "pytest" not in c]
    python = [
        "cd crates/helixio && uv venv -q --python 3.12 .venv && . .venv/bin/activate"
        " && uv pip install -q -r requirements-dev.txt && maturin develop --uv --release --locked",
        *(f". crates/helixio/.venv/bin/activate && {c}" for c in commands if "pytest" in c),
        '. crates/helixio/.venv/bin/activate && (cd crates/helixio && maturin build --release --locked'
        ' --interpreter python --out "$WHEELS") && python tools/check-wheel-types/check.py "$WHEELS"/*.whl',
    ]
    numbers = itertools.count(1)

    def lane(name: str, lane_commands: list[str]) -> list[str]:
        env = {k: v for k, v in os.environ.items() if k not in ("VIRTUAL_ENV", "CONDA_PREFIX")}
        env["CARGO_TARGET_DIR"] = str(ROOT / "target" / "check-merges" / name)
        env["WHEELS"] = str(logs / "wheels")
        env["PYO3_PYTHON"] = str(repo / "crates/helixio/.venv/bin/python") if name == "python" else sys.executable
        failed = []
        for command in lane_commands:
            log, start = logs / f"{next(numbers)}.log", time.monotonic()
            with log.open("w") as out:
                run = subprocess.run(["bash", "-c", f"{export}\n{command}"], cwd=repo, env=env, stdout=out, stderr=out)
            tail = [line for line in log.read_text().splitlines() if re.search(r"passed|test result|SKIPPED|Verified", line)]
            print(f"{'ok  ' if run.returncode == 0 else 'FAIL'} {time.monotonic() - start:4.0f}s  {command}", flush=True)
            for line in tail:
                print(f"       {line}", flush=True)
            if run.returncode:
                print("\n".join(log.read_text().splitlines()[-60:]), flush=True)
                failed.append(command)
                if "maturin develop" in command:
                    break  # the Python checks would test nothing
        return failed

    with ThreadPoolExecutor() as pool:
        return [c for done in pool.map(lane, ("rust", "python"), (rust, python)) for c in done]


def check(directory: Path, full: bool) -> None:
    repo = directory / "repo"
    repo.mkdir()
    copy_checkout(repo)
    git(repo, "tag", "base")
    # `products!` lines merge too, but a product without a pricer does not build.
    for product in (True, False):
        for name in PROBES:
            git(repo, "checkout", "-qB", name, "base")
            probe.add(repo, name, product)
            git(repo, "add", "-A")
            git(repo, "commit", "-qm", name)
        for (first, second), style in itertools.product((PROBES[::-1], PROBES), ("zdiff3", "merge")):
            if problems := merge(repo, first, second, style):
                raise SystemExit("\n".join([f"{first}, then {second} ({style}): not a clean merge", *problems]))
    changed = git(repo, "diff", "--name-status", "base", "result").stdout.split("\n")
    print(f"merged cleanly in both orders: {sum(c.startswith('M') for c in changed)} shared files, "
          f"{sum(c.startswith('A') for c in changed)} new files, every line of both branches once")
    check_lists(repo)
    print("changelog, lists and formatting are valid on the merge")
    if full and (failed := full_checks(repo, directory)):
        raise SystemExit(f"{len(failed)} checks fail on the merge")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--full", action="store_true", help="run the CONTRIBUTING.md checks on the merge as well")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="helixio-merge-", ignore_cleanup_errors=True) as directory:
        check(Path(directory).resolve(), args.full)
