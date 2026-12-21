//! Every field of the market's state is in the input walk, and no enum
//! mirrors a family identity but its recorded borrowed twin.
//!
//! The listing is built from the same walk the lift reads, and the guarantee
//! the module documents is that a store cannot be filled by a builder and stay
//! invisible. A store field with a builder and a reader that is in neither the
//! walk nor the listing breaks it — the guarantee would hold only for the
//! stores that happen to be in the walk already, which is not a guarantee.
//!
//! The Python guard compares the listing against the **builder verbs**. This
//! one compares it against the **struct**, which is one level further back: a
//! field can exist with no verb at all, and the verb-derived guard would never
//! look at it.

use crate::common::market_store_source as store;

/// The fields the input walk yields. Each is read by `inputs()`, which is
/// checked below rather than taken on trust — a name in this list that the walk
/// does not read is the same omission the list exists to catch.
const WALKED: &[&str] = &["terms", "vols", "observations", "marks"];

/// The fields deliberately outside the walk, each with the reason. The state
/// holds nothing beside the walk by construction; this list exists so a field
/// added to it without a family fails naming itself rather than passing as
/// recorded.
const OUTSIDE: &[(&str, &str)] = &[(
    "bond_quotes",
    "the observed quote behind a derived security spread; the spread, in `terms`, is what a \
     valuation reads, and the quote contributes no parameter",
)];

/// The field names of a `struct` declaration, at its own brace depth.
fn struct_fields<'a>(src: &'a str, declaration: &str) -> Vec<&'a str> {
    let body = block_after(src, declaration);
    body.lines()
        .filter_map(|line| {
            let trimmed = line.trim_start();
            // Exactly one level of indentation: a nested type's fields are not
            // this struct's fields.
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

/// Names the first field the walk neither yields nor records as outside it.
///
/// Takes its inputs rather than reading them, so the negative test can hand it
/// a store the struct does not have.
fn walk_fault(
    fields: &[&str],
    walked: &[&str],
    outside: &[(&str, &str)],
    walk_body: &str,
) -> Option<String> {
    for field in fields {
        if walked.contains(field) {
            if !walk_body.contains(&format!("self.state.{field}")) {
                return Some(format!(
                    "`{field}` is recorded as walked and `inputs()` never reads it — \
                     the record is the omission, one level up"
                ));
            }
        } else if !outside.iter().any(|(name, _)| name == field) {
            return Some(format!(
                "`{field}` is a store field the input walk does not yield and nothing \
                 records as outside it; give it an `Input` variant, or record why it is not one"
            ));
        }
    }
    for name in walked.iter().chain(outside.iter().map(|(n, _)| n)) {
        if !fields.contains(name) {
            return Some(format!(
                "`{name}` is recorded here and is no longer a field on the store"
            ));
        }
    }
    None
}

#[test]
fn every_store_field_is_walked_or_recorded_outside_it() {
    let store = store();
    let fields = struct_fields(&store, "struct MarketState {");
    assert!(
        fields.len() >= 4,
        "the struct scan found {} fields; it is not reaching MarketState",
        fields.len()
    );
    let walk = block_after(&store, "fn inputs(&self)");
    assert!(
        walk.contains("chain"),
        "the walk scan did not find the chained iterator"
    );

    if let Some(fault) = walk_fault(&fields, WALKED, OUTSIDE, walk) {
        panic!("{fault}");
    }
}

#[test]
fn the_field_sweep_rejects_a_store_added_beside_the_walk() {
    let body = "self.state.curves self.state.equity_vols";

    // Healthy: one walked field the walk reads, one recorded outside it.
    assert!(
        walk_fault(
            &["curves", "layout"],
            &["curves"],
            &[("layout", "derived")],
            body
        )
        .is_none()
    );

    // The case this guard exists for: a store field in neither list.
    let fault = walk_fault(&["curves", "commodity"], &["curves"], &[], body)
        .expect("a field the walk does not yield must fail");
    assert!(fault.contains("commodity"), "{fault}");

    // A field recorded as walked that `inputs()` never reads — which is what
    // the list would look like if someone added the name and not the chain.
    let fault = walk_fault(&["curves", "equities"], &["curves", "equities"], &[], body)
        .expect("a recorded-but-unwalked field must fail");
    assert!(fault.contains("equities"), "{fault}");

    // A record outliving its field is a stale claim.
    let fault = walk_fault(&["curves"], &["curves", "fixings"], &[], body)
        .expect("a record for a field that no longer exists must fail");
    assert!(fault.contains("no longer a field"), "{fault}");
}

/// The identities an enum in the store module may not mirror, and the one
/// borrowed twin each is allowed — the allocation-free form a lookup on the
/// resolution path compares against, which is the only reason a second
/// enumeration of the same variants exists.
const IDENTITIES: &[(&str, &str, &str)] = &[
    (
        "pub enum CurveId {",
        "CurveIdRef",
        "the borrowed curve identity resolution looks a term up by",
    ),
    (
        "pub enum VolSurfaceId {",
        "VolSurfaceIdRef",
        "the borrowed surface identity resolution looks a vol up by",
    ),
    (
        "pub(crate) enum MarkId {",
        "MarkIdRef",
        "the borrowed mark identity resolution looks a mark up by",
    ),
];

/// The variant names of the enum whose declaration opens with `declaration`.
fn variants<'a>(src: &'a str, declaration: &str) -> Vec<&'a str> {
    block_after(src, declaration)
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim_start();
            if line.len() - trimmed.len() != 4
                || trimmed.starts_with("//")
                || trimmed.starts_with('#')
            {
                return None;
            }
            let name: &str = trimmed
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .next()?;
            name.chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase())
                .then_some(name)
        })
        .collect()
}

