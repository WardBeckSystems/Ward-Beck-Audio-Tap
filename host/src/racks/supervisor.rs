// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The children of the supervisor: one process of the same binary for each rack, restarted when it stops, stopped
//! when the supervisor stops.
//!
//! Why a separate file: the life of the child processes is one job. table.rs keeps what this file learns; forward.rs
//! uses it.
//!
//! - Start: `ward-beck-<name> <the supervisor's arguments> --rack <name> --no-browser` (a hard link to the binary in
//!   ward-beck.processes/, first argument value `ward-beck-<name>`, command name `ward-beck-<name>` or `wb-<name>`: a
//!   process list shows the process; process id 444000 + its slot when the kernel lets the supervisor aim it), with
//!   the shared secret
//!   (WBS_RACK_TOKEN) and the supervisor's address (WBS_RACK_SUPERVISOR). Its stdin is a pipe that the supervisor
//!   holds; its stdout comes back here line by line.
//! - Ready: the child prints `WBS-RACK-READY <port>` when its private port answers. The supervisor then reads its
//!   catalogue (plugins, endpoints, services) into the table.
//! - Stop of a child that nobody asked for (a crash, a kill): it is logged, and the rack starts again after 0.5
//!   seconds, 1 second, 2 seconds … at most 30 seconds; the wait starts again at 0.5 seconds after a run of 60 seconds.
//! - Stop of the supervisor: SIGTERM to each child (it removes its sinks as before), its stdin closes, 5 seconds later
//!   a kill. A child also stops by itself when the supervisor dies: Linux sends it SIGTERM (PR_SET_PDEATHSIG), and on
//!   each operating system its stdin ends (child.rs).

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
#[cfg(not(unix))]
use std::process::ChildStdin;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::{client, table};

/// The write end of a child's stdin (the life line). On Unix a plain file, so that a rolling upgrade can hand it to
/// the supervisor's new image (roll.rs). Why: the child stops when it ends.
#[cfg(unix)]
type Life = std::fs::File;
#[cfg(not(unix))]
type Life = ChildStdin;

/// One running child: its process id, the process (None for a child that the supervisor's earlier image started:
/// roll.rs), its life line and the read end of its stdout. Why: the monitor, the roll and stop_all share them.
pub struct RackProcess {
    pub process_id: u32,
    child: Option<Child>,
    life: Option<Life>,
    /// the raw file descriptor of the read end of its stdout (-1 when none): a rolling upgrade hands it on
    pub output_descriptor: i32,
}

impl RackProcess {
    /// Gives the exit in words when the child has ended ("exit 0", "signal 9"), else None. Why: the monitor.
    pub fn try_exit(&mut self) -> Option<String> {
        if let Some(child) = self.child.as_mut() {
            return match child.try_wait() {
                Ok(Some(exit_status)) => Some(exit_text(&exit_status)),
                Ok(None) => None,
                Err(wait_error) => Some(wait_error.to_string()),
            };
        }
        #[cfg(unix)]
        {
            let mut wait_status: libc::c_int = 0;
            // SAFETY: waitpid on our own child (adopted across the execute call: still our child by process id), no
            // hang.
            let wait_result = unsafe { libc::waitpid(self.process_id as libc::pid_t, &mut wait_status, libc::WNOHANG) };
            if wait_result == 0 {
                return None;
            }
            if wait_result < 0 {
                return Some("gone".into());
            }
            if libc::WIFSIGNALED(wait_status) {
                return Some(format!("signal {}", libc::WTERMSIG(wait_status)));
            }
            Some(format!("exit {}", libc::WEXITSTATUS(wait_status)))
        }
        #[cfg(not(unix))]
        None
    }

    /// Asks the child to stop: SIGTERM (Unix) and the end of its life line. Why: stop_all and the roll.
    fn term(&mut self) {
        #[cfg(unix)]
        // SAFETY: kill with a process id that we own (our own child, not yet reaped).
        unsafe {
            libc::kill(self.process_id as libc::pid_t, libc::SIGTERM);
        }
        self.life.take();
    }

    /// Kills the child and reaps it. Why: a child that did not stop in 5 seconds.
    fn kill(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        #[cfg(unix)]
        // SAFETY: SIGKILL and waitpid on our own child.
        unsafe {
            libc::kill(self.process_id as libc::pid_t, libc::SIGKILL);
            let mut wait_status = 0;
            libc::waitpid(self.process_id as libc::pid_t, &mut wait_status, 0);
        }
    }

    /// Gives the raw file descriptor of the life line (-1 when none). Why: a rolling upgrade hands it to the new image.
    pub fn life_descriptor(&self) -> i32 {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            self.life.as_ref().map(|life_file| life_file.as_raw_fd()).unwrap_or(-1)
        }
        #[cfg(not(unix))]
        -1
    }
}

