// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The SDP (Session Description Protocol) contract. Each `cargo test` checks it: every module and every DSP (Digital
//! Signal Processing) that makes an MXL (Media eXchange Layer) flow tells how the flow is made, with the SDP addition
//! mechanism (plugin/src/path.rs).
//!
//! - A crate that makes an MXL flow (`MxlFlow::new` / `new_unborn`) outside its tests registers a lookup with
//!   `wbs_plugin::path::provide`: for each of its flows, the inputs (other flows, or a signal from outside the Tap) and
//!   the processes on the way, from its state at the time of the question.
//! - The AES67 transmitters walk those hops back to the sources and print the chain in their SDP (`a=x-wbs-path`,
//!   `a=x-wbs-step`, `a=x-wbs-control`); they read it again every 3 seconds and announce a new SDP version when it changes
//!   (apps/aes67 information.rs). So a mix, a SUB and a SUB-GROUP update their SDP and its signalling as sources are added to
//!   and taken from the bus: their own tests show it (Faders: the_buses_follow_what_is_added_and_taken).
//!
//! Why: user, 2026-12-19: "contract that all modules and DSP use the SDP addition mechanism to show flow and
//! construction of flow. A mix and a sub and a sub group should update the sdp and the signalling as things are added
//! and taken from the busses"; after a feedback loop that no SDP described ("all pipewire and all hardware should be
//! using SDP to signal connections").

use std::path::{Path, PathBuf};

/// Tells if the crate in `folder` is a utility library (utils/, or SUB MODULE - core/utils/ of the submodule SUB MODULE - core/). Why: a
/// library makes no flow of its own.
fn is_utility(folder: &Path) -> bool {
    folder.starts_with(root().join("utils")) || folder.starts_with(root().join("SUB MODULE - core/utils"))
}

/// Gives the workspace root. Why: the check reads every crate from it.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

/// Gives the folder of every wbs-* path dependency of the workspace (as tests/modular.rs reads them).
fn crates() -> Vec<(String, PathBuf)> {
    let workspace_manifest = std::fs::read_to_string(root().join("Cargo.toml")).unwrap();
    let mut folders = Vec::new();
    for line in workspace_manifest.lines() {
        let trimmed = line.trim_start();
        let Some(name) = trimmed.split([' ', '=']).next().filter(|name| name.starts_with("wbs-")) else { continue };
        if let Some(path_start) = trimmed.find("path") {
            let rest = &trimmed[path_start..];
            if let Some(quote_start) = rest.find('"') {
                let quoted = &rest[quote_start + 1..];
                folders.push((name.to_string(), root().join(&quoted[..quoted.find('"').unwrap()])));
            }
        }
    }
    folders
}

/// The crates that make flows and describe them elsewhere, each with the reason. Keep it short: an entry is a debt.
const DESCRIBED_ELSEWHERE: &[(&str, &str)] = &[];

/// Tells if a file holds tests only: tests.rs, or a name that ends in _tests.rs (the tests of a long file, in a file
/// of their own; the line `#[cfg(test)]` is then in the file that names it, not in the file itself).
fn is_test_file(name: &str) -> bool {
    name == "tests.rs" || name.ends_with("_tests.rs")
}

/// Gives the source of every .rs file under `folder/src`, each cut at its first `#[cfg(test)]` (a test's flows are
/// not the Tap's). Files of tests only (`is_test_file`) and folders named tests are skipped.
fn sources(folder: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut to_visit = vec![folder.join("src")];
    while let Some(visiting) = to_visit.pop() {
        let Ok(entries) = std::fs::read_dir(&visiting) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|file_name| file_name.to_str()).unwrap_or("");
            if path.is_dir() {
                if name != "tests" {
                    to_visit.push(path);
                }
            } else if name.ends_with(".rs") && !is_test_file(name) {
                let source = std::fs::read_to_string(&path).unwrap_or_default();
                let source = source.split("#[cfg(test)]").next().unwrap_or("").to_string();
                out.push((path, source));
            }
        }
    }
    out
}

