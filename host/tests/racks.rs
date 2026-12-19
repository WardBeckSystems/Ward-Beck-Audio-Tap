// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The split Tap, end to end (docs/PROCESSES.md): the binary starts as a supervisor with one child for each process of
//! host/racks.toml (a plugin, the engine, each turret, panel and line); each is named ward-beck-<name>; APIs of
//! different processes answer through the supervisor's port; a killed turret starts again alone while the others keep
//! their pids and keep serving; the stop of the supervisor leaves no child.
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
    try_get(port, path).ok()
}

/// Sends one GET as `get`; the error says what broke. Why: the roll test names the request that it lost, and how.
fn try_get(port: u16, path: &str) -> Result<(u16, String), String> {
    let t = Instant::now();
    let lost = |what: &str, e: String| format!("{what} after {:.1} s: {e}", t.elapsed().as_secs_f64());
    let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| lost("connect", e.to_string()))?;
    s.set_read_timeout(Some(Duration::from_secs(30))).map_err(|e| lost("timeout", e.to_string()))?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").map_err(|e| lost("send", e.to_string()))?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).map_err(|e| lost("answer", e.to_string()))?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    let status = text.split_whitespace().nth(1).and_then(|s| s.parse().ok()).ok_or_else(|| lost("answer", format!("{} bytes, no status", buf.len())))?;
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    Ok((status, body))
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

/// Holds the other tests of this file until the returned guard goes. Why: a split Tap is 65 processes; three at once
/// took longer than the waits on a busy machine, and too much memory.
fn one_tap() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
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
    start_from(None, false, "racks", 0)
}

/// Starts the Tap like `start`, from a copy of the binary in the scratch folder when `copy` (the rolling upgrade
/// test swaps that file). Why: the test must never replace the built binary itself. `eager`: the lazy processes start at
/// boot too (WBS_LAZY_RACKS=0), so that a roll replaces every process of the plan. `processes`: "racks" or "one".
/// `is12`: the port of the IS-12 node (0: the default one).
fn start_from(copy: Option<&str>, eager: bool, processes: &str, is12: u16) -> (Tap, u16) {
    let port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    assert_ne!(port, 8467);
    let dir = std::env::temp_dir().join(format!("wbs-racks-test-{}-{port}", std::process::id()));
    for d in ["shm", "log", "carts", "config", "data", "state"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    use std::os::unix::process::CommandExt;
    let bin = match copy {
        Some(name) => {
            std::fs::create_dir_all(dir.join("bin")).unwrap();
            let b = dir.join("bin").join(name);
            std::fs::copy(env!("CARGO_BIN_EXE_ward-beck-audio-tap"), &b).unwrap();
            b
        }
        None => PathBuf::from(env!("CARGO_BIN_EXE_ward-beck-audio-tap")),
    };
    let mut cmd = Command::new(&bin);
    if is12 != 0 {
        cmd.env("WBS_IS12_PORT", is12.to_string());
    }
    // Every control protocol on a free port of its own: on the live ports (ST 2138 :9015, OSC :9017, RPC :9016,
    // Ember+ :9000…) the test Tap took them from the live Tap, whose faces then said PORT TAKEN (2026-12-18).
    // The list is host/tests/test-tap-ports.txt, shared by every test that starts a Tap (Tap #69).
    let free = || std::net::TcpListener::bind(("0.0.0.0", 0)).unwrap().local_addr().unwrap().port().to_string();
    for v in include_str!("test-tap-ports.txt").lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if v != "WBS_IS12_PORT" || is12 == 0 {
            cmd.env(v, free());
        }
    }
    let child = cmd
        .arg("--headless")
        .env("WBS_PROCESSES", processes)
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
        // As shipped: a test build of the workspace would make every ring at the start (wbs_mxl `rings_eager`).
        .env("WBS_RINGS_EAGER", "0")
        .env("WBS_LAZY_RACKS", if eager { "0" } else { "1" })
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    (Tap { child, dir }, port)
}

