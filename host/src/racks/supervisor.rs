// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The children of the supervisor: one process of the same binary for each rack, restarted when it stops, stopped
//! when the supervisor stops.
//!
//! Why a separate file: the life of the child processes is one job. table.rs keeps what this file learns; forward.rs
//! uses it.
//!
//! - Start: `ward-beck-audio-tap <the supervisor's arguments> --rack <name> --no-browser` (argv[0]
//!   `ward-beck-audio-tap-<name>`, comm `tap-<name>`: a process list shows the rack), with the shared secret
//!   (WBS_RACK_TOKEN) and the supervisor's address (WBS_RACK_SUPERVISOR). Its stdin is a pipe that the supervisor
//!   holds; its stdout comes back here line by line.
//! - Ready: the child prints `WBS-RACK-READY <port>` when its private port answers. The supervisor then reads its
//!   catalogue (plugins, endpoints, services) into the table.
//! - Stop of a child that nobody asked for (a crash, a kill): it is logged, and the rack starts again after 0.5 s,
//!   1 s, 2 s … max. 30 s; the wait starts again at 0.5 s after a run of 60 s.
//! - Stop of the supervisor: SIGTERM to each child (it removes its sinks as before), its stdin closes, 5 s later a
//!   kill. A child also stops by itself when the supervisor dies: Linux sends it SIGTERM (PR_SET_PDEATHSIG), and on
//!   each OS its stdin ends (child.rs).

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::{client, table};

/// One running child: the process and the write end of its stdin (the life line). Why: stop_all closes it.
struct Proc {
    child: Child,
    stdin: Option<ChildStdin>,
}

/// The running children by rack. Why: the monitor and stop_all share them.
fn procs() -> &'static Mutex<HashMap<&'static str, Proc>> {
    static P: OnceLock<Mutex<HashMap<&'static str, Proc>>> = OnceLock::new();
    P.get_or_init(Default::default)
}

/// True after stop_all began: a child that stops now is not restarted. Why: the shutdown must not race the monitor.
static STOPPING: AtomicBool = AtomicBool::new(false);

/// The arguments of the supervisor, given to each child. Why: the profile and the site must be the same in each rack.
static ARGS: OnceLock<Vec<String>> = OnceLock::new();

/// Starts the children and the monitor thread. Why: main.rs calls it after the port answers.
pub fn start(args: &[String]) {
    let _ = ARGS.set(args.iter().filter(|a| !matches!(a.as_str(), "--local" | "--local-only" | "--telemetry")).cloned().collect());
    wbs_common::spawn_named("racks-supervisor", monitor);
}

/// Gives the address that the children call the supervisor on (the port, on loopback when the bind is any address).
/// Why: a child calls /__rack/ there for a route, a hop or a service of another rack.
pub fn own_addr() -> String {
    let h = crate::http::bind_host();
    let h = if h == "0.0.0.0" || h == "::" || h.is_empty() { "127.0.0.1".to_string() } else { h };
    format!("{h}:{}", wbs_common::port())
}

/// Gives the file the child of `rack` starts from: a hard link `<bin dir>/ward-beck-audio-tap.racks/ward-beck-audio-tap-<rack>`
/// to the binary, made again when the binary is a new file (an install). Falls back to the binary itself.
///
/// Why: a system monitor names a process after the file it runs (/proc/<pid>/exe), not its argv[0] or comm (user,
/// 2026-12-13: "the sub processes need names", "Check the naming"). A hard link is the same file (one inode), so the
/// capabilities from setcap and the code are the same; only the name differs. The folder keeps the links off PATH.
#[cfg(unix)]
fn rack_exe(exe: &std::path::Path, rack: &str) -> std::path::PathBuf {
    use std::os::unix::fs::MetadataExt;
    let Some(dir) = exe.parent().map(|d| d.join("ward-beck-audio-tap.racks")) else { return exe.to_path_buf() };
    let link = dir.join(format!("ward-beck-audio-tap-{rack}"));
    let Ok(bin) = std::fs::metadata(exe) else { return exe.to_path_buf() };
    if let Ok(m) = std::fs::metadata(&link) {
        if m.ino() == bin.ino() && m.dev() == bin.dev() {
            return link;
        }
        let _ = std::fs::remove_file(&link);
    }
    let _ = std::fs::create_dir_all(&dir);
    match std::fs::hard_link(exe, &link) {
        Ok(()) => link,
        Err(e) => {
            wbs_log::warn("processes", &format!("rack {rack}: no named link ({e}); the child runs as the binary itself"));
            exe.to_path_buf()
        }
    }
}

