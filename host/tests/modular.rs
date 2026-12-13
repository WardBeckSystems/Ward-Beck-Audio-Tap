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

/// Fails when a crate depends on a plugin. Why: a plugin must not depend on another plugin. There is no exception: Ember+
/// and SNMP read the IS-12 model and the IS-07 tallies from libraries (utils/nmos-model, utils/tally; Tap #19).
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
                if is_plugin(ddir) {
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
    let racks = ["mod.rs", "plan.rs", "client.rs", "supervisor.rs", "table.rs", "forward.rs", "child.rs", "remote.rs", "proxy.rs", "shm.rs", "procstat.rs"].map(|f| format!("racks/{f}"));
    let files = ["main.rs", "http.rs", "server.rs", "guard.rs", "site.rs", "panels.rs", "sockets.rs", "stream.rs"].map(String::from);
    for f in files.iter().chain(racks.iter()) {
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

/// The graphics crates that must never be in the Tap's build. Why: GPU audit 1.3 (Tap #32): wgpu is ~110 crates and its
/// own lock file; utils/gpu stays experimental and out of the workspace (Cargo.toml `exclude`, docs/GPU.md).
const NO_GRAPHICS: [&str; 6] = ["wgpu", "wgpu-core", "wgpu-hal", "ash", "metal", "naga"];

/// Fails when a graphics library (wgpu and its backends) is in the workspace's resolve, with every feature on, naming the
/// workspace crate that pulls it in and the path to it. Why: the Tap is an audio server; a GPU stack in its build is
/// a cost nobody chose (GPU audit 1.3).
#[test]
fn no_graphics_library_in_the_build() {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = std::process::Command::new(cargo)
        .current_dir(root())
        .args(["metadata", "--format-version", "1", "--all-features"])
        .output()
        .expect("cargo metadata runs");
    assert!(out.status.success(), "cargo metadata failed:\n{}", String::from_utf8_lossy(&out.stderr));
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).expect("cargo metadata gives JSON");
    let name_of: BTreeMap<&str, &str> = meta["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["id"].as_str().unwrap(), p["name"].as_str().unwrap()))
        .collect();
    let deps: BTreeMap<&str, Vec<&str>> = meta["resolve"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| (n["id"].as_str().unwrap(), n["dependencies"].as_array().unwrap().iter().filter_map(|d| d.as_str()).collect()))
        .collect();
    let members: Vec<&str> = meta["workspace_members"].as_array().unwrap().iter().filter_map(|m| m.as_str()).collect();
    let mut bad = Vec::new();
    for m in &members {
        // breadth first from the member, keeping each package's parent, so that the report shows the path
        let mut parent: BTreeMap<&str, &str> = BTreeMap::new();
        let mut queue = std::collections::VecDeque::from([*m]);
        while let Some(id) = queue.pop_front() {
            for d in deps.get(id).map(Vec::as_slice).unwrap_or(&[]) {
                if *d == *m || parent.contains_key(d) {
                    continue;
                }
                parent.insert(d, id);
                if NO_GRAPHICS.contains(&name_of[d]) {
                    let mut chain = vec![name_of[d]];
                    let mut at = id;
                    while at != *m {
                        chain.push(name_of[at]);
                        at = parent[at];
                    }
                    chain.push(name_of[*m]);
                    chain.reverse();
                    bad.push(format!("{} pulls in {} ({})", name_of[*m], name_of[d], chain.join(" -> ")));
                } else if !members.contains(d) {
                    queue.push_back(d);
                }
            }
        }
    }
    bad.sort();
    bad.dedup();
    assert!(bad.is_empty(), "no graphics library in the Tap's build (utils/gpu stays out, docs/GPU.md):\n  {}", bad.join("\n  "));
}
