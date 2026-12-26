// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Every module crate has the version of the Tap.
//!
//! Why: a module crate writes its version out, so that a clone of its own repository builds (Tap #101), and several
//! modules answer it as the version of the Tap (`env!("CARGO_PKG_VERSION")`). A release moves them together:
//! `python3 -I .github/scripts/module-versions.py --write`.

use std::path::Path;

/// Gives the value of the first `version = "…"` line. Why: the workspace and each module crate write it that way.
fn version(manifest: &str) -> Option<&str> {
    manifest.lines().find_map(|line| line.strip_prefix("version = \"")?.split('"').next())
}

#[test]
fn module_crates_have_the_version_of_the_tap() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let workspace = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let wanted = env!("CARGO_PKG_VERSION");
    let mut bad = Vec::new();
    // the module crates of the workspace that take the shared crates by git address
    for folder in workspace.split('"').filter(|word| word.starts_with("modules/")) {
        let Ok(manifest) = std::fs::read_to_string(root.join(folder).join("Cargo.toml")) else { continue };
        if manifest.contains("Ward-Beck-Module-Core") && version(&manifest) != Some(wanted) {
            bad.push(format!("{folder}: {:?}, the Tap is {wanted}", version(&manifest)));
        }
    }
    bad.sort();
    bad.dedup();
    assert!(bad.is_empty(), "python3 -I .github/scripts/module-versions.py --write\n  {}", bad.join("\n  "));
}
