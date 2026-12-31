// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One Tap for each user and port: what a second start does (docs/PROCESSES.md, "A second start").
//!
//! Why: user, 2026-12-25, looking at the module processes: "are they killing and replacing already running? if it's the
//! same... it should use the same or replace it". A second start on a taken port failed at its bind.
//!
//! - The same version (build) runs: join it. This start stays running as a follower: it starts no module and binds no
//!   port. Modules that it names and the running Tap lacks are started beside the others; where one value can hold only,
//!   the running Tap's value stays, and each such setting is reported. When the joined Tap goes away (not after an
//!   ABANDON), the follower takes over.
//! - Another version runs: nothing is stopped by itself, because any module of the running Tap may be on the air and
//!   nothing can prove that one is idle. The follower waits, and takes over when the old Tap goes away. `--take-over`
//!   is the person's confirmation: a split Tap then hands its processes over one at a time (racks/roll.rs), else the
//!   old Tap stops and the new one starts.
//! - Only a process that is checked to be a Tap of this user is ever stopped (wbs_common::tap_process); a port that
//!   another program or another user holds stops the new start with a message.
//! - A dry run (WBS_DRY_RUN=1) and a live Tap never replace each other, and neither adds to the other.
//!
//! The lock file (one for each port, in the user's runtime folder) is held for as long as the Tap runs. It names the
//! holder, the secret that a join gives, and every process that the holder started, so that the next start can stop one
//! that outlived it.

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
#[derive(Debug)]
pub enum Next {
    /// Go on: this process is the Tap of the port.
    Run,
    /// Stay running beside the Tap that was found (`follow`), after the caller opened the browser.
    Join(Joined),
    /// Do not run: exit with this code.
    Leave(i32),
}

/// The Tap that a follower joined.
#[derive(Debug)]
pub struct Joined {
    facts: Facts,
    /// its GET /api/instance, Null for a version that has none
    identity: Value,
}

/// The header of POST /api/instance/join that carries the secret of the lock file.
pub const SECRET_HEADER: &str = "X-WBS-Join";

/// Set for the start that a follower makes when its Tap went away: it replaces nothing and opens no browser.
const FOLLOWED: &str = "WBS_FOLLOWED";

/// The secret that a join must give to this Tap.
static SECRET: OnceLock<String> = OnceLock::new();

/// The lock file that this Tap holds for its life.
static LOCK: Mutex<Option<std::fs::File>> = Mutex::new(None);

/// Gives the version and the build of this Tap, and the settings that a later start must not relax: what GET
/// /api/instance answers. No path is given as text.
pub fn identity() -> Value {
    json!({
        "product": "ward-beck-audio-tap",
        "pid": std::process::id(),
        "version": env!("CARGO_PKG_VERSION"),
        "build": build(),
        "program": number_of(&program().display().to_string()),
        "dry_run": wbs_common::dry_run(),
        "profile": wbs_common::profile::current().name(),
        "loopback": is_loopback_bind(&crate::http::bind_host()),
    })
}

/// Tells if the bind address is of this computer only.
fn is_loopback_bind(host: &str) -> bool {
    host == "localhost" || host == "::1" || host.starts_with("127.")
}

