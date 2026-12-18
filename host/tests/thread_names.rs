// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Every thread of the Tap has a name: a running Tap (dry run) has at most 2 threads that carry the process name
//! (`ward-beck-audio`, the main thread and one spare), in one process and in each process of the split mode (there the
//! process name is `ward-beck-<name>` or `wb-<name>`, argv[0] and the file `ward-beck-<name>`: checked too).
//!
//! Why: the CM444 COMPUTER SPREAD (Computer.WBSps.ca) groups the threads by name. A thread started with
//! `std::thread::spawn` from the main thread gets the process name, and its load cannot be billed to its module
//! (Ward-Beck-Audio-Tap#29: 43 such threads on the live Tap). Use `wbs_common::spawn_named` or
//! `std::thread::Builder::new().name("<module>-<job>")`. The test Tap has its own port (never 8467), shared memory, log,
//! config and data folders, WBS_DRY_RUN=1 and WBS_AES67_TTL=0: the live Tap is not touched.

#![cfg(target_os = "linux")]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The most threads that may carry the process name (the main thread and one spare). Why: the plan of #29.
const MAX_UNNAMED: usize = 2;

/// The name Linux gives the threads of the binary: its file name cut to 15 bytes. Why: /proc/<pid>/task/*/comm.
const PROCESS_NAME: &str = "ward-beck-audio";

/// Sends one GET to the test Tap and gives the body of a 200 answer. Why: std only.
fn get(port: u16, path: &str) -> Option<String> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(30))).ok()?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").ok()?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    (text.split_whitespace().nth(1)? == "200").then(|| text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default())
}

/// Waits until `f` gives Some, max. `secs`. Why: the Tap starts its modules in the background.
fn wait<T>(secs: u64, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if let Some(v) = f() {
            return Some(v);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    None
}

/// Gives the thread names of the process `pid`. Why: the same names the COMPUTER module reads.
fn thread_names(pid: i32) -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(format!("/proc/{pid}/task")) else { return Vec::new() };
    dir.flatten().filter_map(|t| std::fs::read_to_string(t.path().join("comm")).ok()).map(|c| c.trim_end().to_string()).collect()
}

/// Gives the process name (comm) of `pid`: `ward-beck-audio` for one process, `wb-supervisor` for the supervisor,
/// `ward-beck-<name>` or `wb-<name>` for a process of the split mode (racks::child::name_process). Why: a thread without a name carries the name of the thread that started it.
fn comm(pid: i32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).map(|c| c.trim_end().to_string()).unwrap_or_default()
}

/// Gives argv[0] of `pid`. Why: ps shows it (`ward-beck-<name>` for a process of the split mode).
fn arg0(pid: i32) -> String {
    std::fs::read(format!("/proc/{pid}/cmdline")).map(|c| String::from_utf8_lossy(c.split(|b| *b == 0).next().unwrap_or(&[])).into_owned()).unwrap_or_default()
}

/// Gives the pids of the children of `pid`. Why: in racks mode each rack is a child of the supervisor.
fn children(pid: i32) -> Vec<i32> {
    let Ok(dir) = std::fs::read_dir(format!("/proc/{pid}/task")) else { return Vec::new() };
    dir.flatten()
        .filter_map(|t| std::fs::read_to_string(t.path().join("children")).ok())
        .flat_map(|s| s.split_whitespace().filter_map(|p| p.parse().ok()).collect::<Vec<i32>>())
        .collect()
}

/// The test Tap: its process and scratch folder. The drop kills its whole process group and removes the folder.
/// Why: a failed assert must not leave a Tap running.
struct Tap {
    child: Child,
    dir: PathBuf,
    port: u16,
}