/// Stops one child: `term`, then a kill when it still runs after 5 seconds. Gives its exit. Why: the roll stops an
/// old process that nobody waits for in the monitor.
pub fn stop_process(rack: &str, mut process: RackProcess) -> String {
    process.term();
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        if let Some(exit) = process.try_exit() {
            return exit;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    wbs_log::warn("processes", &format!("bucket {rack}: pid {} still running 5 s after the stop: killed", process.process_id));
    process.kill();
    "killed".into()
}

/// Takes the running child of `rack` out of the monitor's care. Why: the roll stops it itself.
pub fn take_process(rack: &str) -> Option<RackProcess> {
    processes().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(rack)
}

/// Gives the child of `rack` to the monitor's care (it is restarted when it stops). Gives the child it replaced.
/// Why: the roll's new process takes the place of the old.
pub fn put_process(rack: &'static str, process: RackProcess) -> Option<RackProcess> {
    processes().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(rack, process)
}

/// Gives (rack, process id, life file descriptor, stdout file descriptor) of each running child. Why: the roll hands
/// them to the new image.
pub fn handover() -> Vec<(&'static str, u32, i32, i32)> {
    processes().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).iter().map(|(rack, process)| (*rack, process.process_id, process.life_descriptor(), process.output_descriptor)).collect()
}

/// The running children by rack. Why: the monitor and stop_all share them.
fn processes() -> &'static Mutex<HashMap<&'static str, RackProcess>> {
    static PROCESSES: OnceLock<Mutex<HashMap<&'static str, RackProcess>>> = OnceLock::new();
    PROCESSES.get_or_init(Default::default)
}

/// True after stop_all began: a child that stops now is not restarted. Why: the shutdown must not race the monitor.
static STOPPING: AtomicBool = AtomicBool::new(false);

/// The arguments of the supervisor, given to each child. Why: the profile and the site must be the same in each rack.
static START_ARGUMENTS: OnceLock<Vec<String>> = OnceLock::new();

/// Starts the children and the monitor thread. Why: main.rs calls it after the port answers.
pub fn start(arguments: &[String]) {
    let _ = START_ARGUMENTS.set(arguments.iter().filter(|argument| !matches!(argument.as_str(), "--local" | "--local-only" | "--telemetry")).cloned().collect());
    super::roll::install_hangup();
    // After a rolling upgrade the port waits here until the children are taken over (no network call: milliseconds).
    // Why: a page that asked before knew no process yet and got 404 for a route that the Tap has (Tap #49).
    let (done, taken) = std::sync::mpsc::channel();
    wbs_common::spawn_named("racks-supervisor", move || monitor(done));
    let _ = taken.recv_timeout(Duration::from_secs(5));
}

/// Gives the address that the children call the supervisor on (the port, on loopback when the bind is any address).
/// Why: a child calls /__rack/ there for a route, a hop or a service of another rack.
pub fn own_address() -> String {
    let bind_host = crate::http::bind_host();
    let bind_host = if bind_host == "0.0.0.0" || bind_host == "::" || bind_host.is_empty() { "127.0.0.1".to_string() } else { bind_host };
    format!("{bind_host}:{}", wbs_common::port())
}

/// The folder of the named links, beside the binary. Why: the links stay off PATH; the uninstaller removes it.
pub const LINK_FOLDER: &str = "ward-beck.processes";
/// The folder of the links before 2026-12-13 (`ward-beck-audio-tap-<rack>`). Why: the supervisor removes it.
const OLD_LINK_FOLDER: &str = "ward-beck-audio-tap.racks";

/// Gives the installed binary: WBS_TAP_BINARY (set by the supervisor before it runs from its own link), else this
/// process's file. Why: after the supervisor runs from `ward-beck.processes/ward-beck-supervisor`, current_exe is the
/// link, and the children's links must sit beside the binary, not inside the link folder.
pub fn binary() -> Option<std::path::PathBuf> {
    if let Some(binary) = std::env::var_os("WBS_TAP_BINARY").filter(|binary| !binary.is_empty()) {
        return Some(binary.into());
    }
    std::env::current_exe().ok()
}

