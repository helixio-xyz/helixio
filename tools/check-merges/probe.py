"""One made-up feature, added everywhere a real one is: the change of one PR.

The files of two probes differ only in their name, which is the hard case for a
line merge: whatever the two share, Git may fold into one copy.
"""

from pathlib import Path

NEW_FILES = {
    "changelog.d/{name}.md": '''\
### Added

- `products.{Name}` holds a quantity, and `risk.{name}_value` prices it.

### Changed

- `products.{Name}` refuses a quantity that is not finite.
''',
    "crates/helixrs/src/instruments/{name}.rs": '''\
//! A made-up product that checks how two branches merge.

/// A labelled quantity.
#[derive(Clone, Debug, PartialEq)]
pub struct {Name} {{
    label: String,
    quantity: f64,
}}

impl {Name} {{
    /// A quantity under a caller's label.
    ///
    /// # Errors
    ///
    /// [`{Name}Error`] unless the quantity is finite.
    pub fn new(label: String, quantity: f64) -> Result<Self, {Name}Error> {{
        if quantity.is_finite() {{
            Ok(Self {{ label, quantity }})
        }} else {{
            Err({Name}Error)
        }}
    }}

    /// The caller's label.
    #[must_use]
    pub fn label(&self) -> &str {{
        &self.label
    }}

    /// The quantity, in units.
    #[must_use]
    pub fn quantity(&self) -> f64 {{
        self.quantity
    }}
}}

/// The quantity is not finite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct {Name}Error;

impl std::fmt::Display for {Name}Error {{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {{
        f.write_str("the quantity must be finite")
    }}
}}

impl std::error::Error for {Name}Error {{}}
''',
    "crates/helixrs/src/analytics/{name}.rs": '''\
//! The value of a made-up product.

use crate::instruments::{name}::{Name};

/// What `held` is worth at `price` per unit.
#[must_use]
pub fn {name}_value(held: &{Name}, price: f64) -> f64 {{
    held.quantity() * price
}}
''',
    "crates/helixrs/tests/{name}.rs": '''\
//! A made-up product, its value and its error.

use helixrs::{{Error, {Name}, {Name}Error, {name}_value}};

#[test]
fn {name}_is_worth_its_quantity_times_the_price() {{
    let held = {Name}::new("desk".to_owned(), 2.0).expect("a finite quantity");
    assert_eq!({name}_value(&held, 1.5), 3.0);
}}

#[test]
fn {name}_refuses_and_the_refusal_converts() {{
    let refused = {Name}::new("desk".to_owned(), f64::NAN).unwrap_err();
    assert_eq!(refused, {Name}Error);
    assert!(matches!(Error::from(refused), Error::Product(_)));
}}
''',
    "crates/helixio/src/{name}.rs": '''\
//! Binding of a made-up product.
use crate::exceptions::value_err;
use pyo3::prelude::*;

/// A labelled quantity.
#[pyclass(name = "{Name}", module = "helixio.products", frozen)]
pub struct Py{Name}(helixrs::{Name});

#[pymethods]
impl Py{Name} {{
    #[new]
    fn new(label: String, quantity: f64) -> PyResult<Self> {{
        helixrs::{Name}::new(label, quantity)
            .map(Self)
            .map_err(value_err)
    }}

    fn __repr__(&self) -> String {{
        format!("{Name}({{:?}}, {{}})", self.0.label(), self.0.quantity())
    }}

    /// The caller's label.
    #[getter]
    fn label(&self) -> &str {{
        self.0.label()
    }}

    /// The quantity, in units.
    #[getter]
    fn quantity(&self) -> f64 {{
        self.0.quantity()
    }}
}}

/// What a holding is worth at a price per unit.
#[pyfunction]
pub(crate) fn {name}_value(held: &Py{Name}, price: f64) -> f64 {{
    helixrs::{name}_value(&held.0, price)
}}
''',
    "crates/helixio/python/helixio/_stubs/{name}.pyi": '''\
"""Stubs of a made-up product."""

class {Name}:
    """A labelled quantity."""

    def __init__(self, label: str, quantity: float) -> None: ...
    @property
    def label(self) -> str:
        """The caller's label."""
    @property
    def quantity(self) -> float:
        """The quantity, in units."""

def {name}_value(held: {Name}, price: float) -> float:
    """What a holding is worth at a price per unit."""
''',
    "crates/helixio/python/tests/round_trips/{name}.py": '''\
"""Spellings on a made-up product."""

from round_trips import OPEN

ROWS = [("{Name}.label", (OPEN, "the caller's own label", None))]
''',
    "tools/check-wheel-types/clients/{name}.py": '''\
"""Typed calls of a made-up product."""

from typing import assert_type

import helixio as hlx

held = hlx.products.{Name}("desk", 2.0)
assert_type(held.label, str)
assert_type(hlx.risk.{name}_value(held, 1.5), float)
''',
    "examples/python/foundations/{name}.py": '''\
"""A made-up product, in two steps.

What it is
    A quantity under a label, worth the quantity times the price of one unit.
    It exists to check how two branches merge, and is in no release. A real
    example says here what a desk uses the contract for.

Convention
    The quantity is signed and in units. The price is per unit, in the currency
    the caller works in, and the value is in the same currency. Nothing is
    discounted, no date is read and no market is needed.

What it shows
    1. a holding is made from a label and a quantity;
    2. its value is the quantity times the price.

Market
    None. The price of 1.50 is made up for illustration. A real example takes
    its inputs from the shared `market` module, so both languages read the same
    quotes on the same date.

Run (from examples/python)
    python -m foundations.{name}
    cargo run -p helixio-examples --example foundations-{name}
"""

import helixio as hlx

# --- 1. Hold a quantity ---------------------------------------------------------
held = hlx.products.{Name}("desk", 2.0)
print(f"quantity {{held.quantity:.2f}}")

# --- 2. Value it ----------------------------------------------------------------
print(f"value {{hlx.risk.{name}_value(held, 1.5):.2f}}")
''',
    "examples/rust/examples/foundations/{name}.rs": '''\
//! A made-up product, in two steps — the Rust twin of
//! `examples/python/foundations/{name}.py`.
//!
//! What it is: a quantity under a label, worth the quantity times the price of
//! one unit. It exists to check how two branches merge, and is in no release.
//! A real example says here what a desk uses the contract for.
//!
//! Convention: the quantity is signed and in units. The price is per unit, in
//! the currency the caller works in, and the value is in the same currency.
//! Nothing is discounted, no date is read and no market is needed.
//!
//! Market: none. The price of 1.50 is made up for illustration.
//!
//! Run:  cargo run -p helixio-examples --example foundations-{name}

use helixrs::{{{Name}, Result, {name}_value}};

fn main() -> Result<()> {{
    // --- 1. Hold a quantity -----------------------------------------------------
    let held = {Name}::new("desk".to_owned(), 2.0)?;
    println!("quantity {{:.2}}", held.quantity());

    // --- 2. Value it ------------------------------------------------------------
    println!("value {{:.2}}", {name}_value(&held, 1.5));
    Ok(())
}}
''',
}

