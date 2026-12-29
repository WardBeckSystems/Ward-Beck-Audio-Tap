// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The build step of the host. It does two jobs:
//! - It writes the plugin list. Each [dependencies] entry of host/Cargo.toml whose crate has a `plug()` is a plugin.
//!   plug_all() in main.rs calls them in that order. A crate with a `subcommand()` is asked first, before the Tap
//!   starts, whether the arguments are its own program. A plugin is an optional dependency: it is in when its feature is
//!   on (all are by default, the feature `plugins`; a member build of XTM (Ward-Beck XTM console) #184 picks some).
//! - It writes the process plan (racks_plan.rs) from host/racks.toml: which plugin runs in which process when the Tap
//!   runs split (docs/PROCESSES.md). plug_all() plugs only the plugins of the process.
//! - It puts the Tap page into OUT_DIR (embed_tap_page): the XTM's one-file Tap page when `WBS_TAP_PAGE` names it,
//!   else the built-in page host/web/tap.html.
//! - On macOS it links host/Info.plist into the binary (link_information_property_list), for the system-audio permission.
//!
//! Why: a module goes into the Tap, or out of it, in one place: its line in Cargo.toml. The source of the host never
//! names a module (host/tests/modular.rs checks this). A release binary serves the XTM's rack at /tap, and a bare
//! `cargo build` still has a page (docs/INSTALL-PROFILES.md item 18, Tap #14).

use std::path::{Path, PathBuf};

/// Reads the host's dependencies and writes `plug_all.rs` into OUT_DIR: a table of each `<crate>::plug`, and the loop that calls them.
///
/// Why: main.rs includes this file, so that the host source names no plugin.
fn main() {
    embed_tap_page();
    link_information_property_list();
    let host = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = host.parent().unwrap().to_path_buf();
    let workspace_manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let host_manifest = std::fs::read_to_string(host.join("Cargo.toml")).unwrap();
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=../Cargo.toml");
    // The dependencies of the host, in order.
    let mut dependencies: Vec<String> = Vec::new();
    // the optional plugins whose feature is off (a member build): their racks.toml lines go without a warning
    let mut off: Vec<String> = Vec::new();
    let mut in_dependencies = false;
    for line in host_manifest.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_dependencies = trimmed == "[dependencies]";
            continue;
        }
        if in_dependencies {
            if let Some(dependency) = trimmed.split(['.', ' ', '=']).next().filter(|first| first.starts_with("wbs-")) {
                // An optional plugin is in only when its feature is on (XTM#184: a member build). Cargo sets
                // CARGO_FEATURE_<NAME> for each optional dependency that is built; the default (`plugins`) sets all.
                if trimmed.contains("optional = true") && !feature_on(dependency) {
                    off.push(dependency.to_string());
                    continue;
                }
                dependencies.push(dependency.to_string());
            }
        }
    }
    let mut calls = block_declarations(&root);
    let mut subcommands = String::new();
    let mut plug_table = String::new();
    let mut plugged: Vec<String> = Vec::new();
    for dependency in dependencies {
        // a dependency that names its own path in host/Cargo.toml is relative to host/
        let Some(folder) = path_of(&workspace_manifest, &dependency).map(|folder| root.join(folder)).or_else(|| path_of(&host_manifest, &dependency).map(|folder| host.join(folder))) else { continue };
        let (library, mut crate_name) = library_of(&folder, &dependency);
        // A renamed dependency (`package = …`) is used by its key.
        if alias(&workspace_manifest, &dependency) {
            crate_name = dependency.replace('-', "_");
        }
        let Ok(source) = std::fs::read_to_string(&library) else { continue };
        println!("cargo:rerun-if-changed={}", library.display());
        if source.contains("pub fn subcommand(") {
            subcommands.push_str(&format!("if let Some(code) = {crate_name}::subcommand(arguments) {{ return Some(code); }}\n"));
        }
        if source.contains("pub fn plug()") || source.contains("pub use plugin::plug;") || source.contains("pub use crate::plugin::plug;") {
            // Each plug-in asks the rack plan first: a rack process plugs only its own plugins (crate::racks::plugs).
            plug_table.push_str(&format!("({dependency:?}, {crate_name}::plug as fn()),\n"));
            plugged.push(dependency);
        }
    }
    // One table and one loop: plug_all() stays as simple with any number of plug-ins.
    calls.push_str(&format!("for (crate_key, plug) in [\n{plug_table}] {{ if crate::racks::plugs(crate_key) {{ plug(); }} }}\n"));
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("plug_all.rs");
    std::fs::write(out, format!("{{\n{calls}}}\n")).unwrap();
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("subcommands.rs");
    std::fs::write(out, format!("{{\nlet _ = arguments;\n{subcommands}None\n}}\n")).unwrap();
    write_rack_plan(&host, &plugged, &off);
}

