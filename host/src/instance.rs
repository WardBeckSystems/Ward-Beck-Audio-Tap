// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One Tap for each user and port: what a second start does (docs/PROCESSES.md, "A second start").
//!
//! Why: user, 2026-12-25, looking at the module processes: "are they killing and replacing already running? if it's the
//! same... it should use the same or replace it". A second start on a taken port failed at its bind.
//!
//! - The same build with the same configuration runs: say so, open the browser when asked, exit 0.
//! - Another build or configuration runs: stop it with all its processes, then take over.
//! - The systemd user service always takes over from a Tap started by hand: systemd keeps the service, and an exit 0
//!   would only make it start again and again.
//! - A Tap that the service runs is stopped with `systemctl --user stop`, so that systemd does not start it again.
//! - Only a process that is checked to be a Tap of this user is ever stopped (wbs_common::tap_process); a port that
//!   another program or another user holds stops the new start with a message.
//! - A dry run (WBS_DRY_RUN=1) and a live Tap never replace each other.
//!
//! The lock file (one for each port, in the user's runtime folder) is held for as long as the Tap runs. It names the
//! holder and every bucket process that the holder started, so that the next start can stop one that outlived it.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use wbs_common::tap_process::{self, Facts, Kind};

/// The longest wait for a Tap that starts or stops at the same time.
const PATIENCE: Duration = Duration::from_secs(30);
/// The longest wait for an old Tap to end after SIGTERM (its buckets get 5 seconds, then the engine removes its sinks).
const STOP_WAIT: Duration = Duration::from_secs(20);

/// What the start does next.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// Go on: this process is the Tap of the port.
    Run,
    /// Use the Tap that runs: exit 0 (the caller opens the browser).
    Use,
    /// Do not run: exit with this code.
    Leave(i32),
}

/// The lock file that this Tap holds for its life.
static LOCK: Mutex<Option<std::fs::File>> = Mutex::new(None);

/// Gives the version, the build and the configuration of this Tap: what GET /api/instance answers, and what a second
/// start compares. The configuration values are given as numbers, not as text: no path leaves the Tap.
pub fn identity() -> Value {
    let configuration: serde_json::Map<String, Value> = configuration().into_iter().map(|(key, value)| (key.to_string(), json!(number_of(&value)))).collect();
    json!({
        "product": "ward-beck-audio-tap",
        "pid": std::process::id(),
        "version": env!("CARGO_PKG_VERSION"),
        "build": build(),
        "dry_run": wbs_common::dry_run(),
        "configuration": configuration,
    })
}

/// Gives the build of this process: the file it runs from (device, file number, size, time of the last change). Why: two
/// builds can carry the same version number. Read one time, at the start: an install replaces the file later.
fn build() -> &'static str {
    static BUILD: OnceLock<String> = OnceLock::new();
    BUILD.get_or_init(|| {
        let metadata = std::fs::metadata("/proc/self/exe").or_else(|_| std::env::current_exe().and_then(std::fs::metadata));
        let Ok(metadata) = metadata else { return String::new() };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            format!("{}:{}:{}:{}", metadata.dev(), metadata.ino(), metadata.len(), metadata.mtime())
        }
        #[cfg(not(unix))]
        format!("{}:{:?}", metadata.len(), metadata.modified().ok())
    })
}

/// Gives the settings that make one running Tap different from another.
fn configuration() -> BTreeMap<&'static str, String> {
    let folder = |path: std::path::PathBuf| std::fs::canonicalize(&path).unwrap_or(path).display().to_string();
    BTreeMap::from([
        ("processes", if crate::racks::is_supervisor() { "racks" } else { "one" }.to_string()),
        ("profile", format!("{:?}", wbs_common::profile::current())),
        ("site", wbs_common::site::current().map(folder).unwrap_or_default()),
        ("bind", crate::http::bind_host()),
        ("configuration file", folder(wbs_common::profile::config_path())),
        ("shared memory", std::env::var("WBS_SHM_BASE").unwrap_or_default()),
        ("modules", wbs_common::modules::current().asked.join(",")),
    ])
}

/// Gives a text as a number that is the same in each process of one build (FNV-1a, 64 bits).
fn number_of(text: &str) -> String {
    let number = text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |number, byte| (number ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3));
    format!("{number:016x}")
}

/// Records a bucket process in the lock file, so that a later start can stop it if it outlives this Tap.
pub fn record_child(process_identifier: u32) {
    let Some(facts) = tap_process::read(process_identifier) else { return };
    if let Some(file) = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_mut() {
        let _ = file.seek(SeekFrom::End(0)).and_then(|_| writeln!(file, "child {process_identifier} {}", facts.start_ticks));
    }
}