/// Gives a hard link `<binary folder>/ward-beck.processes/ward-beck-<name>` to the binary `executable`, made again
/// when the binary is a new file (an install). None when the link cannot be made.
///
/// Why: a system monitor names a process after the file it runs (`/proc/<process id>/exe`), not its first argument value or
/// its command name (user, 2026-12-13: "the sub processes need names", "we can remove the word audio in the [process identifier] name. and tap.
/// Ward-beck=thing-that-is-doing-things"). A hard link is the same file (one inode), so the capabilities from setcap
/// and the code are the same; only the name differs. The folder keeps the links off PATH.
#[cfg(unix)]
pub fn named_link(executable: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let binary_folder = executable.parent()?;
    let link_folder = binary_folder.join(LINK_FOLDER);
    let link = link_folder.join(super::plan::executable_name(name));
    let binary_metadata = std::fs::metadata(executable).ok()?;
    if let Ok(metadata) = std::fs::metadata(&link) {
        if metadata.ino() == binary_metadata.ino() && metadata.dev() == binary_metadata.dev() {
            return Some(link);
        }
    }
    let _ = std::fs::create_dir_all(&link_folder);
    // The links of the old names go (one time): they hold the old binary's inode on disk.
    let _ = std::fs::remove_dir_all(binary_folder.join(OLD_LINK_FOLDER));
    // A new name first, then one rename over the old link: a second Tap of the same binary that starts at the same
    // moment finds the old link or the new one, never none. (A rename onto the same file does nothing: the new name
    // is removed after it.)
    static LINK_COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let fresh = link_folder.join(format!(".{}.{}.{}", super::plan::executable_name(name), std::process::id(), LINK_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let made = std::fs::hard_link(executable, &fresh).and_then(|()| std::fs::rename(&fresh, &link));
    let _ = std::fs::remove_file(&fresh);
    match made {
        Ok(()) => Some(link),
        Err(link_error) => {
            wbs_log::log_limited(wbs_log::Level::Warn, "processes", "named-link", Duration::from_secs(3600), &format!("{name}: no named link ({link_error}); the process runs as the binary itself"));
            None
        }
    }
}

/// Gives the file the child of `rack` starts from: its named link, else the binary itself.
/// Why: see `named_link`.
#[cfg(unix)]
fn rack_executable(executable: &std::path::Path, rack: &str) -> std::path::PathBuf {
    named_link(executable, rack).unwrap_or_else(|| executable.to_path_buf())
}

/// Elsewhere the child runs the binary itself. Why: Windows names a process after its executable file the same way,
/// but a hard link there is not tested yet (docs/PROCESSES.md §7).
#[cfg(not(unix))]
fn rack_executable(executable: &std::path::Path, _rack: &str) -> std::path::PathBuf {
    executable.to_path_buf()
}

/// Runs the supervisor again from its named link `ward-beck-supervisor` (same process id, same arguments), one time,
/// on Linux. Returns when the link cannot be made or the execute call fails: the supervisor then keeps its file name.
///
/// Why: a system monitor shows the file name; the supervisor is started by systemd as the installed binary
/// (ward-beck-audio-tap), and the user wants every process named ward-beck-<thing>. The execute call keeps the process
/// id, so systemd still tracks it. WBS_TAP_BINARY keeps the binary's own path for the children's links.
pub fn execute_named() {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        if std::env::var_os("WBS_TAP_BINARY").is_some() {
            return;
        }
        let Ok(executable) = std::env::current_exe() else { return };
        let Some(link) = named_link(&executable, "supervisor") else { return };
        let execute_error = Command::new(&link).arg0(super::plan::executable_name("supervisor")).args(std::env::args_os().skip(1)).env("WBS_TAP_BINARY", &executable).exec();
        eprintln!("[WARD BECK TAP] supervisor: no exec of {} ({execute_error}); it keeps the binary's name", link.display());
    }
}

/// One lock for the starts of the children. Why: the process id aim (ns_last_pid) and the fork must not interleave.
static SPAWN: Mutex<()> = Mutex::new(());

/// Asks the kernel to give the next process the process id `process_id` (writes `process_id - 1` to
/// /proc/sys/kernel/ns_last_pid). Gives false when it cannot: no CAP_CHECKPOINT_RESTORE (or CAP_SYS_ADMIN), the
/// kernel's highest process id (`pid_max`) too small, not Linux.
///
/// Why: user, 2026-12-13: "can we start all the processes with 444" (CM444 COMPUTER). The kernel gives the next free
/// process id after `ns_last_pid`. Another process can fork in between; the start never fails for this.
fn aim_process_id(process_id: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        let process_id_maximum: u32 = std::fs::read_to_string("/proc/sys/kernel/pid_max").ok().and_then(|text| text.trim().parse().ok()).unwrap_or(0);
        if process_id_maximum <= process_id {
            return false;
        }
        std::fs::write("/proc/sys/kernel/ns_last_pid", (process_id - 1).to_string()).is_ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = process_id;
        false
    }
}

/// Starts the child of `rack` and the relay of its stdout, without the table and the monitor (the roll's new process
/// waits beside the old one). Why: `spawn` and the roll start a child the same way.
pub fn launch(rack: &'static str) -> Result<RackProcess, String> {
    let executable = binary().ok_or("no binary")?;
    let mut command = Command::new(rack_executable(&executable, rack));
    command.args(START_ARGUMENTS.get().map(Vec::as_slice).unwrap_or(&[]))
        .args(["--rack", rack, "--no-browser"])
        .env("WBS_RACK_TOKEN", super::token())
        .env("WBS_RACK_SUPERVISOR", own_address())
        .env("WBS_RACK_PARENT", std::process::id().to_string())
        .env("WBS_PROCESSES", "racks")
        .env("WBS_NO_BROWSER", "1")
        .env(wbs_common::modules::ADDED_VARIABLE, wbs_common::modules::added())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    // Rings on want across the processes (docs/PROCESSES.md §3): each unborn flow writes its flow_def.json, so the
    // other processes can list it and ask its writer for its ring (/__rack/birth). WBS_RINGS_EAGER=1 (by hand) still
    // makes every ring at start.
    command.env("WBS_RINGS_LISTED", "1");
    // A process needs few HTTP (HyperText Transfer Protocol) workers: only the supervisor and the other processes call
    // it.
    if std::env::var_os("WBS_HTTP_WORKERS").is_none() {
        // A worker hears only the pulse and a birth; the master holds the STATEBASE long polls and the registry.
        let thread_count = if super::plan::worker_of(rack).is_some() { "2" } else if super::plan::is_master(rack) { "16" } else { "8" };
        command.env("WBS_HTTP_WORKERS", thread_count);
    }
    // The process in a process list: the first argument value is `ward-beck-<name>` (the arguments `ps` shows), the
    // file is the link of that name (the Name column of a system monitor), and the child names its main thread (the
    // command name; crate::racks::child::name_process).
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.arg0(super::plan::executable_name(rack));
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: prctl and getppid are async-signal-safe; nothing else runs between fork and the execute call.
        unsafe {
            let parent = libc::getpid();
            command.pre_exec(move || {
                // The child gets SIGTERM when the thread that started it (the monitor, which lives as long as the
                // supervisor) ends. If the supervisor is already gone, stop at once.
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 || libc::getppid() != parent {
                    libc::_exit(0);
                }
                Ok(())
            });
        }
    }
    // The process id 444000 + its slot (user, 2026-12-13: "start all the processes with 444"), when the kernel lets us
    // aim, and only for the Tap on the house port: a second Tap must not take the live Tap's slots
    // (plan::aims_process_ids).
    let wanted_process_id = super::plan::slot(rack).filter(|_| super::plan::aims_process_ids()).map(|slot| super::plan::process_id_for(slot, super::roll::generation()));
    let mut child = {
        let _one = SPAWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let aimed = wanted_process_id.is_some_and(aim_process_id);
        let child = command.spawn().map_err(|spawn_error| spawn_error.to_string())?;
        if let Some(wanted) = wanted_process_id {
            if !aimed {
                wbs_log::log_limited(wbs_log::Level::Info, "processes", "pid-aim", Duration::from_secs(86_400), "PIDs 444nnn: no CAP_CHECKPOINT_RESTORE (setcap cap_checkpoint_restore+ep on the binary): the kernel picks the PIDs");
            } else if child.id() != wanted {
                wbs_log::log_limited(wbs_log::Level::Info, "processes", &format!("pid-{rack}"), Duration::from_secs(3600), &format!("{rack}: PID {} (not {wanted}: taken, or another process started between)", child.id()));
            }
        }
        child
    };
    let process_id = child.id();
    crate::instance::record_child(process_id);
    #[cfg(unix)]
    let life = child.stdin.take().map(|stdin_pipe| Life::from(std::os::fd::OwnedFd::from(stdin_pipe)));
    #[cfg(not(unix))]
    let life = child.stdin.take();
    let mut output_descriptor = -1;
    if let Some(output) = child.stdout.take() {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            output_descriptor = output.as_raw_fd();
        }
        wbs_common::spawn_named("rack-stdout", move || relay(rack, process_id, output));
    }
    Ok(RackProcess { process_id, child: Some(child), life, output_descriptor })
}

