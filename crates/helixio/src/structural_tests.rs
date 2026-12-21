//! Source-level checks for market readers and binding dependencies.

use pyo3::types::PyAnyMethods;

/// Every `with_*` writer on `MarketContext` has a way to read back what it
/// pinned, and the way is recorded rather than assumed.
///
/// Three schemes serve the class. A **role-keyed** reader is named for the
/// kind it serves. The **identity** scheme is `curve(id)`, which serves the
/// four rate-curve roles in their printed spelling. The **exogenous-label**
/// scheme is `contents()` to enumerate and `watched(label)` to read. A
/// writer served by one of the latter two has no role-keyed reader *by
/// decision*, and the decision is recorded here with its reason — not left
/// implicit in the absence of a test.
///
/// Readers are taken from `MarketContext`'s own `#[pymethods]` block. A
/// scan of the whole file matches `DiscountCurve::discount` as a reader for
/// `with_discount`, which is a different type's method and would pass this
/// check for the wrong reason.
const READ_SCHEME: &[(&str, &str)] = &[
    (
        "with_discount",
        "role-keyed: discount(currency, collateral=); its factors from discount_factor(...)",
    ),
    ("with_projection", "role-keyed: projection(index)"),
    (
        "with_curve_helpers",
        "identity: curve(...) under every role the helpers' instruments declare",
    ),
    (
        "with_recipe_quotes",
        "identity: curve(...) under every role the recipe's pillars declare; \
         dropped_quotes() for the quotes it left out",
    ),
    ("with_repo_curve", "role-keyed: repo_curve(key)"),
    ("with_security_spread", "role-keyed: security_spread(key)"),
    ("with_repo_spread", "role-keyed: repo_spread(key)"),
    ("with_hull_white", "role-keyed: hull_white(currency)"),
    (
        "with_credit_intensity",
        "role-keyed: credit_intensity(credit, currency)",
    ),
    ("with_credit_crisis", "role-keyed: credit_crisis(credit)"),
    (
        "with_fx_rate_correlation",
        "role-keyed: fx_rate_correlation(base, quote, currency)",
    ),
    (
        "with_fx_credit_correlation",
        "role-keyed: fx_credit_correlation(base, quote, credit)",
    ),
    (
        "with_rate_correlation",
        "role-keyed: rate_correlation(currency, other)",
    ),
    (
        "with_flat_swaption_vol",
        "exogenous label: contents() then watched(label)",
    ),
    ("with_credit_curve", "role-keyed: credit_curve(credit)"),
    (
        "with_credit_quotes",
        "role-keyed: credit_curve(credit), the curve the ladder solves and its recovery",
    ),
    ("with_inflation_curve", "role-keyed: inflation_curve(index)"),
    ("with_fx_rates", "role-keyed: fx_rate(base, quote)"),
    ("with_fixings", "role-keyed: fixing / try_fixing / fixings"),
    ("with_counterparties", "role-keyed: counterparty(acronym)"),
    (
        "with_market_data",
        "identity: curve(...) under every role the demand's recipes build, fx_rate, fixing",
    ),
    ("with_recipes_from", "role-keyed: recipe(key) / recipes()"),
    (
        "with_securities",
        "role-keyed: security(id) / try_security(id)",
    ),
    (
        "with_securities_from",
        "role-keyed: security(id) / try_security(id)",
    ),
    (
        "with_bond_quote",
        "role-keyed: bond_quote(id) / try_bond_quote(id)",
    ),
];

/// The pairing fault in one (writers, readers, record) triple, if any.
///
/// Factored out of the sweep so the negative tests can hand it a market
/// that is wrong on purpose. A check that only ever runs over correct
/// source states nothing about what it would reject.
fn pairing_fault(writers: &[&str], readers: &[&str], record: &[(&str, &str)]) -> Option<String> {
    for writer in writers {
        let noun = &writer["with_".len()..];
        if readers.contains(&noun) {
            continue;
        }
        if !record.iter().any(|(w, _)| w == writer) {
            return Some(format!(
                "`{writer}` pins an input that nothing reads back: add a role-keyed reader named `{noun}`, or record the scheme that serves it"
            ));
        }
    }
    for (writer, _) in record {
        if !writers.contains(writer) {
            return Some(format!(
                "`{writer}` is recorded here and is not a writer on the class"
            ));
        }
    }
    None
}

