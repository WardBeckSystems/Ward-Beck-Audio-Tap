// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The build step of the host. It does two jobs:
//! - It writes the plugin list. Each [dependencies] entry of host/Cargo.toml whose crate has a `plug()` is a plugin.
//!   plug_all() in main.rs calls them in that order.
//! - It puts the Tap page into OUT_DIR (embed_tap_page): the XTM's one-file Tap page when `WBS_TAP_PAGE` names it,
//!   else the built-in page host/web/tap.html.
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
    let host = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = host.parent().unwrap().to_path_buf();
    let ws = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let me = std::fs::read_to_string(host.join("Cargo.toml")).unwrap();
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=../Cargo.toml");
    // The dependencies of the host, in order.
    let mut deps: Vec<String> = Vec::new();
    let mut in_deps = false;
    for l in me.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            in_deps = t == "[dependencies]";
            continue;
        }
        if in_deps {
            if let Some(n) = t.split(['.', ' ', '=']).next().filter(|n| n.starts_with("wbs-")) {
                deps.push(n.to_string());
            }
        }
    }
    let mut calls = String::new();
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
            calls.push_str(&format!("{krate}::plug();\n"));
        }
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("plug_all.rs");
    std::fs::write(out, format!("{{\n{calls}}}\n")).unwrap();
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