/// One `declare` call for each `modules/<repository>/blocks.json`: the block model of the modules (wbs_plugin::blocks).
///
/// Why: each module repository says its blocks in one file; every process of the Tap needs them all, and the source
/// of the host still names no module.
fn block_declarations(root: &Path) -> String {
    let modules = root.join("modules");
    println!("cargo:rerun-if-changed={}", modules.display());
    let mut files: Vec<PathBuf> = std::fs::read_dir(&modules).into_iter().flatten().flatten().map(|entry| entry.path().join("blocks.json")).filter(|file| file.is_file()).collect();
    files.sort();
    files
        .iter()
        .map(|file| {
            println!("cargo:rerun-if-changed={}", file.display());
            format!("wbs_plugin::blocks::declare(include_str!({:?}));\n", file.display().to_string())
        })
        .collect()
}

/// Writes `racks_plan.rs` into OUT_DIR from host/racks.toml: `MASTER` (the process of the parameter registry) and
/// `PLAN` (each process: its name, its plugin crates, and for a worker process its worker kind and number, in the
/// start order). A line `<name> = { crate = "<crate>", worker = "<kind>", count = <count> }` gives `<count>` worker
/// processes `<name>-1` … `<name>-<count>`. A plugged crate that no line names goes into the first process. A line that names a crate that is not
/// plugged is dropped (with a warning; without one when its feature is off: a member build), and a process left with
/// no crate by the features is dropped.
///
/// Why: src/racks/plan.rs includes it, so the process of each plugin is decided in one file beside Cargo.toml, and
/// the host source still names no plugin.
fn write_rack_plan(host: &Path, plugged: &[String], off: &[String]) {
    let file = host.join("racks.toml");
    println!("cargo:rerun-if-changed={}", file.display());
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    // Drop the comments, then read `name = "x"`, `name = [ … ]` (an array can go over lines) and `name = { … }`.
    let clean: String = text.lines().map(|line| line.split('#').next().unwrap_or("")).collect::<Vec<_>>().join("\n");
    let mut master = String::new();
    let mut tally = String::new();
    let mut stop_first: Vec<String> = Vec::new();
    // `lazy = [...]`: worker lines (or single worker processes) that start on their first want, not at boot.
    let mut lazy: Vec<String> = Vec::new();
    // (name, crates, worker: (kind, number))
    let mut processes: Vec<(String, Vec<String>, Option<(String, u32)>)> = Vec::new();
    let mut rest = clean.as_str();
    while let Some(equals) = rest.find('=') {
        let key = rest[..equals].trim().rsplit(|character: char| character.is_whitespace()).next().unwrap_or("").to_string();
        let after = rest[equals + 1..].trim_start();
        if let Some(body) = after.strip_prefix('[') {
            let end = body.find(']').unwrap_or(body.len());
            let crates: Vec<String> = body[..end].split(',').map(|item| item.trim().trim_matches('"').to_string()).filter(|item| !item.is_empty()).collect();
            if key == "stop_first" {
                stop_first = crates;
            } else if key == "lazy" {
                lazy = crates;
            } else {
                processes.push((key, crates, None));
            }
            rest = &body[(end + 1).min(body.len())..];
        } else if let Some(body) = after.strip_prefix('{') {
            let end = body.find('}').unwrap_or(body.len());
            let field = |wanted: &str| {
                body[..end].split(',').find_map(|pair| {
                    let (name, value) = pair.split_once('=')?;
                    (name.trim() == wanted).then(|| value.trim().trim_matches('"').to_string())
                })
            };
            let (crate_name, kind) = (field("crate").unwrap_or_default(), field("worker").unwrap_or_default());
            let count: u32 = field("count").and_then(|text| text.parse().ok()).unwrap_or(1);
            for number in 1..=count {
                processes.push((format!("{key}-{number}"), vec![crate_name.clone()], Some((kind.clone(), number))));
            }
            rest = &body[(end + 1).min(body.len())..];
        } else {
            let line_end = after.find('\n').unwrap_or(after.len());
            if key == "master" {
                master = after[..line_end].trim().trim_matches('"').to_string();
            }
            if key == "tally" {
                tally = after[..line_end].trim().trim_matches('"').to_string();
            }
            rest = &after[line_end..];
        }
    }
    // A process whose every crate is a plugin turned off by a feature (a member build, XTM#184) is not started at all.
    // Why: a member's Tap runs only the processes of its recipe. The default build turns every plugin on: no change.
    let gone: Vec<String> = processes
        .iter()
        .filter(|(_, crates, _)| !crates.is_empty() && crates.iter().all(|crate_name| off.contains(crate_name)))
        .map(|(name, _, _)| name.clone())
        .collect();
    processes.retain(|(name, _, _)| !gone.contains(name));
    if processes.is_empty() {
        processes.push(("engine".into(), Vec::new(), None));
    }
    for (name, crates, _) in processes.iter_mut() {
        crates.retain(|crate_name| {
            let ok = plugged.contains(crate_name);
            if !ok && !off.contains(crate_name) {
                println!("cargo:warning=racks.toml: {crate_name} in process {name} is not a plugin of host/Cargo.toml: left out");
            }
            ok
        });
    }
    for crate_name in plugged {
        if !processes.iter().any(|(_, crates, worker)| worker.is_none() && crates.contains(crate_name)) {
            processes[0].1.push(crate_name.clone());
        }
    }
    if !processes.iter().any(|(name, _, worker)| *name == master && worker.is_none()) {
        master = processes[0].0.clone();
    }
    if !processes.iter().any(|(name, _, worker)| *name == tally && worker.is_none()) {
        tally = master.clone();
    }
    let mut out = format!("/// The process that holds the parameter registry, its change log and the plugin catalogue.\npub const MASTER: &str = {master:?};\n");
    out.push_str(&format!("/// The process that holds the tally store (wbs_tally).\npub const TALLY: &str = {tally:?};\n"));
    stop_first.retain(|kept| processes.iter().any(|(name, _, _)| name == kept));
    out.push_str(&format!("/// The processes that a rolling upgrade stops before their new one starts (host/racks.toml).\npub const STOP_FIRST: &[&str] = &{stop_first:?};\n"));
    // A lazy name is a worker line (`turret` → turret-1 … turret-8) or one worker process; a plugin process cannot
    // be lazy (the supervisor routes by the catalogue that a running process gives).
    let lazy_processes: Vec<String> = processes
        .iter()
        .filter(|(name, _, worker)| {
            worker.is_some() && lazy.iter().any(|lazy_name| name == lazy_name || name.strip_prefix(lazy_name.as_str()).is_some_and(|suffix| suffix.starts_with('-')))
        })
        .map(|(name, _, _)| name.clone())
        .collect();
    for lazy_name in &lazy {
        let dropped = gone.iter().any(|name| name == lazy_name || name.starts_with(&format!("{lazy_name}-")));
        if !dropped && !lazy_processes.iter().any(|name| name == lazy_name || name.starts_with(&format!("{lazy_name}-"))) {
            println!("cargo:warning=racks.toml: lazy {lazy_name} is no worker process: left out");
        }
    }
    out.push_str(&format!("/// The worker processes that start on their first want, not at boot (host/racks.toml `lazy`).\npub const LAZY: &[&str] = &{lazy_processes:?};\n"));
    out.push_str("/// Each process, in the start order (host/racks.toml).\npub const PLAN: &[PlannedProcess] = &[\n");
    for (name, crates, worker) in &processes {
        let worker_text = match worker {
            Some((kind, number)) => format!("Some(({kind:?}, {number}))"),
            None => "None".into(),
        };
        out.push_str(&format!("    PlannedProcess {{ name: {name:?}, crates: &{crates:?}, worker: {worker_text} }},\n"));
    }
    out.push_str("];\n");
    std::fs::write(PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("racks_plan.rs"), out).unwrap();
}