/// Gives the process names of the plan (host/racks.toml): each `<name> = [...]` and each worker `<name>-1 … N`.
/// Why: the test checks that every process of the plan runs, without the host's own code.
fn plan_names() -> Vec<String> {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/racks.toml")).unwrap();
    let mut out = Vec::new();
    for l in text.lines().map(|l| l.split('#').next().unwrap_or("").trim()) {
        let Some((k, v)) = l.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        // `stop_first = [...]` names processes for the rolling upgrade, `lazy = [...]` the ones that start on want;
        // neither is a process.
        if v.starts_with('[') && k != "stop_first" && k != "lazy" {
            out.push(k.to_string());
        } else if v.starts_with('{') {
            let n: u32 = v.split("count").nth(1).and_then(|c| c.trim_start_matches([' ', '=']).split(|c: char| !c.is_ascii_digit()).next()).and_then(|c| c.parse().ok()).unwrap_or(1);
            out.extend((1..=n).map(|i| format!("{k}-{i}")));
        }
    }
    out
}

/// Gives the comm a process must carry: `ward-beck-<name>` when it fits 15 bytes, else `wb-<name>` (cut).
/// Why: the same rule as host/src/racks/plan.rs comm_name, checked from outside.
fn comm_for(name: &str) -> String {
    let long = format!("ward-beck-{name}");
    if long.len() <= 15 {
        return long;
    }
    format!("wb-{name}").chars().take(15).collect()
}

/// Gives the comm of `pid`. Why: ps and top show it.
fn comm(pid: i32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).map(|c| c.trim_end().to_string()).unwrap_or_default()
}

/// Gives the file name that `pid` runs (the Name column of a system monitor). Why: it must be `ward-beck-<name>`.
fn exe_name(pid: i32) -> String {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok().and_then(|p| p.file_name().map(|f| f.to_string_lossy().into_owned())).unwrap_or_default()
}

/// Gives the pid of each process that is up, by name. Why: the kill test compares them before and after.
fn pids(p: &serde_json::Value) -> std::collections::BTreeMap<String, i32> {
    p["racks"].as_array().map(|a| a.iter().filter(|r| r["up"] == true).filter_map(|r| Some((r["name"].as_str()?.to_string(), r["pid"].as_i64()? as i32))).collect()).unwrap_or_default()
}