/// Elsewhere the child runs the binary itself. Why: Windows names a process after its exe the same way, but a hard
/// link there is not tested yet (docs/PROCESSES.md §7).
#[cfg(not(unix))]
fn rack_exe(exe: &std::path::Path, _rack: &str) -> std::path::PathBuf {
    exe.to_path_buf()
}

/// Starts the child of `rack`. Why: the monitor calls it at the start and for each restart.
fn spawn(rack: &'static str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(rack_exe(&exe, rack));
    cmd.args(ARGS.get().map(Vec::as_slice).unwrap_or(&[]))
        .args(["--rack", rack, "--no-browser"])
        .env("WBS_RACK_TOKEN", super::token())
        .env("WBS_RACK_SUPERVISOR", own_addr())
        .env("WBS_RACK_PARENT", std::process::id().to_string())
        .env("WBS_PROCESSES", "racks")
        .env("WBS_NO_BROWSER", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    // Every ring on disk from the start: a flow is born at its first want (wbs_mxl birth.rs, XTM.WBSps.ca#62), and
    // that want is in one process. A reader in another rack (the engine's AES67 of a PL400 player) finds a flow only
    // when its writer made the files (docs/PROCESSES.md §3, §9).
    if std::env::var_os("WBS_RINGS_EAGER").is_none() {
        cmd.env("WBS_RINGS_EAGER", "1");
    }
    // A rack needs fewer HTTP workers than the port: only the supervisor and the other racks call it.
    if std::env::var_os("WBS_HTTP_WORKERS").is_none() {
        cmd.env("WBS_HTTP_WORKERS", "12");
    }
    // The rack in a process list: argv[0] is `ward-beck-audio-tap-<rack>` (the Name column of a system monitor, ps
    // args), and the child names its main thread `tap-<rack>` (comm; crate::racks::child::name_process).
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.arg0(format!("ward-beck-audio-tap-{rack}"));
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: prctl and getppid are async-signal-safe; nothing else runs between fork and exec.
        unsafe {
            let parent = libc::getpid();
            cmd.pre_exec(move || {
                // The child gets SIGTERM when the thread that started it (the monitor, which lives as long as the
                // supervisor) ends. If the supervisor is already gone, stop at once.
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 || libc::getppid() != parent {
                    libc::_exit(0);
                }
                Ok(())
            });
        }
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let pid = child.id();
    let stdin = child.stdin.take();
    if let Some(out) = child.stdout.take() {
        wbs_common::spawn_named("rack-stdout", move || relay(rack, pid, out));
    }
    table::update(rack, |r| {
        r.pid = Some(pid);
        r.port = None;
        r.started = Some(Instant::now());
    });
    procs().lock().unwrap_or_else(|e| e.into_inner()).insert(rack, Proc { child, stdin });
    wbs_log::info("processes", &format!("rack {rack}: started, pid {pid}"));
    Ok(())
}

/// Copies the stdout of a child to the supervisor's stdout (each line marked with its rack), and catches its ready
/// line. Why: the log of the console shows each rack, and the supervisor learns the private port.
fn relay(rack: &'static str, pid: u32, out: std::process::ChildStdout) {
    for line in BufReader::new(out).lines() {
        let Ok(line) = line else { break };
        if let Some(p) = line.strip_prefix("WBS-RACK-READY ") {
            if let Ok(port) = p.trim().parse::<u16>() {
                ready(rack, pid, port);
            }
            continue;
        }
        println!("[{rack}] {line}");
    }
}

/// Records that the child `pid` of `rack` answers on `port`, then reads its catalogue. Why: forward.rs can then send
/// to it, and the master rack can make its stand-ins.
fn ready(rack: &'static str, pid: u32, port: u16) {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let cat = client::request(addr, "GET", "/__rack/catalogue", &[], b"", Duration::from_secs(10)).map(|r| r.json()).unwrap_or_default();
    let plugins: Vec<(String, Vec<wbs_plugin::Endpoint>)> = cat["plugins"].as_array().map(|a| a.iter().map(|p| (p["name"].as_str().unwrap_or("").to_string(), endpoints_of(&p["endpoints"]))).collect()).unwrap_or_default();
    let services: Vec<String> = cat["services"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default();
    let n = plugins.len();
    table::update(rack, |r| {
        if r.pid == Some(pid) {
            r.port = Some(port);
            r.plugins = plugins;
            r.services = services;
        }
    });
    wbs_log::info("processes", &format!("rack {rack}: ready, pid {pid}, port {port}, {n} plugins"));
}

/// Makes the endpoints from their JSON `[{path, get, post}]`. Why: the catalogue of a rack and the table carry them.
pub fn endpoints_of(v: &serde_json::Value) -> Vec<wbs_plugin::Endpoint> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| Some(wbs_plugin::Endpoint { path: x["path"].as_str()?.to_string(), get: x["get"].as_bool().unwrap_or(true), post: x["post"].as_bool().unwrap_or(false) })).collect())
        .unwrap_or_default()
}

