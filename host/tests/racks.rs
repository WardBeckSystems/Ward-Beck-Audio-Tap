// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One process per rack, end to end (docs/PROCESSES.md): the binary starts as a supervisor with one child for each
//! rack; APIs of different racks answer through the supervisor's port; a killed rack starts again while the others
//! keep serving; the stop of the supervisor leaves no child.
//!
//! Why: the split must hold as a whole, not only in its parts. The test Tap has its own port (never 8467), shared
//! memory, log, config and data folders, WBS_DRY_RUN=1 and WBS_AES67_TTL=0: the live Tap is not touched.

#![cfg(target_os = "linux")]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Sends one GET to the test Tap and gives (status, body). None when it does not answer. Why: std only.
fn get(port: u16, path: &str) -> Option<(u16, String)> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(30))).ok()?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").ok()?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    let status = text.split_whitespace().nth(1)?.parse().ok()?;
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    Some((status, body))
}

/// Gives GET /api/processes as JSON. Why: the test reads the pids and restarts from it.
fn processes(port: u16) -> serde_json::Value {
    get(port, "/api/processes").and_then(|(_, b)| serde_json::from_str(&b).ok()).unwrap_or_default()
}

/// Gives the pid of `rack`, when it is up. Why: the test kills one rack.
fn pid_of(p: &serde_json::Value, rack: &str) -> Option<i32> {
    p["racks"].as_array()?.iter().find(|r| r["name"] == rack && r["up"] == true)?["pid"].as_i64().map(|x| x as i32)
}

/// Tells if the process `pid` runs (not gone, not a zombie). Why: the stop must leave none.
fn alive(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|s| s.rsplit(')').next().map(|r| !r.trim_start().starts_with('Z'))).unwrap_or(false)
}

/// Waits until `f` gives Some, max. `secs`. Why: the racks start and restart in the background.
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

/// The test Tap: its supervisor and scratch folder. The drop kills its whole process group and removes the folder.
/// Why: a failed assert must not leave a Tap running.
struct Tap {
    child: Child,
    dir: PathBuf,
}

impl Drop for Tap {
    fn drop(&mut self) {
        // SAFETY: kill of our own process group (the supervisor was started as its leader).
        unsafe {
            libc::kill(-(self.child.id() as i32), 9);
        }
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Starts the binary in racks mode on a free port with scratch folders. Why: see the file comment.
fn start() -> (Tap, u16) {
    let port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    assert_ne!(port, 8467);
    let dir = std::env::temp_dir().join(format!("wbs-racks-test-{}-{port}", std::process::id()));
    for d in ["shm", "log", "carts", "config", "data", "state"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    use std::os::unix::process::CommandExt;
    let child = Command::new(env!("CARGO_BIN_EXE_ward-beck-audio-tap"))
        .arg("--headless")
        .env("WBS_PROCESSES", "racks")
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
    (Tap { child, dir }, port)
}

#[test]
fn one_process_per_rack_restart_and_stop() {
    let (mut tap, port) = start();
    let sup = tap.child.id() as i32;

    // Every rack is up, each in its own process.
    let p = wait(120, || {
        let p = processes(port);
        let racks = p["racks"].as_array()?;
        (racks.len() >= 8 && racks.iter().all(|r| r["up"] == true)).then_some(p)
    })
    .expect("all racks up in 120 s");
    assert_eq!(p["mode"], "racks");
    let pids: Vec<i32> = p["racks"].as_array().unwrap().iter().filter_map(|r| r["pid"].as_i64().map(|x| x as i32)).collect();
    let mut distinct = pids.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(distinct.len(), pids.len(), "one pid for each rack: {pids:?}");
    assert!(pids.len() >= 8 && !pids.contains(&sup), "{pids:?} (supervisor {sup})");
    assert!(pids.iter().all(|p| alive(*p)), "every rack process runs");

    // APIs of different racks answer through the supervisor's port.
    for path in ["/api/faders", "/api/statebase", "/api/router", "/api/carts", "/api/timer", "/api/computer"] {
        let r = wait(30, || get(port, path).filter(|r| r.0 == 200));
        assert!(r.is_some(), "GET {path} through the supervisor");
    }
    // The master rack holds the parameters of the other racks (faders, carts …).
    let params = wait(30, || {
        let (_, b) = get(port, "/api/params?limit=1")?;
        let v: serde_json::Value = serde_json::from_str(&b).ok()?;
        let m = v["modules"].as_array()?;
        (m.iter().any(|x| x == "faders") && m.iter().any(|x| x == "carts")).then_some(v)
    });
    assert!(params.is_some(), "the master's registry lists the parameters of other racks");

    // Kill one rack: it starts again; the others keep serving meanwhile.
    let old = pid_of(&p, "mixers").expect("mixers rack");
    // SAFETY: kill of a child of our test Tap.
    unsafe {
        libc::kill(old, 9);
    }
    assert_eq!(get(port, "/api/statebase").map(|r| r.0), Some(200), "the control rack serves while mixers restarts");
    let back = wait(60, || {
        let p = processes(port);
        let new = pid_of(&p, "mixers")?;
        let r = p["racks"].as_array()?.iter().find(|r| r["name"] == "mixers")?.clone();
        (new != old && r["restarts"].as_u64()? >= 1 && get(port, "/api/faders")?.0 == 200).then_some(r)
    });
    let back = back.expect("mixers started again and answers");
    assert_eq!(back["last_exit"], "signal 9");
    for path in ["/api/router", "/api/statebase", "/api/carts"] {
        assert_eq!(get(port, path).map(|r| r.0), Some(200), "{path} after the restart");
    }

    // Stop the supervisor: it stops every rack, and no child stays.
    let now: Vec<i32> = processes(port)["racks"].as_array().unwrap().iter().filter_map(|r| r["pid"].as_i64().map(|x| x as i32)).collect();
    // SAFETY: SIGTERM to our own child.
    unsafe {
        libc::kill(sup, 15);
    }
    let exited = wait(30, || tap.child.try_wait().ok().flatten());
    assert!(exited.is_some(), "the supervisor exits after SIGTERM");
    assert!(wait(15, || now.iter().all(|p| !alive(*p)).then_some(())).is_some(), "no rack process left: {now:?}");
}