#[test]
fn every_process_named_restart_alone_and_stop() {
    let _one = one_tap();
    let (mut tap, port) = start();
    let sup = tap.child.id() as i32;
    let names = plan_names();
    assert!(names.len() >= 60, "the plan has {} processes", names.len());
    // The intercom endpoints are lazy (racks.toml `lazy`, #38): no process until COMS wants one.
    let lazy = |n: &str| ["turret-", "panel-", "line-", "cc-"].iter().any(|k| n.starts_with(k));

    // Every process of the plan is up, each in its own process, but the lazy ones: asleep, with no process.
    let p = wait(240, || {
        let p = processes(port);
        let racks = p["racks"].as_array()?;
        (racks.len() == names.len() && racks.iter().all(|r| r["up"] == !lazy(r["name"].as_str().unwrap_or("")))).then_some(p)
    })
    .unwrap_or_else(|| panic!("all {} processes up (the lazy ones asleep) in 240 s: {}", names.len(), processes(port)));
    assert_eq!(p["mode"], "racks");
    let up = pids(&p);
    for n in &names {
        assert_eq!(up.contains_key(n), !lazy(n), "process {n} is up (a lazy one asleep)");
    }
    for r in p["racks"].as_array().unwrap().iter().filter(|r| lazy(r["name"].as_str().unwrap_or(""))) {
        assert_eq!(r["asleep"], true, "{} is asleep", r["name"]);
        assert!(r["pid"].is_null());
    }

    // Each plugin process has the plugins of all others, so it reads the supervisor's table no more, though the lazy
    // workers sleep: only the master goes on (#38; a process read it each 2 s for ever, half of an idle Tap).
    let syncing = || -> Vec<String> {
        let tasks = |pid: i32| std::fs::read_dir(format!("/proc/{pid}/task")).into_iter().flatten().flatten();
        let reads = |pid: i32| tasks(pid).any(|t| std::fs::read_to_string(t.path().join("comm")).is_ok_and(|c| c.trim_end() == "racks-sync"));
        up.iter().filter(|(_, pid)| reads(**pid)).map(|(n, _)| n.clone()).collect()
    };
    assert!(wait(30, || (syncing() == ["statebase"]).then_some(())).is_some(), "only the master still reads the table: {:?}", syncing());

    // A receiver for turret 3: COMS wants its endpoint, and only that one starts.
    let set = post_body(port, "/api/coms", r#"{"rx": {"stn3": "wbs-flow-ref-tone"}}"#).map(|r| r.0);
    assert_eq!(set, Some(200), "POST /api/coms gives turret 3 its receiver");
    let p = wait(60, || {
        let p = processes(port);
        pid_of(&p, "turret-3").map(|_| p)
    })
    .unwrap_or_else(|| panic!("turret-3 starts on its want: {}", processes(port)));
    let up = pids(&p);
    assert!(!up.contains_key("turret-4") && !up.contains_key("panel-3"), "only the wanted endpoint starts: {up:?}");
    let mut distinct: Vec<i32> = up.values().copied().collect();
    distinct.sort();
    distinct.dedup();
    assert_eq!(distinct.len(), up.len(), "one pid for each process: {up:?}");
    assert!(!distinct.contains(&sup));

    // The names: the file ward-beck-<name> (a hard link to the binary), argv[0] the same, comm ward-beck-<name> or
    // wb-<name>. The supervisor runs from ward-beck-supervisor.
    for (n, pid) in &up {
        assert_eq!(exe_name(*pid), format!("ward-beck-{n}"), "file of {n}");
        assert_eq!(arg0(*pid), format!("ward-beck-{n}"), "argv[0] of {n}");
        assert_eq!(comm(*pid), comm_for(n), "comm of {n}");
    }
    assert_eq!(exe_name(sup), "ward-beck-supervisor", "the supervisor's file");
    assert_eq!(comm(sup), "wb-supervisor", "the supervisor's comm");

    // No PID slots: the 444nnn slots are the Tap's on the house port 8467, and this test Tap is on a port of its own
    // (plan::aims_pids), so the kernel picks its PIDs and every process still runs. Why: a second Tap that aimed took
    // the live Tap's slots (Ward-Beck-Audio-Tap#65). plan.rs tests the slot numbers themselves.
    for r in p["racks"].as_array().unwrap() {
        assert!(r["pid_slot"].is_null(), "no PID slot for {} in a test Tap: {}", r["name"], r["pid_slot"]);
        assert_eq!(r["exe"], format!("ward-beck-{}", r["name"].as_str().unwrap()));
    }
    assert!(p["supervisor"]["pid_slot"].is_null(), "no PID slot for the test Tap's supervisor");

    // APIs of different processes answer through the supervisor's port.
    for path in ["/api/faders", "/api/statebase", "/api/router", "/api/carts", "/api/timer", "/api/computer", "/api/coms", "/api/is07", "/api/snmp"] {
        let r = wait(30, || get(port, path).filter(|r| r.0 == 200));
        assert!(r.is_some(), "GET {path} through the supervisor");
    }
    // The master holds the parameters of the other processes (faders, carts …).
    let params = wait(30, || {
        let (_, b) = get(port, "/api/params?limit=1")?;
        let v: serde_json::Value = serde_json::from_str(&b).ok()?;
        let m = v["modules"].as_array()?;
        (m.iter().any(|x| x == "faders") && m.iter().any(|x| x == "carts")).then_some(v)
    });
    assert!(params.is_some(), "the master's registry lists the parameters of other processes");
    // The turrets' endpoints report to COMS (their own processes): each turret's receive flow is listed.
    assert!(wait(30, || get(port, "/api/coms").filter(|r| r.0 == 200 && r.1.contains("\"stn\""))).is_some(), "COMS answers with its turrets");

    // Kill one turret: only it starts again; every other process keeps its pid and the APIs keep answering.
    let before = pids(&processes(port));
    let old = before["turret-3"];
    // SAFETY: kill of a child of our test Tap.
    unsafe {
        libc::kill(old, 9);
    }
    assert_eq!(get(port, "/api/coms").map(|r| r.0), Some(200), "COMS serves while turret 3 restarts");
    assert_eq!(get(port, "/api/statebase").map(|r| r.0), Some(200), "the master serves while turret 3 restarts");
    let back = wait(60, || {
        let p = processes(port);
        let r = p["racks"].as_array()?.iter().find(|r| r["name"] == "turret-3")?.clone();
        (r["up"] == true && r["pid"].as_i64()? as i32 != old && r["restarts"].as_u64()? >= 1).then_some((r, p))
    });
    let (back, p) = back.expect("turret-3 started again");
    assert_eq!(back["last_exit"], "signal 9");
    let after = pids(&p);
    for (n, pid) in &before {
        if n != "turret-3" {
            assert_eq!(after.get(n), Some(pid), "{n} kept its pid while turret-3 restarted");
            let r = p["racks"].as_array().unwrap().iter().find(|r| r["name"] == n.as_str()).unwrap();
            assert_eq!(r["restarts"], 0, "{n} did not restart");
        }
    }
    for path in ["/api/router", "/api/statebase", "/api/carts", "/api/coms"] {
        assert_eq!(get(port, path).map(|r| r.0), Some(200), "{path} after the restart");
    }

    // Its receiver is taken away: turret-3 goes back to sleep, and only it; a new receiver starts it again (#38).
    let rx3 = |flow: &str| post_body(port, "/api/coms", &format!("{{\"rx\": {{\"stn3\": \"{flow}\"}}}}")).map(|r| r.0);
    let turret3 = |p: &serde_json::Value| p["racks"].as_array().and_then(|a| a.iter().find(|r| r["name"] == "turret-3").cloned()).unwrap_or_default();
    assert_eq!(rx3(""), Some(200));
    let slept = wait(60, || Some(processes(port)).filter(|p| turret3(p)["asleep"] == true)).expect("turret-3 sleeps once it is unrouted");
    for (n, pid) in &after {
        if n != "turret-3" {
            assert_eq!(pids(&slept).get(n), Some(pid), "{n} runs on while turret-3 sleeps");
        }
    }
    assert_eq!(rx3("wbs-flow-ref-tone"), Some(200));
    assert!(wait(60, || (turret3(&processes(port))["up"] == true).then_some(())).is_some(), "turret-3 wakes on its next want");

    // Nothing is routed to a place and nothing reads one: none of them runs (#38).
    let log = std::fs::read_to_string(tap.dir.join("log/tap.log")).unwrap_or_default();
    let ran: Vec<&str> = log.lines().filter(|l| l.contains("in use, its worker starts")).collect();
    assert!(ran.is_empty(), "no place is in use: {ran:?}");

    // Kill a plugin process (faders): it starts again and answers.
    let old = pid_of(&processes(port), "faders").expect("faders");
    // SAFETY: kill of a child of our test Tap.
    unsafe {
        libc::kill(old, 9);
    }
    let back = wait(60, || {
        let p = processes(port);
        let new = pid_of(&p, "faders")?;
        (new != old && get(port, "/api/faders")?.0 == 200).then_some(())
    });
    assert!(back.is_some(), "faders started again and answers");

    // Stop the supervisor: it stops every process, and no child stays.
    let now: Vec<i32> = processes(port)["racks"].as_array().unwrap().iter().filter_map(|r| r["pid"].as_i64().map(|x| x as i32)).collect();
    // SAFETY: SIGTERM to our own child.
    unsafe {
        libc::kill(sup, 15);
    }
    let exited = wait(30, || tap.child.try_wait().ok().flatten());
    assert!(exited.is_some(), "the supervisor exits after SIGTERM");
    assert!(wait(15, || now.iter().all(|p| !alive(*p)).then_some(())).is_some(), "no process left: {now:?}");
}

/// Fails with the first objects that only one of two lists has. Why: a list has 11,000 objects.
fn same(a: &std::collections::BTreeSet<String>, b: &std::collections::BTreeSet<String>, what: &str) {
    let only = |a: &std::collections::BTreeSet<String>, b| a.difference(b).take(20).cloned().collect::<Vec<_>>();
    assert!(a == b, "{what}: {} and {} objects; only the first: {:#?}; only the second: {:#?}", a.len(), b.len(), only(a, b), only(b, a));
}

/// Opens the IS-12 device `module` of the test Tap. Why: the test reads and sets its objects as a controller does.
fn is12(port: u16, module: &str) -> tungstenite::WebSocket<TcpStream> {
    let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    tungstenite::client(format!("ws://127.0.0.1:{port}/x-nmos/ncp/v1.0/{module}"), s).unwrap_or_else(|e| panic!("IS-12 session on {module}: {e}")).0
}

/// Sends one IS-12 command and gives its result. Why: Get is the method 1m1, Set 1m2 (MS-05-02).
fn command(ws: &mut tungstenite::WebSocket<TcpStream>, oid: u64, method: u32, args: serde_json::Value) -> serde_json::Value {
    let m = serde_json::json!({"messageType": 0, "commands": [{"handle": 1, "oid": oid, "methodId": {"level": 1, "index": method}, "arguments": args}]});
    ws.send(tungstenite::Message::text(m.to_string())).unwrap();
    loop {
        if let tungstenite::Message::Text(t) = ws.read().unwrap() {
            let v: serde_json::Value = serde_json::from_str(t.as_str()).unwrap();
            if v["messageType"] == 1 {
                return v["responses"][0]["result"].clone();
            }
        }
    }
}

/// Gives the IS-12 devices that GET /api/is12 lists. Why: the test waits for them.
fn is12_devices(port: u16) -> Vec<serde_json::Value> {
    let v: serde_json::Value = get(port, "/api/is12").and_then(|(_, b)| serde_json::from_str(&b).ok()).unwrap_or_default();
    v["transmit"]["devices"].as_array().cloned().unwrap_or_default()
}

/// Gives every object of every IS-12 device of the Tap on `port`: "<module> <uuid> <oid> <role>" (not the BCP-008
/// monitors, which come and go with the streams: they are in blocks of their own), once the list stands
/// still for 30 s (the parameters of the other processes come after the devices). Why: the handles must be the same too.
fn is12_objects(port: u16, node: u16) -> std::collections::BTreeSet<String> {
    let (mut last, mut since) = (Vec::new(), Instant::now());
    let list = wait(300, || {
        let now = is12_devices(port);
        if now != last {
            (last, since) = (now, Instant::now());
        }
        (!last.is_empty() && since.elapsed() > Duration::from_secs(30)).then(|| last.clone())
    })
    .expect("the IS-12 device list stands still");
    let mut out = std::collections::BTreeSet::new();
    for d in list {
        let module = d["module"].as_str().unwrap();
        let members = command(&mut is12(node, module), 1, 1, serde_json::json!({"id": {"level": 2, "index": 2}}));
        for m in members["value"].as_array().unwrap_or_else(|| panic!("the members of {module}: {members}")) {
            if m["classId"] == serde_json::json!([1, 1]) {
                continue;
            }
            out.insert(format!("{module} {} {} {}", d["uuid"].as_str().unwrap(), m["oid"], m["role"].as_str().unwrap()));
        }
    }
    out
}

/// A Tap split in processes and a Tap in one process give the same IS-12 devices with the same handles, and a Set goes
/// to the process that owns the module (Ward-Beck-Audio-Tap#63).
#[test]
fn is12_gives_the_same_devices_split_or_not() {
    let _one = one_tap();
    let free = || std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    let node = free();
    let (tap, port) = start_from(None, false, "racks", node);
    let faders = || is12_devices(port).iter().any(|d| d["module"] == "faders").then_some(());
    assert!(wait(240, faders).is_some(), "the split Tap lists the faders: {:?}", is12_devices(port).iter().map(|d| d["module"].clone()).collect::<Vec<_>>());
    // Every process that runs must have reported first: on a busy machine the last one comes minutes after the first.
    let all_up = || {
        let p = processes(port);
        p["racks"].as_array()?.iter().all(|r| r["up"] == true || r["asleep"] == true).then_some(())
    };
    assert!(wait(240, all_up).is_some(), "all processes up or asleep: {}", processes(port));
    let split = is12_objects(port, node);

    // Set and Get of a parameter of another process.
    assert_eq!(post_body(port, "/api/is12", r#"{"control": true}"#).map(|r| r.0), Some(200));
    let pan = split.iter().find(|o| o.starts_with("faders ") && o.ends_with(" faders-1-pan")).expect("the pan of fader 1");
    let oid: u64 = pan.split(' ').nth(2).unwrap().parse().unwrap();
    let mut ws = is12(node, "faders");
    let value = serde_json::json!({"level": 3, "index": 3});
    let set = command(&mut ws, oid, 2, serde_json::json!({"id": value, "value": 0.5}));
    assert_eq!(set["status"], 200, "{set}");
    let faders: serde_json::Value = serde_json::from_str(&get(port, "/api/faders").unwrap().1).unwrap();
    assert_eq!(faders["channels"][0]["pan"], 0.5, "the faders' own process has the new value");
    assert!(wait(10, || (command(&mut ws, oid, 1, serde_json::json!({"id": value}))["value"] == 0.5).then_some(())).is_some(), "Get gives it");

    // The faders' process starts again: the device and its handles stay.
    let old = pid_of(&processes(port), "faders").expect("faders");
    // SAFETY: kill of a child of our test Tap.
    unsafe {
        libc::kill(old, 9);
    }
    assert!(wait(60, || pid_of(&processes(port), "faders").filter(|p| *p != old)).is_some(), "faders started again");
    same(&split, &is12_objects(port, node), "before and after the restart of one process");
    drop(ws);
    drop(tap);

    let node = free();
    let (_tap, port) = start_from(None, false, "one", node);
    assert!(wait(120, || get(port, "/api/is12").filter(|r| r.0 == 200)).is_some(), "the Tap in one process answers");
    let one = is12_objects(port, node);
    assert!(split.len() > 5000, "{} objects", split.len());
    // The copies of the bucket modules (M466.34 …) are declared when COMS and the faders make them, in an order that
    // differs from start to start in both modes: their objects are compared without the handle.
    let names = |l: &std::collections::BTreeSet<String>| -> std::collections::BTreeSet<String> {
        l.iter().map(|o| if o.starts_with("racks ") { o.split(' ').enumerate().filter(|(i, _)| *i != 2).map(|(_, w)| w).collect::<Vec<_>>().join(" ") } else { o.clone() }).collect()
    };
    same(&names(&split), &names(&one), "split and in one process");
}

/// Gives argv[0] of `pid`. Why: ps shows it (`ward-beck-<name>`).
fn arg0(pid: i32) -> String {
    std::fs::read(format!("/proc/{pid}/cmdline")).map(|c| String::from_utf8_lossy(c.split(|b| *b == 0).next().unwrap_or(&[])).into_owned()).unwrap_or_default()
}

/// Sends one POST with an empty JSON body and gives (status, body). Why: the upgrade is a POST.
fn post(port: u16, path: &str) -> Option<(u16, String)> {
    post_body(port, path, "{}")
}

/// Sends one POST with the JSON `body` and gives (status, body). Why: the lazy test gives a turret its receiver.
fn post_body(port: u16, path: &str, body: &str) -> Option<(u16, String)> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(30))).ok()?;
    write!(s, "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).ok()?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    let status = text.split_whitespace().nth(1)?.parse().ok()?;
    Some((status, text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default()))
}

/// Gives the inode of the file that `pid` runs. Why: the new binary is a new file.
fn exe_ino(pid: i32) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(format!("/proc/{pid}/exe")).map(|m| m.ino()).unwrap_or(0)
}