/// The wait before the next start of a rack that stopped `n` times in a row: 0.5 s, 1 s, 2 s … max. 30 s.
/// Why: a rack that stops at once must not take the CPU with starts.
fn backoff(n: u32) -> Duration {
    Duration::from_millis((500u64 << n.min(6)).min(30_000))
}

/// Starts each rack, then watches them each 200 ms and starts again a rack that stopped. Why: see the file comment.
fn monitor() {
    let mut due: HashMap<&'static str, Instant> = HashMap::new();
    let mut quick: HashMap<&'static str, u32> = HashMap::new();
    for rack in super::plan::racks() {
        if let Err(e) = spawn(rack) {
            wbs_log::error("processes", &format!("rack {rack}: cannot start: {e}"));
            due.insert(rack, Instant::now() + backoff(0));
        }
    }
    while !STOPPING.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(200));
        let mut gone: Vec<(&'static str, String, Duration)> = Vec::new();
        {
            let mut p = procs().lock().unwrap_or_else(|e| e.into_inner());
            for (rack, pr) in p.iter_mut() {
                if let Ok(Some(st)) = pr.child.try_wait() {
                    let up = table::all().iter().find(|r| r.name == *rack).and_then(|r| r.started).map(|t| t.elapsed()).unwrap_or_default();
                    gone.push((rack, exit_text(&st), up));
                }
            }
            for (rack, _, _) in &gone {
                p.remove(rack);
            }
        }
        if STOPPING.load(Ordering::Acquire) {
            break;
        }
        for (rack, why, up) in gone {
            let n = if up >= Duration::from_secs(60) { 0 } else { quick.get(rack).copied().unwrap_or(0) + 1 };
            quick.insert(rack, n);
            let wait = backoff(n.saturating_sub(1));
            if let Some(a) = table::addr(rack) {
                client::forget(a);
            }
            table::update(rack, |r| {
                r.port = None;
                r.pid = None;
                r.restarts += 1;
                r.last_exit = Some((why.clone(), wbs_common::now_f64()));
            });
            wbs_log::warn("processes", &format!("rack {rack}: stopped ({why}) after {:.1} s; start again in {:.1} s", up.as_secs_f64(), wait.as_secs_f64()));
            due.insert(rack, Instant::now() + wait);
        }
        let now = Instant::now();
        let start: Vec<&'static str> = due.iter().filter(|(_, t)| **t <= now).map(|(r, _)| *r).collect();
        for rack in start {
            due.remove(rack);
            if let Err(e) = spawn(rack) {
                wbs_log::error("processes", &format!("rack {rack}: cannot start again: {e}"));
                due.insert(rack, now + backoff(quick.get(rack).copied().unwrap_or(0)));
            }
        }
    }
    // Stay alive while stop_all works: the Linux children get SIGTERM when this thread ends (PR_SET_PDEATHSIG).
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

/// Gives the exit of a child in words: "exit 0", "signal 9". Why: the log and GET /api/racks show it.
fn exit_text(st: &std::process::ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(s) = st.signal() {
            return format!("signal {s}");
        }
    }
    match st.code() {
        Some(c) => format!("exit {c}"),
        None => "stopped".into(),
    }
}

/// Stops each child: SIGTERM (Unix) and the end of its stdin, then a kill of each child that still runs after 5 s.
/// Why: the supervisor's stop must stop the whole Tap and leave no child behind.
pub fn stop_all() {
    if STOPPING.swap(true, Ordering::AcqRel) {
        return;
    }
    let mut p = procs().lock().unwrap_or_else(|e| e.into_inner());
    for pr in p.values_mut() {
        #[cfg(unix)]
        // SAFETY: kill with a pid that we own (our own child, not yet reaped).
        unsafe {
            libc::kill(pr.child.id() as libc::pid_t, libc::SIGTERM);
        }
        pr.stdin.take();
    }
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end && p.values_mut().any(|pr| matches!(pr.child.try_wait(), Ok(None))) {
        std::thread::sleep(Duration::from_millis(50));
    }
    for (rack, pr) in p.iter_mut() {
        if matches!(pr.child.try_wait(), Ok(None)) {
            wbs_log::warn("processes", &format!("rack {rack}: still running 5 s after the stop: killed"));
            let _ = pr.child.kill();
            let _ = pr.child.wait();
        }
    }
    p.clear();
}

#[cfg(test)]
mod tests {
    #[test]
    fn backoff_grows_to_30_s() {
        assert_eq!(super::backoff(0).as_millis(), 500);
        assert_eq!(super::backoff(1).as_millis(), 1000);
        assert_eq!(super::backoff(9).as_millis(), 30_000);
    }
}