#[test]
fn every_market_writer_has_a_reader_or_a_recorded_scheme() {
    let src = binding_source();
    let block = market_context_block(&src);
    let all = members(block);
    let writers: Vec<&str> = all
        .iter()
        .copied()
        .filter(|m| m.starts_with("with_"))
        .collect();
    let readers: Vec<&str> = all
        .iter()
        .copied()
        .filter(|m| !m.starts_with("with_"))
        .collect();
    assert!(
        writers.len() >= 15 && readers.len() >= 10,
        "the block scan found {} writers and {} readers; it is not reaching MarketContext",
        writers.len(),
        readers.len()
    );
    if let Some(fault) = pairing_fault(&writers, &readers, READ_SCHEME) {
        panic!("{fault}");
    }
}

#[test]
fn the_pairing_sweep_rejects_a_writer_with_no_way_back() {
    let record: &[(&str, &str)] = &[("with_repo_curve", "identity: curve(\"repo(GC)\")")];

    // Healthy: one role-keyed pair, one recorded scheme.
    assert!(
        pairing_fault(
            &["with_cap_vols", "with_repo_curve"],
            &["cap_vols", "curve"],
            record
        )
        .is_none()
    );

    // The defect this exists for: a new store nothing reads back.
    let fault = pairing_fault(&["with_repo_curve", "with_equity_vols"], &["curve"], record)
        .expect("a writer with no reader and no record must fail");
    assert!(fault.contains("with_equity_vols"), "{fault}");
    assert!(fault.contains("equity_vols"), "{fault}");

    // A record outliving its writer is a stale claim.
    let fault = pairing_fault(&["with_cap_vols"], &["cap_vols"], record)
        .expect("a record for a writer that does not exist must fail");
    assert!(fault.contains("is not a writer"), "{fault}");
}

/// The second `#[pymethods] impl PyMarket` block — the Python surface of
/// `MarketContext`, as opposed to the inherent Rust-side helpers above it.
fn market_context_block(src: &str) -> &str {
    let mut from = 0usize;
    let mut last: Option<&str> = None;
    while let Some(rel) = src[from..].find("impl PyMarket {") {
        let at = from + rel;
        let open = at + src[at..].find('{').expect("the impl opens");
        let bytes = src.as_bytes();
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
        // The Python surface is the block preceded by `#[pymethods]`.
        if src[..at].trim_end().ends_with("#[pymethods]") {
            last = Some(&src[open..j.min(src.len())]);
        }
        from = j.min(src.len()).max(at + 1);
    }
    last.expect("MarketContext has a #[pymethods] block")
}

/// Read methods regardless of whether sibling bindings call them.
fn function_name(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let rest = line
        .strip_prefix("pub(crate) ")
        .or_else(|| line.strip_prefix("pub(super) "))
        .or_else(|| line.strip_prefix("pub "))
        .unwrap_or(line)
        .strip_prefix("fn ")?;
    rest.split(['(', '<']).next()
}

fn members(block: &str) -> Vec<&str> {
    block.lines().filter_map(function_name).collect()
}

#[test]
fn source_checks_include_crate_visible_methods() {
    assert_eq!(
        members("fn a() {}\n    pub(crate) fn b() {}\npub fn c<T>() {}\npub(super) fn d() {}"),
        ["a", "b", "c", "d"]
    );
}

/// Run the same standard-library reader as pytest in the embedded interpreter.
/// Initialize before taking the GIL in tests that also exercise Python.
fn binding_files() -> &'static std::collections::BTreeMap<String, String> {
    use std::collections::BTreeMap;
    use std::sync::OnceLock;

    static FILES: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    FILES.get_or_init(|| {
        super::gil(|py| {
            let reader = pyo3::types::PyModule::from_code(
                py,
                pyo3::ffi::c_str!(include_str!("../python/tests/rust_sources.py")),
                c"rust_sources.py",
                c"rust_sources",
            )
            .expect("load the shared binding source reader");
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
            reader
                .call_method1("production_sources", (root,))
                .and_then(|files| files.extract())
                .expect("read production binding sources")
        })
    })
}

pub(super) fn binding_source() -> String {
    binding_files()
        .values()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn only_the_qad_binding_can_depend_on_the_ad_backend() {
    for (file, src) in binding_files() {
        if file == "qad.rs" || file.starts_with("qad/") {
            assert!(
                !src.contains("::tape") && !src.contains("Tape"),
                "{file} accesses tape controls"
            );
        } else {
            assert!(!src.contains("helixrs::qad"), "{file} names the AD module");
        }
    }
}
