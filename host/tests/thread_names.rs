// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Every thread of the Tap has a name: a running Tap (dry run) has at most 2 threads that carry the process name
//! (`ward-beck-audio`, the main thread and one spare), in one process and in each process of the split mode (there the
//! process name is `ward-beck-<name>` or `wb-<name>`, the first argument and the file `ward-beck-<name>`: checked too).
//!
//! Why: the CM444 COMPUTER SPREAD (Computer.WBSps.ca) groups the threads by name. A thread started with
//! `std::thread::spawn` from the main thread gets the process name, and its load cannot be billed to its module
//! (Ward-Beck-Audio-Tap#29: 43 such threads on the live Tap). Use `wbs_common::spawn_named` or
//! `std::thread::Builder::new().name("<module>-<job>")`. The test Tap has its own port (never 8467), shared memory, log,
//! configuration and data folders, WBS_DRY_RUN=1 and WBS_AES67_TTL=0: the live Tap is not touched.

#![cfg(target_os = "linux")]

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The most threads that may carry the process name (the main thread and one spare). Why: the plan of #29.
const MAXIMUM_UNNAMED: usize = 2;

/// The name Linux gives the threads of the binary: its file name cut to 15 bytes. Why: /proc/<process identifier>/task/*/comm.
const PROCESS_NAME: &str = "ward-beck-audio";

/// Sends one GET to the test Tap and gives the body of a 200 answer. Why: the standard library only.
fn get(port: u16, path: &str) -> Option<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(30))).ok()?;
    write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").ok()?;
    let mut response_bytes = Vec::new();
    stream.read_to_end(&mut response_bytes).ok()?;
    let text = String::from_utf8_lossy(&response_bytes).into_owned();
    (text.split_whitespace().nth(1)? == "200").then(|| text.split_once("\r\n\r\n").map(|(_, body)| body.to_string()).unwrap_or_default())
}

/// Waits until `probe` gives Some, at most `seconds`. Why: the Tap starts its modules in the background.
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

/// Gives the identifiers of the threads of `process_id` that carry the name of their process. Why: such a thread cannot
/// be billed to its module.
fn unnamed_threads(process_id: i32) -> BTreeSet<String> {
    let name = comm(process_id);
    let Ok(task_folder) = std::fs::read_dir(format!("/proc/{process_id}/task")) else { return BTreeSet::new() };
    task_folder
        .flatten()
        .filter(|task| std::fs::read_to_string(task.path().join("comm")).is_ok_and(|comm_text| comm_text.trim_end() == name))
        .map(|task| task.file_name().to_string_lossy().into_owned())
        .collect()
}

/// Gives the threads that carry the name of their process now and still after `between`.
///
/// Why: a new thread has the name of the thread that started it until it runs and names itself. On a loaded computer
/// that takes a moment, so one look finds threads that are only starting.
fn stay_unnamed(process_id: i32, between: Duration) -> BTreeSet<String> {
    let first = unnamed_threads(process_id);
    if first.len() <= MAXIMUM_UNNAMED {
        return first;
    }
    std::thread::sleep(between);
    first.intersection(&unnamed_threads(process_id)).cloned().collect()
}

/// Gives the process name (comm) of `process_id`: `ward-beck-audio` for one process, `wb-supervisor` for the supervisor,
/// `ward-beck-<name>` or `wb-<name>` for a process of the split mode (racks::child::name_process). Why: a thread without a name carries the name of the thread that started it.
fn comm(process_id: i32) -> String {
    std::fs::read_to_string(format!("/proc/{process_id}/comm")).map(|comm_text| comm_text.trim_end().to_string()).unwrap_or_default()
}

/// Gives the first argument of the command line of `process_id`. Why: ps shows it (`ward-beck-<name>` for a process of
/// the split mode).
fn first_argument(process_id: i32) -> String {
    std::fs::read(format!("/proc/{process_id}/cmdline"))
        .map(|command_line| String::from_utf8_lossy(command_line.split(|byte| *byte == 0).next().unwrap_or(&[])).into_owned())
        .unwrap_or_default()
}