/// Fails when a crate makes an MXL flow and registers no path lookup.
#[test]
fn every_flow_maker_tells_how_its_flows_are_made() {
    let mut bad = Vec::new();
    let mut makers = 0;
    for (name, folder) in crates() {
        if is_utility(&folder) {
            continue; // the MXL library itself (utils/mxl) and the other libraries make no flow of their own
        }
        let source_files = sources(&folder);
        let makes: Vec<&PathBuf> = source_files
            .iter()
            .filter(|(_, source)| source.contains("MxlFlow::new(") || source.contains("MxlFlow::new_unborn("))
            .map(|(path, _)| path)
            .collect();
        if makes.is_empty() {
            continue;
        }
        makers += 1;
        let provides = source_files.iter().any(|(_, source)| source.contains("path::provide("));
        if !provides && !DESCRIBED_ELSEWHERE.iter().any(|(exception_name, _)| *exception_name == name) {
            let at: Vec<String> = makes.iter().map(|path| path.strip_prefix(root()).unwrap_or(path).display().to_string()).collect();
            bad.push(format!("{name} makes MXL flows ({}) but registers no wbs_plugin::path::provide lookup", at.join(", ")));
        }
    }
    assert!(makers > 10, "the check found only {makers} flow makers: it reads the wrong place");
    assert!(bad.is_empty(), "The SDP contract (plugin/src/path.rs): every flow says how it is made.\n{}", bad.join("\n"));
}

/// Fails when an entry of DESCRIBED_ELSEWHERE no longer makes a flow or now provides. Why: a stale exception hides a
/// new flow.
#[test]
fn no_stale_exception() {
    for (name, why) in DESCRIBED_ELSEWHERE {
        assert!(!why.is_empty(), "{name}: an exception needs its reason");
        let Some((_, folder)) = crates().into_iter().find(|(crate_name, _)| crate_name == name) else { panic!("{name}: no such crate") };
        let source_files = sources(&folder);
        assert!(source_files.iter().any(|(_, source)| source.contains("MxlFlow::new")), "{name} makes no flow now: take it out of DESCRIBED_ELSEWHERE");
        assert!(!source_files.iter().any(|(_, source)| source.contains("path::provide(")), "{name} provides now: take it out of DESCRIBED_ELSEWHERE");
    }
}

/// Gives the test code of a crate: what follows `#[cfg(test)]` in each file under the source folder, and the files
/// of tests only (`is_test_file`) or in a folder named tests (under the source folder and beside it).
fn test_sources(folder: &Path) -> String {
    let mut out = String::new();
    let mut to_visit = vec![folder.join("src"), folder.join("tests")];
    while let Some(visiting) = to_visit.pop() {
        let Ok(entries) = std::fs::read_dir(&visiting) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                to_visit.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let source = std::fs::read_to_string(&path).unwrap_or_default();
                let all_test = path.file_name().and_then(|file_name| file_name.to_str()).is_some_and(is_test_file) || path.components().any(|component| component.as_os_str() == "tests");
                out.push_str(if all_test { &source } else { source.split_once("#[cfg(test)]").map(|(_, test_part)| test_part).unwrap_or("") });
            }
        }
    }
    out
}

