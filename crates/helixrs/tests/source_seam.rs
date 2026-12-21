//! The reading seam's own tests.
//!
//! A guard that has only ever run against healthy input proves nothing about
//! what it would reject, so each property is shown failing as well as passing.

use crate::common::{data, floor, source, strip_test_code};

#[test]
fn the_stripper_removes_a_whole_block_and_keeps_what_follows() {
    let src = "pub fn live() -> u8 { 1 }\n\
               #[cfg(test)]\n\
               mod tests {\n\
                   fn fixture() -> &'static str { \"fn wrong(convention: &str)\" }\n\
               }\n\
               pub fn also_live() -> u8 { 2 }\n";
    let out = strip_test_code(src);
    assert!(
        out.contains("live()") && out.contains("also_live()"),
        "{out}"
    );
    assert!(!out.contains("fixture"), "{out}");
    assert!(!out.contains("wrong(convention"), "{out}");

    // Two blocks, not only the first.
    let twice = format!("{src}#[cfg(test)]\nmod more {{ fn f() {{}} }}\npub fn third() {{}}\n");
    let out = strip_test_code(&twice);
    assert!(out.contains("third()"), "{out}");
    assert!(!out.contains("mod more"), "{out}");
}

#[test]
fn the_stripper_leaves_a_file_with_no_test_code_alone() {
    let src = "pub fn a() {}\npub fn b() {}\n";
    assert_eq!(strip_test_code(src), src);
}

#[test]
#[should_panic(expected = "against a floor of")]
fn a_floor_that_is_not_met_fails() {
    floor("short", 10_000, "a deliberately small source");
}

#[test]
#[should_panic(expected = "the stripper is cutting live code")]
fn a_source_that_is_almost_all_test_code_fails() {
    // Not a hypothetical shape: a file whose live half shrinks away is exactly
    // what a stripper bug looks like, and it would not empty the file.
    let whole = format!(
        "pub fn a() {{}}\n#[cfg(test)]\nmod t {{{}}}\n",
        " ".repeat(500)
    );
    source(&whole, 1, "a mostly-test file");
}

#[test]
fn a_healthy_source_passes_both_halves() {
    let whole = format!(
        "{}\n#[cfg(test)]\nmod t {{ fn f() {{}} }}\n",
        "pub fn live() {}\n".repeat(50)
    );
    let out = source(&whole, 100, "a healthy file");
    assert!(out.contains("live()"));
    assert!(!out.contains("mod t"));
}

#[test]
fn data_is_floored_but_not_stripped() {
    let text = "# a declaration\n#[cfg(test)] is just text here\n";
    assert_eq!(data(text, 10, "a declaration"), text);
}
