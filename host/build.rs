// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The build step of the host. It does two jobs:
//! - It writes the plugin list. Each [dependencies] entry of host/Cargo.toml whose crate has a `plug()` is a plugin.
//!   plug_all() in main.rs calls them in that order. A plugin is an optional dependency: it is in when its feature is
//!   on (all are by default, the feature `plugins`; a member build of XTM#184 picks some).
//! - It writes the process plan (racks_plan.rs) from host/racks.toml: which plugin runs in which process when the Tap
//!   runs split (docs/PROCESSES.md). plug_all() plugs only the plugins of the process.
//! - It puts the Tap page into OUT_DIR (embed_tap_page): the XTM's one-file Tap page when `WBS_TAP_PAGE` names it,
//!   else the built-in page host/web/tap.html.
//! - On macOS it links host/Info.plist into the binary (link_info_plist), for the system-audio permission.
//!
//! Why: a module goes into the Tap, or out of it, in one place: its line in Cargo.toml. The source of the host never
//! names a module (host/tests/modular.rs checks this). A release binary serves the XTM's rack at /tap, and a bare
//! `cargo build` still has a page (docs/INSTALL-PROFILES.md item 18, Tap #14).

use std::path::{Path, PathBuf};

/// Reads the host's dependencies and writes `plug_all.rs` into OUT_DIR: one `<crate>::plug();` for each plugin.
///
/// Why: main.rs includes this file, so that the host source names no plugin.
fn main() {
    embed_tap_page();
    link_info_plist();
    let host = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = host.parent().unwrap().to_path_buf();
    let ws = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let me = std::fs::read_to_string(host.join("Cargo.toml")).unwrap();
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=../Cargo.toml");
    // The dependencies of the host, in order.
    let mut deps: Vec<String> = Vec::new();
    // the optional plugins whose feature is off (a member build): their racks.toml lines go without a warning
    let mut off: Vec<String> = Vec::new();
    let mut in_deps = false;
    for l in me.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            in_deps = t == "[dependencies]";
            continue;
        }
        if in_deps {
            if let Some(n) = t.split(['.', ' ', '=']).next().filter(|n| n.starts_with("wbs-")) {
                // An optional plugin is in only when its feature is on (XTM#184: a member build). Cargo sets
                // CARGO_FEATURE_<NAME> for each optional dependency that is built; the default (`plugins`) sets all.
                if t.contains("optional = true") && !feature_on(n) {
                    off.push(n.to_string());
                    continue;
                }
                deps.push(n.to_string());
            }
        }
    }
    let mut calls = String::new();
    let mut plugged: Vec<String> = Vec::new();
    for d in deps {
        let Some(dir) = path_of(&ws, &d) else { continue };
        let dir = root.join(dir);
        let (lib, mut krate) = lib_of(&dir, &d);
        // A renamed dependency (`package = …`) is used by its key.
        if alias(&ws, &d) {
            krate = d.replace('-', "_");
        }
        let Ok(src) = std::fs::read_to_string(&lib) else { continue };
        println!("cargo:rerun-if-changed={}", lib.display());
        if src.contains("pub fn plug()") || src.contains("pub use plugin::plug;") || src.contains("pub use crate::plugin::plug;") {
            // Each plug-in asks the rack plan first: a rack process plugs only its own plugins (crate::racks::plugs).
            calls.push_str(&format!("if crate::racks::plugs({d:?}) {{ {krate}::plug(); }}\n"));
            plugged.push(d);
        }
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("plug_all.rs");
    std::fs::write(out, format!("{{\n{calls}}}\n")).unwrap();
    write_rack_plan(&host, &plugged, &off);
}

