// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The SDP contract. Each `cargo test` checks it: every module and every DSP that makes an MXL flow tells how the flow
//! is made, with the SDP addition mechanism (plugin/src/path.rs).
//!
//! - A crate that makes an MXL flow (`MxlFlow::new` / `new_unborn`) outside its tests registers a lookup with
//!   `wbs_plugin::path::provide`: for each of its flows, the inputs (other flows, or a signal from outside the Tap) and
//!   the processes on the way, from its state at the time of the question.
//! - The AES67 transmitters walk those hops back to the sources and print the chain in their SDP (`a=x-wbs-path`,
//!   `a=x-wbs-step`, `a=x-wbs-control`); they read it again each 3 s and announce a new SDP version when it changes
//!   (apps/aes67 info.rs). So a mix, a SUB and a SUB-GROUP update their SDP and its signalling as sources are added to
//!   and taken from the bus: their own tests show it (Faders: the_buses_follow_what_is_added_and_taken).
//!
//! Why: user, 2026-12-19: "contract that all modules and DSP use the SDP addition mechanism to show flow and
//! construction of flow. A mix and a sub and a sub group should update the sdp and the signalling as things are added
//! and taken from the busses"; after a feedback loop that no SDP described ("all pipewire and all hardware should be
//! using SDP to signal connections").

use std::path::{Path, PathBuf};

/// Gives the workspace root. Why: the check reads every crate from it.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

/// Gives the folder of every wbs-* path dependency of the workspace (as tests/modular.rs reads them).
fn crates() -> Vec<(String, PathBuf)> {
    let ws = std::fs::read_to_string(root().join("Cargo.toml")).unwrap();
    let mut m = Vec::new();
    for l in ws.lines() {
        let t = l.trim_start();
        let Some(name) = t.split([' ', '=']).next().filter(|n| n.starts_with("wbs-")) else { continue };
        if let Some(i) = t.find("path") {
            let rest = &t[i..];
            if let Some(q) = rest.find('"') {
                let p = &rest[q + 1..];
                m.push((name.to_string(), root().join(&p[..p.find('"').unwrap()])));
            }
        }
    }
    m
}

/// The crates that make flows and describe them elsewhere, each with the reason. Keep it short: an entry is a debt.
const DESCRIBED_ELSEWHERE: &[(&str, &str)] = &[];