/// Gives the path of the lock file of `port`: in the user's runtime folder, else in a private folder of the temporary
/// folder. Why the port: a test Tap on its own port is independent of the live Tap.
fn lock_path(port: u16) -> Option<std::path::PathBuf> {
    let runtime = std::path::PathBuf::from(format!("/run/user/{}", tap_process::my_user()));
    let base = if runtime.is_dir() { runtime } else { std::env::temp_dir() };
    let folder = wbs_common::private_base(&base.join("ward-beck-audio-tap"));
    (!folder.starts_with("/dev/null") && wbs_common::claim_private_folder(&folder)).then(|| folder.join(format!("instance-{port}.lock")))
}

/// Takes the lock of `path`. None while another process holds it.
#[cfg(unix)]
fn take_lock(path: &std::path::Path) -> Option<std::fs::File> {
    use std::os::unix::io::AsRawFd;
    let file = wbs_common::open_options_without_links().read(true).write(true).create(true).truncate(false).open(path).ok()?;
    // SAFETY: flock on a file that is open in this function.
    (unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0).then_some(file)
}

/// Takes no lock on other operating systems: the bind of the port is the only guard there.
#[cfg(not(unix))]
fn take_lock(path: &std::path::Path) -> Option<std::fs::File> {
    std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path).ok()
}

/// Gives the processes of one kind of line ("holder" or "child") of the lock file text, with their start times.
fn recorded(text: &str, kind: &str) -> Vec<(u32, u64)> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            (words.next()? == kind).then_some(())?;
            Some((words.next()?.parse().ok()?, words.next()?.parse().ok()?))
        })
        .collect()
}

/// Reads the process of a recorded line, only while it is still the same process of this user.
fn still(process_identifier: u32, start_ticks: u64) -> Option<Facts> {
    tap_process::read(process_identifier).filter(|facts| facts.start_ticks == start_ticks && !facts.ended && facts.user == tap_process::my_user())
}

/// Sends `signal` to the process `facts`, only while it is still the same process. Gives true when it was sent.
fn send_signal(facts: &Facts, signal: i32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: kill of a process that was just checked to be the same one.
        tap_process::runs(facts) && unsafe { libc::kill(facts.process_identifier as libc::pid_t, signal) } == 0
    }
    #[cfg(not(unix))]
    {
        let _ = (facts, signal);
        false
    }
}