/// Starts the child of `rack` and gives it to the monitor. Why: the monitor calls it at the start and for each
/// restart; the roll for a process that stops first.
pub fn spawn(rack: &'static str) -> Result<(), String> {
    let process = launch(rack)?;
    let process_id = process.process_id;
    table::update(rack, |entry| {
        entry.process_id = Some(process_id);
        entry.port = None;
        entry.started = Some(Instant::now());
    });
    processes().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(rack, process);
    // The ready line may have come before the table knew the process id (a quick child).
    apply_ready(rack, process_id);
    wbs_log::information("processes", &format!("bucket {rack}: started, pid {process_id}"));
    Ok(())
}

/// Copies the stdout of a child to the supervisor's stdout (each line marked with its rack), and catches its ready
/// line. Why: the log of the console shows each rack, and the supervisor learns the private port.
pub fn relay(rack: &'static str, process_id: u32, output: impl std::io::Read) {
    for line in BufReader::new(output).lines() {
        let Ok(line) = line else { break };
        if let Some(ready_line) = line.strip_prefix("WBS-RACK-READY ") {
            if let Ok(port) = ready_line.trim().parse::<u16>() {
                ready(rack, process_id, port);
            }
            continue;
        }
        println!("[{rack}] {line}");
    }
}

/// What a ready child told: its port and its catalogue. Why: the table (or the roll) takes it.
#[derive(Clone)]
pub struct Ready {
    pub port: u16,
    pub plugins: Vec<(String, Vec<wbs_plugin::Endpoint>)>,
    pub services: Vec<String>,
    pub version: String,
    pub binary: u64,
}

/// The ready children that nobody took yet, by process id. Why: a quick child can be ready before its starter
/// recorded it.
fn readies() -> &'static Mutex<HashMap<u32, Ready>> {
    static READIES: OnceLock<Mutex<HashMap<u32, Ready>>> = OnceLock::new();
    READIES.get_or_init(Default::default)
}

/// Records that the child `process_id` of `rack` answers on `port`, reads its catalogue and gives it to the table (or
/// the roll). Why: forward.rs can then send to it, and the master rack can make its stand-ins.
pub fn ready(rack: &'static str, process_id: u32, port: u16) {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let catalogue = client::request(address, "GET", "/__rack/catalogue", &[], b"", Duration::from_secs(10)).map(|response| response.json()).unwrap_or_default();
    let plugins: Vec<(String, Vec<wbs_plugin::Endpoint>)> = catalogue["plugins"].as_array().map(|listed| listed.iter().map(|plugin| (plugin["name"].as_str().unwrap_or("").to_string(), endpoints_of(&plugin["endpoints"]))).collect()).unwrap_or_default();
    let services: Vec<String> = catalogue["services"].as_array().map(|listed| listed.iter().filter_map(|service| service.as_str().map(String::from)).collect()).unwrap_or_default();
    let plugin_count = plugins.len();
    let ready = Ready { port, plugins, services, version: catalogue["version"].as_str().unwrap_or("").to_string(), binary: catalogue["binary"].as_u64().unwrap_or(0) };
    readies().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(process_id, ready);
    wbs_log::information("processes", &format!("bucket {rack}: ready, pid {process_id}, port {port}, {plugin_count} plugins"));
    apply_ready(rack, process_id);
}

