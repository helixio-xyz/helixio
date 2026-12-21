//! Every `with_*` method that returns the modified value warns when its
//! result is dropped: a forgotten rebinding is a silent no-op otherwise.

use std::path::Path;

/// The `pub fn with_*` methods under `dir` that return `Self` and carry no
/// `#[must_use]`, as `file:line name`.
fn unmarked(text: &str, file: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut found = Vec::new();
    for (at, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        let Some(rest) = trimmed.strip_prefix("pub fn with_") else {
            continue;
        };
        // The signature runs to the body's brace; it returns the value where
        // what follows the last arrow is `Self` alone.
        let signature: String = lines[at..]
            .iter()
            .take(40)
            .map(|l| l.split("//").next().unwrap_or_default())
            .collect::<Vec<_>>()
            .join(" ");
        let signature = signature.split('{').next().unwrap_or_default();
        let returns_self = signature
            .rsplit_once("->")
            .is_some_and(|(_, ret)| ret.split("where").next().unwrap_or_default().trim() == "Self");
        if !returns_self {
            continue;
        }
        // Attributes and doc lines sit directly above, in any order.
        let marked = lines[..at]
            .iter()
            .rev()
            .take_while(|l| {
                let l = l.trim_start();
                l.starts_with("#[")
                    || l.starts_with("///")
                    || l.starts_with("clippy::")
                    || l.starts_with("reason")
                    || l.starts_with(")]")
            })
            .any(|l| l.contains("must_use"));
        if !marked {
            let name = rest.split(['(', '<']).next().unwrap_or_default();
            found.push(format!("{file}:{} with_{name}", at + 1));
        }
    }
    found
}

fn walk(dir: &Path, found: &mut Vec<String>, read: &mut usize) {
    for entry in std::fs::read_dir(dir).expect("src is readable") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            walk(&path, found, read);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).expect("a source file");
            *read += text.matches("pub fn with_").count();
            found.extend(unmarked(&text, &path.display().to_string()));
        }
    }
}

#[test]
fn every_with_method_returning_self_is_must_use() {
    let (mut found, mut read) = (Vec::new(), 0);
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
        &mut read,
    );
    assert!(
        read > 300,
        "the scan read the sources: {read} `with_` methods"
    );
    assert!(
        found.is_empty(),
        "`with_*` methods returning `Self` without `#[must_use]`:\n  {}",
        found.join("\n  ")
    );
}

/// The scan names a planted omission and passes its marked twin, so a clean
/// run is not a scan that sees nothing.
#[test]
fn the_scan_names_a_planted_omission() {
    let planted = "impl T {\n    /// Sets x.\n    pub fn with_x(mut self, x: f64) -> Self {\n        self\n    }\n\n    /// Sets y.\n    #[must_use]\n    pub fn with_y(\n        mut self,\n        y: f64,\n    ) -> Self {\n        self\n    }\n\n    /// Fallible: `Result` is already must-use.\n    pub fn with_z(self) -> Result<Self, E> {\n        Ok(self)\n    }\n}\n";
    assert_eq!(unmarked(planted, "planted.rs"), vec!["planted.rs:3 with_x"]);
}