impl Drop for Tap {
    fn drop(&mut self) {
        // SAFETY: kill of our own process group (the Tap was started as its leader).
        unsafe {
            libc::kill(-(self.child.id() as i32), 9);
        }
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Starts the binary in the mode `processes` (one | racks) on a free port with scratch folders. In racks mode the lazy
/// processes (racks.toml `lazy`) start at boot too (WBS_LAZY_RACKS=0). Why: see the file comment; the threads and the
/// names of the 24 intercom endpoints are checked as those of every other process.
fn start(processes: &str) -> Tap {
    let port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    assert_ne!(port, 8467);
    let dir = std::env::temp_dir().join(format!("wbs-thread-names-{}-{port}", std::process::id()));
    for d in ["shm", "log", "carts", "config", "data", "state"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    use std::os::unix::process::CommandExt;
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ward-beck-audio-tap"));
    // Every control port on a free port of its own (host/tests/test-tap-ports.txt): the live Tap keeps its own (Tap #69).
    for v in include_str!("test-tap-ports.txt").lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        cmd.env(v, std::net::TcpListener::bind(("0.0.0.0", 0)).unwrap().local_addr().unwrap().port().to_string());
    }
    let child = cmd
        .arg("--headless")
        .env("WBS_PROCESSES", processes)
        .env("WBS_LAZY_RACKS", "0")
        .env("WBS_PORT", port.to_string())
        .env("WBS_SHM_BASE", dir.join("shm"))
        .env("WBS_LOG_FILE", dir.join("log/tap.log"))
        .env("WBS_CARTS_DIR", dir.join("carts"))
        .env("WBS_CONFIG", dir.join("config/tap.json"))
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_DATA_HOME", dir.join("data"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("WBS_DRY_RUN", "1")
        .env("WBS_AES67_TTL", "0")
        .env("WBS_NO_BROWSER", "1")
        .env("WBS_PANEL_PORTS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    Tap { child, dir, port }
}

/// Gives (name, pid when it is up, restarts) of each process of the plan, from GET /api/processes; empty when it does
/// not answer. Why: the test waits for the plan itself, not for a number that a change of racks.toml makes wrong.
fn plan(port: u16) -> Vec<(String, Option<i32>, u64)> {
    let v: serde_json::Value = get(port, "/api/processes").and_then(|b| serde_json::from_str(&b).ok()).unwrap_or_default();
    let racks = v["racks"].as_array().cloned().unwrap_or_default();
    racks.iter().map(|r| (r["name"].as_str().unwrap_or("").to_string(), r["pid"].as_i64().filter(|_| r["up"] == true).map(|p| p as i32), r["restarts"].as_u64().unwrap_or(0))).collect()
}

/// Waits until every process of the plan is up, max. 240 s, prints how many and how long, and gives their number.
/// Why: a failure must name the processes that are missing (Ward-Beck-Audio-Tap#44: the log did not even give the count).
fn wait_for_plan(tap: &Tap) -> usize {
    let t0 = Instant::now();
    let up = wait(240, || Some(plan(tap.port)).filter(|p| !p.is_empty() && p.iter().all(|r| r.1.is_some())));
    let all = up.unwrap_or_else(|| {
        let p = plan(tap.port);
        let missing: Vec<_> = p.iter().filter(|r| r.1.is_none()).map(|r| format!("{} ({} restarts)", r.0, r.2)).collect();
        panic!("{} of {} processes are up after 240 s ({} children); not up: {missing:?}", p.len() - missing.len(), p.len(), children(tap.child.id() as i32).len())
    });
    println!("{} processes up in {:.1} s", all.len(), t0.elapsed().as_secs_f64());
    all.len()
}

/// Gives, for each process of the Tap, its pid and its threads named as the process, when more than MAX_UNNAMED.
/// Why: the message of a failure names the process and the count.
fn offenders(tap: &Tap) -> Vec<(i32, usize)> {
    let sup = tap.child.id() as i32;
    std::iter::once(sup)
        .chain(children(sup))
        .map(|p| (p, comm(p)))
        .map(|(p, name)| (p, thread_names(p).iter().filter(|n| **n == name).count()))
        .filter(|(_, n)| *n > MAX_UNNAMED)
        .collect()
}

/// Lets the started Tap run its modules, reads some APIs (their threads start on demand), then gives the offenders.
/// Why: a thread started late (by a request or a timer) must count too.
fn settle_and_count(tap: &Tap) -> Vec<(i32, usize)> {
    assert!(wait(120, || get(tap.port, "/api/computer")).is_some(), "the test Tap answers /api/computer in 120 s");
    std::thread::sleep(Duration::from_secs(15));
    for path in ["/api/status", "/api/router", "/api/faders", "/api/discovery", "/api/computer"] {
        let _ = get(tap.port, path);
    }
    std::thread::sleep(Duration::from_secs(5));
    offenders(tap)
}

#[test]
fn every_thread_has_a_name() {
    // One process: the /proc count and the COMPUTER SPREAD agree.
    let tap = start("one");
    let bad = settle_and_count(&tap);
    assert!(bad.is_empty(), "threads named {PROCESS_NAME} (pid, count), max. {MAX_UNNAMED}: {bad:?}");
    let spread: serde_json::Value = wait(30, || serde_json::from_str(&get(tap.port, "/api/computer")?).ok()).expect("/api/computer");
    let group = spread["spread"].as_array().and_then(|g| g.iter().find(|g| g["name"] == PROCESS_NAME)).and_then(|g| g["threads"].as_u64()).unwrap_or(0);
    assert!(group as usize <= MAX_UNNAMED, "the SPREAD group {PROCESS_NAME} has {group} threads, max. {MAX_UNNAMED}");
    drop(tap);

    // Split mode: the supervisor and each process.
    let tap = start("racks");
    let planned = wait_for_plan(&tap);
    assert!(planned >= 60, "the plan has {planned} processes, the intercom endpoints with them");
    let bad = settle_and_count(&tap);
    assert!(bad.is_empty(), "threads named as their process (pid, count), max. {MAX_UNNAMED}: {bad:?}");
    // Each process says what it is in a process list: argv[0] ward-beck-<name>, comm ward-beck-<name> (or wb-<name>
    // when that is over 15 bytes). Never "audio", never "tap" (user, 2026-12-13).
    assert_eq!(comm(tap.child.id() as i32), "wb-supervisor", "the supervisor's name");
    let is_rack = |p: &i32| std::fs::read(format!("/proc/{p}/cmdline")).map(|c| c.split(|b| *b == 0).any(|a| a == b"--rack")).unwrap_or(false);
    let racks: Vec<i32> = children(tap.child.id() as i32).into_iter().filter(is_rack).collect();
    assert_eq!(racks.len(), planned, "every process of the plan is still up and its name is checked");
    for p in racks {
        let (c, a) = (comm(p), arg0(p));
        let name = a.strip_prefix("ward-beck-").unwrap_or_else(|| panic!("pid {p}: argv[0] {a:?} is not ward-beck-<name>"));
        let want = if a.len() <= 15 { a.clone() } else { format!("wb-{name}").chars().take(15).collect() };
        assert_eq!(c, want, "pid {p}: comm for argv[0] {a:?}");
        assert!(!a.contains("audio") && !a.contains("-tap"), "pid {p}: {a:?}");
    }
}