/// Gives the ready news of `process_id` to the table when the table has that process id, else to the roll when it
/// waits for that process id. Kept for later otherwise. Why: see `readies`.
pub fn apply_ready(rack: &'static str, process_id: u32) {
    let Some(ready) = readies().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get(&process_id).cloned() else { return };
    let mut took = false;
    table::update(rack, |table_row| {
        if table_row.process_id == Some(process_id) {
            table_row.port = Some(ready.port);
            table_row.plugins = ready.plugins.clone();
            table_row.services = ready.services.clone();
            table_row.version = ready.version.clone();
            table_row.binary = ready.binary;
            took = true;
        }
    });
    if !took {
        took = super::roll::pending_ready(rack, process_id, &ready);
    }
    if took {
        readies().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(&process_id);
    }
}

/// Makes the endpoints from their JSON (JavaScript Object Notation) `[{path, get, post}]`. Why: the catalogue of a rack
/// and the table carry them.
pub fn endpoints_of(answer: &serde_json::Value) -> Vec<wbs_plugin::Endpoint> {
    answer
        .as_array()
        .map(|endpoint_list| endpoint_list.iter().filter_map(|endpoint| Some(wbs_plugin::Endpoint { path: endpoint["path"].as_str()?.to_string(), get: endpoint["get"].as_bool().unwrap_or(true), post: endpoint["post"].as_bool().unwrap_or(false) })).collect())
        .unwrap_or_default()
}

/// Stops a child of the earlier image that the new binary's plan does not have, and closes what was handed over.
pub fn stop_unplanned(process_id: u32, life: i32, output_descriptor: i32) {
    #[cfg(unix)]
    {
        use std::os::unix::io::FromRawFd;
        // SAFETY: the earlier image handed these file descriptors over for this child, and nothing else owns them.
        let life = (life >= 0).then(|| unsafe { Life::from_raw_fd(life) });
        if output_descriptor >= 0 {
            drop(unsafe { std::fs::File::from_raw_fd(output_descriptor) });
        }
        let process = RackProcess { process_id, child: None, life, output_descriptor: -1 };
        wbs_common::spawn_named("rack-unplanned", move || {
            stop_process("unplanned", process);
        });
    }
    #[cfg(not(unix))]
    let _ = (process_id, life, output_descriptor);
}

/// Takes over the children that the supervisor's earlier image started (a rolling upgrade ran the new binary in
/// place: roll.rs hands each child's process id, port, life line and stdout over in WBS_ADOPT). Gives their racks.
/// Why: the children go on; only the supervisor got its new binary.
fn adopt() -> Vec<&'static str> {
    let mut out = Vec::new();
    for (rack, process_id, port, life, output_descriptor) in super::roll::adopted() {
        #[cfg(unix)]
        {
            use std::os::unix::io::FromRawFd;
            // SAFETY: the earlier image handed these file descriptors over for this child (close-on-exec off), and
            // nothing else owns them in this image.
            super::roll::close_on_execute(life);
            super::roll::close_on_execute(output_descriptor);
            let life = (life >= 0).then(|| unsafe { Life::from_raw_fd(life) });
            if output_descriptor >= 0 {
                let output = unsafe { std::fs::File::from_raw_fd(output_descriptor) };
                wbs_common::spawn_named("rack-stdout", move || relay(rack, process_id, output));
            }
            // The port is known: the process answers at once; its catalogue follows (`ready`).
            table::update(rack, |entry| {
                entry.process_id = Some(process_id);
                entry.port = (port != 0).then_some(port);
                entry.started = Some(Instant::now());
            });
            processes().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(rack, RackProcess { process_id, child: None, life, output_descriptor });
            // A lazy rack that runs was wanted: it stays in the care of the monitor and the next roll (#38).
            woken_set().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(rack);
            if port != 0 {
                wbs_common::spawn_named("rack-adopt", move || ready(rack, process_id, port));
            }
            // A process that the install choice no longer has stops (Ward-Beck-Audio-Tap#84).
            if !super::plan::find(rack).is_some_and(super::plan::chosen) {
                if let Some(process) = take_process(rack) {
                    wbs_common::spawn_named("rack-left-out", move || {
                        stop_process(rack, process);
                    });
                }
                continue;
            }
            out.push(rack);
        }
        #[cfg(not(unix))]
        let _ = (rack, process_id, port, life, output_descriptor);
    }
    if !out.is_empty() {
        wbs_log::information("processes", &format!("supervisor: new binary, {} processes taken over", out.len()));
    }
    out
}

/// The wait before the next start of a rack that stopped `restart_count` times in a row: 0.5 seconds, 1 second, 2
/// seconds … at most 30 seconds. Why: a rack that stops at once must not take the CPU (Central Processing Unit) with
/// starts.
fn backoff(restart_count: u32) -> Duration {
    Duration::from_millis((500u64 << restart_count.min(6)).min(30_000))
}

/// The lazy racks (racks.toml `lazy`) that a plugin wanted: started, and from then on restarted as any other.
/// Why: a lazy rack starts one time, on its first want (Ward-Beck-Audio-Tap#38).
fn woken_set() -> &'static Mutex<std::collections::HashSet<&'static str>> {
    static WOKEN_RACKS: OnceLock<Mutex<std::collections::HashSet<&'static str>>> = OnceLock::new();
    WOKEN_RACKS.get_or_init(Default::default)
}

/// Tells if the lazy rack `rack` was wanted (it runs, or restarts). Why: GET /api/processes tells an asleep rack
/// from a stopped one.
pub fn woken(rack: &str) -> bool {
    woken_set().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).contains(rack)
}