/// Waits until none of `processes` runs, at most `patience`. Gives the ones that still do.
fn wait_for_end(processes: &[Facts], patience: Duration) -> Vec<Facts> {
    let end = Instant::now() + patience;
    loop {
        let left: Vec<Facts> = processes.iter().filter(|facts| tap_process::runs(facts)).cloned().collect();
        if left.is_empty() || Instant::now() >= end {
            return left;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Stops `processes`: SIGTERM, then SIGKILL after `patience`. Why: nothing of an old Tap may run beside the new one.
fn end_processes(processes: &[Facts], patience: Duration) {
    #[cfg(unix)]
    {
        for facts in processes {
            send_signal(facts, libc::SIGTERM);
        }
        for facts in wait_for_end(processes, patience) {
            wbs_log::warn("instance", &format!("{} (pid {}) still runs: killed", facts.name, facts.process_identifier));
            send_signal(&facts, libc::SIGKILL);
        }
        wait_for_end(processes, Duration::from_secs(2));
    }
    #[cfg(not(unix))]
    let _ = (processes, patience);
}

/// Stops the bucket processes that the lock file names and whose Tap is gone. Why: a bucket that hangs outlives a
/// supervisor that was killed, holds its devices, and would run beside its successor.
fn end_orphans(text: &str) {
    let orphans: Vec<Facts> = recorded(text, "child")
        .into_iter()
        .filter_map(|(process_identifier, start_ticks)| still(process_identifier, start_ticks))
        .filter(|facts| facts.kind() == Kind::Rack && !tap_process::read(facts.parent).is_some_and(|parent| parent.is_tap()))
        .collect();
    if !orphans.is_empty() {
        wbs_log::warn("instance", &format!("{} processes of a Tap that is gone still run: stopped", orphans.len()));
        end_processes(&orphans, Duration::from_secs(5));
    }
}

/// Gives the user number and the socket number of each listener of `port` in a socket table of Linux (/proc/net/tcp).
fn listeners_in(table: &str, port: u16) -> Vec<(u32, u64)> {
    let suffix = format!(":{port:04X}");
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            // Fields: number, local address, far address, state, queues, timer, retransmits, user, timeout, socket.
            let fields: Vec<&str> = line.split_whitespace().collect();
            (fields.get(1)?.ends_with(&suffix) && *fields.get(3)? == "0A").then_some(())?;
            Some((fields.get(7)?.parse().ok()?, fields.get(9)?.parse().ok()?))
        })
        .collect()
}

/// Gives the listeners of `port` on this computer.
fn listeners(port: u16) -> Vec<(u32, u64)> {
    ["/proc/net/tcp", "/proc/net/tcp6"].iter().flat_map(|path| listeners_in(&std::fs::read_to_string(path).unwrap_or_default(), port)).collect()
}

/// Stops the audio and device programs that a Tap left behind and that hold the listening socket of the port open. Why:
/// after a rolling upgrade of an earlier build each program inherited that socket, and kept the port taken after the Tap
/// was gone.
fn end_port_holders(port: u16) {
    let user = tap_process::my_user();
    let sockets: Vec<String> = listeners(port).into_iter().filter(|(owner, _)| *owner == user).map(|(_, socket)| format!("socket:[{socket}]")).collect();
    if sockets.is_empty() {
        return;
    }
    let holds = |process_identifier: u32| std::fs::read_dir(format!("/proc/{process_identifier}/fd")).is_ok_and(|folder| folder.flatten().any(|entry| std::fs::read_link(entry.path()).is_ok_and(|target| sockets.iter().any(|socket| target.as_os_str() == socket.as_str()))));
    let started_by_a_tap = |process_identifier: u32| std::fs::read(format!("/proc/{process_identifier}/environ")).unwrap_or_default().split(|byte| *byte == 0).any(|value| value.starts_with(b"WBS_TAP_BINARY=") || value.starts_with(b"WBS_RACK_PARENT="));
    let left: Vec<Facts> = tap_process::all()
        .into_iter()
        .filter(|facts| facts.user == user && tap_process::helper(&facts.name) && !tap_process::read(facts.parent).is_some_and(|parent| parent.is_tap() || parent.kind() == Kind::Rack))
        .filter(|facts| holds(facts.process_identifier) && started_by_a_tap(facts.process_identifier))
        .collect();
    end_processes(&left, Duration::from_secs(2));
}

/// The Tap that answers on the port.
struct Running {
    facts: Facts,
    version: String,
    /// its GET /api/instance, Null for a version that has none
    identity: Value,
}

/// Sends one GET to the Tap on `address` and gives its JSON (JavaScript Object Notation) answer.
fn ask(address: SocketAddr, path: &str) -> Option<Value> {
    let response = crate::racks::client::request(address, "GET", path, &[], b"", Duration::from_secs(3)).ok()?;
    crate::racks::client::forget(address);
    (response.status == 200).then(|| response.json())
}

/// Gives the Tap that answers on `port`, only when every listener there is this user's and the process it names is
/// checked to be a Tap of this user.
fn running(port: u16, address: SocketAddr) -> Option<Running> {
    let user = tap_process::my_user();
    let listening = listeners(port);
    if listening.is_empty() || listening.iter().any(|(owner, _)| *owner != user) {
        return None;
    }
    let identity = ask(address, "/api/instance").filter(|answer| answer["product"] == "ward-beck-audio-tap").unwrap_or(Value::Null);
    // A version before /api/instance tells its process and version in its list of processes.
    let (process_identifier, version) = if identity.is_null() {
        let listed = ask(address, "/api/processes")?;
        let first = match listed["mode"].as_str()? {
            "racks" => &listed["supervisor"],
            "one" => &listed["racks"][0]["stats"],
            _ => return None,
        };
        (first["pid"].as_u64()?, listed["supervisor"]["version"].as_str().unwrap_or("an earlier version").to_string())
    } else {
        (identity["pid"].as_u64()?, identity["version"].as_str().unwrap_or("?").to_string())
    };
    let facts = tap_process::read(u32::try_from(process_identifier).ok()?).filter(|facts| facts.user == user && facts.is_tap())?;
    Some(Running { facts, version, identity })
}

/// Gives the systemd user service that the process of the control group text belongs to.
fn service_of(control_group: &str) -> Option<&'static str> {
    ["ward-beck-audio-tap.service", "ward-beck-audio-tab.service"].into_iter().find(|unit| control_group.lines().any(|line| line.ends_with(&format!("/{unit}"))))
}

/// Gives the control group text of a process ("self" or a number).
fn control_group(process: &str) -> String {
    std::fs::read_to_string(format!("/proc/{process}/cgroup")).unwrap_or_default()
}