#: (file, the line a new line goes in front of, the new lines). The line is the
#: end of its list, so two probes always meet at one place.
NEW_LINES = [
    ("crates/helixrs/src/instruments.rs", "\n#[macro_use]\nmod any_instrument;", "pub mod {name};\n"),
    ("crates/helixrs/src/analytics.rs", None, "pub mod {name};\n"),
    ("crates/helixrs/src/lib.rs", "}};\n\n/// The version of this crate",
     "    analytics::{name}::{name}_value,\n    instruments::{name}::{Name},\n    instruments::{name}::{Name}Error,\n"),
    ("crates/helixrs/src/error/conversions.rs", "}}\n\ngrouped! {{\n    Reference;",
     "    crate::instruments::{name}::{Name}Error,\n"),
    ("crates/helixrs/surface.txt", None, "collapses_into  {Name}Error  ValueError  # a quantity that is not finite\n"),
    ("crates/helixrs/tests/main.rs", None, "mod {name};\n"),
    ("crates/helixio/src/lib.rs", "\n/// Erase the concrete Python type", "mod {name};\n"),
    ("crates/helixio/src/lib.rs", "    }}\n    Ok(())\n}}\n\n/// The `helixio._core` extension module",
     "        class {name}::Py{Name};\n        function {name}::{name}_value;\n"),
    ("crates/helixio/python/helixio/_stubs/__init__.pyi", None, "from helixio._stubs.{name} import *\n"),
    ("crates/helixio/python/helixio/products.py", ")\n\n__all__", "    {Name},\n"),
    ("crates/helixio/python/helixio/products.py", "]\n", '    "{Name}",\n'),
    ("crates/helixio/python/helixio/risk.py", ")\nfrom helixio._core import credit_measures", "    {name}_value,\n"),
    ("crates/helixio/python/helixio/risk.py", "]\n", '    "{name}_value",\n'),
    ("examples/rust/Cargo.toml", "]\n\n[package]",
     '    {{ name = "foundations-{name}", path = "examples/foundations/{name}.rs" }},\n'),
    ("examples/README.md", "\n### curves",
     "| [{name}](python/foundations/{name}.py) · [rs](rust/examples/foundations/{name}.rs) |  | A made-up product |\n"),
]

#: A registered product needs a pricer, so this entry is merged and not built.
#: It is the one entry of two lines. Its doc line has to differ from the other
#: branch's, as it does for real products: Git keeps one copy of equal lines.
PRODUCT_LINE = ("crates/helixrs/src/instruments.rs", "}}\n",
                '    /// The made-up product `{name}`.\n    {Name}({name}::{Name}) => "{Name}",\n')


def add(root: Path, name: str, product: bool = False) -> None:
    """Write the change for `name` (snake_case) into the checkout at `root`."""
    names = {"name": name, "Name": "".join(part.title() for part in name.split("_"))}
    for path, text in NEW_FILES.items():
        target = root / path.format(**names)
        if target.exists():
            raise SystemExit(f"{target} already exists")
        target.write_text(text.format(**names), encoding="utf-8")
    for path, before, lines in NEW_LINES + [PRODUCT_LINE] * product:
        text = (root / path).read_text(encoding="utf-8")
        before = "" if before is None else before.format()
        at = text.rfind(before) if before else len(text)
        if at < 0:
            raise SystemExit(f"{path}: the end of its list moved; expected {before!r}")
        (root / path).write_text(text[:at] + lines.format(**names) + text[at:], encoding="utf-8")