/// Gives the path of the program that this Tap starts from (the installed binary, not the named link).
fn program() -> std::path::PathBuf {
    let path = crate::racks::supervisor::binary().unwrap_or_default();
    // After an install replaced the file, Linux shows the old path with " (deleted)".
    path.to_str().and_then(|text| text.strip_suffix(" (deleted)")).map(std::path::PathBuf::from).unwrap_or(path)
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

/// Gives the settings of one value of this start, by name, as text. The running Tap's value always stays.
fn single_settings() -> Vec<(&'static str, String)> {
    let folder = |path: std::path::PathBuf| std::fs::canonicalize(&path).unwrap_or(path).display().to_string();
    vec![
        ("processes", if crate::racks::is_supervisor() { "racks" } else { "one" }.to_string()),
        ("profile", wbs_common::profile::current().name().to_string()),
        ("site", wbs_common::site::current().map(folder).unwrap_or_else(|| "none".into())),
        ("bind", crate::http::bind_host()),
        ("configuration file", folder(wbs_common::profile::configuration_path())),
        ("shared memory", std::env::var("WBS_SHM_BASE").unwrap_or_else(|_| "default".into())),
        ("dry run", wbs_common::dry_run().to_string()),
    ]
}

/// Gives what a join asks for: the settings of this start, and the modules that it names (empty: it names none, and
/// the default of "every module" adds nothing).
fn request() -> Value {
    let settings: serde_json::Map<String, Value> = single_settings().into_iter().map(|(key, value)| (key.to_string(), json!(value))).collect();
    json!({"settings": settings, "modules": wbs_common::modules::asked_names()})
}

/// One line of the answer to a join.
fn line(setting: &str, outcome: &str, running: &str, asked: &str, why: &str) -> Value {
    json!({"setting": setting, "outcome": outcome, "running": running, "asked": asked, "why": why})
}

/// Merges the request of a joining start into this Tap: it adds the modules that this Tap lacks, and keeps its own
/// value of everything else. Gives `{settings: [{setting, outcome, running, asked, why}]}`, only for what differs.
pub fn merge(body: &str) -> Value {
    let asked: Value = serde_json::from_str(body).unwrap_or_default();
    let mut lines: Vec<Value> = Vec::new();
    for (setting, running) in single_settings() {
        let Some(theirs) = asked["settings"][setting].as_str().filter(|theirs| *theirs != running) else { continue };
        let why = match setting {
            "dry run" => "a dry run and a live Tap never change each other",
            "bind" | "profile" => "the running value stays; a join never changes what the network can reach",
            _ => "the running value stays; a change would restart modules that may be on the air",
        };
        lines.push(line(setting, "ignored", &running, theirs, why));
    }
    let names: Vec<String> = asked["modules"].as_array().map(|listed| listed.iter().filter_map(|name| name.as_str().map(String::from)).collect()).unwrap_or_default();
    if !names.is_empty() {
        let choice = wbs_common::modules::choose(&names);
        let missing = crate::racks::plan::PLAN.iter().any(|process| process.worker.is_none() && choice.runs(process.name) && !wbs_common::modules::runs(process.name));
        let text = names.join(",");
        let running = wbs_common::modules::current();
        let running = if running.limited() { running.asked.join(",") } else { "all".to_string() };
        if asked["settings"]["dry run"].as_str() != Some(&wbs_common::dry_run().to_string()) {
            lines.push(line("modules", "ignored", &running, &text, "a dry run and a live Tap never change each other"));
        } else if !missing {
            // Nothing that it names is missing.
        } else if !crate::racks::is_supervisor() {
            lines.push(line("modules", "ignored", &running, &text, "the running Tap is one process: adding a module would restart all of it"));
        } else if choice.limited() {
            match crate::racks::supervisor::add_modules(&names) {
                Ok(added) => lines.push(line("modules", "added", &running, &text, &format!("started beside the others: {}", added.join(" ")))),
                Err(why) => lines.push(line("modules", "ignored", &running, &text, &why)),
            }
        } else {
            lines.push(line("modules", "ignored", &running, &text, "\"all\" is not added at once: name the modules"));
        }
    }
    for entry in &lines {
        wbs_log::information("instance", &format!("join: {}: {} (running {}, asked {}): {}", entry["setting"].as_str().unwrap_or(""), entry["outcome"].as_str().unwrap_or(""), entry["running"].as_str().unwrap_or(""), entry["asked"].as_str().unwrap_or(""), entry["why"].as_str().unwrap_or("")));
    }
    json!({"settings": lines})
}

/// Tells if `given` is the secret of this Tap.
pub fn trusted(given: &str) -> bool {
    SECRET.get().is_some_and(|secret| wbs_common::guard::same_secret(given.as_bytes(), secret.as_bytes()))
}

/// Writes into the lock file that this Tap was abandoned from the page: a follower then does not take over.
pub fn mark_abandoned() {
    if let Some(file) = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_mut() {
        let _ = file.seek(SeekFrom::End(0)).and_then(|_| writeln!(file, "abandoned {}", std::process::id()));
    }
}

/// Gives the word after "secret" in the lock file text.
fn secret_in(text: &str) -> Option<&str> {
    text.lines().find_map(|line| line.strip_prefix("secret "))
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
fn lock_path(port: u16, kind: &str) -> Option<std::path::PathBuf> {
    let runtime = std::path::PathBuf::from(format!("/run/user/{}", tap_process::my_user()));
    let base = if runtime.is_dir() { runtime } else { std::env::temp_dir() };
    let folder = wbs_common::private_base(&base.join("ward-beck-audio-tap"));
    (!folder.starts_with("/dev/null") && wbs_common::claim_private_folder(&folder)).then(|| folder.join(format!("{kind}-{port}.lock")))
}

/// Takes the lock of `path`. None while another process holds it.
#[cfg(unix)]
fn take_lock(path: &std::path::Path) -> Option<std::fs::File> {
    use std::os::unix::io::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let file = wbs_common::open_options_without_links().read(true).write(true).create(true).truncate(false).mode(0o600).open(path).ok()?;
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

/// Stops the Tap `old` and everything that it started. Err: it is still there, or systemd would start it again.
fn stop(old: &Facts) -> Result<(), String> {
    let processes = tap_process::all();
    // Taken while it runs: what it started. The programs it opened for the person (a browser) are not in the list.
    let family: Vec<Facts> = tap_process::descendants(old.process_identifier, &processes).into_iter().filter(|facts| facts.user == old.user && (facts.kind() == Kind::Rack || tap_process::helper(&facts.name) || facts.name.starts_with("ward-beck") || facts.name.starts_with("wb-"))).collect();
    let service = service_of(&control_group(&old.process_identifier.to_string())).filter(|unit| {
        wbs_common::run_command(&["systemctl", "--user", "show", "-p", "MainPID", "--value", unit], Duration::from_secs(10)).is_some_and(|main| main.trim() == old.process_identifier.to_string())
    });
    if let Some(unit) = service {
        println!("[WARD BECK TAP] It is the service {unit}: systemctl --user stop (start it again with: systemctl --user start {unit})");
        if !matches!(wbs_common::run_command_full(&["systemctl", "--user", "stop", unit], Duration::from_secs(40)), Some((_, 0))) {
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

/// Tells if the running Tap is this same version (the same build).
fn same_version(identity: &Value) -> bool {
    identity["build"] == build()
}

/// Gives the address of the Tap of this computer on `port`.
fn loopback_address(port: u16) -> Option<SocketAddr> {
    let host = match crate::http::bind_host() {
        any if any == "0.0.0.0" || any == "::" || any.is_empty() || any == "localhost" => "127.0.0.1".to_string(),
        host => host,
    };
    format!("{host}:{port}").parse().or_else(|_| format!("[{host}]:{port}").parse()).ok()
}

/// Says which processes of the running Tap stay on its version, and why.
fn say_what_stays(address: SocketAddr, version: &str) {
    let listed = ask(address, "/api/processes").unwrap_or_default();
    let names = |up: bool| listed["racks"].as_array().map(|racks| racks.iter().filter(|rack| (rack["up"] == true) == up).filter_map(|rack| rack["name"].as_str()).collect::<Vec<_>>().join(" ")).unwrap_or_default();
    println!("[WARD BECK TAP] Still on version {version}: {}", names(true));
    println!("[WARD BECK TAP] Why: each may carry live audio or control, and nothing can prove that one is idle. Nothing was stopped.");
    if !names(false).is_empty() {
        println!("[WARD BECK TAP] Not running now: {}", names(false));
    }
    println!("[WARD BECK TAP] This start takes over when that Tap stops. To hand over now (sound drops while the engine, the sinks and the devices change): --take-over");
}

/// Asks the running split Tap to hand its processes over one at a time to the installed program, and waits for the end.
/// Why: the port never closes, and only one process changes at a time.
fn roll(address: SocketAddr) -> Result<(), String> {
    let answer = crate::racks::client::request(address, "POST", "/api/processes/upgrade", &[], b"{}", Duration::from_secs(10))?.json();
    if answer["started"] != true {
        return Err(format!("the running Tap did not start a roll: {answer}"));
    }
    let end = Instant::now() + Duration::from_secs(600);
    let mut rolled = false;
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(500));
        let listed = ask(address, "/api/processes").unwrap_or_default();
        let state = listed["roll"]["state"].as_str().unwrap_or("");
        rolled |= state == "rolling";
        if state.starts_with("failed") {
            return Err(state.to_string());
        }
        if state.starts_with("done") && (rolled || listed["roll"]["running"] == false) && ask(address, "/api/instance").is_some_and(|identity| same_version(&identity)) {
            return Ok(());
        }
    }
    Err("the roll did not end in 10 minutes".into())
}

/// Tells if the running Tap can hand its processes over to this program: it is split, and it starts from the same path.
fn can_roll(found: &Running) -> bool {
    if found.facts.kind() != Kind::Supervisor {
        return false;
    }
    if !found.identity.is_null() {
        return found.identity["program"] == number_of(&program().display().to_string());
    }
    // A version without /api/instance: only the service's own Tap is known to start from the installed path.
    let installed = std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".local/bin/ward-beck-audio-tap"));
    let service = service_of(&control_group(&found.facts.process_identifier.to_string()));
    service.is_some() && installed.is_some_and(|installed| installed == program())
}

/// Says what to do now that this start found the port's state, and takes the port's lock when this Tap is to run.
/// Why: see the file comment. main.rs calls it before it starts anything.
pub fn claim(arguments: &[String]) -> Next {
    // Elsewhere there is no process table to check a Tap by: a second start fails at its bind, as before.
    if !cfg!(target_os = "linux") {
        return Next::Run;
    }
    build();
    let port = wbs_common::port();
    let (Some(path), Some(takeover_path), Some(address)) = (lock_path(port, "instance"), lock_path(port, "takeover"), loopback_address(port)) else { return Next::Run };
    // The same process after a rolling upgrade or a new install choice: it keeps the listening socket and takes the
    // lock again.
    if std::env::var_os("WBS_LISTEN_FD").is_some() {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if let Some(mut file) = take_lock(&path) {
                let mut text = String::new();
                let _ = file.read_to_string(&mut text);
                match secret_in(&text) {
                    Some(secret) => {
                        let _ = SECRET.set(secret.to_string());
                    }
                    // The image before this one had no lock.
                    None => write_holder(&mut file),
                }
                keep(file);
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        return Next::Run;
    }
    // A follower whose Tap went away replaces nothing: it runs, or joins what runs now.
    let followed = std::env::var_os(FOLLOWED).is_some();
    let confirmed = !followed && arguments.iter().any(|argument| argument == "--take-over");
    let is_free = || TcpListener::bind(address).map(drop).map_err(|bind_error| bind_error.kind()) != Err(std::io::ErrorKind::AddrInUse);
    let mut start = Instant::now();
    // The lock, kept from the moment that it is free: a third start then sees who is at work.
    let mut lock: Option<std::fs::File> = None;
    // Held from a confirmed hand-over until this start ends its claim, so that no follower takes over in between.
    let mut takeover: Option<std::fs::File> = None;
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
                let identity = found.identity.clone();
                let joined_process = found.facts.process_identifier;
                if same_version(&identity) {
                    println!("[WARD BECK TAP] Joined: version {} (pid {joined_process}) on http://127.0.0.1:{port} is this same build. Its modules run one time; this start stays beside it.", found.version);
                    report_join(address, &path);
                    return Next::Join(Joined { facts: found.facts, identity });
                }
                let dry = wbs_common::dry_run();
                // A version without /api/instance does not say: a dry run never stops it.
                if identity["dry_run"].as_bool().map_or(dry, |theirs| theirs != dry) {
                    eprintln!("[WARD BECK TAP] A Tap (pid {joined_process}) of another version runs on port {port}. A dry run and a live Tap never replace each other: choose another WBS_PORT.");
                    return Next::Leave(1);
                }
                println!("[WARD BECK TAP] A Tap of another version ({}, pid {joined_process}) runs on port {port}; this is version {}.", found.version, env!("CARGO_PKG_VERSION"));
                if !confirmed {
                    say_what_stays(address, &found.version);
                    wbs_log::warn("instance", &format!("another version waits for pid {joined_process} to stop: nothing is stopped without --take-over"));
                    return Next::Join(Joined { facts: found.facts, identity });
                }
                // One start at a time changes the running Tap, and a follower waits while it does.
                if takeover.is_none() {
                    takeover = take_lock(&takeover_path);
                }
                if takeover.is_none() {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }
                wbs_log::warn("instance", &format!("--take-over: replacing the version of pid {joined_process}"));
                if can_roll(&found) {
                    println!("[WARD BECK TAP] Handing over one process at a time (confirmed).");
                    drop(lock.take());
                    return match roll(address) {
                        Ok(()) => {
                            println!("[WARD BECK TAP] Every process runs the new version. Joined pid {joined_process}.");
                            Next::Join(Joined { facts: found.facts, identity: ask(address, "/api/instance").unwrap_or(identity) })
                        }
                        Err(why) => {
                            eprintln!("[WARD BECK TAP] The hand-over stopped: {why}. The processes not yet changed keep running.");
                            Next::Join(Joined { facts: found.facts, identity })
                        }
                    };
                }
                println!("[WARD BECK TAP] It cannot hand its processes to this program: stopping it, then starting (confirmed).");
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

/// Gives the joined Tap the settings of this start, and prints what it did with each that differs.
fn report_join(address: SocketAddr, path: &std::path::Path) {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let Some(secret) = secret_in(&text) else { return };
    let headers = [(SECRET_HEADER.to_string(), secret.to_string())];
    let answer = crate::racks::client::request(address, "POST", "/api/instance/join", &headers, request().to_string().as_bytes(), Duration::from_secs(10));
    let Ok(answer) = answer else { return };
    crate::racks::client::forget(address);
    for entry in answer.json()["settings"].as_array().cloned().unwrap_or_default() {
        println!("[WARD BECK TAP] {}: {} (running {}, asked {}): {}", entry["setting"].as_str().unwrap_or(""), entry["outcome"].as_str().unwrap_or(""), entry["running"].as_str().unwrap_or(""), entry["asked"].as_str().unwrap_or(""), entry["why"].as_str().unwrap_or(""));
    }
}

/// Stays beside the joined Tap, doing nothing, until it goes away; then starts this program again as the Tap. A stop of
/// this process stops only this process.
///
/// Why a start again and not a jump into main: the program file, the settings and the configuration are read fresh.
pub fn follow(mut joined: Joined, arguments: &[String]) -> ! {
    // Not a supervisor's name: nothing may take this process for a Tap.
    crate::racks::child::name_process("joined");
    let port = wbs_common::port();
    let paths = (lock_path(port, "instance"), lock_path(port, "takeover"), loopback_address(port));
    let (Some(path), Some(takeover_path), Some(address)) = paths else { std::process::exit(1) };
    loop {
        std::thread::sleep(Duration::from_millis(500));
        // A change of version by a confirmed start is not the end of the Tap.
        if tap_process::runs(&joined.facts) || take_lock(&takeover_path).is_none() {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        if recorded_abandon(&text, joined.facts.process_identifier) {
            println!("[WARD BECK TAP] The joined Tap was abandoned: this start ends too.");
            std::process::exit(crate::http::EXIT_ABANDON);
        }
        if let Some(found) = running(port, address) {
            println!("[WARD BECK TAP] Another Tap runs now (pid {}): joined it.", found.facts.process_identifier);
            joined = Joined { facts: found.facts, identity: found.identity };
            continue;
        }
        // Someone else starts on this port: wait.
        if take_lock(&path).is_none() {
            continue;
        }
        println!("[WARD BECK TAP] The joined Tap (pid {}) is gone: taking over.", joined.facts.process_identifier);
        wbs_log::warn("instance", &format!("the joined Tap pid {} is gone: taking over", joined.facts.process_identifier));
        let mut command = std::process::Command::new(program());
        command.env(FOLLOWED, "1").env_remove("WBS_TAP_BINARY");
        // The guards of the Tap that was joined stay: never a live run after a dry one, nor a wider network.
        let mut arguments = arguments.to_vec();
        if joined.identity["dry_run"] == true {
            command.env("WBS_DRY_RUN", "1");
        }
        if joined.identity["loopback"] == true && !is_loopback_bind(&crate::http::bind_host()) {
            command.env("WBS_BIND", "127.0.0.1");
        }
        if let Some(theirs) = joined.identity["profile"].as_str().and_then(wbs_common::profile::Profile::parse).filter(|theirs| wider(wbs_common::profile::current(), *theirs)) {
            println!("[WARD BECK TAP] Keeping profile {}: this start's profile reaches more of the network.", theirs.name());
            if let Some(flag_position) = arguments.iter().position(|argument| argument == "--profile") {
                arguments.drain(flag_position..(flag_position + 2).min(arguments.len()));
            }
            arguments.retain(|argument| !argument.starts_with("--profile="));
            command.env("WBS_PROFILE", theirs.name());
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let execute_error = command.args(&arguments).exec();
            eprintln!("[WARD BECK TAP] cannot start again: {execute_error}");
        }
        std::process::exit(1);
    }
}

/// Tells if the profile `mine` allows something that the profile `theirs` does not.
fn wider(mine: wbs_common::profile::Profile, theirs: wbs_common::profile::Profile) -> bool {
    let (mine, theirs) = (wbs_common::profile::table(mine), wbs_common::profile::table(theirs));
    (mine.receive && !theirs.receive) || (mine.transmit && !theirs.transmit) || (mine.announce && !theirs.announce) || (!mine.loopback_only && theirs.loopback_only) || (mine.docker_extras && !theirs.docker_extras)
}

/// Tells if the lock file text says that the Tap `process_identifier` was abandoned.
fn recorded_abandon(text: &str, process_identifier: u32) -> bool {
    text.lines().any(|line| line.strip_prefix("abandoned ").and_then(|word| word.parse().ok()) == Some(process_identifier))
}

/// Writes this process into the lock file as its holder, in place of what an earlier Tap wrote.
fn write_holder(file: &mut std::fs::File) {
    let own = tap_process::read(std::process::id()).map(|facts| facts.start_ticks).unwrap_or(0);
    let secret = SECRET.get_or_init(|| {
        let mut bytes = [0u8; 16];
        // Without randomness no join is possible (an empty secret is never written).
        let read = std::fs::File::open("/dev/urandom").and_then(|mut source| source.read_exact(&mut bytes));
        if read.is_err() {
            return String::new();
        }
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    });
    let _ = file.set_len(0).and_then(|()| file.seek(SeekFrom::Start(0))).and_then(|_| writeln!(file, "holder {} {own}", std::process::id()));
    if !secret.is_empty() {
        let _ = writeln!(file, "secret {secret}");
    }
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
        assert_eq!(secret_in("holder 1 2\nsecret ab12\n"), Some("ab12"));
        assert!(recorded_abandon("holder 10 100\nabandoned 10\n", 10) && !recorded_abandon("abandoned 11\n", 10));
    }

    /// A profile that allows more than the other is wider.
    #[test]
    fn wider_profiles() {
        use wbs_common::profile::Profile;
        assert!(wider(Profile::Full, Profile::Listen) && wider(Profile::Listen, Profile::Local));
        assert!(!wider(Profile::Local, Profile::Full) && !wider(Profile::Full, Profile::Full));
    }
}