/// The lazy racks wanted since the monitor's last pass: the monitor starts them. Why: a child must be started by the
/// monitor thread, which lives as long as the supervisor (PR_SET_PDEATHSIG follows the thread that forked), not by
/// the HTTP (HyperText Transfer Protocol) worker that heard the want.
static WANTED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// Asks for the lazy rack `rack` to run (GET /__rack/wake): on its first want the monitor starts it within 200
/// milliseconds.
/// Gives Ok(true) when this want starts it, Ok(false) when it already runs or starts (or is not lazy: it started at
/// boot), Err when there is no such rack or the Tap stops.
///
/// Why: Ward-Beck-Audio-Tap#38: the intercom endpoints with nothing routed to them have no process; COMS wants one
/// when it gets a receiver.
pub fn wake(rack: &str) -> Result<bool, String> {
    let Some(planned) = super::plan::find(rack) else { return Err(format!("no bucket {rack}")) };
    let rack: &'static str = planned.name;
    if !super::plan::is_lazy(rack) {
        return Ok(false);
    }
    if STOPPING.load(Ordering::Acquire) {
        return Err("the Tap stops".into());
    }
    // One start: the first want inserts; a rack that runs already (adopted after a rolling upgrade) only joins.
    let running = processes().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).contains_key(rack);
    if !woken_set().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(rack) || running {
        return Ok(false);
    }
    WANTED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(rack);
    wbs_log::information("processes", &format!("bucket {rack}: wanted, starts (lazy)"));
    Ok(true)
}

/// Puts the lazy rack `rack` to sleep (GET /__rack/sleep): its process gets the stop, and the monitor does not start it
/// again before the next want. Gives Ok(true) when a process stops, Ok(false) when none runs or the rack is not lazy,
/// Err when there is no such rack, a roll runs, or the Tap stops.
///
/// Why: Ward-Beck-Audio-Tap#38: an intercom endpoint whose receiver was taken away ran on with nothing to do. The
/// process stays in `processes` until it ended, so a want in between starts the new one after the old one, never
/// beside it.
pub fn sleep(rack: &str) -> Result<bool, String> {
    let Some(planned) = super::plan::find(rack) else { return Err(format!("no bucket {rack}")) };
    let rack: &'static str = planned.name;
    if !super::plan::is_lazy(rack) {
        return Ok(false);
    }
    if STOPPING.load(Ordering::Acquire) || super::roll::running() {
        return Err("the Tap stops or rolls".into());
    }
    let was = woken_set().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(rack);
    WANTED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).retain(|wanted| *wanted != rack);
    let mut running = processes().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(process) = running.get_mut(rack) else { return Ok(false) };
    if was {
        wbs_log::information("processes", &format!("bucket {rack}: no longer wanted, stops (lazy)"));
    }
    process.term();
    Ok(true)
}

/// Starts the processes that the modules `names` add to the running choice. No running process is stopped, restarted
/// or changed: each new one gets its row in the table and is started by the monitor (a lazy one on its first want).
/// Gives the names of the added processes.
pub fn add_modules(names: &[String]) -> Result<Vec<&'static str>, String> {
    if STOPPING.load(Ordering::Acquire) || super::roll::running() {
        return Err("the Tap stops or rolls: start again in a moment".into());
    }
    let before = super::plan::racks();
    wbs_common::modules::add(names);
    let added: Vec<&'static str> = super::plan::racks().into_iter().filter(|rack| !before.contains(rack)).collect();
    for &rack in &added {
        table::add(rack);
        if !super::plan::is_lazy(rack) {
            WANTED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(rack);
        }
    }
    Ok(added)
}

/// Gives the lazy racks wanted since the last call, for the monitor to start. Why: see `WANTED`.
fn take_wanted() -> Vec<&'static str> {
    std::mem::take(&mut *WANTED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
}

