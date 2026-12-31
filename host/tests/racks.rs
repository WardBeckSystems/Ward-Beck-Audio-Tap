// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The split Tap, end to end (docs/PROCESSES.md): the binary starts as a supervisor with one child for each process of
//! host/racks.toml (a plugin, the engine, each turret, panel and line); each is named ward-beck-<name>; APIs (Application
//! Programming Interfaces) of
//! different processes answer through the supervisor's port; a killed turret starts again alone while the others keep
//! their process identifiers and keep serving; the stop of the supervisor leaves no child.
//!
//! Why: the split must hold as a whole, not only in its parts. The test Tap has its own port (never 8467), shared
//! memory, log, configuration and data folders, WBS_DRY_RUN=1 and WBS_AES67_TTL=0: the live Tap is not touched.

#![cfg(target_os = "linux")]

#[path = "racks_checks/helpers.rs"]
mod helpers;
use helpers::process_ids;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Sends one GET to the test Tap and gives (status, body). None when it does not answer. Why: the standard library only.
fn get(port: u16, path: &str) -> Option<(u16, String)> {
    try_get(port, path).ok()
}

/// Sends one GET as `get`; the error says what broke. Why: the roll test names the request that it lost, and how.
fn try_get(port: u16, path: &str) -> Result<(u16, String), String> {
    let started = Instant::now();
    let lost = |what: &str, error: String| format!("{what} after {:.1} s: {error}", started.elapsed().as_secs_f64());
    let mut stream = TcpStream::connect(("127.0.0.1", port)).map_err(|error| lost("connect", error.to_string()))?;
    stream.set_read_timeout(Some(Duration::from_secs(30))).map_err(|error| lost("timeout", error.to_string()))?;
    write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").map_err(|error| lost("send", error.to_string()))?;
    let mut response_bytes = Vec::new();
    stream.read_to_end(&mut response_bytes).map_err(|error| lost("answer", error.to_string()))?;
    let text = String::from_utf8_lossy(&response_bytes).into_owned();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|status_word| status_word.parse().ok())
        .ok_or_else(|| lost("answer", format!("{} bytes, no status", response_bytes.len())))?;
    let body = text.split_once("\r\n\r\n").map(|(_, body)| body.to_string()).unwrap_or_default();
    Ok((status, body))
}

/// Gives GET /api/processes as JSON (JavaScript Object Notation). Why: the test reads the process identifiers and
/// restarts from it.
fn processes(port: u16) -> serde_json::Value {
    get(port, "/api/processes").and_then(|(_, body)| serde_json::from_str(&body).ok()).unwrap_or_default()
}

/// Gives the process identifier of `rack`, when it is up. Why: the test kills one rack.
fn process_id_of(processes_reply: &serde_json::Value, rack: &str) -> Option<i32> {
    processes_reply["racks"].as_array()?.iter().find(|rack_entry| rack_entry["name"] == rack && rack_entry["up"] == true)?["pid"]
        .as_i64()
        .map(|process_id| process_id as i32)
}

/// Tells if the process `process_id` runs (not gone, not a zombie). Why: the stop must leave none.
fn alive(process_id: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{process_id}/stat"))
        .ok()
        .and_then(|status_line| status_line.rsplit(')').next().map(|after_name| !after_name.trim_start().starts_with('Z')))
        .unwrap_or(false)
}