/// Gives the process identifiers of the children of `process_id`. Why: in racks mode each rack is a child of the
/// supervisor.
fn children(process_id: i32) -> Vec<i32> {
    let Ok(task_folder) = std::fs::read_dir(format!("/proc/{process_id}/task")) else { return Vec::new() };
    task_folder
        .flatten()
        .filter_map(|task| std::fs::read_to_string(task.path().join("children")).ok())
        .flat_map(|children_text| children_text.split_whitespace().filter_map(|child_word| child_word.parse().ok()).collect::<Vec<i32>>())
        .collect()
}

/// The test Tap: its process and scratch folder. The drop kills its whole process group and removes the folder.
/// Why: a failed assert must not leave a Tap running.
struct Tap {
    child: Child,
    folder: PathBuf,
    port: u16,
}

impl Drop for Tap {
    fn drop(&mut self) {
        // SAFETY: kill of our own process group (the Tap was started as its leader).
        unsafe {
            libc::kill(-(self.child.id() as i32), 9);
        }
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Starts the binary in the mode `processes` (one | racks) on a free port with scratch folders. In racks mode the lazy
/// processes (racks.toml `lazy`) start at boot too (WBS_LAZY_RACKS=0). Why: see the file comment; the threads and the
/// names of the 24 intercom endpoints are checked as those of every other process.
fn start(processes: &str) -> Tap {
    let port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    assert_ne!(port, 8467);
    let folder = std::env::temp_dir().join(format!("wbs-thread-names-{}-{port}", std::process::id()));
    for subfolder in ["shm", "log", "carts", "config", "data", "state"] {
        std::fs::create_dir_all(folder.join(subfolder)).unwrap();
    }
    use std::os::unix::process::CommandExt;
    let mut tap_command = Command::new(env!("CARGO_BIN_EXE_ward-beck-audio-tap"));
    // Every control port on a free port of its own (host/tests/test-tap-ports.txt): the live Tap keeps its own (Tap #69).
    for variable_name in include_str!("test-tap-ports.txt").lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        tap_command.env(variable_name, std::net::TcpListener::bind(("0.0.0.0", 0)).unwrap().local_addr().unwrap().port().to_string());
    }
    let child = tap_command
        .arg("--headless")
        .env("WBS_PROCESSES", processes)
        .env("WBS_LAZY_RACKS", "0")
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
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    Tap { child, folder, port }
}

/// Gives (name, process identifier when it is up, restarts) of each process of the plan, from GET /api/processes; empty when it does
/// not answer. Why: the test waits for the plan itself, not for a number that a change of racks.toml makes wrong.
fn plan(port: u16) -> Vec<(String, Option<i32>, u64)> {
    let reply: serde_json::Value = get(port, "/api/processes").and_then(|body| serde_json::from_str(&body).ok()).unwrap_or_default();
    let racks = reply["racks"].as_array().cloned().unwrap_or_default();
    racks
        .iter()
        .map(|rack_entry| {
            (
                rack_entry["name"].as_str().unwrap_or("").to_string(),
                rack_entry["pid"].as_i64().filter(|_| rack_entry["up"] == true).map(|process_id| process_id as i32),
                rack_entry["restarts"].as_u64().unwrap_or(0),
            )
        })
        .collect()
}

/// Waits until every process of the plan is up, at most 240 seconds, prints how many and how long, and gives their
/// number.
/// Why: a failure must name the processes that are missing (Ward-Beck-Audio-Tap#44: the log did not even give the count).
fn wait_for_plan(tap: &Tap) -> usize {
    let started = Instant::now();
    let up = wait(240, || Some(plan(tap.port)).filter(|plan_entries| !plan_entries.is_empty() && plan_entries.iter().all(|entry| entry.1.is_some())));
    let all = up.unwrap_or_else(|| {
        let plan_entries = plan(tap.port);
        let missing: Vec<_> = plan_entries.iter().filter(|entry| entry.1.is_none()).map(|entry| format!("{} ({} restarts)", entry.0, entry.2)).collect();
        panic!(
            "{} of {} processes are up after 240 s ({} children); not up: {missing:?}",
            plan_entries.len() - missing.len(),
            plan_entries.len(),
            children(tap.child.id() as i32).len()
        )
    });
    println!("{} processes up in {:.1} s", all.len(), started.elapsed().as_secs_f64());
    all.len()
}

/// Gives, for each process of the Tap, its process identifier and the count of its threads that stay named as the
/// process, when more than MAXIMUM_UNNAMED. Why: the message of a failure names the process and the count.
fn offenders(tap: &Tap) -> Vec<(i32, usize)> {
    let supervisor_process_id = tap.child.id() as i32;
    std::iter::once(supervisor_process_id)
        .chain(children(supervisor_process_id))
        .map(|process_id| (process_id, stay_unnamed(process_id, Duration::from_secs(5)).len()))
        .filter(|(_, unnamed_count)| *unnamed_count > MAXIMUM_UNNAMED)
        .collect()
}

/// Gives a line for each thread named as the process `process_id`: its identifier, state, processor time and start time
/// (both in clock ticks) and where it waits, now and again after 10 seconds. Why: a failure that does not repeat on a
/// developer's computer must say whether the threads stay and what they do.
fn describe_unnamed(process_id: i32) -> String {
    let list = || -> Vec<String> {
        let name = comm(process_id);
        let Ok(task_folder) = std::fs::read_dir(format!("/proc/{process_id}/task")) else { return Vec::new() };
        task_folder
            .flatten()
            .filter(|task| std::fs::read_to_string(task.path().join("comm")).is_ok_and(|comm_text| comm_text.trim_end() == name))
            .map(|task| {
                let status = std::fs::read_to_string(task.path().join("stat")).unwrap_or_default();
                // the fields after the name in brackets: state is the first, the times are the 12th, 13th and 20th
                let fields: Vec<&str> = status.rsplit_once(')').map_or_else(Vec::new, |(_, rest)| rest.split_whitespace().collect());
                let field = |place: usize| fields.get(place).copied().unwrap_or("?");
                let waits = std::fs::read_to_string(task.path().join("wchan")).unwrap_or_default();
                format!(
                    "  thread {} state {} user time {} system time {} started {} waits in {waits}",
                    task.file_name().to_string_lossy(),
                    field(0),
                    field(11),
                    field(12),
                    field(19)
                )
            })
            .collect()
    };
    let first = list();
    std::thread::sleep(Duration::from_secs(10));
    let second = list();
    format!("process {process_id}:\n{}\n 10 seconds later:\n{}", first.join("\n"), second.join("\n"))
}

/// Gives the description of the threads of each offender. Why: the text of a failed assert.
fn describe(offending: &[(i32, usize)]) -> String {
    offending.iter().map(|(process_id, _)| describe_unnamed(*process_id)).collect::<Vec<_>>().join("\n")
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

/// Checks the count itself on this test program, with no Tap: a thread that names itself late is no offender, and one
/// that never does is.
#[test]
fn a_thread_that_is_only_starting_does_not_count() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static DONE: AtomicBool = AtomicBool::new(false);
    let own = std::process::id() as i32;
    let name = std::ffi::CString::new(comm(own)).unwrap();
    // `named_after`: None is a thread that keeps the name of the process.
    let start_thread = |named_after: Option<Duration>| {
        let name = name.clone();
        std::thread::spawn(move || {
            // SAFETY: prctl sets the name of this thread from a string that ends with a zero.
            unsafe { libc::prctl(libc::PR_SET_NAME, name.as_ptr()) };
            if let Some(after) = named_after {
                std::thread::sleep(after);
                unsafe { libc::prctl(libc::PR_SET_NAME, c"late-name".as_ptr()) };
            }
            while !DONE.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
        })
    };
    let count = |between: u64| stay_unnamed(own, Duration::from_millis(between)).len();
    let before = count(0);
    let mut threads: Vec<_> = (0..4).map(|_| start_thread(Some(Duration::from_millis(500)))).collect();
    assert!(wait(5, || (unnamed_threads(own).len() >= before + 4).then_some(())).is_some(), "one look sees the starting threads");
    assert_eq!(count(2000), before, "two looks do not");
    threads.extend((0..4).map(|_| start_thread(None)));
    assert!(wait(5, || (unnamed_threads(own).len() >= before + 4).then_some(())).is_some());
    assert_eq!(count(500), before + 4, "a thread that never takes a name counts");
    DONE.store(true, Ordering::SeqCst);
    threads.into_iter().for_each(|thread| thread.join().unwrap());
}

#[test]
fn every_thread_has_a_name() {
    // One process: the /proc count and the COMPUTER SPREAD agree.
    let tap = start("one");
    let bad = settle_and_count(&tap);
    assert!(bad.is_empty(), "threads named {PROCESS_NAME} (pid, count), max. {MAXIMUM_UNNAMED}: {bad:?}\n{}", describe(&bad));
    // Asked again while it is over the limit: one look can count threads that are only starting.
    let mut group = None;
    wait(30, || {
        let spread: serde_json::Value = serde_json::from_str(&get(tap.port, "/api/computer")?).ok()?;
        let groups = spread["spread"].as_array()?;
        group = Some(groups.iter().find(|group| group["name"] == PROCESS_NAME).and_then(|group| group["threads"].as_u64()).unwrap_or(0));
        group.filter(|threads| *threads as usize <= MAXIMUM_UNNAMED)
    });
    let group = group.expect("/api/computer");
    assert!(group as usize <= MAXIMUM_UNNAMED, "the SPREAD group {PROCESS_NAME} has {group} threads, max. {MAXIMUM_UNNAMED}");
    drop(tap);

    // Split mode: the supervisor and each process.
    let tap = start("racks");
    let planned = wait_for_plan(&tap);
    assert!(planned >= 60, "the plan has {planned} processes, the intercom endpoints with them");
    let bad = settle_and_count(&tap);
    assert!(bad.is_empty(), "threads named as their process (pid, count), max. {MAXIMUM_UNNAMED}: {bad:?}\n{}", describe(&bad));
    // Each process says what it is in a process list: the first argument ward-beck-<name>, comm ward-beck-<name> (or
    // wb-<name> when that is over 15 bytes). Never "audio", never "tap" (user, 2026-12-13).
    assert_eq!(comm(tap.child.id() as i32), "wb-supervisor", "the supervisor's name");
    let is_rack = |process_id: &i32| {
        std::fs::read(format!("/proc/{process_id}/cmdline"))
            .map(|command_line| command_line.split(|byte| *byte == 0).any(|argument| argument == b"--rack"))
            .unwrap_or(false)
    };
    let racks: Vec<i32> = children(tap.child.id() as i32).into_iter().filter(is_rack).collect();
    assert_eq!(racks.len(), planned, "every process of the plan is still up and its name is checked");
    for process_id in racks {
        let (comm_name, argument) = (comm(process_id), first_argument(process_id));
        let name = argument.strip_prefix("ward-beck-").unwrap_or_else(|| panic!("pid {process_id}: argv[0] {argument:?} is not ward-beck-<name>"));
        let want = if argument.len() <= 15 { argument.clone() } else { format!("wb-{name}").chars().take(15).collect() };
        assert_eq!(comm_name, want, "pid {process_id}: comm for argv[0] {argument:?}");
        assert!(!argument.contains("audio") && !argument.contains("-tap"), "pid {process_id}: {argument:?}");
    }
}
