# Contributing to Helixio

We welcome contributions from people, AI-assisted teams and fully autonomous
agents. All submissions follow the same review and merge rules. A human owner,
sponsor, pre-submission review and AI disclosure are optional.

Start with the [quickstart](README.md#quickstart) to see how a trade, a market and a valuation fit together. The [examples](examples/README.md) pair each Python workflow with a Rust program.

## Build a checkout

Install rustup and uv. Run these commands in a POSIX shell from the repository root. The [toolchain file](rust-toolchain.toml) pins Rust, Clippy and rustfmt. Python 3.12 or later works. CI uses Python 3.13 for the development build.

```sh
rustup toolchain install
cd crates/helixio
uv venv --python 3.12 .venv
source .venv/bin/activate
uv pip install -r requirements-dev.txt
export PYO3_PYTHON="$VIRTUAL_ENV/bin/python"
maturin develop --uv --release --locked
cd ../..
```

The [development requirements](crates/helixio/requirements-dev.txt) install maturin, pytest and the dataframe libraries used by the tests. Keep this environment active. After changing Rust, rebuild the extension before testing Python. Pytest imports the installed binary.

```sh
(cd crates/helixio && maturin develop --uv --release --locked)
```

## Run the checks

From the root, use the same warning policy as the [pull request checks](.github/workflows/checks.yml).

```sh
export RUSTFLAGS="-D warnings" RUSTDOCFLAGS="-D warnings"
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets
cargo doc --locked --no-deps --workspace
cargo test --locked --workspace
cargo test --locked -p helixrs
(cd crates/helixio && HELIXIO_REQUIRE_TWINS=1 python -m pytest python/tests -q -ra)
```

The workspace enables serialization through the Python binding. The standalone core run checks the build without serde. The Python run requires Cargo to build and execute the Rust examples. Report any skipped tests and their reasons. Use release builds for timing comparisons.

For a smaller test cycle, replace the filters below with the family you changed.

```sh
cargo test --locked -p helixrs --test suite -- fx_
(cd crates/helixio && python -m pytest python/tests -k fx -q)
```

## Add to a shared list

Most features add a line to the same few files. Each file is set up so two
branches that add different names merge without a hand edit. Add your lines this
way, and do not re-sort or re-wrap the lines around them.

| What you add | Where |
|---|---|
| Changelog entry | A new file in [changelog.d](changelog.d/README.md). Do not edit `CHANGELOG.md`. |
| Python stub | A new file in [_stubs](crates/helixio/python/helixio/_stubs/) and its line in `__init__.pyi`. Change an existing class where it is. |
| Row of `test_round_trips.py` | A new file in [round_trips](crates/helixio/python/tests/round_trips/) that sets `ROWS`. |
| Typed client call | A new file in [clients](tools/check-wheel-types/clients/). |
| Rust export | One full path per line in the last `pub use crate::{…}` of [lib.rs](crates/helixrs/src/lib.rs). |
| Error conversion | One line under its domain in [conversions.rs](crates/helixrs/src/error/conversions.rs). |
| Binding | A `mod` line, and one `class` or `function` line in `register_listed`, in [lib.rs](crates/helixio/src/lib.rs). |
| Module, integration test, surface entry, Python export, example target, index row | One line in the list, such as [tests/main.rs](crates/helixrs/tests/main.rs) or [surface.txt](crates/helixrs/surface.txt). |

Do not write a count of examples, products or tests anywhere: two branches that
write the same number merge into a wrong one.

Git keeps the lines of both branches in the files that
[.gitattributes](.gitattributes) marks `merge=union`. GitHub may not read that
setting and can still report a conflict on a pull request. If it does, run
`git merge origin/main` in your branch and push. Git resolves these files itself.
A union merge never stops at two edits of one existing line, so read the merged
diff if you changed or removed lines in one of those files.

[check-merges](tools/check-merges/check.py) adds two made-up features on two
branches and merges them. The Python tests run it. After changing one of these
files or its layout, run it with `--full`, which also builds the result and runs
every check above on it.

```sh
python tools/check-merges/check.py --full
```

## Add a product

1. Define the contract and validation in the appropriate [instrument family](crates/helixrs/src/instruments/). Add its variant and public name to the `products!` invocation in [instruments.rs](crates/helixrs/src/instruments.rs). This generates `AnyInstrument`, its name table and dispatch. Preserve the order of existing serialized variants.
2. Add the constructor in the [core product API](crates/helixrs/src/products.rs) where applicable. Use decimals for rates, spreads and volatilities. Python dates accept `datetime.date` or ISO text. Document units, conventions and defaults.
3. Declare the required inputs through `PricingRiskFactors`. Implement `Priceable<R>` over the resolved `PricingView` in the matching [pricer module](crates/helixrs/src/market/pricers/). Keep one scalar-generic calculation for values and derivatives. Return a typed error naming the product for an unsupported operation.
4. Test a known value, missing or invalid inputs, and relevant date boundaries. Extend the [product differential tests](crates/helixrs/src/market/product_differential.rs) with the expected risk axes. Compare sensitivities against central differences across the market inputs, including inputs absent from reported rows. Declare new integration test files in [tests/main.rs](crates/helixrs/tests/main.rs).
5. Expose the constructor in the matching [PyO3 product module](crates/helixio/src/products/) and register it as `products::name` in `register_listed` of [lib.rs](crates/helixio/src/lib.rs). Keep calculations in Rust and re-export the binding from the appropriate [Python module](crates/helixio/python/helixio/). Add a [type stub file](crates/helixio/python/helixio/_stubs/), and update the runtime docstring and Python tests with it.
6. Add matching Rust and Python examples and list both in the [example index](examples/README.md). Use the same numbered steps, values and output order. State a precision for iterative results. Add a [changelog file](changelog.d/README.md). Update the [family map](contributing/skills/helixio-add-product/references/families.md). In the sibling `helixio-ai` repository, update the user skill under `skills/helixio`, add representative constructions to `skills/catalogue.py` and update the corresponding product cards. Run `python skills/catalogue.py` and `python skills/manage.py render` there.

## Check the public API

The [Python tests](crates/helixio/python/tests/) enforce the following conventions.

| Change | Where to check |
|---|---|
| Public Rust item | Bind it, document the exception in [surface.txt](crates/helixrs/surface.txt), or give it the narrowest appropriate visibility. Run `test_correspondence.py`. |
| Python method | Check any affected entries in [parity_gaps.txt](crates/helixio/python/tests/parity_gaps.txt) with `test_core_parity.py`. |
| Signature or default | Keep the hand-maintained stub and runtime API synchronized. Run `test_stub_parity.py` and `test_signature_parity.py`. |
| Name or docstring | Run `test_runtime_docstrings.py` and check examples that use the changed API. |
| User-facing example | Run `test_readme.py` and `test_examples.py` here and `tests/test_core_skill.py` in `helixio-ai`. Check the numerical output at the coarser displayed precision. |
| Test that reads repository files | Add a reader in [source_seam.py](crates/helixio/python/tests/source_seam.py) and test its coverage in `test_source_seam.py`. |

For invalid arguments, raise `ValueError` or `TypeError` with the accepted inputs. Map failures inside a library layer to the corresponding `HelixError` subclass.

## API naming suggestions

These are suggestions. Choose names and aliases that make calls clear in context.

- Prefer matching Rust and Python names, such as `MarketContext`, when they describe the same concept.
- Consider `calibrate` for curve fitting, `npv` for present value and `report` for combined results. Prefer short verbs when the arguments already convey the context.
- Group products, curves and measures in their modules. Favor one obvious import path, avoid repeating the module name, and consider keeping containers and errors at the top level.
- Prefer `currency`, `collateral`, `index`, `credit_index` and `template` when the context makes the identifier clear. Let templates supply information they already carry.
- Consider `price_basis` for clean or dirty quotes, `basis` for zero or par risk, `yield_convention` for yields and `street` for linker markets. A function accepting a price basis rarely needs `clean` or `dirty` in its name.
- Use descriptive convention names such as `business_day_convention`, `roll_convention`, `vol_convention` and `delta_convention` when several conventions could apply.

## Name things

One concept has one name, in both languages. Use the glossary for every public parameter, and do not add an alias for a name it retires: `test_parameter_glossary.py` scans the stub for the retired names and fails naming the function.

### Glossary

| Concept | Name | Replaces |
|---|---|---|
| Size of a swap, option, forward, TRS, CDS | `notional` | (already the only name) |
| Size of a security position (bond, repo collateral, loan) | `face` | `nominal` |
| FX size | `base_amount`, `quote_amount` | `notional_base` |
| Equity size | `quantity` | (already the only name) |
| Futures size | `contracts`, `contract_size` | `point_value` |
| Date the trade is struck | `trade_date` | `valuation` on template products, `today` |
| Date the market is read | `as_of` | (already the only name) |
| Swap-like accrual span | `effective`, `termination` | `end` on the builder |
| Security life | `issue`, `maturity` | `issue_date` |
| Financing and deposit span | `start`, `end` | `maturity` on money markets |
| Option expiry date / year fraction | `expiry` / `expiry_years` | float `expiry` |
| FX settlement date | `value_date` | `delivery` |
| Two dates of a P&L | `start`, `end` | `as_of1`/`as_of2`, `before`/`after`, `from`/`to` |
| Tenor | `tenor: Period or spelling` | `tenor_years`, `months` |
| Running premium of a credit product | `coupon` | `spread` on tranche and nth-to-default |
| Credit name, one / many | `reference`, `references` | `entity`, `entities`, `credit`, `identity` |
| Credit index | `credit_index` | `index` where it means a credit index |
| Equity name | `equity` | `name` |
| Collateral issuer | `issuer` | (already the only name) |
| Currency | `currency`; `reporting_currency` | `ccy`, `pnl_ccy`, `reporting`, `code` |
| Business-day adjustment | `business_day_convention` | `convention`, `payment_convention`, `bdc` |
| Roll | `roll_convention` | `roll` |
| Quoted price basis | `price_basis` | `basis` on bond methods |
| Yield convention | `yield_convention` | `convention` on bond methods |
| Linker market convention | `linker_convention` | `street` |
| Curve interpolation | `interpolation` | `scheme`, `interp` |
| Volatility convention | `vol_convention` | `convention` on surfaces |
| Quoted floating margin | `quoted_margin` | `margin` |
| Vendor calculation code | `calc_method` | `calc_type` |
| Repo curve key | `repo_key` | `schedule` on tri-party repo |
| Stub rate rule on a leg | `stub_rate` | `stub` on legs (`stub` stays on `schedule`) |
| Correlation value | `correlation` | `value` |

Spelling is British: `amortising`. `yield_` stays as the parameter name, because `yield` is a keyword. A side or direction parameter is not named here; the enumerations that carry them have their own rules.

### Renamed functions

| Current | New | Why |
|---|---|---|
| `Calendar.end_of_month(date)` | `last_business_day_of_month` | collides with the `end_of_month` flag |
| `DayCountFraction.day_count(start, end)` | `days_between` | returns days, not a day count |
| `Schedule.paying(...)` | `payment_dates` | legs already name the result so |
| `dates.tenor`, `dates.forward_tenor` | `Period.parse`, `dates.parse_forward_tenor` returning `Period` | shadows the parameter; returned strings |
| `cds_standard_maturity` + `_months` | one `cds_standard_maturity(trade_date, tenor)` | two functions, one concept |
| `helixrs::codes`, `helixrs::register` | `index_codes`, `register_index` | unqualified at the crate root |
| `cds_option` (pricer) | `cds_option_value` | reads as a constructor |
| `basket_total_return_swap` | `bond_basket_total_return_swap` | sibling is `equity_basket_…` |
| free `float_float_swaption(swap, …)` | `float_float_swaption_on` | same name, different shape as the template method |
| `calibrate_and_pin` | `calibrate_hull_white_and_pin` | does not say what it calibrates |
| `Book.fetch_report`, `MarketContext.fetch_report` | `last_fetch` | not a report |
| `Book.demand_for`, `Book.install` | `market_data_demand`, `install_market_data` | the ask and the supply name what they carry; `recipe_ask` returns a `RecipeAsk` and keeps its name |
| `risk.explain` | `risk.explain_pnl` | `Book.explain_pnl` is the same verb |
| `MarketBond.yield_()` | `quoted_yield()` | core name; distinct from yield-from-price |
| `Instrument.npv_ccy()` | `npv_currency()` | glossary |
| `with_fx_exercise` | `with_exercise_decision` | core name |
| `pin_input` / `pinned_input` | `with_pinned_input` / `pinned_input` | setter pattern |
| `FpmlTrade.us()` | `reporting_party()` | opaque |
| `MarketContext::as_of(date)` (Rust constructor) | `MarketContext::new(date)`; `as_of()` is the getter | Python reads `as_of()` as the getter |
| `ProductBuilder` bare setters | `with_*` | half already are |
| `linker.real_price`, `linker.real_yield` | `real_price_from_real_yield`, `real_yield_from_real_price` | `<market>_<output>_from_<input>`, one pattern for every inverse pair |
| `uk_money_yield`, `uk_real_yield_from_money` | `uk_money_yield_from_real_yield`, `uk_real_yield_from_money_yield` | same pattern |
| `uk_money_price`, `uk_real_yield_from_money_dirty` | `uk_money_dirty_price_from_real_yield`, `uk_real_yield_from_money_dirty_price` | same pattern; the price is dirty |
| `anbima_price`, `anbima_yield_from_price` | `anbima_price_from_real_yield`, `anbima_real_yield_from_price` | same pattern; the yield is real |
| `discount_margin`, `simple_margin`, `spread_duration` | `frn_discount_margin`, `frn_simple_margin`, `frn_spread_duration` | floating-rate-note readings that refused every other product at runtime |
| `fair_margin` | `trs_fair_margin` | a bond total return swap's reading |
| `capitalisations`, `accreted_face`, `accreted_redemption` | `pik_capitalisations`, `pik_accreted_face`, `pik_accreted_redemption` | payment-in-kind readings |

Rust variants take the Python spelling: `BusinessDayConvention::None` and `RollConvention::None` are `Unadjusted`, `ImmCycle::Imm3M` and `Imm1M` are `Quarterly` and `Monthly`, `PeriodEnum` is `PeriodUnit`, and the four-member `YieldConvention` is `StreetYieldConvention`. Canonical codes do not change with a variant's name, and vendor calculation codes are never renamed or re-keyed.

### Shapes

- A leg builder returns a `Leg` and takes `direction` and `discount`; the coupon-list form is named `*_coupons`.
- For a market input `x`, `with_x` sets it, `x` returns it or refuses with the missing-input error, and `try_x` returns nothing when it is absent.
- `as_of`, `collateral` and every option after the contract terms are keyword-only in Python. A calibrator takes `(reference, calibration_instruments, *, discount, market, …)`. Year comes before month.
- A report's table is read with `records()`. A value an object holds is a property; a value it works out is a call.
- A function returning several values returns them under names, and a structured input is a named record.
- A new Rust constructor takes at most six positional arguments. Contract terms beyond that go in a `…Terms` struct with public named fields; optional conventions go on a builder, required arguments in its constructor and each option a `with_*` method (`Schedule::builder`, `CreditDefaultSwap::standard`).
- A Rust calibrator takes the market: `*_on(&MarketContext, calibration_instruments, …, &CalibrationOptions)`. A verb with default options has a plain form and a `_using` form that takes them.
- A Rust constructor that can fail on caller input returns `Result` with a typed error, one message per cause. It does not panic, and the verb stays `new`.
- Every `with_*` method returning `Self` carries `#[must_use]`.

### `#[non_exhaustive]`

Mark an enum `#[non_exhaustive]` when a later release may add a variant without that being a breaking change:

- every error enum, and `helixrs::Error`;
- an enum that names things the library keeps adding: products, selectors, curve identities, measures, lenses.

Leave it off a small closed vocabulary whose members are the whole market convention (`Side`, `Direction`, `ProtectionSide`, `StubPeriodType`): a caller's exhaustive `match` over one is correct, and a new member there is a breaking change that should be seen.

## Update Python types

Stub a new class or function in a file of its own under [_stubs](crates/helixio/python/helixio/_stubs/) and list it in `__init__.pyi`. Change an existing one in [_core.pyi](crates/helixio/python/helixio/_core.pyi). Do either alongside the binding and its Python exports. Check parameter order, names, defaults and return types against the runtime API. Add representative calls in a new file under [clients](tools/check-wheel-types/clients/) when extending an API. With the development environment active, run the parity tests and build a wheel in a fresh directory.

```sh
(cd crates/helixio && python -m pytest python/tests/test_stub_parity.py python/tests/test_signature_parity.py -q)
wheels=$(mktemp -d)
(cd crates/helixio && maturin build --release --locked --interpreter python --out "$wheels")
python tools/check-wheel-types/check.py "$wheels"/*.whl
```

The [checker](tools/check-wheel-types/check.py) installs the wheel and pinned mypy in a temporary environment outside the checkout. It verifies the installed typing files, executes the clients, type-checks optional dataframe calls without importing the extras and requires one specific error for an integer date.

## Prepare a pull request

Helixio is licensed under [Apache-2.0](LICENSE.md). Unless you state otherwise,
a contribution you submit is licensed under the same terms, as section 5 of
the license describes. Submit only work you have the right to license.

For a sensitive report, follow [SECURITY.md](SECURITY.md).

- Use a commit subject that describes what changes for callers. List the tests you ran in the pull request. Keep numerical changes separate from code moves. Explain any tolerance change with a reproducible case.
- Mark a known simplification in the code with a comment that starts `// Limitation:` and states what is approximated and when it matters.
- Use QuantLib as the primary numerical reference, followed by ORE and Strata. Record the relevant assumptions when comparing results. The build runs independently of these reference libraries.
- Label synthetic data and document the source and redistribution terms for published data. Keep the [shared example market](examples/python/market/) and [Rust market fixture](examples/rust/src/lib.rs) consistent.
- Keep all three copies of `LICENSE.md` identical and both package copies of `NOTICE.txt` identical. Keep the QuantLib, holidays and fdlibm license texts in the [Python bundle](crates/helixio/THIRD_PARTY_LICENSES.txt) and review dependency licenses when `Cargo.lock` changes.

## Evidence for review

Choose the rows that apply. Matching Python and Rust outputs check the bindings.
Both call the same engine, so establish numerical correctness independently.

| Change | Include in the pull request |
|---|---|
| Model | Independent formula or versioned reference, limiting cases, units and errors |
| Product | Known price, required risk factors, invalid inputs and date boundaries |
| Sensitivity | AAD and central differences, signed bump, units, error and justified tolerance |
| Curve | Input repricing and calibration residuals by tenor |
| Calendar | Rule source and dates on both sides of the boundary |
| Performance | Reproducible command, hardware, build profile, workload and before/after timings |
| Binding | Signature, stub, exceptions and Rust parity checks |
| Regression | Minimal synthetic case that fails before the fix and passes afterwards |
| Documentation | Links checked and commands run for changed examples |

For example, take a synthetic one-year payment of USD 100 discounted at
a continuously compounded rate of 4%. For a +1 bp sensitivity, compare
the analytic change `-100 exp(-0.04) × 0.0001` with half the difference
between prices at 4.01% and 3.99%. Both give about −0.00960789 USD/bp.
The central difference has a leading error of about 1.6 × 10⁻¹¹ USD/bp,
so an absolute tolerance of 2 × 10⁻¹¹ covers truncation and rounding here.
Report the actual AAD result separately. Choose a bound for your own case.

## When CI runs

[Checks](.github/workflows/checks.yml) run on every pull request and on every
push to `main`. A merged pull request therefore runs twice. The run on `main`
verifies the merged result and warms the build cache that later pull requests
reuse, so keep both.

- Merge through pull requests. Do not push to `main` past the required checks.
- Tests read `README.md`, `CONTRIBUTING.md`, the examples index and the skill
  guides, so a change to those is not exempt. Add `[skip ci]` to a commit
  message only when no test reads the files it touches.
- To rehearse a release, run the release gates manually from the Actions tab.
  Do not push a tag to rehearse: a tag starting with `v` publishes to PyPI.

## Release checks

[Pull request checks](.github/workflows/checks.yml) run the Rust and Python
suites on Linux and macOS and check dependencies against [deny.toml](deny.toml).
Set `HELIXIO_REQUIRE_TWINS=1` to fail if the Rust examples cannot run.

Before tagging, a maintainer runs `python tools/changelog/changelog.py release`
with the version. It moves the entries of `changelog.d` into `CHANGELOG.md`. The
release stops if any entry is left behind.

Maintainers can run [release gates](.github/workflows/release-gates.yml)
manually to build a Windows x86-64 ABI3 wheel and test clean installs on
Python 3.12, 3.13 and 3.14.

A pushed tag matching `v` plus the workspace version runs
[release](.github/workflows/release.yml). It runs the checks and the release
gates, builds ABI3 wheels for x86-64 and ARM64 on Linux, macOS and Windows
plus a source archive, uploads them to PyPI and then creates the GitHub release from the
[release notes](.github/release-notes.md). Nothing is uploaded unless the
gates pass. A published version cannot be replaced. Check the release notes
against the [saved state format](crates/helixrs/src/persist.rs) before tagging.