/// Gives the racks that the boot starts: every rack of the plan but the adopted ones and the lazy ones (they start on
/// their first want, `wake`). Why: see `boot` and `wake`.
fn boot_order(adopted: &[&'static str]) -> Vec<&'static str> {
    super::plan::racks().into_iter().filter(|rack| !adopted.contains(rack) && !super::plan::is_lazy(rack)).collect()
}

/// The racks started together at boot, after the master and the engine. Why (#39): see `boot`.
const BOOT_BATCH: usize = 8;
/// The longest wait for a boot batch to answer before the next batch starts. Why (#39): see `boot`.
const BOOT_WAIT: Duration = Duration::from_secs(1);
/// True while the boot starts the racks batch by batch. Why: forward.rs waits for a rack that is not started yet.
static BOOTING: AtomicBool = AtomicBool::new(true);

/// Tells if the supervisor still starts the racks of the boot. Why: forward.rs `starting` waits for such a rack
/// (no process id yet) as for one that starts, instead of answering 503.
pub fn booting() -> bool {
    BOOTING.load(Ordering::Acquire)
}

/// Starts the racks of the boot: the master and the engine first, then the rest in batches of 8; each batch waits
/// until its racks answer (a port) or 1 second. A rack that cannot start goes to `due`.
///
/// Why (#39): all ~80 processes at once filled the supervisor's workers with their first births, routes and service
/// calls; pages got 503 after 10 seconds in the queue and the audio threads stalled. A few at a time keeps the queue short.
fn boot(adopted: &[&'static str], due: &mut HashMap<&'static str, Instant>) {
    let mut order = boot_order(adopted);
    let count = order.len();
    let first = |rack: &&'static str| super::plan::is_master(rack) || *rack == "engine";
    let lead: Vec<&'static str> = order.iter().copied().filter(first).collect();
    order.retain(|rack| !first(rack));
    let boot_start = Instant::now();
    for batch in std::iter::once(lead.as_slice()).chain(order.chunks(BOOT_BATCH)) {
        if STOPPING.load(Ordering::Acquire) {
            break;
        }
        let mut started = Vec::new();
        for &rack in batch {
            match spawn(rack) {
                Ok(()) => started.push(rack),
                Err(spawn_error) => {
                    wbs_log::error("processes", &format!("bucket {rack}: cannot start: {spawn_error}"));
                    due.insert(rack, Instant::now() + backoff(0));
                }
            }
        }
        let end = Instant::now() + BOOT_WAIT;
        while Instant::now() < end && !STOPPING.load(Ordering::Acquire) && !started.iter().all(|rack| table::address(rack).is_some()) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    BOOTING.store(false, Ordering::Release);
    let lazy = super::plan::racks().into_iter().filter(|rack| super::plan::is_lazy(rack) && !adopted.contains(rack)).count();
    let choice = wbs_common::modules::current();
    if choice.limited() {
        wbs_log::information("processes", &format!("supervisor: the install choice ({}): {} processes of the plan are left out", choice.asked.join(", "), super::plan::PLAN.len() - super::plan::racks().len()));
    }
    wbs_log::information("processes", &format!("supervisor: boot started {count} processes in {:.1} s; {lazy} lazy ones start on their first want", boot_start.elapsed().as_secs_f64()));
}

/// Starts each rack, then watches them each 200 milliseconds and starts again a rack that stopped. It tells `taken` when it has
/// the children of the earlier image. Why: see the file comment and `start`.
fn monitor(taken: std::sync::mpsc::Sender<()>) {
    let mut due: HashMap<&'static str, Instant> = HashMap::new();
    let mut quick: HashMap<&'static str, u32> = HashMap::new();
    let adopted = adopt();
    let _ = taken.send(());
    boot(&adopted, &mut due);
    while !STOPPING.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(200));
        let mut gone: Vec<(&'static str, String, Duration)> = Vec::new();
        {
            let mut running = processes().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            for (rack, process) in running.iter_mut() {
                if let Some(why) = process.try_exit() {
                    let up = table::all().iter().find(|entry| entry.name == *rack).and_then(|entry| entry.started).map(|started| started.elapsed()).unwrap_or_default();
                    gone.push((rack, why, up));
                }
            }
            for (rack, _, _) in &gone {
                running.remove(rack);
            }
        }
        if STOPPING.load(Ordering::Acquire) {
            break;
        }
        // A lazy rack put to sleep does not wait for a new start.
        due.retain(|rack, _| !super::plan::is_lazy(rack) || woken(rack));
        for (rack, why, up) in gone {
            if super::plan::is_lazy(rack) && !woken(rack) {
                // Put to sleep (`sleep`): it stops by design and starts on its next want.
                if let Some(address) = table::address(rack) {
                    client::forget(address);
                }
                table::update(rack, |entry| {
                    entry.port = None;
                    entry.process_id = None;
                });
                wbs_log::information("processes", &format!("bucket {rack}: asleep ({why}) after {:.1} s", up.as_secs_f64()));
                continue;
            }
            let restart_count = if up >= Duration::from_secs(60) { 0 } else { quick.get(rack).copied().unwrap_or(0) + 1 };
            quick.insert(rack, restart_count);
            let wait = backoff(restart_count.saturating_sub(1));
            if let Some(address) = table::address(rack) {
                client::forget(address);
            }
            table::update(rack, |entry| {
                entry.port = None;
                entry.process_id = None;
                entry.restarts += 1;
                entry.last_exit = Some((why.clone(), wbs_common::now_seconds()));
            });
            wbs_log::warn("processes", &format!("bucket {rack}: stopped ({why}) after {:.1} s; start again in {:.1} s", up.as_secs_f64(), wait.as_secs_f64()));
            due.insert(rack, Instant::now() + wait);
        }
        // A rolling upgrade goes one step (roll.rs).
        super::roll::tick();
        let now = Instant::now();
        // The lazy racks wanted since the last pass (`wake`): they start now, or after a back-off when they cannot.
        for rack in take_wanted() {
            if processes().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).contains_key(rack) || due.contains_key(rack) {
                continue;
            }
            if let Err(spawn_error) = spawn(rack) {
                wbs_log::error("processes", &format!("bucket {rack}: wanted, cannot start: {spawn_error}"));
                due.insert(rack, now + backoff(0));
            }
        }
        let start: Vec<&'static str> = due.iter().filter(|(_, due_at)| **due_at <= now).map(|(rack, _)| *rack).collect();
        for rack in start {
            due.remove(rack);
            // A roll or a want started it meanwhile: a second process of one bucket is never started.
            if processes().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).contains_key(rack) {
                continue;
            }
            if let Err(spawn_error) = spawn(rack) {
                wbs_log::error("processes", &format!("bucket {rack}: cannot start again: {spawn_error}"));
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
fn exit_text(exit_status: &std::process::ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = exit_status.signal() {
            return format!("signal {signal}");
        }
    }
    match exit_status.code() {
        Some(code) => format!("exit {code}"),
        None => "stopped".into(),
    }
}

/// Stops each child: SIGTERM (Unix) and the end of its stdin, then a kill of each child that still runs after 5
/// seconds.
/// Why: the supervisor's stop must stop the whole Tap and leave no child behind.
pub fn stop_all() {
    if STOPPING.swap(true, Ordering::AcqRel) {
        return;
    }
    let mut running = processes().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // A roll's new process that is not ready yet stops too.
    if let Some((rack, pending)) = super::roll::take_pending() {
        running.insert(rack, pending);
    }
    for process in running.values_mut() {
        process.term();
    }
    let mut ended: std::collections::HashSet<&'static str> = Default::default();
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        for (rack, process) in running.iter_mut() {
            if !ended.contains(rack) && process.try_exit().is_some() {
                ended.insert(rack);
            }
        }
        if ended.len() == running.len() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    for (rack, process) in running.iter_mut() {
        if !ended.contains(rack) {
            wbs_log::warn("processes", &format!("bucket {rack}: still running 5 s after the stop: killed"));
            process.kill();
        }
    }
    running.clear();
}

#[cfg(test)]
mod tests {
    #[test]
    fn backoff_grows_to_30_seconds() {
        assert_eq!(super::backoff(0).as_millis(), 500);
        assert_eq!(super::backoff(1).as_millis(), 1000);
        assert_eq!(super::backoff(9).as_millis(), 30_000);
    }

    /// The boot leaves the lazy racks (the intercom endpoints) to their first want, and an adopted rack to its
    /// old process. Why: Ward-Beck-Audio-Tap#38.
    #[test]
    fn boot_leaves_the_lazy_racks() {
        let order = super::boot_order(&["router"]);
        assert!(!order.contains(&"router"), "adopted");
        assert!(order.contains(&"coms") && order.contains(&"engine"));
        for rack in super::super::plan::LAZY {
            assert!(!order.contains(rack), "{rack} starts on want");
        }
        assert_eq!(super::wake("router"), Ok(false), "not lazy: it started at boot");
        assert!(super::wake("no-such-rack").is_err());
        // The first want of a lazy rack queues its start for the monitor; a second want does not start it again.
        assert_eq!(super::wake("turret-5"), Ok(true));
        assert_eq!(super::wake("turret-5"), Ok(false));
        assert!(super::woken("turret-5") && !super::woken("turret-6"));
        assert_eq!(super::take_wanted(), vec!["turret-5"]);
        assert!(super::take_wanted().is_empty());
        // No longer wanted: asleep again, and the next want starts it again.
        assert_eq!(super::wake("turret-7"), Ok(true));
        assert_eq!(super::sleep("turret-7"), Ok(false), "no process yet: only the want goes");
        assert!(!super::woken("turret-7") && super::take_wanted().is_empty());
        assert_eq!(super::wake("turret-7"), Ok(true));
        assert_eq!(super::take_wanted(), vec!["turret-7"]);
        assert_eq!(super::sleep("router"), Ok(false), "not lazy: it never sleeps");
        assert!(super::sleep("no-such-rack").is_err());
    }

    /// Without CAP_CHECKPOINT_RESTORE (the test binary has no capabilities) the aim gives false and changes nothing;
    /// a process id above the kernel's highest (`pid_max`) is refused before the write. The spawn goes on with the
    /// process id the kernel gives.
    #[test]
    fn aim_without_the_capability_falls_back() {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let effective_capabilities = status.lines().find(|line| line.starts_with("CapEff:")).map(|line| line.split_whitespace().nth(1).unwrap_or("0").to_string());
        let has = effective_capabilities.as_deref().and_then(|hexadecimal| u64::from_str_radix(hexadecimal, 16).ok()).is_some_and(|mask| mask & (1 << 40 | 1 << 21) != 0);
        if !has {
            assert!(!super::aim_process_id(444_001), "no capability: no aim");
        }
        assert!(!super::aim_process_id(u32::MAX), "above pid_max: no aim");
        // A child still starts: the fallback is the kernel's own process id.
        let finished = std::process::Command::new("true").spawn().and_then(|mut child| child.wait());
        assert!(finished.is_ok());
    }

    /// Taps of one binary that start at the same moment all get the named link. Why: the second start found the link
    /// there, gave up and kept the binary's name (CI, 2026-12-17).
    #[cfg(unix)]
    #[test]
    fn starts_at_the_same_moment_all_get_the_link() {
        let folder = std::env::temp_dir().join(format!("wbs-named-link-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let executable = folder.join("tap");
        std::fs::write(&executable, "x").unwrap();
        for _ in 0..200 {
            // The links of the binary before the install are still there.
            let link = folder.join(super::LINK_FOLDER).join(super::super::plan::executable_name("supervisor"));
            let _ = std::fs::remove_dir_all(folder.join(super::LINK_FOLDER));
            std::fs::create_dir_all(folder.join(super::LINK_FOLDER)).unwrap();
            std::fs::write(&link, "old").unwrap();
            let go = std::sync::Barrier::new(8);
            std::thread::scope(|scope| {
                let all: Vec<_> = (0..8).map(|_| scope.spawn(|| { go.wait(); super::named_link(&executable, "supervisor").and_then(|found| std::fs::read(found).ok()) })).collect();
                assert!(all.into_iter().all(|starter| starter.join().unwrap().as_deref() == Some(b"x")), "each start can run the new file from its link");
            });
        }
        let _ = std::fs::remove_dir_all(&folder);
    }
}
