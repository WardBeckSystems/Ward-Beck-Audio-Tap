// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Build step: the host's plugin list. Every [dependencies] entry of host/Cargo.toml whose crate has a `plug()` is a
//! plugin: plug_all() calls them in that order. So a module goes into the Tap (or out of it) in one place, its
//! Cargo.toml line, and the host's source never names a module.

use std::path::{Path, PathBuf};

fn main() {
    let host = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = host.parent().unwrap().to_path_buf();
    let ws = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let me = std::fs::read_to_string(host.join("Cargo.toml")).unwrap();
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=../Cargo.toml");
    // the host's dependencies, in order
    let mut deps: Vec<String> = Vec::new();
    let mut in_deps = false;
    for l in me.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            in_deps = t == "[dependencies]";
            continue;
        }
        if in_deps {
            if let Some(n) = t.split(|c: char| c == '.' || c == ' ' || c == '=').next().filter(|n| n.starts_with("wbs-")) {
                deps.push(n.to_string());
            }
        }
    }
    let mut calls = String::new();
    for d in deps {
        let Some(dir) = path_of(&ws, &d) else { continue };
        let dir = root.join(dir);
        let (lib, mut krate) = lib_of(&dir, &d);
        // a renamed dependency (`package = …`) is used by its key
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

/// `name = { path = "…" }` (or `package = …` alias) in the workspace's [workspace.dependencies].
fn path_of(ws: &str, name: &str) -> Option<String> {
    let l = ws.lines().find(|l| l.trim_start().starts_with(&format!("{name} ")) || l.trim_start().starts_with(&format!("{name}=")))?;
    let i = l.find("path")?;
    let q = l[i..].find('"')? + i + 1;
    Some(l[q..q + l[q..].find('"')?].to_string())
}

/// The crate's lib.rs and the name it is used by (the [lib] name if set, else the package name with _).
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

fn alias(ws: &str, name: &str) -> bool {
    ws.lines().any(|l| (l.trim_start().starts_with(&format!("{name} ")) || l.trim_start().starts_with(&format!("{name}="))) && l.contains("package"))
}