/// Tells if systemd started this process as the Tap's user service.
fn is_the_service() -> bool {
    std::env::var("SYSTEMD_EXEC_PID").is_ok_and(|value| value == std::process::id().to_string()) && service_of(&control_group("self")).is_some()
}

/// Stops the Tap `old` and everything that it started. Err: it is still there, or systemd would start it again.
fn stop(old: &Facts) -> Result<(), String> {
    let processes = tap_process::all();
    // Taken while it runs: what it started. The programs it opened for the person (a browser) are not in the list.
    let family: Vec<Facts> = tap_process::descendants(old.process_identifier, &processes).into_iter().filter(|facts| facts.user == old.user && (facts.kind() == Kind::Rack || tap_process::helper(&facts.name) || facts.name.starts_with("ward-beck") || facts.name.starts_with("wb-"))).collect();
    let service = service_of(&control_group(&old.process_identifier.to_string())).filter(|unit| {
        wbs_common::run_cmd(&["systemctl", "--user", "show", "-p", "MainPID", "--value", unit], Duration::from_secs(10)).is_some_and(|main| main.trim() == old.process_identifier.to_string())
    });
    if let Some(unit) = service {
        println!("[WARD BECK TAP] It is the service {unit}: systemctl --user stop (start it again with: systemctl --user start {unit})");
        if !matches!(wbs_common::run_cmd_full(&["systemctl", "--user", "stop", unit], Duration::from_secs(40)), Some((_, 0))) {
            return Err(format!("systemctl --user stop {unit} failed: the service would start the old Tap again"));
        }
    } else {
        // A keeper (--keep) would start it again: the keeper goes first.
        if let Some(keeper) = processes.iter().find(|facts| facts.process_identifier == old.parent && facts.user == old.user && facts.kind() == Kind::Keeper) {
            end_processes(std::slice::from_ref(keeper), Duration::from_secs(5));
        }
    }
    end_processes(std::slice::from_ref(old), STOP_WAIT);
    if tap_process::runs(old) {
        return Err(format!("pid {} did not stop", old.process_identifier));
    }
    // Each bucket stops by itself when its supervisor ends; what is still there after that is stopped here.
    let left = wait_for_end(&family, Duration::from_secs(8));
    end_processes(&left, Duration::from_secs(3));
    Ok(())
}

/// Says why a running Tap is not the same as this one. None: the same build and configuration.
fn difference(identity: &Value) -> Option<String> {
    if identity.is_null() {
        return Some("an earlier version".into());
    }
    if identity["build"] != build() {
        return Some("another build".into());
    }
    let changed: Vec<&str> = configuration().into_iter().filter(|(key, value)| identity["configuration"][*key] != number_of(value)).map(|(key, _)| key).collect();
    (!changed.is_empty()).then(|| format!("another configuration ({})", changed.join(", ")))
}

