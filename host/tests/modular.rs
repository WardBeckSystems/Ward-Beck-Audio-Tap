// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The modularity rule. Each `cargo test` checks it: a crate depends only on the shell and the shell libraries.
//!
//! - A plugin crate (it has a `plug()`: an app or a module) depends only on library crates: the plugin contract,
//!   utils/*, the generators, or the module's own core library. It never depends on another plugin.
//! - A library depends only on libraries.
//! - Only the host takes in the plugins. Its build.rs plugs in each plugin that its Cargo.toml lists.
//! - No build script reads the sources of a different crate.
//!
//! Why: DOCUMENTATION.md section 4. A module repository must stand alone.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Gives the workspace root. Why: all checks read the manifests from it.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

/// Gives the map of workspace dependency name → folder (path dependencies only). Why: each check walks all crates.
fn crates() -> BTreeMap<String, PathBuf> {
    let ws = std::fs::read_to_string(root().join("Cargo.toml")).unwrap();
    let mut m = BTreeMap::new();
    for l in ws.lines() {
        let t = l.trim_start();
        let Some(name) = t.split([' ', '=']).next().filter(|n| n.starts_with("wbs-")) else { continue };
        if let Some(i) = t.find("path") {
            let rest = &t[i..];
            if let Some(q) = rest.find('"') {
                let p = &rest[q + 1..];
                m.insert(name.to_string(), root().join(&p[..p.find('"').unwrap()]));
            }
        }
    }
    m
}

/// Tells if the crate in `dir` is a plugin (its lib has a `plug()`). Why: the rule is different for plugins and libraries.
fn is_plugin(dir: &Path) -> bool {
    let toml = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap_or_default();
    let lib = toml
        .split("[lib]")
        .nth(1)
        .and_then(|s| s.lines().find(|l| l.trim_start().starts_with("path")))
        .and_then(|l| l.split('"').nth(1).map(String::from))
        .unwrap_or_else(|| "src/lib.rs".into());
    let src = std::fs::read_to_string(dir.join(lib)).unwrap_or_default();
    src.contains("pub fn plug()") || src.contains("pub use plugin::plug;") || src.contains("pub use crate::plugin::plug;")
}

/// Gives the wbs-* crates that the Cargo.toml in `dir` depends on: to build, to test or in its build step.
/// Why: a plugin dependency in any of these sections breaks the rule.
fn deps(dir: &Path) -> Vec<String> {
    let toml = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap_or_default();
    let mut out = Vec::new();
    let mut on = false;
    for l in toml.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            on = matches!(t, "[dependencies]" | "[dev-dependencies]" | "[build-dependencies]");
            continue;
        }
        if on {
            if let Some(n) = t.split(['.', ' ', '=']).next().filter(|n| n.starts_with("wbs-")) {
                out.push(n.to_string());
            }
        }
    }
    out
}

/// The one exception (user, 2026-12-12: "Allow IS-07/IS-12"). The control protocols that serve the console's NMOS
/// trees again read the trees from the plugins that keep them.
///
/// Why: Ember+ and SNMP mirror the IS-12 device tree. SNMP also mirrors the IS-07 tallies. They add no state of
/// their own to those trees.
const MIRRORS: &[(&str, &str)] = &[("wbs-ember", "wbs-is12"), ("wbs-snmp", "wbs-is12"), ("wbs-snmp", "wbs-is07")];

/// Fails when a crate depends on a plugin (except MIRRORS). Why: a plugin must not depend on another plugin.
#[test]
fn plugins_depend_only_on_the_shell_and_its_libraries() {
    let all = crates();
    let host = root().join("host");
    let mut bad = Vec::new();
    for (name, dir) in &all {
        if *dir == host {
            continue;
        }
        let me = if is_plugin(dir) { "plugin" } else { "library" };
        for d in deps(dir) {
            if let Some(ddir) = all.get(&d) {
                if is_plugin(ddir) && !MIRRORS.contains(&(name.as_str(), d.as_str())) {
                    bad.push(format!("{me} {name} depends on the plugin {d}"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "modularity: only the shell and its libraries may be depended on:\n  {}", bad.join("\n  "));
}

/// Fails when a host source file names a plugin crate. Why: the host takes in plugins only through its Cargo.toml.
#[test]
fn the_host_names_no_plugin_in_its_source() {
    let all = crates();
    let plugins: Vec<String> = all.iter().filter(|(_, d)| is_plugin(d)).map(|(n, _)| n.replace('-', "_")).collect();
    let mut bad = Vec::new();
    for f in ["main.rs", "http.rs", "server.rs", "guard.rs", "site.rs", "panels.rs", "sockets.rs", "stream.rs"] {
        let src = std::fs::read_to_string(root().join("host/src").join(f)).unwrap_or_default();
        for p in &plugins {
            if src.contains(&format!("{p}::")) || src.contains(&format!("use {p}")) {
                bad.push(format!("host/src/{f} names {p}"));
            }
        }
    }
    assert!(bad.is_empty(), "the host takes plugins in only through its Cargo.toml (build.rs):\n  {}", bad.join("\n  "));
}

/// Fails when a build.rs reads a path outside its own crate. Why: a module repository must build alone.
#[test]
fn no_build_script_reads_another_crate() {
    let mut bad = Vec::new();
    for dir in crates().values() {
        let Ok(b) = std::fs::read_to_string(dir.join("build.rs")) else { continue };
        if b.contains("\"../") || b.contains("join(\"..") || b.contains("../../") {
            bad.push(dir.display().to_string());
        }
    }
    // The host's build.rs reads the workspace manifest and the lib.rs of each dependency to find plug(). That is its job.
    bad.retain(|d| !d.ends_with("/host"));
    assert!(bad.is_empty(), "a build step reads only its own crate:\n  {}", bad.join("\n  "));
}
