// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The build step of a plugin crate (crate wbs-plugin-build): it writes the endpoint catalogue of the crate.
//!
//! Why: NMOS (Networked Media Open Specifications) IS-12, the diagnostics and /api/plugins list the endpoints of each plugin, and no crate may read the
//! sources of a different crate (host/tests/modular.rs).
//!
//! - The build.rs of the crate calls it: `fn main() { wbs_plugin_build::endpoints(); }`.
//! - It reads only the sources of its own crate.
//! - It finds each `impl Plugin for` and the `/api/…` paths that its file answers (GET where a get function answers
//!   the path, else POST).
//! - It writes `$OUT_DIR/wbs_endpoints.rs`. `wbs_plugin::endpoints!()` makes `Plugin::endpoints()` from it.
//! - A path that ends in "/" is a prefix. The catalogue leaves it out.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Writes the catalogue of this crate (rows of (plugin, path, GET, POST)) into OUT_DIR. Why: the build.rs of each plugin calls it.
pub fn endpoints() {
    let here = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let mut files = Vec::new();
    rust_files(&here.join("src"), 6, &mut files);
    files.sort();
    println!("cargo:rerun-if-changed={}", here.join("src").display());
    let mut generated = String::from("&[\n");
    for (name, paths) in catalogue(&files) {
        for (path, answers_get, answers_post) in paths {
            let _ = writeln!(generated, "    ({name:?}, {path:?}, {answers_get}, {answers_post}),");
        }
    }
    generated.push_str("]\n");
    std::fs::write(out.join("wbs_endpoints.rs"), generated).expect("write wbs_endpoints.rs");
}

/// Gives (plugin name, [(path, get, post)]) of each file in `files` that implements Plugin.
/// Why: endpoints writes it. Two files of the same plugin join into one row.
pub fn catalogue(files: &[PathBuf]) -> Vec<(String, Vec<(String, bool, bool)>)> {
    let mut rows: Vec<(String, Vec<(String, bool, bool)>)> = Vec::new();
    for file in files {
        let Ok(text) = std::fs::read_to_string(file) else { continue };
        if !text.contains("Plugin for") {
            continue;
        }
        println!("cargo:rerun-if-changed={}", file.display());
        if let Some((name, paths)) = scan(&text) {
            match rows.iter_mut().find(|row| row.0 == name) {
                Some(row) => row.1.extend(paths),
                None => rows.push((name, paths)),
            }
        }
    }
    rows
}

/// Adds each .rs file under `folder` to `out` (at most `depth` levels; no target, web, tests or build.rs).
/// Why: the catalogue reads only the sources of the crate.
fn rust_files(folder: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if !matches!(file_name.as_str(), "target" | "node_modules" | ".git" | "web" | "tests") {
                rust_files(&path, depth - 1, out);
            }
        } else if file_name.ends_with(".rs") && file_name != "build.rs" {
            out.push(path);
        }
    }
}

/// Gives (plugin name, [(path, get, post)]) of one source file that implements Plugin. Why: catalogue calls it for each file.
pub fn scan(text: &str) -> Option<(String, Vec<(String, bool, bool)>)> {
    let implementation_start = text.find("impl Plugin for").or_else(|| text.find("impl wbs_plugin::Plugin for"))?;
    let body = &text[implementation_start..];
    let name_function = body.find("fn name(")?;
    let quote = body[name_function..].find('"')? + name_function + 1;
    let name = body[quote..quote + body[quote..].find('"')?].to_string();
    // The routes: the full file (a post helper is often above the implementation).
    let body = text;
    // The function that holds each literal: (where its name starts, its name).
    let mut functions: Vec<(usize, String)> = Vec::new();
    let mut search_from = 0;
    while let Some(found) = body[search_from..].find("fn ") {
        let name_start = search_from + found + 3;
        let identifier: String = body[name_start..].chars().take_while(|character| character.is_alphanumeric() || *character == '_').collect();
        functions.push((name_start, identifier));
        search_from = name_start;
    }
    let mut paths: Vec<(String, bool, bool)> = Vec::new();
    let mut search_from = 0;
    while let Some(found) = body[search_from..].find("\"/api/") {
        let path_start = search_from + found + 1;
        let Some(path_length) = body[path_start..].find('"') else { break };
        let path = body[path_start..path_start + path_length].to_string();
        search_from = path_start + path_length + 1;
        if path.ends_with('/') || path.contains(['{', ' ', '?', '*']) {
            continue;
        }
        let in_function = functions.iter().rev().find(|(at, _)| *at < path_start).map(|(_, identifier)| identifier.as_str()).unwrap_or("");
        // GET only where a get function answers the path. A controller reads each value, so a controller must never
        // read a path that acts (a test tone, a pipeline start). All other paths are POST.
        let (answers_get, answers_post) = match in_function {
            "post_bytes" => continue,
            function if function.contains("get") => (true, false),
            _ => (false, true),
        };
        if let Some(row) = paths.iter_mut().find(|row| row.0 == path) {
            row.1 |= answers_get;
            row.2 |= answers_post;
        } else {
            paths.push((path, answers_get, answers_post));
        }
    }
    Some((name, paths))
}