/// Says what to do now that this start found the port's state, and takes the port's lock when this Tap is to run.
/// Why: see the file comment. main.rs calls it before it starts anything.
pub fn claim() -> Next {
    // Elsewhere there is no process table to check a Tap by: a second start fails at its bind, as before.
    if !cfg!(target_os = "linux") {
        return Next::Run;
    }
    build();
    let port = wbs_common::port();
    let Some(path) = lock_path(port) else { return Next::Run };
    // The same process after a rolling upgrade or a new install choice: it keeps the listening socket and takes the
    // lock again.
    if std::env::var_os("WBS_LISTEN_FD").is_some() {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if let Some(file) = take_lock(&path) {
                keep(file);
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        return Next::Run;
    }
    let host = match crate::http::bind_host() {
        any if any == "0.0.0.0" || any == "::" || any.is_empty() || any == "localhost" => "127.0.0.1".to_string(),
        host => host,
    };
    let Ok(address) = format!("{host}:{port}").parse::<SocketAddr>().or_else(|_| format!("[{host}]:{port}").parse()) else { return Next::Run };
    let is_free = || TcpListener::bind(address).map(drop).map_err(|bind_error| bind_error.kind()) != Err(std::io::ErrorKind::AddrInUse);
    let service = is_the_service();
    let mut start = Instant::now();
    // The lock, kept from the moment that it is free: a third start then sees who is at work.
    let mut lock: Option<std::fs::File> = None;
    loop {
        if lock.is_none() {
            lock = take_lock(&path).map(|mut file| {
                let mut text = String::new();
                let _ = file.read_to_string(&mut text);
                // The lock was free, so the Tap that wrote the file is gone.
                end_orphans(&text);
                write_holder(&mut file);
                file
            });
        }
        if lock.is_some() && is_free() {
            keep(lock.take().unwrap_or_else(|| unreachable!("checked above")));
            return Next::Run;
        }
        let text = if lock.is_some() { String::new() } else { std::fs::read_to_string(&path).unwrap_or_default() };
        if let Some(found) = running(port, address) {
            let holder = recorded(&text, "holder").first().copied().and_then(|(process_identifier, start_ticks)| still(process_identifier, start_ticks));
            // Another start holds the lock and is at work on this port: wait for what it does.
            let other_start = lock.is_none() && holder.is_some_and(|holder| holder.process_identifier != found.facts.process_identifier);
            if !other_start {
                let dry = wbs_common::dry_run();
                // A version without /api/instance does not say: a dry run never stops it.
                if found.identity["dry_run"].as_bool().map_or(dry, |theirs| theirs != dry) {
                    eprintln!("[WARD BECK TAP] A Tap (pid {}) runs on port {port}. A dry run and a live Tap never replace each other: choose another WBS_PORT.", found.facts.process_identifier);
                    return Next::Leave(1);
                }
                let theirs_is_service = service_of(&control_group(&found.facts.process_identifier.to_string())).is_some();
                let why = difference(&found.identity).or_else(|| (service && !theirs_is_service).then(|| "started by hand, and this is the service".to_string()));
                let Some(why) = why else {
                    println!("[WARD BECK TAP] Already running: version {} (pid {}) on http://127.0.0.1:{port}, the same build and configuration. Using it.", found.version, found.facts.process_identifier);
                    return Next::Use;
                };
                println!("[WARD BECK TAP] A Tap (version {}, pid {}) runs on port {port}: {why}. Stopping it, then taking over.", found.version, found.facts.process_identifier);
                wbs_log::info("instance", &format!("replacing the Tap pid {} (version {}): {why}", found.facts.process_identifier, found.version));
                if let Err(stop_error) = stop(&found.facts) {
                    eprintln!("[WARD BECK TAP] {stop_error}");
                    return Next::Leave(1);
                }
                end_port_holders(port);
                // The waits below count from the end of the stop.
                start = Instant::now();
                continue;
            }
        } else if lock.is_some() {
            // The port is taken and nobody there answers as a Tap: left-over programs of a Tap, or another program.
            end_port_holders(port);
        }
        // With the lock no other start is at work, so only a port that drains during an execute call is worth a wait.
        if start.elapsed() >= if lock.is_some() { Duration::from_secs(20) } else { PATIENCE } {
            eprintln!("[WARD BECK TAP] Port {port} is taken and no Ward-Beck Tap of this user answers there (or one is still starting): nothing was stopped.");
            return Next::Leave(1);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Writes this process into the lock file as its holder, in place of what an earlier Tap wrote.
fn write_holder(file: &mut std::fs::File) {
    let own = tap_process::read(std::process::id()).map(|facts| facts.start_ticks).unwrap_or(0);
    let _ = file.set_len(0).and_then(|()| file.seek(SeekFrom::Start(0))).and_then(|_| writeln!(file, "holder {} {own}", std::process::id()));
}

/// Keeps the lock for the life of this process.
fn keep(file: std::fs::File) {
    *LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(file);
}

/// The unit tests of the reading of the tables.
#[cfg(test)]
mod tests {
    use super::*;

    /// Only listeners of the asked port count, with their user.
    #[test]
    fn listeners_of_one_port() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
            0: 0100007F:2113 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4711 1 0 100\n\
            1: 0100007F:2113 0100007F:9C40 01 00000000:00000000 00:00000000 00000000  1000        0 4712 1 0 100\n\
            2: 0100007F:2114 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1001        0 4713 1 0 100\n";
        assert_eq!(listeners_in(table, 8467), [(1000, 4711)]);
        assert_eq!(listeners_in(table, 8468), [(1001, 4713)]);
    }

    /// The service is known by the end of its control group path.
    #[test]
    fn service_by_control_group() {
        assert_eq!(service_of("0::/user.slice/user@1000.service/app.slice/ward-beck-audio-tap.service\n"), Some("ward-beck-audio-tap.service"));
        assert_eq!(service_of("0::/user.slice/user@1000.service/app.slice/app-terminal.scope\n"), None);
    }

    /// The lock file lines are read by their first word.
    #[test]
    fn lines_of_the_lock_file() {
        let text = "holder 10 100\nchild 11 101\nchild 12 102\nrubbish\n";
        assert_eq!(recorded(text, "holder"), [(10, 100)]);
        assert_eq!(recorded(text, "child"), [(11, 101), (12, 102)]);
    }
}