/// On a macOS target, links host/Info.plist into the binaries as the __TEXT,__info_plist section.
///
/// Why: the Tap runs as a bare binary (a LaunchAgent), with no app bundle. macOS reads the usage description of the
/// system-audio permission (NSAudioCaptureUsageDescription) from that section before the process tap may record.
fn link_information_property_list() {
    println!("cargo:rerun-if-changed=Info.plist");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let plist = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("Info.plist");
    println!("cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{}", plist.display());
}

/// Copies the Tap page to `$OUT_DIR/tap.html` and sets `WBS_TAP_PAGE_SOURCE` ("xtm" or "built-in") for the crate.
/// The page is the file that `WBS_TAP_PAGE` names, when that file can be read; else host/web/tap.html.
///
/// Why: src/tap_page.rs includes the page from OUT_DIR, so one build step decides which page the binary serves. The
/// release sets WBS_TAP_PAGE to the XTM's dist-tap/tap.html; a bare build (CI, a developer) uses the built-in page.
/// Cargo runs this again when the variable or either file changes, so OUT_DIR never keeps an old page.
fn embed_tap_page() {
    let built_in = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("web").join("tap.html");
    println!("cargo:rerun-if-env-changed=WBS_TAP_PAGE");
    println!("cargo:rerun-if-changed={}", built_in.display());
    let named = std::env::var("WBS_TAP_PAGE").ok().map(|value| value.trim().to_string()).filter(|value| !value.is_empty()).map(PathBuf::from);
    if let Some(path) = &named {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let (page, source) = match named.as_ref().and_then(|path| std::fs::read(path).ok().map(|bytes| (path.clone(), bytes))) {
        Some((path, bytes)) => {
            println!("cargo:warning=Tap page: the XTM page {} ({} bytes)", path.display(), bytes.len());
            (bytes, "xtm")
        }
        None => {
            if let Some(path) = &named {
                println!("cargo:warning=Tap page: WBS_TAP_PAGE={} cannot be read", path.display());
            }
            println!("cargo:warning=Tap page: the built-in page {}", built_in.display());
            (std::fs::read(&built_in).unwrap(), "built-in")
        }
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("tap.html");
    std::fs::write(out, page).unwrap();
    println!("cargo:rustc-env=WBS_TAP_PAGE_SOURCE={source}");
}

/// Tells if the feature of the optional dependency `dependency` is on in this build (its CARGO_FEATURE_ variable is set).
///
/// Why: each plugin crate is optional (host/Cargo.toml [features]); a member build turns on only the crates of its
/// recipe, and the plugin list and the process plan must then name only those.
fn feature_on(dependency: &str) -> bool {
    std::env::var_os(format!("CARGO_FEATURE_{}", dependency.to_uppercase().replace('-', "_"))).is_some()
}

/// Gives the path of `name = { path = "…" }` (or a `package = …` alias) in the workspace's [workspace.dependencies].
///
/// Why: the host's Cargo.toml uses `workspace = true`, so the crate folder is only in the workspace manifest.
fn path_of(workspace_manifest: &str, name: &str) -> Option<String> {
    let line = workspace_manifest.lines().find(|line| line.trim_start().starts_with(&format!("{name} ")) || line.trim_start().starts_with(&format!("{name}=")))?;
    let path_at = line.find("path")?;
    let quote_after = line[path_at..].find('"')? + path_at + 1;
    Some(line[quote_after..quote_after + line[quote_after..].find('"')?].to_string())
}

/// Gives the crate's lib.rs and the name that code uses for the crate (the name in the library table of its Cargo.toml
/// if set, else the package name with an underscore for each hyphen).
///
/// Why: build.rs must read the library source (lib.rs) to find `plug()`, and must write the correct crate name in the
/// call.
fn library_of(folder: &Path, dependency: &str) -> (PathBuf, String) {
    let toml = std::fs::read_to_string(folder.join("Cargo.toml")).unwrap_or_default();
    let mut library_name = None;
    let mut library_path = None;
    let mut in_library = false;
    for line in toml.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_library = trimmed == "[lib]";
            continue;
        }
        if in_library {
            if let Some(value) = trimmed.strip_prefix("name").and_then(|rest| rest.split('"').nth(1)) {
                library_name = Some(value.to_string());
            }
            if let Some(value) = trimmed.strip_prefix("path").and_then(|rest| rest.split('"').nth(1)) {
                library_path = Some(value.to_string());
            }
        }
    }
    let library = folder.join(library_path.unwrap_or_else(|| "src/lib.rs".into()));
    (library, library_name.unwrap_or_else(|| dependency.replace('-', "_")))
}

/// Tells if `name` is a renamed dependency (`package = …`) in the workspace manifest. Why: a renamed crate is called by its key.
fn alias(workspace_manifest: &str, name: &str) -> bool {
    workspace_manifest.lines().any(|line| (line.trim_start().starts_with(&format!("{name} ")) || line.trim_start().starts_with(&format!("{name}="))) && line.contains("package"))
}
