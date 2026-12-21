//! The seam every source-reading harness in this crate reads through.
//!
//! Every scan selects its source files, strips test-only code where needed
//! and enforces a minimum size. This prevents an empty scan or a negative
//! fixture from being counted as evidence about the production code.

#![allow(unreachable_pub)]

pub mod alloc;
pub(crate) mod credit;
pub(crate) mod pricing;

/// Whether this build is the platform the pinned figures were recorded on:
/// macOS, where the release gates run.
///
/// A figure pinned to the bit pins the platform's `exp`, `ln` and `pow` with
/// it, and those differ in the last digits from one C library to the next.
pub const PINNED_PLATFORM: bool = cfg!(target_os = "macos");

/// Holds `actual` to a figure pinned on [`PINNED_PLATFORM`]: to the bit
/// there, where not one bit may move, and to eleven significant digits
/// anywhere else, where the platform's own math library rounds differently
/// and a real change would still show.
///
/// # Panics
/// Where the figure moved.
#[track_caller]
pub fn assert_pinned(actual: f64, pinned: f64, what: &str) {
    if PINNED_PLATFORM {
        assert_eq!(
            actual.to_bits(),
            pinned.to_bits(),
            "{what}: {actual:e} vs pinned {pinned:e}"
        );
    } else {
        assert!(
            (actual - pinned).abs() <= 1e-11 * pinned.abs(),
            "{what}: {actual:e} vs pinned {pinned:e}, beyond a math library's rounding"
        );
    }
}

/// The date `y`-`m`-`day`, which the caller states is valid.
pub fn d(y: i32, m: u32, day: u32) -> jiff::civil::Date {
    helixrs::dates::from_ymd(y, m, day).expect("valid date")
}

/// Projection curves paired with the index keys they answer for: the
/// [`CurveByIndex`](helixrs::cashflows::legs::CurveByIndex) source for a bare
/// leg read against loose curves, outside any instrument's pricing view.
///
/// A key the pairing does not hold yields no curve rather than a substitute.
pub struct Projections<'a, R: helixrs::Scalar> {
    entries: Vec<(&'a str, &'a dyn helixrs::YieldCurve<R>)>,
}

impl<'a, R: helixrs::Scalar> Projections<'a, R> {
    /// No projection curve at all — a table over fixed coupons only.
    pub fn none() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// The curve resolved under `key`.
    pub fn of(key: &'a str, curve: &'a dyn helixrs::YieldCurve<R>) -> Self {
        Self {
            entries: vec![(key, curve)],
        }
    }

    /// This pairing with one more key.
    pub fn and(mut self, key: &'a str, curve: &'a dyn helixrs::YieldCurve<R>) -> Self {
        self.entries.push((key, curve));
        self
    }
}

impl<R: helixrs::Scalar> helixrs::cashflows::legs::CurveByIndex<R> for Projections<'_, R> {
    fn curve(&self, index: &str) -> Option<&dyn helixrs::YieldCurve<R>> {
        self.entries
            .iter()
            .find(|(k, _)| *k == index)
            .map(|(_, curve)| *curve)
    }
}

/// The US dollar.
pub fn usd() -> helixrs::Currency {
    "USD".parse().expect("a currency")
}

/// The euro.
pub fn eur() -> helixrs::Currency {
    "EUR".parse().expect("a currency")
}

/// The valuation date most files share, 2 January 2026.
pub fn valuation() -> jiff::civil::Date {
    d(2026, 1, 2)
}

