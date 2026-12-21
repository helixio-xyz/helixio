//! One version number, agreed by everything that reports one.
//!
//! A release's compatibility contract is stated in terms of a
//! version number, so a number that disagrees with itself makes the contract
//! unreadable. Three places report one — the workspace, each crate's package,
//! and the `__version__` the Python package re-exports — and they agree
//! only because both crates write `version.workspace = true`. That is a line
//! somebody can delete, and nothing else would notice.
//!
//! The verdict is computed over **passed-in** declarations rather than over the
//! files directly, so the negative tests below can hand it the wrong ones and
//! prove it discriminates.

/// The `version = "..."` under `[workspace.package]`.
fn workspace_version(manifest: &str) -> Option<&str> {
    let after = manifest.split("[workspace.package]").nth(1)?;
    // Stop at the next section, so a `version` belonging to a dependency
    // further down the file cannot be read as the workspace's.
    let section = after.split("\n[").next()?;
    for line in section.lines() {
        if let Some(rest) = line.trim().strip_prefix("version") {
            let rest = rest.trim_start().strip_prefix('=')?;
            return Some(rest.trim().trim_matches('"'));
        }
    }
    None
}

/// Whether a member crate takes its version from the workspace.
fn inherits(manifest: &str) -> bool {
    manifest
        .lines()
        .any(|l| l.trim() == "version.workspace = true")
}

/// The workspace manifest, or `None` outside a checkout (see `common::workspace_file`).
fn root() -> Option<String> {
    crate::common::workspace_file("Cargo.toml").map(|s| crate::common::data(&s, 400, "Cargo.toml"))
}

#[test]
fn the_workspace_states_one_version() {
    let Some(manifest) = root() else { return };
    let declared = workspace_version(&manifest).expect("the workspace declares a version");
    assert_eq!(
        declared,
        helixrs::version(),
        "the workspace manifest says {declared} and the compiled crate reports {} — \
         these are the same number by construction, so a difference means the build \
         under test is not the tree under test",
        helixrs::version()
    );
}

#[test]
fn both_crates_take_the_workspace_version() {
    for name in ["helixrs", "helixio"] {
        let Some(manifest) = crate::common::workspace_file(&format!("crates/{name}/Cargo.toml"))
        else {
            return;
        };
        assert!(
            inherits(&manifest),
            "{name} does not write `version.workspace = true`, so its package version \
             and the wheel built from it can drift from the workspace's. One release \
             carries one number."
        );
    }
}

#[test]
fn the_declared_version_is_well_formed() {
    let Some(manifest) = root() else { return };
    let declared = workspace_version(&manifest).expect("the workspace declares a version");
    let parts: Vec<&str> = declared.split('.').collect();
    assert_eq!(parts.len(), 3, "{declared} is not a three-part version");
    assert!(
        parts.iter().all(|p| p.parse::<u32>().is_ok()),
        "{declared} has a part that is not a number"
    );
}

// --- the verdict discriminates --------------------------------------------------

#[test]
fn a_missing_workspace_version_is_noticed() {
    assert_eq!(
        workspace_version("[workspace.package]\nedition = \"2024\"\n"),
        None
    );
}

#[test]
fn a_dependency_version_is_not_read_as_the_workspaces() {
    let manifest = "[workspace.package]\nedition = \"2024\"\n\n\
                    [workspace.dependencies]\nserde = { version = \"1.0\" }\n";
    assert_eq!(
        workspace_version(manifest),
        None,
        "a version under a later section was read as the workspace's"
    );
}

#[test]
fn a_crate_that_pins_its_own_version_is_noticed() {
    assert!(
        !inherits("[package]\nname = \"x\"\nversion = \"9.9.9\"\n"),
        "a crate pinning its own version read as inheriting"
    );
    assert!(inherits(
        "[package]\nname = \"x\"\nversion.workspace = true\n"
    ));
}