/// Every `enum` the store module declares, by name.
fn store_enums(src: &str) -> Vec<String> {
    src.lines()
        .filter_map(|line| {
            let trimmed = line.trim_start();
            let rest = trimmed
                .strip_prefix("pub(crate) enum ")
                .or_else(|| trimmed.strip_prefix("pub(super) enum "))
                .or_else(|| trimmed.strip_prefix("pub enum "))
                .or_else(|| trimmed.strip_prefix("enum "))?;
            Some(
                rest.chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect(),
            )
        })
        .collect()
}

/// A store enum whose variants are an identity's, one for one, is the
/// per-kind list the families exist to remove — unless it is that identity's
/// recorded borrowed twin.
#[test]
fn no_store_enum_mirrors_a_family_identity_but_its_borrowed_twin() {
    let store = store();
    let risk = crate::common::source(
        include_str!("../src/market/risk.rs"),
        20_000,
        "market/risk.rs",
    );
    let enums = store_enums(&store);
    assert!(
        enums.len() >= 5,
        "the enum scan found {} enums in the store module; it is not reading the module",
        enums.len()
    );
    for (declaration, twin, reason) in IDENTITIES {
        let identity: Vec<&str> = variants(&risk, declaration);
        assert!(
            identity.len() >= 6,
            "{declaration} read too few variants: {identity:?}"
        );
        assert!(!reason.trim().is_empty());
        let mut twins_seen = 0;
        for name in &enums {
            let head = store
                .find(&format!("enum {name} "))
                .or_else(|| store.find(&format!("enum {name}<")))
                .expect("a declared enum is findable");
            let decl = &store[head..];
            let decl = &decl[..=decl.find('{').expect("an enum opens a block")];
            let mine = variants(&store, decl);
            if mine == identity {
                assert_eq!(
                    name, twin,
                    "`{name}` mirrors {declaration} variant for variant; only `{twin}` may ({reason})"
                );
                twins_seen += 1;
            }
        }
        assert_eq!(
            twins_seen, 1,
            "the recorded twin `{twin}` was not found mirroring {declaration}"
        );
    }
}
