// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin features (XTM (Ward-Beck XTM console) #184). Each plugin crate of host/Cargo.toml is optional, a feature of its own name; the
//! default feature `plugins` must name every one of them, so a bare `cargo build` is still the whole Tap, and `core`
//! (the base of every member build) names only plugins.
//!
//! Why: a plugin added to [dependencies] but not to `plugins` would leave the default Tap without it, with no error.

use std::path::Path;

/// Gives the names in the array `key = [ … ]` of the [features] section.
fn feature(toml: &str, key: &str) -> Vec<String> {
    let features_section = toml.split("[features]").nth(1).expect("host/Cargo.toml has a [features] section");
    let start = features_section.find(&format!("\n{key} = [")).unwrap_or_else(|| panic!("no feature {key}"));
    let body = &features_section[start..];
    let body = &body[body.find('[').unwrap() + 1..body.find(']').unwrap()];
    body.split(',').map(|crate_name| crate_name.trim().trim_matches('"').to_string()).filter(|crate_name| !crate_name.is_empty()).collect()
}

#[test]
fn every_optional_plugin_is_in_the_default_build() {
    let toml = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let dependencies = toml.split("[dependencies]").nth(1).unwrap().split("\n[").next().unwrap();
    let optional: Vec<String> = dependencies
        .lines()
        .filter(|line| line.contains("optional = true"))
        .filter_map(|line| line.split([' ', '.', '=']).next().map(String::from))
        .collect();
    assert!(!optional.is_empty(), "no optional plugin in [dependencies]");
    let plugins = feature(&toml, "plugins");
    let missing: Vec<_> = optional.iter().filter(|crate_name| !plugins.contains(crate_name)).collect();
    assert!(missing.is_empty(), "optional plugins missing from the feature `plugins` (the default build): {missing:?}");
    let extra: Vec<_> = plugins.iter().filter(|crate_name| !optional.contains(crate_name)).collect();
    assert!(extra.is_empty(), "`plugins` names crates that are not optional dependencies: {extra:?}");
    let core = feature(&toml, "core");
    let bad: Vec<_> = core.iter().filter(|crate_name| !optional.contains(crate_name)).collect();
    assert!(bad.is_empty(), "`core` names crates that are not optional plugins: {bad:?}");
}