/// Fails when a crate that makes MXL flows has no test that reads its path. Why: a lookup that is registered but
/// stays the same when a source is added to or taken from a bus tells nothing (user, 2026-12-19: "a mix and a sub and a
/// sub group should update the sdp and the signalling as things are added and taken from the busses"). Each crate has
/// a test (the_path_follows_what_is_added_and_taken, or …_follows_its_source) that changes its state and reads the hop
/// again: it calls its lookup (hop…() or path::chain…()).
#[test]
fn every_flow_maker_tests_that_its_path_follows_it() {
    let mut bad = Vec::new();
    for (name, folder) in crates() {
        if is_utility(&folder) || DESCRIBED_ELSEWHERE.iter().any(|(exception_name, _)| *exception_name == name) {
            continue;
        }
        let source_files = sources(&folder);
        if !source_files.iter().any(|(_, source)| source.contains("MxlFlow::new(") || source.contains("MxlFlow::new_unborn(")) {
            continue;
        }
        let test_code = test_sources(&folder);
        let reads = ["hop(", "hop_in(", "hop_of(", "path::chain", "chain_with(", "path::hop("].iter().any(|lookup_call| test_code.contains(lookup_call));
        if !reads {
            bad.push(format!("{name} ({}) makes MXL flows but no test reads its path as its state changes", folder.strip_prefix(root()).unwrap_or(&folder).display()));
        }
    }
    assert!(bad.is_empty(), "The SDP contract: each flow maker tests that its path follows what is added and taken.\n{}", bad.join("\n"));
}

/// The commands that connect sound outside MXL: a feed (parec | pacat, pw-cat), a PipeWire link, a loopback.
const LINKERS: &[&str] = &["\"parec\"", "\"pacat\"", "\"pw-link\"", "\"pw-loopback\"", "\"pw-cat\"", "\"pw-record\"", "\"pw-play\"", "module-loopback"];

/// Fails when a crate starts a PipeWire or hardware connection and does not register it with `wbs_plugin::path::link`.
///
/// Why: user, 2026-12-19: "all pipewire and all hardware should be using SDP to signal connections", "if that were the
/// case this loop would have been prevented": a link is a hop of the paths (`pw:<node>`), shown in the SDP of what it
/// feeds, and a link that would close a loop is refused before it is made (plugin/src/path.rs `link`).
#[test]
fn every_pipewire_connection_is_a_link_of_the_paths() {
    let mut bad = Vec::new();
    for (name, folder) in crates() {
        let source_files = sources(&folder);
        let at: Vec<String> = source_files
            .iter()
            .filter(|(_, source)| LINKERS.iter().any(|linker| source.contains(linker)))
            .map(|(path, _)| path.strip_prefix(root()).unwrap_or(path).display().to_string())
            .collect();
        if at.is_empty() {
            continue;
        }
        if !source_files.iter().any(|(_, source)| source.contains("path::link(")) {
            bad.push(format!("{name} connects sound outside MXL ({}) but registers no wbs_plugin::path::link", at.join(", ")));
        }
    }
    assert!(bad.is_empty(), "The SDP contract: every PipeWire and hardware connection is a link of the paths.\n{}", bad.join("\n"));
}

/// Fails when a crate makes MXL flows and declares no application (`wbs_plugin::shape::declare`): its name, model and
/// domain, whose shape (an SVG (Scalable Vector Graphics)) tops the SDP of each of its flows for other machines.
///
/// Why: user, 2026-12-19: "make each domain declare a shape of itself", "the applications on the machine should
/// declare themselves", "it's sort of the top level to other machines" (plugin/src/shape.rs).
#[test]
fn every_flow_maker_declares_itself() {
    let mut bad = Vec::new();
    for (name, folder) in crates() {
        if is_utility(&folder) {
            continue;
        }
        let source_files = sources(&folder);
        if !source_files.iter().any(|(_, source)| source.contains("MxlFlow::new(") || source.contains("MxlFlow::new_unborn(")) {
            continue;
        }
        if !source_files.iter().any(|(_, source)| source.contains("shape::declare(")) {
            bad.push(format!(
                "{name} ({}) makes MXL flows but declares no application (wbs_plugin::shape::declare)",
                folder.strip_prefix(root()).unwrap_or(&folder).display()
            ));
        }
    }
    assert!(bad.is_empty(), "The SDP contract: each application declares itself, its domain and its shape.\n{}", bad.join("\n"));
}