/// The rolling upgrade (user, 2026-12-13: "when the installation of the new tap happens, each process should be
/// replaced one at a time"): a new binary file under a running split Tap; POST /api/processes/upgrade; each process is
/// replaced, one after the other (no two steps at once), the supervisor last and in place (same PID, new file), and
/// the port answers every request throughout.
#[test]
fn rolling_upgrade_one_at_a_time() {
    let _one = one_tap();
    let (tap, port) = start_from(Some("ward-beck-audio-tap"), true, "racks", 0);
    let sup = tap.child.id() as i32;
    let names = plan_names();
    let p = wait(240, || {
        let p = processes(port);
        let racks = p["racks"].as_array()?;
        (racks.len() == names.len() && racks.iter().all(|r| r["up"] == true)).then_some(p)
    })
    .unwrap_or_else(|| panic!("all processes up: {}", processes(port)));
    let before = pids(&p);

    // The install: a new file takes the binary's name in one rename (install.sh does the same).
    use std::os::unix::fs::MetadataExt;
    let bin = tap.dir.join("bin/ward-beck-audio-tap");
    let fresh = tap.dir.join("bin/ward-beck-audio-tap.new");
    std::fs::copy(&bin, &fresh).unwrap();
    std::fs::rename(&fresh, &bin).unwrap();
    let new_ino = std::fs::metadata(&bin).unwrap().ino();
    assert_ne!(exe_ino(sup), new_ino);

    // A page that asks all the time: every answer must come (the port never closes, a request never breaks).
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let poller = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let (mut asked, mut failed) = (0u32, Vec::new());
            while !stop.load(std::sync::atomic::Ordering::Acquire) {
                for path in ["/api/timer", "/api/processes"] {
                    asked += 1;
                    match try_get(port, path) {
                        Ok((200, _)) => {}
                        other => failed.push(format!("{path}: {:?}", other.map(|o| o.0))),
                    }
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            (asked, failed)
        })
    };

    let r = post(port, "/api/processes/upgrade").expect("POST /api/processes/upgrade answers");
    assert_eq!(r.0, 200, "{}", r.1);
    // The watch of the binary may have started it a moment before: either way a roll runs.
    let done = wait(900, || {
        let p = processes(port);
        let st = p["roll"]["state"].as_str()?.to_string();
        assert!(!st.starts_with("failed"), "the roll failed: {}", p["roll"]);
        st.starts_with("done").then_some(p)
    })
    .unwrap_or_else(|| panic!("the roll ends in 15 min: {}", processes(port)["roll"]));
    stop.store(true, std::sync::atomic::Ordering::Release);
    let (asked, failed) = poller.join().unwrap();
    if !failed.is_empty() {
        // Why: the folder goes with the test; the roll's last lines say what the supervisor did at that moment.
        let log = std::fs::read_to_string(tap.dir.join("log/tap.log")).unwrap_or_default();
        let lines: Vec<&str> = log.lines().filter(|l| ["[roll]", "[http]", "[processes]"].iter().any(|k| l.contains(k))).collect();
        eprintln!("{}", lines[lines.len().saturating_sub(40)..].join("\n"));
    }
    assert!(failed.is_empty(), "the port answered every request during the roll: {} of {asked} failed: {failed:?}", failed.len());
    let steps_n = done["roll"]["steps"].as_array().map(Vec::len).unwrap_or(0);
    let took = done["roll"]["steps"].as_array().and_then(|a| Some(a.last()?["end"].as_f64()? - a.first()?["start"].as_f64()?)).unwrap_or(0.0);
    eprintln!("roll: {steps_n} steps in {took:.1} s, {asked} requests during the roll, none failed");

    // Every process has a new pid and runs the new file; the supervisor kept its PID and runs the new file too. The
    // new supervisor reads each process's catalogue again after it took them over: wait for the whole list.
    let done = wait(30, || {
        let p = processes(port);
        let r = p["racks"].as_array()?;
        r.iter().all(|x| x["up"] == true && x["binary"].as_u64() == Some(new_ino)).then_some(p)
    })
    .unwrap_or_else(|| panic!("all processes up after the roll: {}", processes(port)));
    let after = pids(&done);
    assert_eq!(after.len(), names.len(), "all processes up after the roll");
    for (n, pid) in &after {
        assert_ne!(before.get(n), Some(pid), "{n} was replaced");
        assert_eq!(exe_ino(*pid), new_ino, "{n} runs the new binary");
        assert_eq!(exe_name(*pid), format!("ward-beck-{n}"), "{n} keeps its name");
    }
    // The new process takes the flows from the old one beside it: within one Tap no writer is refused (#64).
    let log = std::fs::read_to_string(tap.dir.join("log/tap.log")).unwrap_or_default();
    let refused: Vec<&str> = log.lines().filter(|l| l.contains(": refused, the process")).take(5).collect();
    assert!(refused.is_empty(), "no flow was refused in the roll: {refused:?}");
    assert!(alive(sup), "the supervisor kept its PID");
    assert_eq!(exe_ino(sup), new_ino, "the supervisor runs the new binary");
    assert_eq!(exe_name(sup), "ward-beck-supervisor");
    for (n, pid) in &before {
        assert!(!alive(*pid), "the old {n} stopped");
    }
    // One at a time: the plan backwards (leaves first, the engine last), each step after the one before.
    let steps = done["roll"]["steps"].as_array().cloned().unwrap_or_default();
    assert_eq!(steps.len(), names.len(), "one step for each process");
    let order: Vec<String> = steps.iter().map(|s| s["name"].as_str().unwrap_or("").to_string()).collect();
    let mut want = names.clone();
    want.reverse();
    assert_eq!(order, want, "the order: the plan backwards");
    let mut end = 0.0;
    for s in &steps {
        assert_eq!(s["ok"], true, "{s}");
        let (a, b) = (s["start"].as_f64().unwrap(), s["end"].as_f64().unwrap());
        assert!(a + 0.001 >= end, "step {} started before the one before ended", s["name"]);
        end = b;
    }
    // Every process runs the new binary. (The next generation of PID slots, 444200 + slot, is the house Tap's only:
    // this test Tap has none, plan::aims_pids; plan.rs tests pid_for.)
    for r in done["racks"].as_array().unwrap() {
        assert!(r["pid_slot"].is_null(), "no PID slot for {} in a test Tap", r["name"]);
        assert_eq!(r["binary"].as_u64(), Some(new_ino), "{} reports the new binary", r["name"]);
    }
    assert_eq!(done["roll"]["gen"], 1);
    for path in ["/api/faders", "/api/router", "/api/carts", "/api/coms", "/api/statebase"] {
        let got = get(port, path).map(|r| r.0);
        if got != Some(200) {
            // Why: the folder goes with the test; the last lines say which process did not answer, and why.
            let log = std::fs::read_to_string(tap.dir.join("log/tap.log")).unwrap_or_default();
            let lines: Vec<&str> = log.lines().filter(|l| ["[roll]", "[http]", "[processes]", "WARN", "ERROR"].iter().any(|k| l.contains(k))).collect();
            eprintln!("{}\n{}", lines[lines.len().saturating_sub(40)..].join("\n"), processes(port));
        }
        assert_eq!(got, Some(200), "{path} after the roll");
    }
}
