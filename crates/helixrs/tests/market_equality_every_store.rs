//! Check every field of `MarketContext` against its equality implementation.
//!
//! `MarketState` derives equality, including basket and CMS spread correlations.
//! For the context itself, each field must appear in `eq` or have a documented
//! reason for exclusion. Stale exclusions also fail the check.

use crate::common::market_store_source as store;

/// The fields deliberately outside equality, each with the reason. These are
/// the records of how the market was or would be built, and the caches
/// derived from the compared state — never a store the lift reads.
const OUTSIDE: &[(&str, &str)] = &[
    (
        "build",
        "how the market was or would be built — provenance, refits, recipes; history, not state",
    ),
    (
        "misdated",
        "derived from the dated stores' reference dates against `as_of`, which are compared",
    ),
    (
        "layout",
        "derived from the walk over the compared state; a cache, not state",
    ),
    (
        "fetched",
        "the market data the current snapshot was built from; history, not state",
    ),
    (
        "source_recipes",
        "how the current date's curves were, or would be, built from a source's recipes; the build record, not state",
    ),
    (
        "asked",
        "what the current snapshot asked of a source, kept for a refresh; a record of how the market was filled, not state",
    ),
    (
        "report",
        "what the last fetch asked for and got; a record of how the market was filled, not state",
    ),
];

/// The field names of a `struct` declaration, at its own brace depth.
fn struct_fields<'a>(src: &'a str, declaration: &str) -> Vec<&'a str> {
    let body = block_after(src, declaration);
    body.lines()
        .filter_map(|line| {
            let trimmed = line.trim_start();
            if line.len() - trimmed.len() != 4 {
                return None;
            }
            let field = trimmed.strip_prefix("pub(super) ").unwrap_or(trimmed);
            let (name, rest) = field.split_once(':')?;
            if !rest.starts_with(' ') || name.is_empty() {
                return None;
            }
            name.chars()
                .all(|c| c.is_ascii_lowercase() || c == '_')
                .then_some(name)
        })
        .collect()
}

/// The brace-matched block that follows `opening` — the first one only.
fn block_after<'a>(src: &'a str, opening: &str) -> &'a str {
    let at = src.find(opening).unwrap_or_else(|| {
        panic!("`{opening}` is not in the store module; the scan is reading nothing")
    });
    let open = at + src[at..].find('{').expect("the declaration opens a block");
    let bytes = src.as_bytes();
    let mut depth = 0i32;
    for (j, byte) in bytes.iter().enumerate().skip(open) {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return &src[open + 1..j];
                }
            }
            _ => {}
        }
    }
    panic!("`{opening}` never closes");
}

/// The fields an equality body compares: every `self.<field>` that is held
/// `==` against `other.<field>`. Read by token, so rustfmt's wrapping of a
/// long conjunction does not matter.
fn compared_fields(eq_body: &str) -> Vec<String> {
    let tokens: Vec<&str> = eq_body.split_whitespace().collect();
    let mut out = Vec::new();
    for window in tokens.windows(3) {
        let [lhs, op, rhs] = window else { continue };
        let (Some(field), Some(other)) = (lhs.strip_prefix("self."), rhs.strip_prefix("other."))
        else {
            continue;
        };
        if *op == "==" && field == other {
            out.push(field.to_owned());
        }
    }
    out
}

/// Names the first field equality neither compares nor records as outside it.
///
/// Takes its inputs rather than reading them, so the negative test can hand it
/// a struct the store does not have.
fn equality_fault(
    fields: &[&str],
    compared: &[String],
    outside: &[(&str, &str)],
) -> Option<String> {
    for field in fields {
        let is_compared = compared.iter().any(|c| c == field);
        let is_outside = outside.iter().any(|(name, _)| name == field);
        match (is_compared, is_outside) {
            (true, true) => {
                return Some(format!(
                    "`{field}` is compared by `eq` and recorded as outside equality; one claim is wrong"
                ));
            }
            (false, false) => {
                return Some(format!(
                    "`{field}` is a store field `eq` does not compare and nothing records as \
                     outside equality; compare it, or record why two markets differing in it are one"
                ));
            }
            _ => {}
        }
    }
    for (name, reason) in outside {
        if !fields.contains(name) {
            return Some(format!(
                "`{name}` is recorded as outside equality and is no longer a field on the store"
            ));
        }
        if reason.trim().is_empty() {
            return Some(format!(
                "`{name}` is recorded as outside equality without a reason"
            ));
        }
    }
    for name in compared {
        if !fields.contains(&name.as_str()) {
            return Some(format!(
                "`eq` compares `{name}`, which is not a field on the store"
            ));
        }
    }
    None
}

#[test]
fn every_store_field_is_compared_or_recorded_outside_equality() {
    let store = store();
    let fields = struct_fields(&store, "pub struct MarketContext {");
    assert!(
        fields.len() >= 5,
        "the struct scan found {} fields; it is not reaching MarketContext",
        fields.len()
    );
    let imp = block_after(&store, "impl PartialEq for MarketContext");
    let compared = compared_fields(block_after(imp, "fn eq("));
    assert!(
        compared.len() >= 2,
        "the equality scan found {} comparisons; it is not reading the `eq` body",
        compared.len()
    );

    if let Some(fault) = equality_fault(&fields, &compared, OUTSIDE) {
        panic!("{fault}");
    }
}

#[test]
fn the_field_sweep_rejects_a_store_left_out_of_the_comparison() {
    let compared =
        |names: &[&str]| -> Vec<String> { names.iter().map(|n| (*n).to_owned()).collect() };

    // Healthy: one compared field, one recorded outside.
    assert!(
        equality_fault(
            &["curves", "layout"],
            &compared(&["curves"]),
            &[("layout", "derived")]
        )
        .is_none()
    );

    // A field missing from both lists must fail the check.
    let fault = equality_fault(
        &["curves", "basket_correlations"],
        &compared(&["curves"]),
        &[],
    )
    .expect("a field eq does not compare must fail");
    assert!(fault.contains("basket_correlations"), "{fault}");

    // A field claimed both ways.
    let fault = equality_fault(
        &["curves", "layout"],
        &compared(&["curves", "layout"]),
        &[("layout", "derived")],
    )
    .expect("a field compared and recorded outside must fail");
    assert!(fault.contains("one claim is wrong"), "{fault}");

    // A record outliving its field is a stale claim.
    let fault = equality_fault(
        &["curves"],
        &compared(&["curves"]),
        &[("recipes", "history")],
    )
    .expect("a record for a field that no longer exists must fail");
    assert!(fault.contains("no longer a field"), "{fault}");

    // A comparison of a field that does not exist is a stale `eq`.
    let fault = equality_fault(&["curves"], &compared(&["curves", "credit"]), &[])
        .expect("a comparison of a field that no longer exists must fail");
    assert!(fault.contains("not a field"), "{fault}");
}

#[test]
fn the_comparison_scan_reads_a_wrapped_conjunction() {
    let body = "self.as_of == other.as_of\n            && self.curves\n                == other.curves\n            && self.fx == other.fixings";
    // The mismatched last pair is not a comparison of one field.
    assert_eq!(compared_fields(body), ["as_of", "curves"]);
}
