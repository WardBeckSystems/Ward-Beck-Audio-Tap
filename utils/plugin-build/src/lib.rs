// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The build step of a plugin crate (crate wbs-plugin-build): it writes the endpoint catalogue of the crate.
//!
//! Why: NMOS IS-12, the diagnostics and /api/plugins list the endpoints of each plugin, and no crate may read the
//! sources of a different crate (host/tests/modular.rs).
//!
//! - The build.rs of the crate calls it: `fn main() { wbs_plugin_build::endpoints(); }`.
//! - It reads only the sources of its own crate.
//! - It finds each `impl Plugin for` and the `/api/…` paths that its file answers (GET where a get fn answers the
//!   path, else POST).
//! - It writes `$OUT_DIR/wbs_endpoints.rs`. `wbs_plugin::endpoints!()` makes `Plugin::endpoints()` from it.
//! - A path that ends in "/" is a prefix. The catalogue leaves it out.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Writes the catalogue of this crate (rows of (plugin, path, GET, POST)) into OUT_DIR. Why: the build.rs of each plugin calls it.
pub fn endpoints() {
    let here = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let mut files = Vec::new();
    rs_files(&here.join("src"), 6, &mut files);
    files.sort();
    println!("cargo:rerun-if-changed={}", here.join("src").display());
    let mut g = String::from("&[\n");
    for (name, paths) in catalogue(&files) {
        for (p, a, b) in paths {
            let _ = writeln!(g, "    ({name:?}, {p:?}, {a}, {b}),");
        }
    }
    g.push_str("]\n");
    std::fs::write(out.join("wbs_endpoints.rs"), g).expect("write wbs_endpoints.rs");
}

/// Gives (plugin name, [(path, get, post)]) of each file in `files` that implements Plugin.
/// Why: endpoints writes it. Two files of the same plugin join into one row.
pub fn catalogue(files: &[PathBuf]) -> Vec<(String, Vec<(String, bool, bool)>)> {
    let mut cat: Vec<(String, Vec<(String, bool, bool)>)> = Vec::new();
    for f in files {
        let Ok(t) = std::fs::read_to_string(f) else { continue };
        if !t.contains("Plugin for") {
            continue;
        }
        println!("cargo:rerun-if-changed={}", f.display());
        if let Some((name, paths)) = scan(&t) {
            match cat.iter_mut().find(|c| c.0 == name) {
                Some(c) => c.1.extend(paths),
                None => cat.push((name, paths)),
            }
        }
    }
    cat
}

/// Adds each .rs file under `dir` to `out` (max. `depth` levels; no target, web, tests or build.rs).
/// Why: the catalogue reads only the sources of the crate.
fn rs_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth == 0 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let n = e.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if !matches!(n.as_str(), "target" | "node_modules" | ".git" | "web" | "tests") {
                rs_files(&p, depth - 1, out);
            }
        } else if n.ends_with(".rs") && n != "build.rs" {
            out.push(p);
        }
    }
}

/// Gives (plugin name, [(path, get, post)]) of one source file that implements Plugin. Why: catalogue calls it for each file.
pub fn scan(text: &str) -> Option<(String, Vec<(String, bool, bool)>)> {
    let i = text.find("impl Plugin for").or_else(|| text.find("impl wbs_plugin::Plugin for"))?;
    let body = &text[i..];
    let n = body.find("fn name(")?;
    let q = body[n..].find('"')? + n + 1;
    let name = body[q..q + body[q..].find('"')?].to_string();
    // The routes: the full file (a post helper is often above the impl).
    let body = text;
    // The fn that holds each literal.
    let mut fns: Vec<(usize, String)> = Vec::new();
    let mut k = 0;
    while let Some(f) = body[k..].find("fn ") {
        let s = k + f + 3;
        let id: String = body[s..].chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        fns.push((s, id));
        k = s;
    }
    let mut paths: Vec<(String, bool, bool)> = Vec::new();
    let mut k = 0;
    while let Some(f) = body[k..].find("\"/api/") {
        let s = k + f + 1;
        let Some(e) = body[s..].find('"') else { break };
        let p = body[s..s + e].to_string();
        k = s + e + 1;
        if p.ends_with('/') || p.contains(['{', ' ', '?', '*']) {
            continue;
        }
        let in_fn = fns.iter().rev().find(|(at, _)| *at < s).map(|(_, id)| id.as_str()).unwrap_or("");
        // GET only where a get fn answers the path. A controller reads each value, so a controller must never read
        // a path that acts (a test tone, a pipeline start). All other paths are POST.
        let (g, po) = match in_fn {
            "post_bytes" => continue,
            f if f.contains("get") => (true, false),
            _ => (false, true),
        };
        if let Some(x) = paths.iter_mut().find(|x| x.0 == p) {
            x.1 |= g;
            x.2 |= po;
        } else {
            paths.push((p, g, po));
        }
    }
    Some((name, paths))
}