/// `src` with every `#[cfg(test)]` block removed.
///
/// A harness that reads unstripped text extracts the negative tests' fixture
/// strings — which carry deliberately wrong signatures, because that is what a
/// negative test is — and reports them as findings.
pub fn strip_test_code(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    while let Some(rel) = src[i..].find("#[cfg(test)]") {
        let at = i + rel;
        out.push_str(&src[i..at]);
        let Some(open_rel) = src[at..].find('{') else {
            return out;
        };
        let open = at + open_rel;
        let mut depth = 0i32;
        let mut j = open;
        while j < bytes.len() {
            match bytes[j] {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            j += 1;
        }
        i = (j + 1).min(src.len());
    }
    out.push_str(&src[i.min(src.len())..]);
    out
}

/// `text`, having checked it carries at least `minimum` characters.
///
/// The floor is the **caller's** number, not a global minimum here: a sweep can
/// read a whole file and still extract nothing, so the useful claim is what
/// this harness expects to find.
#[track_caller]
pub fn floor(text: &str, minimum: usize, what: &str) -> String {
    assert!(
        text.len() >= minimum,
        "{what} came back with {} characters against a floor of {minimum}; \
         the read is not reaching what this check constrains",
        text.len()
    );
    text.to_owned()
}

/// A source file, stripped and floored.
#[track_caller]
pub fn source(whole: &str, minimum: usize, what: &str) -> String {
    let stripped = strip_test_code(whole);
    // The stripper removes whole brace blocks, so a bug in it shrinks what
    // every caller reads without emptying it — which no non-empty check would
    // catch.
    assert!(
        stripped.len() * 5 > whole.len() * 2,
        "stripping test code left {} of {} characters of {what}; \
         the stripper is cutting live code",
        stripped.len(),
        whole.len()
    );
    floor(&stripped, minimum, what)
}

/// Read the store and its declared production modules for the field, identity
/// and equality checks. Strip test code in each file before joining them.
pub fn market_store_source() -> String {
    fn read_module(path: &std::path::Path) -> String {
        let raw = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let production = source(&raw, 1, &path.display().to_string());
        let mut all = production.clone();
        for name in production
            .lines()
            .filter_map(|line| line.strip_prefix("mod ")?.strip_suffix(';'))
        {
            let child = path.with_extension("").join(format!("{name}.rs"));
            all.push('\n');
            all.push_str(&read_module(&child));
        }
        all
    }

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/market/store.rs");
    let store = read_module(&root);
    floor(&store, 100_000, "the market store")
}

/// A data file — a fixture, a declaration, the README. Floored, not stripped:
/// it is not Rust, and there is no test code in it to remove.
#[track_caller]
pub fn data(whole: &str, minimum: usize, what: &str) -> String {
    floor(whole, minimum, what)
}

/// A file of the **workspace**, read at run time, or `None` outside a checkout.
///
/// The version gate reads the workspace manifest, which sits two directories
/// above this crate. `include_str!` would bind it at compile time, and a copy
/// of this crate taken from its
/// release archive has no workspace above it, so the test binary would not
/// compile there. Reading at run time keeps the archive's `cargo test` green:
/// where the file is absent the gate reports that it is not in a checkout and
/// has nothing to hold, and where it is present the gate holds it. The path tried is printed either way, so a
/// skip inside the checkout is visible as the wrong path, not as silence.
pub fn workspace_file(relative: &str) -> Option<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join(relative);
    match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(err) => {
            println!(
                "not in a workspace checkout: {} ({err}); nothing to gate",
                path.display()
            );
            None
        }
    }
}

/// Every file under `tests/` is a module of the suite. With `autotests = false`
/// a file without its `mod` line in `main.rs` would never be compiled, so this
/// is the check that a new file was declared.
#[test]
fn every_test_file_is_declared() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests");
    let main = std::fs::read_to_string(format!("{dir}/main.rs")).expect("tests/main.rs");
    let mut missing = Vec::new();
    for entry in std::fs::read_dir(dir).expect("the tests directory") {
        let path = entry.expect("an entry").path();
        if path.extension().is_some_and(|e| e == "rs") {
            let stem = path
                .file_stem()
                .expect("a stem")
                .to_string_lossy()
                .into_owned();
            if stem != "main" && !main.contains(&format!("mod {stem};")) {
                missing.push(stem);
            }
        }
    }
    missing.sort();
    assert!(
        missing.is_empty(),
        "declare in tests/main.rs: {}",
        missing.join(", ")
    );
}

/// No module of the suite rebinds a calendar. An ingest is process-wide and
/// the suite's tests run concurrently in one process, so an override of a
/// shipped centre changes the dates of whatever else is scheduling on it at
/// that moment. Such tests belong in `tests/isolated/`, a target of their own.
#[test]
fn no_suite_module_ingests_a_calendar() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests");
    let mut offenders = Vec::new();
    for entry in std::fs::read_dir(dir).expect("the tests directory") {
        let path = entry.expect("an entry").path();
        if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).expect("a test file");
            if text.contains("ingest_calendar") {
                offenders.push(
                    path.file_name()
                        .expect("a name")
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    offenders.sort();
    assert!(
        offenders.is_empty(),
        "move to tests/isolated/ as a target of its own: {}",
        offenders.join(", ")
    );
}
