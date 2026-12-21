---
name: helixio-dev
description: Set up a Helixio source checkout, diagnose a build, implement a focused fix or select Rust and Python tests.
---

# Develop in a checkout

1. Read AGENTS.md and CONTRIBUTING.md from the repository root. Identify the
   expected behavior, smallest affected surface and a synthetic reproduction.
   Inspect the working tree and preserve any unrelated work.
2. Follow “Build a checkout” with the pinned Rust toolchain and uv. Keep
   crates/helixio/.venv active and PYO3_PYTHON pointed at that interpreter.
3. Trace calculations in crates/helixrs/src, bindings in crates/helixio/src
   and exports in crates/helixio/python/helixio. Find an existing test for
   the behavior before adding one. Reproduce a bug before changing the code.
4. Run the smallest relevant test first. For an FX forward, try
   `cargo test --locked -p helixrs --test suite -- fx_` from the root.
   After Rust edits rebuild with
   `(cd crates/helixio && maturin develop --uv --release --locked)`
   before running Python. For this example use
   `(cd crates/helixio && python -m pytest python/tests/test_products_fx.py -q)`.
5. Expand to the applicable API checks and full checks in CONTRIBUTING.md.
   Use helixio-validate for numeric changes and helixio-review before submission.
   Report changed behavior, commands, failures and omissions. Keep release
   actions outside this workflow.
