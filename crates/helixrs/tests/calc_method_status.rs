//! Which vendor calc types are fully pinned, and which await independent
//! confirmation.
//!
//! A registry row books the part of its convention that is pinned and
//! says, as data, what is not: a rounding tail, a tax mode, a projection
//! awaiting independent confirmation. The load-bearing claim is that the
//! data and the row comments cannot drift — the pending set is re-derived here
//! from the comments themselves and must equal the table, code for code.

use std::collections::BTreeSet;

use helixrs::statics::calc_methods::{ConventionStatus, VendorCalcMethod};

fn registry_source() -> String {
    crate::common::source(
        include_str!("../src/statics/calc_methods.rs"),
        20_000,
        "src/statics/calc_methods.rs",
    )
}

/// The body of `from_code`'s match: from `match code {` to the arm list's end.
fn match_body(source: &str) -> Vec<&str> {
    let start = source
        .find("pub fn from_code(code: u16)")
        .expect("the resolver is in the file");
    let rest = &source[start..];
    let open = rest
        .find("match code {")
        .expect("the resolver matches on the code");
    let body = &rest[open..];
    let close = body.find("\n        };").expect("the match closes");
    body[..close].lines().collect()
}

/// The codes an arm line names — `12 =>` or `12 | 13 =>` at arm indent.
fn arm_codes(line: &str) -> Option<Vec<u16>> {
    let indent = line.len() - line.trim_start().len();
    if indent != 12 {
        return None;
    }
    let (head, _) = line.trim_start().split_once("=>")?;
    let codes: Option<Vec<u16>> = head.split('|').map(|c| c.trim().parse().ok()).collect();
    codes.filter(|c| !c.is_empty())
}

/// Every code whose row comments carry the `PENDING` marker. A row's comments are the block
/// directly above its arm line (section rules `// ---` excepted) through to
/// the line before the next row's block.
fn pending_by_comment(lines: &[&str]) -> BTreeSet<u16> {
    let is_row_comment =
        |l: &str| l.starts_with("            //") && !l.starts_with("            // ---");
    let mut rows: Vec<(usize, Vec<u16>)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if let Some(codes) = arm_codes(line) {
            let mut top = i;
            while top > 0 && is_row_comment(lines[top - 1]) {
                top -= 1;
            }
            rows.push((top, codes));
        }
    }
    let mut pending = BTreeSet::new();
    for (k, (top, codes)) in rows.iter().enumerate() {
        let end = rows.get(k + 1).map_or(lines.len(), |(next, _)| *next);
        let says_pending = lines[*top..end]
            .iter()
            .any(|l| l.trim_start().starts_with("//") && l.contains("PENDING"));
        if says_pending {
            pending.extend(codes.iter().copied());
        }
    }
    pending
}

#[test]
fn the_pending_table_is_what_the_row_comments_say() {
    let source = registry_source();
    let derived = pending_by_comment(&match_body(&source));
    assert!(
        derived.len() >= 50,
        "only {} pending rows found: the arm parser has stopped reading the registry",
        derived.len()
    );
    let table: BTreeSet<u16> = VendorCalcMethod::pending()
        .iter()
        .map(|(c, _)| *c)
        .collect();
    let missing: Vec<&u16> = derived.difference(&table).collect();
    let stale: Vec<&u16> = table.difference(&derived).collect();
    assert!(
        missing.is_empty(),
        "these rows' comments say PENDING and the table has no entry: {missing:?}"
    );
    assert!(
        stale.is_empty(),
        "the table marks these pending but their comments no longer say so: {stale:?}"
    );
}

#[test]
fn the_table_is_sorted_unique_and_every_code_resolves_with_its_gap() {
    let pending = VendorCalcMethod::pending();
    assert!(
        pending.windows(2).all(|w| w[0].0 < w[1].0),
        "ascending and unique"
    );
    for (code, gap) in pending {
        assert!(!gap.is_empty(), "{code}: a pending row names its gap");
        let method = VendorCalcMethod::from_code(*code).expect("a pending code still resolves");
        assert_eq!(method.status, ConventionStatus::Pending(gap));
        assert!(!method.status.is_pinned());
    }
}

#[test]
fn a_pinned_code_says_so_and_a_pending_one_names_its_gap() {
    let uk = VendorCalcMethod::from_code(26).expect("UK DMO");
    assert_eq!(uk.status, ConventionStatus::Pinned);
    let jgb = VendorCalcMethod::from_code(51).expect("JGB");
    let ConventionStatus::Pending(gap) = jgb.status else {
        panic!("JGB conventions are partly pending")
    };
    assert!(gap.contains("JSDA"), "{gap}");
}

/// The listing is the table: every pending code is a registered code, and
/// every registered code reports the status the pending table gives it.
#[test]
fn the_listing_is_the_table() {
    let codes = VendorCalcMethod::codes();
    assert!(codes.windows(2).all(|w| w[0] < w[1]));
    for (code, _) in VendorCalcMethod::pending() {
        assert!(codes.contains(code), "{code} is pending but not registered");
    }
    let registry = VendorCalcMethod::registry();
    assert_eq!(registry.len(), codes.len());
    let pending = registry.iter().filter(|m| !m.status.is_pinned()).count();
    assert_eq!(pending, VendorCalcMethod::pending().len());
}
