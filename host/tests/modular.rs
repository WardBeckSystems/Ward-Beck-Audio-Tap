// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The modularity rule, checked on every `cargo test`: nothing depends on anything but the shell and the shell
//! libraries. A plugin crate (it has a `plug()`: an app or a module) depends only on library crates (the plugin
//! contract, utils/*, the generators, a module's own core library), never on another plugin; a library depends only
//! on libraries. The host alone takes the plugins in (its build.rs plugs every one its Cargo.toml lists). And no
//! build script reads another crate's sources.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

/// workspace dependency name → its path (path dependencies only).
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

/// The wbs-* crates `dir`'s Cargo.toml depends on: to build, to test or in its build step.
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

/// The one exception (user, 2026-12-12: "Allow IS-07/IS-12"): the control protocols that re-serve the console's NMOS
/// trees read them from the plugins that keep them. Ember+ and SNMP mirror the IS-12 device tree, SNMP the IS-07
/// tallies; they add no state of their own to those trees.
const MIRRORS: &[(&str, &str)] = &[("wbs-ember", "wbs-is12"), ("wbs-snmp", "wbs-is12"), ("wbs-snmp", "wbs-is07")];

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

#[test]
fn the_host_names_no_plugin_in_its_source() {
    let all = crates();
    let plugins: Vec<String> = all.iter().filter(|(_, d)| is_plugin(d)).map(|(n, _)| n.replace('-', "_")).collect();
    let mut bad = Vec::new();
    for f in ["main.rs", "http.rs", "server.rs", "guard.rs"] {
        let src = std::fs::read_to_string(root().join("host/src").join(f)).unwrap_or_default();
        for p in &plugins {
            if src.contains(&format!("{p}::")) || src.contains(&format!("use {p}")) {
                bad.push(format!("host/src/{f} names {p}"));
            }
        }
    }
    assert!(bad.is_empty(), "the host takes plugins in only through its Cargo.toml (build.rs):\n  {}", bad.join("\n  "));
}

#[test]
fn no_build_script_reads_another_crate() {
    let mut bad = Vec::new();
    for dir in crates().values() {
        let Ok(b) = std::fs::read_to_string(dir.join("build.rs")) else { continue };
        if b.contains("\"../") || b.contains("join(\"..") || b.contains("../../") {
            bad.push(dir.display().to_string());
        }
    }
    // the host's build.rs reads the workspace manifest and each dependency's lib.rs to find plug(): that is its job
    bad.retain(|d| !d.ends_with("/host"));
    assert!(bad.is_empty(), "a build step reads only its own crate:\n  {}", bad.join("\n  "));
}
