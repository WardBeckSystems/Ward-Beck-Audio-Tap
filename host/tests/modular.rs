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
    let workspace_manifest = std::fs::read_to_string(root().join("Cargo.toml")).unwrap();
    let mut folders = BTreeMap::new();
    for line in workspace_manifest.lines() {
        let trimmed = line.trim_start();
        let Some(name) = trimmed.split([' ', '=']).next().filter(|name| name.starts_with("wbs-")) else { continue };
        if let Some(path_start) = trimmed.find("path") {
            let rest = &trimmed[path_start..];
            if let Some(quote_start) = rest.find('"') {
                let quoted = &rest[quote_start + 1..];
                folders.insert(name.to_string(), root().join(&quoted[..quoted.find('"').unwrap()]));
            }
        }
    }
    folders
}

/// Tells if the crate in `folder` is a plugin (its library has a `plug()`). Why: the rule is different for plugins and
/// libraries.
fn is_plugin(folder: &Path) -> bool {
    let toml = std::fs::read_to_string(folder.join("Cargo.toml")).unwrap_or_default();
    let library_path = toml
        .split("[lib]")
        .nth(1)
        .and_then(|library_section| library_section.lines().find(|line| line.trim_start().starts_with("path")))
        .and_then(|line| line.split('"').nth(1).map(String::from))
        .unwrap_or_else(|| "src/lib.rs".into());
    let source = std::fs::read_to_string(folder.join(library_path)).unwrap_or_default();
    source.contains("pub fn plug()") || source.contains("pub use plugin::plug;") || source.contains("pub use crate::plugin::plug;")
}

/// Gives the wbs-* crates that the Cargo.toml in `folder` depends on: to build, to test or in its build step.
/// Why: a plugin dependency in any of these sections breaks the rule.
fn dependencies(folder: &Path) -> Vec<String> {
    let toml = std::fs::read_to_string(folder.join("Cargo.toml")).unwrap_or_default();
    let mut out = Vec::new();
    let mut in_dependency_section = false;
    for line in toml.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_dependency_section = matches!(trimmed, "[dependencies]" | "[dev-dependencies]" | "[build-dependencies]");
            continue;
        }
        if in_dependency_section {
            if let Some(name) = trimmed.split(['.', ' ', '=']).next().filter(|name| name.starts_with("wbs-")) {
                out.push(name.to_string());
            }
        }
    }
    out
}

/// Fails when a crate depends on a plugin. Why: a plugin must not depend on another plugin. There is no exception: Ember+
/// and SNMP (Simple Network Management Protocol) read the IS-12 model and the IS-07 tallies from libraries (utils/nmos-model, utils/tally; Tap #19).
#[test]
fn plugins_depend_only_on_the_shell_and_its_libraries() {
    let all = crates();
    let host = root().join("host");
    let mut bad = Vec::new();
    for (name, folder) in &all {
        if *folder == host {
            continue;
        }
        let kind = if is_plugin(folder) { "plugin" } else { "library" };
        for dependency in dependencies(folder) {
            if let Some(dependency_folder) = all.get(&dependency) {
                if is_plugin(dependency_folder) {
                    bad.push(format!("{kind} {name} depends on the plugin {dependency}"));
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
    let plugins: Vec<String> = all.iter().filter(|(_, folder)| is_plugin(folder)).map(|(name, _)| name.replace('-', "_")).collect();
    let mut bad = Vec::new();
    let racks = ["mod.rs", "plan.rs", "client.rs", "supervisor.rs", "table.rs", "forward.rs", "child.rs", "remote.rs", "proxy.rs", "shared_memory.rs", "procstat.rs"]
        .map(|file_name| format!("racks/{file_name}"));
    let files = ["main.rs", "http.rs", "server.rs", "site.rs", "panels.rs", "sockets.rs", "stream.rs"].map(String::from);
    for file_name in files.iter().chain(racks.iter()) {
        let source = std::fs::read_to_string(root().join("host/src").join(file_name)).unwrap_or_default();
        for plugin in &plugins {
            if source.contains(&format!("{plugin}::")) || source.contains(&format!("use {plugin}")) {
                bad.push(format!("host/src/{file_name} names {plugin}"));
            }
        }
    }
    assert!(bad.is_empty(), "the host takes plugins in only through its Cargo.toml (build.rs):\n  {}", bad.join("\n  "));
}

/// Fails when a build.rs reads a path outside its own crate. Why: a module repository must build alone.
#[test]
fn no_build_script_reads_another_crate() {
    let mut bad = Vec::new();
    for folder in crates().values() {
        let Ok(build_script) = std::fs::read_to_string(folder.join("build.rs")) else { continue };
        if build_script.contains("\"../") || build_script.contains("join(\"..") || build_script.contains("../../") {
            bad.push(folder.display().to_string());
        }
    }
    // The host's build.rs reads the workspace manifest and the lib.rs of each dependency to find plug(). That is its job.
    bad.retain(|folder| !folder.ends_with("/host"));
    assert!(bad.is_empty(), "a build step reads only its own crate:\n  {}", bad.join("\n  "));
}

/// The graphics crates that must never be in the Tap's build. Why: GPU (Graphics Processing Unit) audit 1.3 (Tap #32): wgpu is about 110 crates and its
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
    let metadata: serde_json::Value = serde_json::from_slice(&out.stdout).expect("cargo metadata gives JSON");
    let name_of: BTreeMap<&str, &str> = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|package| (package["id"].as_str().unwrap(), package["name"].as_str().unwrap()))
        .collect();
    let dependencies: BTreeMap<&str, Vec<&str>> = metadata["resolve"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| (node["id"].as_str().unwrap(), node["dependencies"].as_array().unwrap().iter().filter_map(|dependency| dependency.as_str()).collect()))
        .collect();
    let members: Vec<&str> = metadata["workspace_members"].as_array().unwrap().iter().filter_map(|member| member.as_str()).collect();
    let mut bad = Vec::new();
    for member in &members {
        // breadth first from the member, keeping each package's parent, so that the report shows the path
        let mut parent: BTreeMap<&str, &str> = BTreeMap::new();
        let mut queue = std::collections::VecDeque::from([*member]);
        while let Some(package_id) = queue.pop_front() {
            for dependency in dependencies.get(package_id).map(Vec::as_slice).unwrap_or(&[]) {
                if *dependency == *member || parent.contains_key(dependency) {
                    continue;
                }
                parent.insert(dependency, package_id);
                if NO_GRAPHICS.contains(&name_of[dependency]) {
                    let mut chain = vec![name_of[dependency]];
                    let mut at = package_id;
                    while at != *member {
                        chain.push(name_of[at]);
                        at = parent[at];
                    }
                    chain.push(name_of[*member]);
                    chain.reverse();
                    bad.push(format!("{} pulls in {} ({})", name_of[*member], name_of[dependency], chain.join(" -> ")));
                } else if !members.contains(dependency) {
                    queue.push_back(dependency);
                }
            }
        }
    }
    bad.sort();
    bad.dedup();
    assert!(bad.is_empty(), "no graphics library in the Tap's build (utils/gpu stays out, docs/GPU.md):\n  {}", bad.join("\n  "));
}