/// Gives the source of every .rs file under `dir/src`, each cut at its first `#[cfg(test)]` (a test's flows are not
/// the Tap's). Files named tests.rs and folders named tests are skipped.
fn sources(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut todo = vec![dir.join("src")];
    while let Some(d) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if p.is_dir() {
                if name != "tests" {
                    todo.push(p);
                }
            } else if name.ends_with(".rs") && name != "tests.rs" {
                let s = std::fs::read_to_string(&p).unwrap_or_default();
                let s = s.split("#[cfg(test)]").next().unwrap_or("").to_string();
                out.push((p, s));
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
    for (name, dir) in crates() {
        if dir.starts_with(root().join("utils")) {
            continue; // the MXL library itself (utils/mxl) and the other libraries make no flow of their own
        }
        let src = sources(&dir);
        let makes: Vec<&PathBuf> = src.iter().filter(|(_, s)| s.contains("MxlFlow::new(") || s.contains("MxlFlow::new_unborn(")).map(|(p, _)| p).collect();
        if makes.is_empty() {
            continue;
        }
        makers += 1;
        let provides = src.iter().any(|(_, s)| s.contains("path::provide("));
        if !provides && !DESCRIBED_ELSEWHERE.iter().any(|(n, _)| *n == name) {
            let at: Vec<String> = makes.iter().map(|p| p.strip_prefix(root()).unwrap_or(p).display().to_string()).collect();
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
        let Some((_, dir)) = crates().into_iter().find(|(n, _)| n == name) else { panic!("{name}: no such crate") };
        let src = sources(&dir);
        assert!(src.iter().any(|(_, s)| s.contains("MxlFlow::new")), "{name} makes no flow now: take it out of DESCRIBED_ELSEWHERE");
        assert!(!src.iter().any(|(_, s)| s.contains("path::provide(")), "{name} provides now: take it out of DESCRIBED_ELSEWHERE");
    }
}

/// Gives the test code of a crate: what follows `#[cfg(test)]` in each file under src, and the files named tests.rs or
/// in a folder named tests (under src and beside it).
fn test_sources(dir: &Path) -> String {
    let mut out = String::new();
    let mut todo = vec![dir.join("src"), dir.join("tests")];
    while let Some(d) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let s = std::fs::read_to_string(&p).unwrap_or_default();
                let all_test = p.file_name().is_some_and(|n| n == "tests.rs") || p.components().any(|c| c.as_os_str() == "tests");
                out.push_str(if all_test { &s } else { s.split_once("#[cfg(test)]").map(|(_, t)| t).unwrap_or("") });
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
    for (name, dir) in crates() {
        if dir.starts_with(root().join("utils")) || DESCRIBED_ELSEWHERE.iter().any(|(n, _)| *n == name) {
            continue;
        }
        let src = sources(&dir);
        if !src.iter().any(|(_, s)| s.contains("MxlFlow::new(") || s.contains("MxlFlow::new_unborn(")) {
            continue;
        }
        let t = test_sources(&dir);
        let reads = ["hop(", "hop_in(", "hop_of(", "path::chain", "chain_with(", "path::hop("].iter().any(|k| t.contains(k));
        if !reads {
            bad.push(format!("{name} ({}) makes MXL flows but no test reads its path as its state changes", dir.strip_prefix(root()).unwrap_or(&dir).display()));
        }
    }
    assert!(bad.is_empty(), "The SDP contract: each flow maker tests that its path follows what is added and taken.\n{}", bad.join("\n"));
}

/// The commands that connect sound outside MXL: a feed (parec | pacat, pw-cat), a PipeWire link, a loopback.
const LINKERS: &[&str] = &["\"parec\"", "\"pacat\"", "\"pw-link\"", "\"pw-loopback\"", "\"pw-cat\"", "\"pw-record\"", "\"pw-play\"", "module-loopback"];

/// Fails when a crate starts a PipeWire or hardware connection and does not register it with `wbs_plugin::path::link`.
///
/// Why: user, 2026-12-19: "all pipewire and all hardware should be using SDP to signal connections", "if that were the
/// case this loop would have been prevented": a link is a hop of the paths (pw:<node>), shown in the SDP of what it
/// feeds, and a link that would close a loop is refused before it is made (plugin/src/path.rs `link`).
#[test]
fn every_pipewire_connection_is_a_link_of_the_paths() {
    let mut bad = Vec::new();
    for (name, dir) in crates() {
        let src = sources(&dir);
        let at: Vec<String> = src.iter().filter(|(_, s)| LINKERS.iter().any(|k| s.contains(k))).map(|(p, _)| p.strip_prefix(root()).unwrap_or(p).display().to_string()).collect();
        if at.is_empty() {
            continue;
        }
        if !src.iter().any(|(_, s)| s.contains("path::link(")) {
            bad.push(format!("{name} connects sound outside MXL ({}) but registers no wbs_plugin::path::link", at.join(", ")));
        }
    }
    assert!(bad.is_empty(), "The SDP contract: every PipeWire and hardware connection is a link of the paths.\n{}", bad.join("\n"));
}

/// Fails when a crate makes MXL flows and declares no application (`wbs_plugin::shape::declare`): its name, model and
/// domain, whose shape (an SVG) tops the SDP of each of its flows for other machines.
///
/// Why: user, 2026-12-19: "make each domain declare a shape of itself", "the applications on the machine should
/// declare themselves", "it's sort of the top level to other machines" (plugin/src/shape.rs).
#[test]
fn every_flow_maker_declares_itself() {
    let mut bad = Vec::new();
    for (name, dir) in crates() {
        if dir.starts_with(root().join("utils")) {
            continue;
        }
        let src = sources(&dir);
        if !src.iter().any(|(_, s)| s.contains("MxlFlow::new(") || s.contains("MxlFlow::new_unborn(")) {
            continue;
        }
        if !src.iter().any(|(_, s)| s.contains("shape::declare(")) {
            bad.push(format!("{name} ({}) makes MXL flows but declares no application (wbs_plugin::shape::declare)", dir.strip_prefix(root()).unwrap_or(&dir).display()));
        }
    }
    assert!(bad.is_empty(), "The SDP contract: each application declares itself, its domain and its shape.\n{}", bad.join("\n"));
}