/// Waits until `probe` gives Some, at most `seconds`. Why: the racks start and restart in the background.
fn wait<Answer>(seconds: u64, mut probe: impl FnMut() -> Option<Answer>) -> Option<Answer> {
    let end = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < end {
        if let Some(answer) = probe() {
            return Some(answer);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    None
}

/// Holds the other tests of this file until the returned guard goes. Why: a split Tap is 65 processes; three at once
/// took longer than the waits on a busy machine, and too much memory.
fn one_tap() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The test Tap: its supervisor and scratch folder. The drop kills its whole process group and removes the folder.
/// Why: a failed assert must not leave a Tap running.
struct Tap {
    child: Child,
    folder: PathBuf,
}

impl Drop for Tap {
    fn drop(&mut self) {
        // SAFETY: kill of our own process group (the supervisor was started as its leader).
        unsafe {
            libc::kill(-(self.child.id() as i32), 9);
        }
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Starts the binary in racks mode on a free port with scratch folders. Why: see the file comment.
fn start() -> (Tap, u16) {
    start_from(None, false, "racks", 0)
}

/// Starts the Tap like `start`, with an install choice (WBS_MODULES). Why: the choice test (Ward-Beck-Audio-Tap#84).
fn start_chosen(modules: &str) -> (Tap, u16) {
    // The one variable reaches the child through this process: the tests of this file run one at a time (`one_tap`).
    std::env::set_var("WBS_MODULES", modules);
    let started = start();
    std::env::remove_var("WBS_MODULES");
    started
}

/// A Tap installed with the router alone starts the router and the core and nothing else, says which views it leaves
/// out, and has no route of a module that was left out. Why: Ward-Beck-Audio-Tap#84.
#[test]
fn a_choice_of_modules_starts_only_those() {
    let _one = one_tap();
    let (_tap, port) = start_chosen("ROUTER");
    let expected: Vec<String> = ["computer", "diagnostics", "engine", "is07", "patchbay", "router", "setup", "siteupdate", "statebase"].iter().map(|name| name.to_string()).collect();
    let up = wait(60, || {
        let up: Vec<String> = process_ids(&processes(port)).keys().filter(|name| *name != "supervisor").cloned().collect();
        (up.len() >= expected.len()).then_some(up)
    });
    assert_eq!(up, Some(expected.clone()));
    let listed = processes(port)["racks"].as_array().map(|racks| racks.len());
    assert_eq!(listed, Some(expected.len()), "a row for each process, none for a module left out");
    let version: serde_json::Value = wait(30, || get(port, "/api/version").filter(|(status, _)| *status == 200)).and_then(|(_, body)| serde_json::from_str(&body).ok()).unwrap_or_default();
    let hidden = version["modules"]["hidden_views"].as_array().cloned().unwrap_or_default();
    assert!(hidden.iter().any(|view| view == "coms") && !hidden.iter().any(|view| view == "routing"), "{version}");
    assert!(wait(30, || get(port, "/api/router").filter(|(status, _)| *status == 200)).is_some(), "the router answers");
    assert_eq!(get(port, "/api/coms").map(|(status, _)| status), Some(404), "no route of a module left out");
    for path in SUPPORT_PATHS {
        assert!(wait(30, || get(port, path).filter(|(status, _)| *status == 200)).is_some(), "{path} answers in a Tap of one module");
    }
}

/// The routes that a person who helps with a Tap reads: every choice keeps them.
const SUPPORT_PATHS: [&str; 6] = ["/api/profile", "/api/diagnostics", "/api/sound", "/api/settings", "/api/computer", "/api/site/update"];

/// A Tap that runs as one process (macOS and Windows run so) follows the choice too: it has the routes of the chosen
/// module and of the core, and none of a module left out. Why: Ward-Beck-Audio-Tap#84.
#[test]
fn a_choice_of_modules_in_one_process() {
    let _one = one_tap();
    std::env::set_var("WBS_MODULES", "router");
    let (_tap, port) = start_from(None, false, "one", 0);
    std::env::remove_var("WBS_MODULES");
    for path in SUPPORT_PATHS.iter().chain(&["/api/router"]) {
        assert!(wait(60, || get(port, path).filter(|(status, _)| *status == 200)).is_some(), "{path} answers");
    }
    assert_eq!(get(port, "/api/coms").map(|(status, _)| status), Some(404), "no route of a module left out");
}

/// Starts the Tap like `start`, from a copy of the binary in the scratch folder when `copy` (the rolling upgrade
/// test swaps that file). Why: the test must never replace the built binary itself. `eager`: the lazy processes start at
/// boot too (WBS_LAZY_RACKS=0), so that a roll replaces every process of the plan. `processes`: "racks" or "one".
/// `is12`: the port of the IS-12 node (0: the default one).
fn start_from(copy: Option<&str>, eager: bool, processes: &str, is12: u16) -> (Tap, u16) {
    let port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    assert_ne!(port, 8467);
    let folder = std::env::temp_dir().join(format!("wbs-racks-test-{}-{port}", std::process::id()));
    for subfolder in ["shm", "log", "carts", "config", "data", "state"] {
        std::fs::create_dir_all(folder.join(subfolder)).unwrap();
    }
    // An install choice that is in tap.json at the start, as the installer leaves it (`start_saved`).
    if let Some(saved) = SAVED_CHOICE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take() {
        std::fs::write(folder.join("config/tap.json"), saved).unwrap();
    }
    use std::os::unix::process::CommandExt;
    let binary = match copy {
        Some(name) => {
            std::fs::create_dir_all(folder.join("bin")).unwrap();
            let binary_copy = folder.join("bin").join(name);
            std::fs::copy(env!("CARGO_BIN_EXE_ward-beck-audio-tap"), &binary_copy).unwrap();
            binary_copy
        }
        None => PathBuf::from(env!("CARGO_BIN_EXE_ward-beck-audio-tap")),
    };
    let mut tap_command = Command::new(&binary);
    if is12 != 0 {
        tap_command.env("WBS_IS12_PORT", is12.to_string());
    }
    // Every control protocol on a free port of its own: on the live ports (ST 2138 :9015, OSC (Open Sound Control)
    // :9017, RPC (Remote Procedure Call) :9016, Ember+ :9000…) the test Tap took them from the live Tap, whose faces then
    // said PORT TAKEN (2026-12-18). The list is host/tests/test-tap-ports.txt, shared by every test that starts a Tap
    // (Tap #69).
    let free = || std::net::TcpListener::bind(("0.0.0.0", 0)).unwrap().local_addr().unwrap().port().to_string();
    for variable_name in include_str!("test-tap-ports.txt").lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        if variable_name != "WBS_IS12_PORT" || is12 == 0 {
            tap_command.env(variable_name, free());
        }
    }
    let child = tap_command
        .arg("--headless")
        .env("WBS_PROCESSES", processes)
        .env("WBS_PORT", port.to_string())
        .env("WBS_SHM_BASE", folder.join("shm"))
        .env("WBS_LOG_FILE", folder.join("log/tap.log"))
        .env("WBS_CARTS_DIR", folder.join("carts"))
        .env("WBS_CONFIG", folder.join("config/tap.json"))
        .env("XDG_CONFIG_HOME", folder.join("config"))
        .env("XDG_DATA_HOME", folder.join("data"))
        .env("XDG_STATE_HOME", folder.join("state"))
        .env("WBS_DRY_RUN", "1")
        .env("WBS_PROFILE", "full")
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
    (Tap { child, folder }, port)
}

/// The tap.json that the next `start_from` writes. Why: the choice must be in the file, not in WBS_MODULES, to be
/// changed by POST /api/modules.
static SAVED_CHOICE: std::sync::Mutex<Option<&'static str>> = std::sync::Mutex::new(None);

/// A choice changed while the Tap runs starts the module that was added and stops the one taken away; the modules that
/// stay keep their process. Why: Ward-Beck-Audio-Tap#84.
#[test]
fn a_changed_choice_starts_and_stops_only_what_changed() {
    let _one = one_tap();
    *SAVED_CHOICE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(r#"{"modules":["router"]}"#);
    let (_tap, port) = start();
    let up_with = |names: &[&str]| {
        let expected: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        wait(90, || {
            let up = process_ids(&processes(port));
            let listed: Vec<&String> = up.keys().filter(|name| *name != "supervisor").collect();
            listed.iter().copied().eq(expected.iter()).then_some(up)
        })
    };
    // POST until the Tap takes it: it refuses while processes still start.
    let choose = |names: &str| {
        let body = format!(r#"{{"modules":[{names}]}}"#);
        wait(90, || post_body(port, "/api/modules", &body).filter(|(status, _)| *status != 409))
    };
    let before = up_with(&["computer", "diagnostics", "engine", "is07", "patchbay", "router", "setup", "siteupdate", "statebase"]).expect("the router alone");
    assert_eq!(choose(r#""nothing""#).map(|(status, _)| status), Some(400), "a wrong name changes nothing");

    assert_eq!(choose(r#""router","paging""#).map(|(status, _)| status), Some(200));
    let added = up_with(&["computer", "diagnostics", "engine", "is07", "paging", "patchbay", "router", "setup", "siteupdate", "statebase"]).expect("paging was added");
    for name in ["engine", "is07", "router"] {
        assert_eq!(added.get(name), before.get(name), "{name} runs on");
    }
    for name in ["patchbay", "statebase"] {
        assert_ne!(added.get(name), before.get(name), "{name} reads the new choice");
    }
    assert!(wait(30, || get(port, "/api/version").filter(|(_, body)| body.contains("paging"))).is_some(), "/api/version says the new choice");

    assert_eq!(choose(r#""router""#).map(|(status, _)| status), Some(200));
    let removed = up_with(&["computer", "diagnostics", "engine", "is07", "patchbay", "router", "setup", "siteupdate", "statebase"]).expect("paging was taken away");
    assert_eq!(removed.get("router"), before.get("router"), "the router ran on through both changes");
    let paging = added["paging"];
    assert!(wait(20, || (!alive(paging)).then_some(())).is_some(), "the process taken away is gone");
    let answer: serde_json::Value = get(port, "/api/modules").and_then(|(_, body)| serde_json::from_str(&body).ok()).unwrap_or_default();
    assert_eq!(answer["asked"], serde_json::json!(["router"]), "{answer}");
}

/// Gives the process names of the plan (host/racks.toml): each `<name> = [...]` and each worker `<name>-1 … N`.
/// Why: the test checks that every process of the plan runs, without the host's own code.
fn plan_names() -> Vec<String> {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/racks.toml")).unwrap();
    let mut out = Vec::new();
    for line in text.lines().map(|line| line.split('#').next().unwrap_or("").trim()) {
        let Some((key, value)) = line.split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim());
        // `stop_first = [...]` names processes for the rolling upgrade, `lazy = [...]` the ones that start on want;
        // neither is a process.
        if value.starts_with('[') && key != "stop_first" && key != "lazy" {
            out.push(key.to_string());
        } else if value.starts_with('{') {
            let worker_count: u32 = value
                .split("count")
                .nth(1)
                .and_then(|after_count| after_count.trim_start_matches([' ', '=']).split(|character: char| !character.is_ascii_digit()).next())
                .and_then(|digits| digits.parse().ok())
                .unwrap_or(1);
            out.extend((1..=worker_count).map(|worker_number| format!("{key}-{worker_number}")));
        }
    }
    out
}

/// Gives the comm a process must carry: `ward-beck-<name>` when it fits 15 bytes, else `wb-<name>` (cut).
/// Why: the same rule as host/src/racks/plan.rs command_name, checked from outside.
fn comm_for(name: &str) -> String {
    let long = format!("ward-beck-{name}");
    if long.len() <= 15 {
        return long;
    }
    format!("wb-{name}").chars().take(15).collect()
}

/// Gives the comm of `process_id`. Why: ps and top show it.
fn comm(process_id: i32) -> String {
    std::fs::read_to_string(format!("/proc/{process_id}/comm")).map(|comm_text| comm_text.trim_end().to_string()).unwrap_or_default()
}

/// Gives the file name that `process_id` runs (the Name column of a system monitor). Why: it must be `ward-beck-<name>`.
fn executable_name(process_id: i32) -> String {
    std::fs::read_link(format!("/proc/{process_id}/exe"))
        .ok()
        .and_then(|link_target| link_target.file_name().map(|file_name| file_name.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

#[test]
fn every_process_named_restart_alone_and_stop() {
    let _one = one_tap();
    let (mut tap, port) = start();
    let supervisor_process_id = tap.child.id() as i32;
    let names = plan_names();
    assert!(names.len() >= 60, "the plan has {} processes", names.len());
    // The intercom endpoints are lazy (racks.toml `lazy`, #38): no process until COMS wants one.
    let lazy = |name: &str| ["turret-", "panel-", "line-", "cc-"].iter().any(|prefix| name.starts_with(prefix));

    // Every process of the plan is up, each in its own process, but the lazy ones: asleep, with no process.
    let processes_reply = wait(240, || {
        let processes_reply = processes(port);
        let racks = processes_reply["racks"].as_array()?;
        (racks.len() == names.len() && racks.iter().all(|rack_entry| rack_entry["up"] == !lazy(rack_entry["name"].as_str().unwrap_or("")))).then_some(processes_reply)
    })
    .unwrap_or_else(|| panic!("all {} processes up (the lazy ones asleep) in 240 s: {}", names.len(), processes(port)));
    assert_eq!(processes_reply["mode"], "racks");
    let up = process_ids(&processes_reply);
    for name in &names {
        assert_eq!(up.contains_key(name), !lazy(name), "process {name} is up (a lazy one asleep)");
    }
    for rack_entry in processes_reply["racks"].as_array().unwrap().iter().filter(|rack_entry| lazy(rack_entry["name"].as_str().unwrap_or(""))) {
        assert_eq!(rack_entry["asleep"], true, "{} is asleep", rack_entry["name"]);
        assert!(rack_entry["pid"].is_null());
    }

    // Each plugin process has the plugins of all others, so it reads the supervisor's table no more, though the lazy
    // workers sleep: only the master goes on (#38; a process read it every 2 seconds for ever, half of an idle Tap).
    let syncing = || -> Vec<String> {
        let tasks = |process_id: i32| std::fs::read_dir(format!("/proc/{process_id}/task")).into_iter().flatten().flatten();
        let reads = |process_id: i32| {
            tasks(process_id).any(|task| std::fs::read_to_string(task.path().join("comm")).is_ok_and(|comm_text| comm_text.trim_end() == "racks-sync"))
        };
        up.iter().filter(|(_, process_id)| reads(**process_id)).map(|(name, _)| name.clone()).collect()
    };
    assert!(wait(30, || (syncing() == ["statebase"]).then_some(())).is_some(), "only the master still reads the table: {:?}", syncing());

    // A receiver for turret 3: COMS wants its endpoint, and only that one starts.
    let set = post_body(port, "/api/coms", r#"{"rx": {"stn3": "wbs-flow-ref-tone"}}"#).map(|reply| reply.0);
    assert_eq!(set, Some(200), "POST /api/coms gives turret 3 its receiver");
    let processes_reply = wait(60, || {
        let processes_reply = processes(port);
        process_id_of(&processes_reply, "turret-3").map(|_| processes_reply)
    })
    .unwrap_or_else(|| panic!("turret-3 starts on its want: {}", processes(port)));
    let up = process_ids(&processes_reply);
    assert!(!up.contains_key("turret-4") && !up.contains_key("panel-3"), "only the wanted endpoint starts: {up:?}");
    let mut distinct: Vec<i32> = up.values().copied().collect();
    distinct.sort();
    distinct.dedup();
    assert_eq!(distinct.len(), up.len(), "one pid for each process: {up:?}");
    assert!(!distinct.contains(&supervisor_process_id));

    // The names: the file ward-beck-<name> (a hard link to the binary), the first argument the same, comm
    // ward-beck-<name> or wb-<name>. The supervisor runs from ward-beck-supervisor.
    for (name, process_id) in &up {
        assert_eq!(executable_name(*process_id), format!("ward-beck-{name}"), "file of {name}");
        assert_eq!(first_argument(*process_id), format!("ward-beck-{name}"), "argv[0] of {name}");
        assert_eq!(comm(*process_id), comm_for(name), "comm of {name}");
    }
    assert_eq!(executable_name(supervisor_process_id), "ward-beck-supervisor", "the supervisor's file");
    assert_eq!(comm(supervisor_process_id), "wb-supervisor", "the supervisor's comm");

    // GET /api/ports joins the sockets of every process (Ward-Beck-Audio-Tap#114).
    let ports_reply = helpers::ports_with_every_answer(|| get(port, "/api/ports").map(|(_, body)| body));
    helpers::each_process_listed(&ports_reply, port, &processes(port));

    // No process identifier slots: the 444nnn slots are the Tap's on the house port 8467, and this test Tap is on a
    // port of its own (plan::aims_process_ids), so the kernel picks its process identifiers and every process still runs. Why:
    // a second Tap that aimed took the live Tap's slots (Ward-Beck-Audio-Tap#65). plan.rs tests the slot numbers
    // themselves.
    for rack_entry in processes_reply["racks"].as_array().unwrap() {
        assert!(rack_entry["pid_slot"].is_null(), "no PID slot for {} in a test Tap: {}", rack_entry["name"], rack_entry["pid_slot"]);
        assert_eq!(rack_entry["exe"], format!("ward-beck-{}", rack_entry["name"].as_str().unwrap()));
    }
    assert!(processes_reply["supervisor"]["pid_slot"].is_null(), "no PID slot for the test Tap's supervisor");

    // APIs of different processes answer through the supervisor's port.
    for path in ["/api/faders", "/api/statebase", "/api/router", "/api/carts", "/api/timer", "/api/computer", "/api/coms", "/api/is07", "/api/snmp"] {
        let answered = wait(30, || get(port, path).filter(|reply| reply.0 == 200));
        assert!(answered.is_some(), "GET {path} through the supervisor");
    }
    // The master holds the parameters of the other processes (faders, carts …).
    let parameters = wait(30, || {
        let (_, body) = get(port, "/api/params?limit=1")?;
        let reply: serde_json::Value = serde_json::from_str(&body).ok()?;
        let modules = reply["modules"].as_array()?;
        (modules.iter().any(|module| module == "faders") && modules.iter().any(|module| module == "carts")).then_some(reply)
    });
    assert!(parameters.is_some(), "the master's registry lists the parameters of other processes");
    // The turrets' endpoints report to COMS (their own processes): each turret's receive flow is listed.
    assert!(wait(30, || get(port, "/api/coms").filter(|reply| reply.0 == 200 && reply.1.contains("\"stn\""))).is_some(), "COMS answers with its turrets");

    // Kill one turret: only it starts again; every other process keeps its process identifier and the APIs keep
    // answering.
    let before = process_ids(&processes(port));
    let old = before["turret-3"];
    // SAFETY: kill of a child of our test Tap.
    unsafe {
        libc::kill(old, 9);
    }
    assert_eq!(get(port, "/api/coms").map(|reply| reply.0), Some(200), "COMS serves while turret 3 restarts");
    assert_eq!(get(port, "/api/statebase").map(|reply| reply.0), Some(200), "the master serves while turret 3 restarts");
    let back = wait(60, || {
        let processes_reply = processes(port);
        let rack_entry = processes_reply["racks"].as_array()?.iter().find(|rack_entry| rack_entry["name"] == "turret-3")?.clone();
        (rack_entry["up"] == true && rack_entry["pid"].as_i64()? as i32 != old && rack_entry["restarts"].as_u64()? >= 1).then_some((rack_entry, processes_reply))
    });
    let (back, processes_reply) = back.expect("turret-3 started again");
    assert_eq!(back["last_exit"], "signal 9");
    let after = process_ids(&processes_reply);
    for (name, process_id) in &before {
        if name != "turret-3" {
            assert_eq!(after.get(name), Some(process_id), "{name} kept its pid while turret-3 restarted");
            let rack_entry = processes_reply["racks"].as_array().unwrap().iter().find(|rack_entry| rack_entry["name"] == name.as_str()).unwrap();
            assert_eq!(rack_entry["restarts"], 0, "{name} did not restart");
        }
    }
    for path in ["/api/router", "/api/statebase", "/api/carts", "/api/coms"] {
        assert_eq!(get(port, path).map(|reply| reply.0), Some(200), "{path} after the restart");
    }

    // Its receiver is taken away: turret-3 goes back to sleep, and only it; a new receiver starts it again (#38).
    let route_turret_3 = |flow: &str| post_body(port, "/api/coms", &format!("{{\"rx\": {{\"stn3\": \"{flow}\"}}}}")).map(|reply| reply.0);
    let turret3 = |processes_reply: &serde_json::Value| {
        processes_reply["racks"]
            .as_array()
            .and_then(|rack_list| rack_list.iter().find(|rack_entry| rack_entry["name"] == "turret-3").cloned())
            .unwrap_or_default()
    };
    assert_eq!(route_turret_3(""), Some(200));
    let slept = wait(60, || Some(processes(port)).filter(|processes_reply| turret3(processes_reply)["asleep"] == true)).expect("turret-3 sleeps once it is unrouted");
    for (name, process_id) in &after {
        if name != "turret-3" {
            assert_eq!(process_ids(&slept).get(name), Some(process_id), "{name} runs on while turret-3 sleeps");
        }
    }
    assert_eq!(route_turret_3("wbs-flow-ref-tone"), Some(200));
    assert!(wait(60, || (turret3(&processes(port))["up"] == true).then_some(())).is_some(), "turret-3 wakes on its next want");

    (0..3).for_each(|_| { assert_eq!(get(port, "/api/bcp008").map(|reply| reply.0), Some(200)); std::thread::sleep(std::time::Duration::from_secs(2)) }); // NMOS (Networked Media Open Specifications) BCP-008 reads every head while asked: it must start no place (#38).
    // Nothing is routed to a place and nothing reads one: none of them runs (#38).
    let log = std::fs::read_to_string(tap.folder.join("log/tap.log")).unwrap_or_default();
    let ran: Vec<&str> = log.lines().filter(|line| line.contains("in use, its worker starts")).collect();
    assert!(ran.is_empty(), "no place is in use: {ran:?}");

    // Kill a plugin process (faders): it starts again and answers.
    let old = process_id_of(&processes(port), "faders").expect("faders");
    // SAFETY: kill of a child of our test Tap.
    unsafe {
        libc::kill(old, 9);
    }
    let back = wait(60, || {
        let processes_reply = processes(port);
        let new = process_id_of(&processes_reply, "faders")?;
        (new != old && get(port, "/api/faders")?.0 == 200).then_some(())
    });
    assert!(back.is_some(), "faders started again and answers");

    // Stop the supervisor: it stops every process, and no child stays.
    let now: Vec<i32> = processes(port)["racks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|rack_entry| rack_entry["pid"].as_i64().map(|process_id| process_id as i32))
        .collect();
    // SAFETY: SIGTERM (the terminate signal) to our own child.
    unsafe {
        libc::kill(supervisor_process_id, 15);
    }
    let exited = wait(30, || tap.child.try_wait().ok().flatten());
    assert!(exited.is_some(), "the supervisor exits after SIGTERM");
    assert!(wait(15, || now.iter().all(|process_id| !alive(*process_id)).then_some(())).is_some(), "no process left: {now:?}");
}

/// Fails with the first objects that only one of two lists has. Why: a list has 11,000 objects.
fn same(first: &std::collections::BTreeSet<String>, second: &std::collections::BTreeSet<String>, what: &str) {
    let only = |left: &std::collections::BTreeSet<String>, right| left.difference(right).take(20).cloned().collect::<Vec<_>>();
    assert!(
        first == second,
        "{what}: {} and {} objects; only the first: {:#?}; only the second: {:#?}",
        first.len(),
        second.len(),
        only(first, second),
        only(second, first)
    );
}

/// Opens the IS-12 device `module` of the test Tap. Why: the test reads and sets its objects as a controller does.
fn is12(port: u16, module: &str) -> tungstenite::WebSocket<TcpStream> {
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    tungstenite::client(format!("ws://127.0.0.1:{port}/x-nmos/ncp/v1.0/{module}"), stream).unwrap_or_else(|error| panic!("IS-12 session on {module}: {error}")).0
}

/// Sends one IS-12 command and gives its result. Why: Get is the method 1m1, Set 1m2 (MS-05-02).
fn command(socket: &mut tungstenite::WebSocket<TcpStream>, object_id: u64, method: u32, arguments: serde_json::Value) -> serde_json::Value {
    let request = serde_json::json!({"messageType": 0, "commands": [{"handle": 1, "oid": object_id, "methodId": {"level": 1, "index": method}, "arguments": arguments}]});
    socket.send(tungstenite::Message::text(request.to_string())).unwrap();
    loop {
        if let tungstenite::Message::Text(text) = socket.read().unwrap() {
            let reply: serde_json::Value = serde_json::from_str(text.as_str()).unwrap();
            if reply["messageType"] == 1 {
                return reply["responses"][0]["result"].clone();
            }
        }
    }
}

/// Gives the IS-12 devices that GET /api/is12 lists. Why: the test waits for them.
fn is12_devices(port: u16) -> Vec<serde_json::Value> {
    let reply: serde_json::Value = get(port, "/api/is12").and_then(|(_, body)| serde_json::from_str(&body).ok()).unwrap_or_default();
    reply["transmit"]["devices"].as_array().cloned().unwrap_or_default()
}

/// Gives every object of every IS-12 device of the Tap on `port`: "<module> <uuid> <oid> <role>" (not the BCP-008
/// (Best Current Practice) monitors, which come and go with the streams: they are in blocks of their own), once the
/// list of devices stands still for 30 seconds and then the list of objects for 60 seconds. Why: the handles must be
/// the same too, and the parameters come after the devices: the states of the inputs are found every 10 seconds, and
/// those of the AES67 flows came 40 seconds after the others in a Tap of one process.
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
    let (mut objects, mut unchanged_since) = (is12_objects_now(&list, node), Instant::now());
    wait(420, || {
        std::thread::sleep(Duration::from_secs(5));
        let now = is12_objects_now(&list, node);
        if now != objects {
            (objects, unchanged_since) = (now, Instant::now());
        }
        (unchanged_since.elapsed() > Duration::from_secs(60)).then_some(())
    })
    .expect("the IS-12 object list stands still");
    objects
}

/// Gives the objects that the devices of `list` hold at this moment. Why: the list is read until it stands still.
fn is12_objects_now(list: &[serde_json::Value], node: u16) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    for device in list {
        let module = device["module"].as_str().unwrap();
        let members = command(&mut is12(node, module), 1, 1, serde_json::json!({"id": {"level": 2, "index": 2}}));
        for member in members["value"].as_array().unwrap_or_else(|| panic!("the members of {module}: {members}")) {
            if member["classId"] == serde_json::json!([1, 1]) {
                continue;
            }
            out.insert(format!("{module} {} {} {}", device["uuid"].as_str().unwrap(), member["oid"], member["role"].as_str().unwrap()));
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
    let faders = || is12_devices(port).iter().any(|device| device["module"] == "faders").then_some(());
    assert!(
        wait(240, faders).is_some(),
        "the split Tap lists the faders: {:?}",
        is12_devices(port).iter().map(|device| device["module"].clone()).collect::<Vec<_>>()
    );
    // Every process that runs must have reported first: on a busy machine the last one comes minutes after the first.
    let all_up = || {
        let processes_reply = processes(port);
        processes_reply["racks"].as_array()?.iter().all(|rack_entry| rack_entry["up"] == true || rack_entry["asleep"] == true).then_some(())
    };
    assert!(wait(240, all_up).is_some(), "all processes up or asleep: {}", processes(port));
    let split = is12_objects(port, node);

    // Set and Get of a parameter of another process.
    assert_eq!(post_body(port, "/api/is12", r#"{"control": true}"#).map(|reply| reply.0), Some(200));
    let pan = split.iter().find(|object| object.starts_with("faders ") && object.ends_with(" faders-1-pan")).expect("the pan of fader 1");
    let object_id: u64 = pan.split(' ').nth(2).unwrap().parse().unwrap();
    let mut socket = is12(node, "faders");
    let value = serde_json::json!({"level": 3, "index": 3});
    let set = command(&mut socket, object_id, 2, serde_json::json!({"id": value, "value": 0.5}));
    assert_eq!(set["status"], 200, "{set}");
    let faders: serde_json::Value = serde_json::from_str(&get(port, "/api/faders").unwrap().1).unwrap();
    assert_eq!(faders["channels"][0]["pan"], 0.5, "the faders' own process has the new value");
    assert!(
        wait(10, || (command(&mut socket, object_id, 1, serde_json::json!({"id": value}))["value"] == 0.5).then_some(())).is_some(),
        "Get gives it"
    );

    // The faders' process starts again: the device and its handles stay.
    let old = process_id_of(&processes(port), "faders").expect("faders");
    // SAFETY: kill of a child of our test Tap.
    unsafe {
        libc::kill(old, 9);
    }
    assert!(wait(60, || process_id_of(&processes(port), "faders").filter(|process_id| *process_id != old)).is_some(), "faders started again");
    same(&split, &is12_objects(port, node), "before and after the restart of one process");
    drop(socket);
    drop(tap);

    let node = free();
    let (_tap, port) = start_from(None, false, "one", node);
    assert!(wait(120, || get(port, "/api/is12").filter(|reply| reply.0 == 200)).is_some(), "the Tap in one process answers");
    let one = is12_objects(port, node);
    assert!(split.len() > 5000, "{} objects", split.len());
    // The copies of the bucket modules (M466.34 …) are declared when COMS and the faders make them, in an order that
    // differs from start to start in both modes: their objects are compared without the handle. The same holds for the
    // meters of the inputs (`inputs-…`): they are declared in the order in which the flows that a device reads appear.
    let names = |list: &std::collections::BTreeSet<String>| -> std::collections::BTreeSet<String> {
        list.iter()
            .map(|object| {
                if object.starts_with("racks ") || object.contains(" inputs-") {
                    object.split(' ').enumerate().filter(|(word_index, _)| *word_index != 2).map(|(_, word)| word).collect::<Vec<_>>().join(" ")
                } else {
                    object.clone()
                }
            })
            .collect()
    };
    same(&names(&split), &names(&one), "split and in one process");
}

/// Gives the first argument of the command line of `process_id`. Why: ps shows it (`ward-beck-<name>`).
fn first_argument(process_id: i32) -> String {
    std::fs::read(format!("/proc/{process_id}/cmdline"))
        .map(|command_line| String::from_utf8_lossy(command_line.split(|byte| *byte == 0).next().unwrap_or(&[])).into_owned())
        .unwrap_or_default()
}

/// Sends one POST with an empty JSON body and gives (status, body). Why: the upgrade is a POST.
fn post(port: u16, path: &str) -> Option<(u16, String)> {
    post_body(port, path, "{}")
}

/// Sends one POST with the JSON `body` and gives (status, body). Why: the lazy test gives a turret its receiver.
fn post_body(port: u16, path: &str, body: &str) -> Option<(u16, String)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(30))).ok()?;
    write!(stream, "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).ok()?;
    let mut response_bytes = Vec::new();
    stream.read_to_end(&mut response_bytes).ok()?;
    let text = String::from_utf8_lossy(&response_bytes).into_owned();
    let status = text.split_whitespace().nth(1)?.parse().ok()?;
    Some((status, text.split_once("\r\n\r\n").map(|(_, reply_body)| reply_body.to_string()).unwrap_or_default()))
}

/// Gives the inode of the file that `process_id` runs. Why: the new binary is a new file.
fn executable_inode(process_id: i32) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(format!("/proc/{process_id}/exe")).map(|metadata| metadata.ino()).unwrap_or(0)
}

/// The rolling upgrade (user, 2026-12-13: "when the installation of the new tap happens, each process should be
/// replaced one at a time"): a new binary file under a running split Tap; POST /api/processes/upgrade; each process is
/// replaced, one after the other (no two steps at once), the supervisor last and in place (same process identifier,
/// new file), and the port answers every request throughout.
#[test]
fn rolling_upgrade_one_at_a_time() {
    let _one = one_tap();
    let (tap, port) = start_from(Some("ward-beck-audio-tap"), true, "racks", 0);
    let supervisor_process_id = tap.child.id() as i32;
    let names = plan_names();
    let processes_reply = wait(240, || {
        let processes_reply = processes(port);
        let racks = processes_reply["racks"].as_array()?;
        (racks.len() == names.len() && racks.iter().all(|rack_entry| rack_entry["up"] == true)).then_some(processes_reply)
    })
    .unwrap_or_else(|| panic!("all processes up: {}", processes(port)));
    let before = process_ids(&processes_reply);

    // The install: a new file takes the binary's name in one rename (install.sh does the same).
    use std::os::unix::fs::MetadataExt;
    let binary = tap.folder.join("bin/ward-beck-audio-tap");
    let fresh = tap.folder.join("bin/ward-beck-audio-tap.new");
    std::fs::copy(&binary, &fresh).unwrap();
    std::fs::rename(&fresh, &binary).unwrap();
    let new_inode = std::fs::metadata(&binary).unwrap().ino();
    assert_ne!(executable_inode(supervisor_process_id), new_inode);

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
                        other => failed.push(format!("{path}: {:?}", other.map(|outcome| outcome.0))),
                    }
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            (asked, failed)
        })
    };

    let upgrade_reply = post(port, "/api/processes/upgrade").expect("POST /api/processes/upgrade answers");
    assert_eq!(upgrade_reply.0, 200, "{}", upgrade_reply.1);
    // The watch of the binary may have started it a moment before: either way a roll runs.
    let done = wait(900, || {
        let processes_reply = processes(port);
        let state = processes_reply["roll"]["state"].as_str()?.to_string();
        assert!(!state.starts_with("failed"), "the roll failed: {}", processes_reply["roll"]);
        state.starts_with("done").then_some(processes_reply)
    })
    .unwrap_or_else(|| panic!("the roll ends in 15 min: {}", processes(port)["roll"]));
    stop.store(true, std::sync::atomic::Ordering::Release);
    let (asked, failed) = poller.join().unwrap();
    if !failed.is_empty() {
        // Why: the folder goes with the test; the roll's last lines say what the supervisor did at that moment.
        let log = std::fs::read_to_string(tap.folder.join("log/tap.log")).unwrap_or_default();
        let lines: Vec<&str> = log.lines().filter(|line| ["[roll]", "[http]", "[processes]"].iter().any(|marker| line.contains(marker))).collect();
        eprintln!("{}", lines[lines.len().saturating_sub(40)..].join("\n"));
    }
    assert!(failed.is_empty(), "the port answered every request during the roll: {} of {asked} failed: {failed:?}", failed.len());
    let step_count = done["roll"]["steps"].as_array().map(Vec::len).unwrap_or(0);
    let took = done["roll"]["steps"]
        .as_array()
        .and_then(|step_list| Some(step_list.last()?["end"].as_f64()? - step_list.first()?["start"].as_f64()?))
        .unwrap_or(0.0);
    eprintln!("roll: {step_count} steps in {took:.1} s, {asked} requests during the roll, none failed");

    // Every process has a new process identifier and runs the new file; the supervisor kept its process identifier and
    // runs the new file too. The new supervisor reads each process's catalogue again after it took them over: wait for
    // the whole list.
    let done = wait(30, || {
        let processes_reply = processes(port);
        let racks = processes_reply["racks"].as_array()?;
        racks.iter().all(|rack_entry| rack_entry["up"] == true && rack_entry["binary"].as_u64() == Some(new_inode)).then_some(processes_reply)
    })
    .unwrap_or_else(|| panic!("all processes up after the roll: {}", processes(port)));
    let after = process_ids(&done);
    assert_eq!(after.len(), names.len(), "all processes up after the roll");
    for (name, process_id) in &after {
        assert_ne!(before.get(name), Some(process_id), "{name} was replaced");
        assert_eq!(executable_inode(*process_id), new_inode, "{name} runs the new binary");
        assert_eq!(executable_name(*process_id), format!("ward-beck-{name}"), "{name} keeps its name");
    }
    // The new process takes the flows from the old one beside it: within one Tap no writer is refused (#64).
    let log = std::fs::read_to_string(tap.folder.join("log/tap.log")).unwrap_or_default();
    let refused: Vec<&str> = log.lines().filter(|line| line.contains(": refused, the process")).take(5).collect();
    assert!(refused.is_empty(), "no flow was refused in the roll: {refused:?}");
    assert!(alive(supervisor_process_id), "the supervisor kept its PID");
    assert_eq!(executable_inode(supervisor_process_id), new_inode, "the supervisor runs the new binary");
    assert_eq!(executable_name(supervisor_process_id), "ward-beck-supervisor");
    for (name, process_id) in &before {
        assert!(!alive(*process_id), "the old {name} stopped");
    }
    // One at a time: the plan backwards (leaves first, the engine last), each step after the one before.
    let steps = done["roll"]["steps"].as_array().cloned().unwrap_or_default();
    assert_eq!(steps.len(), names.len(), "one step for each process");
    let order: Vec<String> = steps.iter().map(|step| step["name"].as_str().unwrap_or("").to_string()).collect();
    let mut want = names.clone();
    want.reverse();
    assert_eq!(order, want, "the order: the plan backwards");
    let mut end = 0.0;
    for step in &steps {
        assert_eq!(step["ok"], true, "{step}");
        let (step_start, step_end) = (step["start"].as_f64().unwrap(), step["end"].as_f64().unwrap());
        assert!(step_start + 0.001 >= end, "step {} started before the one before ended", step["name"]);
        end = step_end;
    }
    // Every process runs the new binary. (The next generation of process identifier slots, 444200 + slot, is the house
    // Tap's only: this test Tap has none, plan::aims_process_ids; plan.rs tests process_id_for.)
    for rack_entry in done["racks"].as_array().unwrap() {
        assert!(rack_entry["pid_slot"].is_null(), "no PID slot for {} in a test Tap", rack_entry["name"]);
        assert_eq!(rack_entry["binary"].as_u64(), Some(new_inode), "{} reports the new binary", rack_entry["name"]);
    }
    assert_eq!(done["roll"]["gen"], 1);
    for path in ["/api/faders", "/api/router", "/api/carts", "/api/coms", "/api/statebase"] {
        let got = get(port, path).map(|reply| reply.0);
        if got != Some(200) {
            // Why: the folder goes with the test; the last lines say which process did not answer, and why.
            let log = std::fs::read_to_string(tap.folder.join("log/tap.log")).unwrap_or_default();
            let lines: Vec<&str> = log.lines().filter(|line| ["[roll]", "[http]", "[processes]", "WARN", "ERROR"].iter().any(|marker| line.contains(marker))).collect();
            eprintln!("{}\n{}", lines[lines.len().saturating_sub(40)..].join("\n"), processes(port));
        }
        assert_eq!(got, Some(200), "{path} after the roll");
    }
}