/// Writes `racks_plan.rs` into OUT_DIR from host/racks.toml: `MASTER` (the process of the parameter registry) and
/// `PLAN` (each process: its name, its plugin crates, and for a worker process its worker kind and number, in the
/// start order). A line `<name> = { crate = "c", worker = "k", count = N }` gives N worker processes `<name>-1` …
/// `<name>-N`. A plugged crate that no line names goes into the first process. A line that names a crate that is not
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
    let clean: String = text.lines().map(|l| l.split('#').next().unwrap_or("")).collect::<Vec<_>>().join("\n");
    let mut master = String::new();
    let mut tally = String::new();
    let mut stop_first: Vec<String> = Vec::new();
    // `lazy = [...]`: worker lines (or single worker processes) that start on their first want, not at boot.
    let mut lazy: Vec<String> = Vec::new();
    // (name, crates, worker: (kind, n))
    let mut procs: Vec<(String, Vec<String>, Option<(String, u32)>)> = Vec::new();
    let mut rest = clean.as_str();
    while let Some(eq) = rest.find('=') {
        let key = rest[..eq].trim().rsplit(|c: char| c.is_whitespace()).next().unwrap_or("").to_string();
        let after = rest[eq + 1..].trim_start();
        if let Some(body) = after.strip_prefix('[') {
            let end = body.find(']').unwrap_or(body.len());
            let crates: Vec<String> = body[..end].split(',').map(|c| c.trim().trim_matches('"').to_string()).filter(|c| !c.is_empty()).collect();
            if key == "stop_first" {
                stop_first = crates;
            } else if key == "lazy" {
                lazy = crates;
            } else {
                procs.push((key, crates, None));
            }
            rest = &body[(end + 1).min(body.len())..];
        } else if let Some(body) = after.strip_prefix('{') {
            let end = body.find('}').unwrap_or(body.len());
            let field = |k: &str| {
                body[..end].split(',').find_map(|kv| {
                    let (a, b) = kv.split_once('=')?;
                    (a.trim() == k).then(|| b.trim().trim_matches('"').to_string())
                })
            };
            let (krate, kind) = (field("crate").unwrap_or_default(), field("worker").unwrap_or_default());
            let count: u32 = field("count").and_then(|c| c.parse().ok()).unwrap_or(1);
            for n in 1..=count {
                procs.push((format!("{key}-{n}"), vec![krate.clone()], Some((kind.clone(), n))));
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
    let gone: Vec<String> = procs.iter().filter(|(_, cs, _)| !cs.is_empty() && cs.iter().all(|c| off.contains(c))).map(|(n, _, _)| n.clone()).collect();
    procs.retain(|(n, _, _)| !gone.contains(n));
    if procs.is_empty() {
        procs.push(("engine".into(), Vec::new(), None));
    }
    for (name, crates, _) in procs.iter_mut() {
        crates.retain(|c| {
            let ok = plugged.contains(c);
            if !ok && !off.contains(c) {
                println!("cargo:warning=racks.toml: {c} in process {name} is not a plugin of host/Cargo.toml: left out");
            }
            ok
        });
    }
    for c in plugged {
        if !procs.iter().any(|(_, cs, w)| w.is_none() && cs.contains(c)) {
            procs[0].1.push(c.clone());
        }
    }
    if !procs.iter().any(|(n, _, w)| *n == master && w.is_none()) {
        master = procs[0].0.clone();
    }
    if !procs.iter().any(|(n, _, w)| *n == tally && w.is_none()) {
        tally = master.clone();
    }
    let mut out = format!("/// The process that holds the parameter registry, its change log and the plugin catalogue.\npub const MASTER: &str = {master:?};\n");
    out.push_str(&format!("/// The process that holds the tally store (wbs_tally).\npub const TALLY: &str = {tally:?};\n"));
    stop_first.retain(|n| procs.iter().any(|(p, _, _)| p == n));
    out.push_str(&format!("/// The processes that a rolling upgrade stops before their new one starts (host/racks.toml).\npub const STOP_FIRST: &[&str] = &{stop_first:?};\n"));
    // A lazy name is a worker line (`turret` → turret-1 … turret-8) or one worker process; a plugin process cannot
    // be lazy (the supervisor routes by the catalogue that a running process gives).
    let lazy_procs: Vec<String> = procs
        .iter()
        .filter(|(p, _, w)| w.is_some() && lazy.iter().any(|l| p == l || p.strip_prefix(l.as_str()).is_some_and(|r| r.starts_with('-'))))
        .map(|(p, _, _)| p.clone())
        .collect();
    for l in &lazy {
        let dropped = gone.iter().any(|p| p == l || p.starts_with(&format!("{l}-")));
        if !dropped && !lazy_procs.iter().any(|p| p == l || p.starts_with(&format!("{l}-"))) {
            println!("cargo:warning=racks.toml: lazy {l} is no worker process: left out");
        }
    }
    out.push_str(&format!("/// The worker processes that start on their first want, not at boot (host/racks.toml `lazy`).\npub const LAZY: &[&str] = &{lazy_procs:?};\n"));
    out.push_str("/// Each process, in the start order (host/racks.toml).\npub const PLAN: &[Proc] = &[\n");
    for (name, crates, worker) in &procs {
        let w = match worker {
            Some((k, n)) => format!("Some(({k:?}, {n}))"),
            None => "None".into(),
        };
        out.push_str(&format!("    Proc {{ name: {name:?}, crates: &{crates:?}, worker: {w} }},\n"));
    }
    out.push_str("];\n");
    std::fs::write(PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("racks_plan.rs"), out).unwrap();
}

/// On a macOS target, links host/Info.plist into the binaries as the __TEXT,__info_plist section.
///
/// Why: the Tap runs as a bare binary (a LaunchAgent), with no app bundle. macOS reads the usage description of the
/// system-audio permission (NSAudioCaptureUsageDescription) from that section before the process tap may record.
fn link_info_plist() {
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
    let named = std::env::var("WBS_TAP_PAGE").ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(p) = &named {
        println!("cargo:rerun-if-changed={}", p.display());
    }
    let (page, source) = match named.as_ref().and_then(|p| std::fs::read(p).ok().map(|b| (p.clone(), b))) {
        Some((p, bytes)) => {
            println!("cargo:warning=Tap page: the XTM page {} ({} bytes)", p.display(), bytes.len());
            (bytes, "xtm")
        }
        None => {
            if let Some(p) = &named {
                println!("cargo:warning=Tap page: WBS_TAP_PAGE={} cannot be read", p.display());
            }
            println!("cargo:warning=Tap page: the built-in page {}", built_in.display());
            (std::fs::read(&built_in).unwrap(), "built-in")
        }
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("tap.html");
    std::fs::write(out, page).unwrap();
    println!("cargo:rustc-env=WBS_TAP_PAGE_SOURCE={source}");
}

/// Tells if the feature of the optional dependency `dep` is on in this build (its CARGO_FEATURE_ variable is set).
///
/// Why: each plugin crate is optional (host/Cargo.toml [features]); a member build turns on only the crates of its
/// recipe, and the plugin list and the process plan must then name only those.
fn feature_on(dep: &str) -> bool {
    std::env::var_os(format!("CARGO_FEATURE_{}", dep.to_uppercase().replace('-', "_"))).is_some()
}

/// Gives the path of `name = { path = "…" }` (or a `package = …` alias) in the workspace's [workspace.dependencies].
///
/// Why: the host's Cargo.toml uses `workspace = true`, so the crate folder is only in the workspace manifest.
fn path_of(ws: &str, name: &str) -> Option<String> {
    let l = ws.lines().find(|l| l.trim_start().starts_with(&format!("{name} ")) || l.trim_start().starts_with(&format!("{name}=")))?;
    let i = l.find("path")?;
    let q = l[i..].find('"')? + i + 1;
    Some(l[q..q + l[q..].find('"')?].to_string())
}

/// Gives the crate's lib.rs and the name that code uses for the crate (the [lib] name if set, else the package name with _).
///
/// Why: build.rs must read lib.rs to find `plug()`, and must write the correct crate name in the call.
fn lib_of(dir: &Path, dep: &str) -> (PathBuf, String) {
    let toml = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap_or_default();
    let mut lib_name = None;
    let mut lib_path = None;
    let mut in_lib = false;
    for l in toml.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            in_lib = t == "[lib]";
            continue;
        }
        if in_lib {
            if let Some(v) = t.strip_prefix("name").and_then(|r| r.split('"').nth(1)) {
                lib_name = Some(v.to_string());
            }
            if let Some(v) = t.strip_prefix("path").and_then(|r| r.split('"').nth(1)) {
                lib_path = Some(v.to_string());
            }
        }
    }
    let lib = dir.join(lib_path.unwrap_or_else(|| "src/lib.rs".into()));
    (lib, lib_name.unwrap_or_else(|| dep.replace('-', "_")))
}

/// Tells if `name` is a renamed dependency (`package = …`) in the workspace manifest. Why: a renamed crate is called by its key.
fn alias(ws: &str, name: &str) -> bool {
    ws.lines().any(|l| (l.trim_start().starts_with(&format!("{name} ")) || l.trim_start().starts_with(&format!("{name}="))) && l.contains("package"))
}
