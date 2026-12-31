// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The rolling upgrade: when a new binary is installed while the split Tap runs, the supervisor replaces its children
//! one at a time, then runs the new binary itself in place. The port never closes.
//!
//! User, 2026-12-13: "when the installation of the new tap happens, each process should be replaced one at a time".
//!
//! Why a separate file: the upgrade is one job. supervisor.rs gives the parts (launch, ready, stop, hand over); this
//! file decides the order and each step. The monitor thread calls `tick` each 200 milliseconds, so every child is
//! started by that one thread (PR_SET_PDEATHSIG follows the thread that started the child, and that thread survives
//! the execute call).
//!
//! - Start: `POST /api/processes/upgrade`, SIGHUP to the supervisor (install.sh does one of them after setcap), or the
//!   binary file has a new inode and has not changed for 5 seconds (WBS_ROLL_WATCH=0 turns this off).
//! - Order: the plan backwards: the worker processes (lines, panels, turrets) first, the engine (the audio core) last
//!   of the children, the supervisor after them.
//! - A step: the new process for the slot starts from a new hard link to the new binary, waits until it is ready, takes
//!   the routes (the table), and then the old one stops (1 second later, so its answers in flight end). A process of
//!   racks.toml `stop_first` (it holds a fixed port, the rings or a device) stops first, then its new one starts;
//!   requests to it wait meanwhile (forward.rs `starting`).
//! - A failure (the new process stops, or is not ready in 60 seconds): the new one stops, the old one keeps running (for a
//!   stop-first process: the new one stays under the monitor's restarts), and the roll stops there. The log says so.
//! - The supervisor last: the accept thread stops taking connections (they wait in the socket's queue), the answers in
//!   flight end, and the supervisor runs the new binary with an execute call (same process id, so systemd keeps it).
//!   It hands over the listening socket (WBS_LISTEN_FD), each child's process id, port, life line and stdout
//!   (WBS_ADOPT), the shared secret, the process id generation and this log. The children go on.
//! - Process ids: each roll is the next generation: the new process of slot `slot` aims at 444000 + 200 × (generation
//!   modulo 5) + slot (plan.rs).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::supervisor::{self, RackProcess, Ready};
use super::{client, plan, table};

/// The wait for a new process to be ready. Why: a busy machine starts a process in seconds, not minutes.
const READY_WAIT: Duration = Duration::from_secs(60);

/// The generation of the processes: 0 at the first start, +1 for each roll. Why: the process id aim
/// (plan::process_id_for).
static GENERATION: AtomicU32 = AtomicU32::new(0);

/// Gives the generation of the processes. Why: supervisor.rs aims each new process id with it.
pub fn generation() -> u32 {
    GENERATION.load(Ordering::Acquire)
}

/// A roll was asked for (the API, SIGHUP, the watch). Why: `tick` starts it in the monitor thread.
static REQUEST: AtomicBool = AtomicBool::new(false);
/// The reason of the asked roll. Why: the log and /api/processes say why it ran.
static WHY: Mutex<String> = Mutex::new(String::new());

/// A new install choice was saved (POST /api/modules). Why: `tick` applies it in the monitor thread.
static NEW_CHOICE: AtomicBool = AtomicBool::new(false);

/// Tells if a saved install choice can be applied while the Tap runs, else why not. Why: POST /api/modules answers it;
/// the listening port and the running processes are handed over by an execute call, which Linux has.
pub fn can_apply_choice() -> Result<(), &'static str> {
    if !cfg!(target_os = "linux") || !super::is_supervisor() || LISTENER.load(Ordering::Acquire) < 0 {
        return Err("restart the Tap to apply it");
    }
    // A process that starts now would be handed over before it said its port.
    let starting = table::all().iter().any(|entry| entry.port.is_none() && (!plan::is_lazy(entry.name) || supervisor::woken(entry.name)));
    if running() || supervisor::booting() || starting {
        return Err("the Tap is still starting processes: try again in a moment");
    }
    Ok(())
}

/// Asks the monitor to apply the saved install choice. Why: see `apply_choice`.
pub fn request_choice() {
    NEW_CHOICE.store(true, Ordering::Release);
}

/// Applies the saved install choice (Ward-Beck-Audio-Tap#84): the supervisor runs itself again with the children handed
/// over, as at the end of a roll. The new image reads tap.json: it stops the processes left out (`adopt`) and starts the
/// ones added (`boot`); every other process runs on. Two processes start again with it: the master (its parameter
/// registry has the modules of the old choice) and the patchbay (/api/version says which views are left out).
fn apply_choice() {
    // The answer to the POST that asked goes out before the port drains.
    std::thread::sleep(Duration::from_millis(300));
    // A hosted page that asked reads the outcome from this process (crate::confirm), before the Tap runs itself again.
    crate::confirm::wait_for_readers();
    let restart = [plan::MASTER, "patchbay"];
    for rack in restart {
        if let Some(old) = supervisor::take_process(rack) {
            supervisor::stop_process(rack, old);
        }
        table::update(rack, |entry| {
            entry.process_id = None;
            entry.port = None;
        });
    }
    if let Err(execute_error) = execute_supervisor(&[], "a new install choice", wbs_common::now_seconds()) {
        wbs_log::warn("roll", &format!("the new install choice waits for a restart of the Tap: {execute_error}"));
        for rack in restart {
            if let Err(spawn_error) = supervisor::spawn(rack) {
                wbs_log::error("roll", &format!("{rack}: cannot start again: {spawn_error}"));
            }
        }
    }
}

/// The raw file descriptor of the main port's listening socket (-1: none). Why: the execute call hands it to the new
/// image.
static LISTENER: AtomicI32 = AtomicI32::new(-1);

/// Keeps the raw file descriptor of the main port's listening socket. Why: see LISTENER; http.rs calls it after the
/// bind.
pub fn keep_listener(listener_descriptor: i32) {
    LISTENER.store(listener_descriptor, Ordering::Release);
}

/// Tells if a roll runs now. Why: a lazy rack is not put to sleep while the roll replaces the processes.
pub fn running() -> bool {
    STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).roll.is_some()
}

/// Asks for a rolling upgrade. Gives false when one runs already or the Tap is not split. Why: the API and SIGHUP.
pub fn request(why: &str) -> bool {
    if !super::is_supervisor() || STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).roll.is_some() {
        return false;
    }
    *WHY.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = why.to_string();
    REQUEST.store(true, Ordering::Release);
    true
}

/// The SIGHUP (hang-up signal) flag of the supervisor. Why: install.sh can send SIGHUP; `tick` reads the flag.
static HANGUP: OnceLock<Arc<AtomicBool>> = OnceLock::new();

/// Makes SIGHUP ask for a roll (the supervisor only). Why: see HANGUP.
pub fn install_hangup() {
    #[cfg(unix)]
    {
        let flag = HANGUP.get_or_init(|| Arc::new(AtomicBool::new(false))).clone();
        if let Err(register_error) = signal_hook::flag::register(signal_hook::consts::SIGHUP, flag) {
            wbs_log::warn("roll", &format!("no SIGHUP handler: {register_error}"));
        }
    }
}

/// One finished step, for the log and /api/processes. Why: a person sees what the roll did, in order.
#[derive(Clone, Debug)]
pub struct Done {
    pub name: String,
    pub mode: String,
    pub old_process_id: Option<u32>,
    pub new_process_id: Option<u32>,
    /// unix seconds of the step's start and end
    pub start: f64,
    pub end: f64,
    pub ok: bool,
    pub note: String,
}

impl Done {
    /// Gives the step as JSON (JavaScript Object Notation). Why: /api/processes and the hand-over to the new image.
    fn to_json(&self) -> Value {
        json!({"name": self.name, "mode": self.mode, "old_pid": self.old_process_id, "new_pid": self.new_process_id, "start": self.start, "end": self.end, "ok": self.ok, "note": self.note})
    }
    /// Reads a step from its JSON. Why: the new image shows the log of the roll that started it.
    fn from_json(step: &Value) -> Done {
        let process_id = |key: &str| step[key].as_u64().map(|number| number as u32);
        Done {
            name: step["name"].as_str().unwrap_or("").into(),
            mode: step["mode"].as_str().unwrap_or("").into(),
            old_process_id: process_id("old_pid"),
            new_process_id: process_id("new_pid"),
            start: step["start"].as_f64().unwrap_or(0.0),
            end: step["end"].as_f64().unwrap_or(0.0),
            ok: step["ok"].as_bool().unwrap_or(false),
            note: step["note"].as_str().unwrap_or("").into(),
        }
    }
}

/// The step that runs now. Why: `tick` moves it on.
struct Step {
    rack: &'static str,
    stop_first: bool,
    old_process_id: Option<u32>,
    new_process_id: Option<u32>,
    begun: Instant,
    start: f64,
}

/// A roll that runs. Why: `tick` works on it.
struct Roll {
    queue: VecDeque<&'static str>,
    step: Option<Step>,
}

/// The old processes of overlap steps that have not stopped yet. Why: the execute call of the supervisor would end the
/// thread that stops them, and leave them running.
static STOPPING_OLD: AtomicU32 = AtomicU32::new(0);

/// The state of the rolls: the one that runs, the log of the last one and its result. Why: /api/processes shows it.
#[derive(Default)]
struct State {
    roll: Option<Roll>,
    log: Vec<Done>,
    result: String,
    why: String,
    started: f64,
    /// a binary that failed to roll is not tried again by the watch
    failed_inode: u64,
}

static STATE: Mutex<State> = Mutex::new(State { roll: None, log: Vec::new(), result: String::new(), why: String::new(), started: 0.0, failed_inode: 0 });

/// The new process of an overlap step, until it takes the routes. Why: supervisor.rs gives it its ready news, and
/// stop_all stops it.
struct Pending {
    rack: &'static str,
    process: Option<RackProcess>,
    ready: Option<Ready>,
}

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);

/// Takes the ready news of `process_id` when it is the roll's new process of `rack`. Gives true when taken. Why:
/// supervisor::apply_ready calls it for a ready child that the table does not know yet.
pub fn pending_ready(rack: &str, process_id: u32, ready: &Ready) -> bool {
    let mut pending = PENDING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match pending.as_mut() {
        Some(waiting) if waiting.rack == rack && waiting.process.as_ref().is_some_and(|process| process.process_id == process_id) => {
            waiting.ready = Some(ready.clone());
            true
        }
        _ => false,
    }
}

/// Takes the roll's new process out (for stop_all). Why: the stop of the supervisor must leave no child.
pub fn take_pending() -> Option<(&'static str, RackProcess)> {
    let mut pending = PENDING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let waiting = pending.take()?;
    Some((waiting.rack, waiting.process?))
}

/// Gives (inode, change time) of the installed binary. Why: the watch sees a new file, and waits until it is still.
fn binary_stamp() -> Option<(u64, i64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = std::fs::metadata(supervisor::binary()?).ok()?;
        Some((metadata.ino(), metadata.ctime()))
    }
    #[cfg(not(unix))]
    None
}

/// Watches the binary each 2 seconds: a new inode that has not changed for 5 seconds asks for a roll. Why: an install
/// that does not call the API (Application Programming Interface) still gets the new binary into each process; the 5
/// seconds let setcap finish first.
fn watch() {
    static LAST: Mutex<Option<(Instant, Option<(u64, i64)>, Instant)>> = Mutex::new(None);
    static RUNNING: OnceLock<u64> = OnceLock::new();
    if std::env::var("WBS_ROLL_WATCH").is_ok_and(|setting| setting == "0") {
        return;
    }
    let running = *RUNNING.get_or_init(super::binary_id);
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = Instant::now();
    if last.as_ref().is_some_and(|(looked_at, _, _)| now.duration_since(*looked_at) < Duration::from_secs(2)) {
        return;
    }
    let stamp = binary_stamp();
    let since = match last.as_ref() {
        Some((_, last_stamp, since)) if *last_stamp == stamp => *since,
        _ => now,
    };
    *last = Some((now, stamp, since));
    let Some((inode, _)) = stamp else { return };
    let failed = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).failed_inode;
    if running != 0 && inode != running && inode != failed && now.duration_since(since) >= Duration::from_secs(5) {
        request("the installed binary is a new file");
    }
}

/// Moves the roll on by one step, or starts one that was asked for. Runs in the monitor thread. Why: see the file
/// comment.
pub fn tick() {
    if !super::is_supervisor() {
        return;
    }
    if HANGUP.get().is_some_and(|flag| flag.swap(false, Ordering::AcqRel)) {
        request("SIGHUP");
    }
    watch();
    if NEW_CHOICE.swap(false, Ordering::AcqRel) && !running() {
        apply_choice();
        return;
    }
    if REQUEST.swap(false, Ordering::AcqRel) {
        begin();
    }
    // The step that runs, or the next one.
    let (rack, step_running) = {
        let state = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(roll) = state.roll.as_ref() else { return };
        match roll.step.as_ref() {
            Some(step) => (Some(step.rack), true),
            None => (roll.queue.front().copied(), false),
        }
    };
    match (rack, step_running) {
        (None, _) if STOPPING_OLD.load(Ordering::Acquire) == 0 => finish(),
        (None, _) => {}
        (Some(rack), false) => start_step(rack),
        (Some(_), true) => progress(),
    }
}

/// Starts a roll: the next generation, every process in the plan backwards. Why: see the file comment.
fn begin() {
    let why = WHY.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
    let mut state = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if state.roll.is_some() {
        return;
    }
    GENERATION.fetch_add(1, Ordering::AcqRel);
    // A lazy rack that nobody wanted yet has no process to replace: it starts from the new binary on its want (#38).
    let asleep = |rack: &&'static str| plan::is_lazy(rack) && !supervisor::woken(rack) && table::all().iter().any(|entry| entry.name == *rack && entry.process_id.is_none());
    let mut queue: VecDeque<&'static str> = plan::racks().into_iter().filter(|rack| !asleep(rack)).collect();
    queue = queue.into_iter().rev().collect();
    state.roll = Some(Roll { queue, step: None });
    state.log.clear();
    state.result = "rolling".into();
    state.why = why.clone();
    state.started = wbs_common::now_seconds();
    wbs_log::information("roll", &format!("rolling upgrade ({why}): {} processes one at a time, then the supervisor; PID generation {}", plan::racks().len(), generation()));
}

/// Starts the step of `rack`: its new process beside the old one, or (stop-first) the old one stops and the new one
/// starts. Why: see the file comment.
fn start_step(rack: &'static str) {
    let stop_first = plan::stops_first(rack);
    let old_process_id = table::all().iter().find(|entry| entry.name == rack).and_then(|entry| entry.process_id);
    let mut step = Step { rack, stop_first, old_process_id, new_process_id: None, begun: Instant::now(), start: wbs_common::now_seconds() };
    {
        let mut state = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(roll) = state.roll.as_mut() {
            roll.queue.pop_front();
        }
    }
    let old_text = old_process_id.map(|process_id| process_id.to_string()).unwrap_or("-".into());
    if stop_first {
        wbs_log::information("roll", &format!("{rack}: stop pid {old_text} first (it holds a port, the rings or a device), then start the new one"));
        table::update(rack, |entry| entry.rolling = true);
        if let Some(address) = table::address(rack) {
            client::forget(address);
        }
        table::update(rack, |entry| {
            entry.process_id = None;
            entry.port = None;
        });
        if let Some(old) = supervisor::take_process(rack) {
            let exit = supervisor::stop_process(rack, old);
            wbs_log::information("roll", &format!("{rack}: old process stopped ({exit})"));
        }
        match supervisor::spawn(rack) {
            Ok(()) => step.new_process_id = table::all().iter().find(|entry| entry.name == rack).and_then(|entry| entry.process_id),
            Err(spawn_error) => {
                table::update(rack, |entry| entry.rolling = false);
                return fail(step, &format!("cannot start: {spawn_error}"));
            }
        }
    } else {
        match supervisor::launch(rack) {
            Ok(process) => {
                let process_id = process.process_id;
                step.new_process_id = Some(process_id);
                wbs_log::information("roll", &format!("{rack}: new process pid {process_id} starts beside pid {old_text}"));
                *PENDING.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Pending { rack, process: Some(process), ready: None });
                supervisor::apply_ready(rack, process_id);
            }
            Err(launch_error) => return fail(step, &format!("cannot start: {launch_error}")),
        }
    }
    keep(step);
}

/// Checks the step that runs: the new process ready (then it takes over), stopped or late (then the roll fails).
/// Why: see the file comment.
fn progress() {
    let step = {
        let mut state = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        match state.roll.as_mut().and_then(|roll| roll.step.take()) {
            Some(step) => step,
            None => return,
        }
    };
    let rack = step.rack;
    if step.stop_first {
        let entry = table::all().into_iter().find(|entry| entry.name == rack);
        if entry.as_ref().is_some_and(|entry| entry.port.is_some() && entry.process_id == step.new_process_id) {
            table::update(rack, |entry| entry.rolling = false);
            return done(step, true, "");
        }
        if step.begun.elapsed() > READY_WAIT {
            table::update(rack, |entry| entry.rolling = false);
            return fail(step, "the new process was not ready in 60 s (it stays under the restarts)");
        }
        return keep(step);
    }
    // Overlap: the new process is ready → it takes the routes, then the old one stops.
    let mut pending_lock = PENDING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(pending) = pending_lock.as_mut() else { return fail(step, "the new process is gone") };
    if let Some(ready) = pending.ready.take() {
        let new_process = pending.process.take();
        *pending_lock = None;
        drop(pending_lock);
        let Some(new_process) = new_process else { return fail(step, "the new process is gone") };
        let new_process_id = new_process.process_id;
        let old_address = table::address(rack);
        table::update(rack, |entry| {
            entry.process_id = Some(new_process_id);
            entry.port = Some(ready.port);
            entry.plugins = ready.plugins.clone();
            entry.services = ready.services.clone();
            entry.version = ready.version.clone();
            entry.binary = ready.binary;
            entry.started = Some(Instant::now());
        });
        let old = supervisor::put_process(rack, new_process);
        if let Some(address) = old_address {
            client::forget(address);
        }
        if let Some(old) = old {
            // 1 second for the answers in flight of the old process, then it stops (not counted as a restart).
            STOPPING_OLD.fetch_add(1, Ordering::AcqRel);
            wbs_common::spawn_named("roll-stop", move || {
                std::thread::sleep(Duration::from_secs(1));
                let process_id = old.process_id;
                let exit = supervisor::stop_process(rack, old);
                wbs_log::information("roll", &format!("{rack}: old process pid {process_id} stopped ({exit})"));
                STOPPING_OLD.fetch_sub(1, Ordering::AcqRel);
            });
        }
        return done(step, true, "");
    }
    let ended = pending.process.as_mut().and_then(|process| process.try_exit());
    if ended.is_some() || step.begun.elapsed() > READY_WAIT {
        let why = ended.map(|exit| format!("the new process stopped ({exit})")).unwrap_or_else(|| "the new process was not ready in 60 s".into());
        let new_process = pending.process.take();
        *pending_lock = None;
        drop(pending_lock);
        if let Some(process) = new_process {
            supervisor::stop_process(rack, process);
        }
        return fail(step, &format!("{why}; the old process keeps running"));
    }
    drop(pending_lock);
    keep(step);
}

/// Puts the step back: it is not finished. Why: the next tick looks again.
fn keep(step: Step) {
    if let Some(roll) = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).roll.as_mut() {
        roll.step = Some(step);
    }
}

/// Logs a finished step. Why: the log and /api/processes.
fn done(step: Step, ok: bool, note: &str) {
    let finished = Done {
        name: step.rack.to_string(),
        mode: if step.stop_first { "stop-first" } else { "overlap" }.into(),
        old_process_id: step.old_process_id,
        new_process_id: step.new_process_id,
        start: step.start,
        end: wbs_common::now_seconds(),
        ok,
        note: note.to_string(),
    };
    if ok {
        let text = |process_id: Option<u32>| process_id.map(|process_id| process_id.to_string()).unwrap_or("-".into());
        wbs_log::information("roll", &format!("{}: replaced, pid {} → {} in {:.1} s", finished.name, text(finished.old_process_id), text(finished.new_process_id), finished.end - finished.start));
    }
    STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).log.push(finished);
}

/// Stops the roll at a failed step: the processes not yet replaced keep the old binary. Why: a broken new binary
/// must not take the whole Tap down.
fn fail(step: Step, why: &str) {
    let rack = step.rack;
    done(step, false, why);
    wbs_log::error("roll", &format!("rolling upgrade stopped at {rack}: {why}. The other processes keep their binary; install again or restart the Tap."));
    let mut state = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    state.roll = None;
    state.result = format!("failed at {rack}: {why}");
    state.failed_inode = binary_stamp().map(|stamp| stamp.0).unwrap_or(0);
}

/// Ends the roll of the children and runs the supervisor's new binary in place. Why: see the file comment.
fn finish() {
    let (log, why, started) = {
        let mut state = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.roll = None;
        state.result = "children done; the supervisor runs its new binary".into();
        (state.log.clone(), state.why.clone(), state.started)
    };
    wbs_log::information("roll", &format!("all {} processes replaced; the supervisor runs its new binary now (same PID, same port)", log.len()));
    match execute_supervisor(&log, &why, started) {
        Ok(()) => {}
        Err(execute_error) => {
            wbs_log::warn("roll", &format!("the supervisor keeps its binary: {execute_error}"));
            STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).result = format!("done; the supervisor keeps its binary ({execute_error})");
        }
    }
}

/// Sets close-on-exec of `descriptor` again, after the hand-over. Why: without it every program that a process starts
/// afterwards inherits the listening socket and the other processes' life lines: the port stays taken and a process
/// does not see the end of its life line.
pub fn close_on_execute(descriptor: i32) {
    #[cfg(unix)]
    if descriptor >= 0 {
        // SAFETY: fcntl on a file descriptor of this process.
        unsafe {
            libc::fcntl(descriptor, libc::F_SETFD, libc::FD_CLOEXEC);
        }
    }
    #[cfg(not(unix))]
    let _ = descriptor;
}

/// Clears close-on-exec of `descriptor`. Why: the file descriptor must live on in the new image.
#[cfg(unix)]
fn inherit(descriptor: i32) {
    if descriptor >= 0 {
        // SAFETY: fcntl on a file descriptor of this process.
        unsafe {
            libc::fcntl(descriptor, libc::F_SETFD, 0);
        }
    }
}

/// Runs the new binary in this process (an execute call, from its named link), with the listening socket and the
/// children handed over. Returns only when it cannot. Why: see the file comment.
fn execute_supervisor(log: &[Done], why: &str, started: f64) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let listener = LISTENER.load(Ordering::Acquire);
        if listener < 0 {
            return Err("no listening socket to hand over".into());
        }
        let binary = supervisor::binary().ok_or("no binary")?;
        let link = supervisor::named_link(&binary, "supervisor").unwrap_or_else(|| binary.clone());
        let ports: std::collections::HashMap<&str, u16> = table::all().iter().filter_map(|entry| Some((entry.name, entry.port?))).collect();
        let mut adopt = Vec::new();
        for (rack, process_id, life, output) in supervisor::handover() {
            inherit(life);
            inherit(output);
            adopt.push(format!("{rack},{process_id},{},{life},{output}", ports.get(rack).copied().unwrap_or(0)));
        }
        let address: std::net::SocketAddr = supervisor::own_address().parse().map_err(|parse_error| format!("{parse_error}"))?;
        // The port drains: new connections wait in the socket's queue for the new image.
        if !crate::server::drain(address, Duration::from_secs(3)) {
            wbs_log::warn("roll", "answers still in flight (long polls, calls between processes): the supervisor runs its new binary anyway");
        }
        inherit(listener);
        let carried = json!({"log": log.iter().map(Done::to_json).collect::<Vec<_>>(), "why": why, "started": started});
        let execute_error = std::process::Command::new(&link)
            .arg0(plan::executable_name("supervisor"))
            .args(std::env::args_os().skip(1))
            .env("WBS_TAP_BINARY", &binary)
            .env("WBS_LISTEN_FD", listener.to_string())
            .env("WBS_ADOPT", adopt.join(";"))
            .env("WBS_ROLL_GEN", generation().to_string())
            .env(wbs_common::modules::ADDED_VARIABLE, wbs_common::modules::added())
            .env("WBS_ROLL_LOG", carried.to_string())
            .env("WBS_RACK_TOKEN", super::token())
            .exec();
        crate::server::undrain();
        Err(format!("exec {}: {execute_error}", link.display()))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (log, why, started);
        Err("in place only on Linux".into())
    }
}

/// Reads what the earlier image handed over (WBS_ADOPT, WBS_ROLL_GEN, WBS_ROLL_LOG) and gives the children to take
/// over: (rack, process id, port, life file descriptor, stdout file descriptor). Why: supervisor.rs takes them over at
/// its start.
pub fn adopted() -> Vec<(&'static str, u32, u16, i32, i32)> {
    if let Some(handed_generation) = std::env::var("WBS_ROLL_GEN").ok().and_then(|text| text.parse().ok()) {
        GENERATION.store(handed_generation, Ordering::Release);
    }
    if let Some(carried) = std::env::var("WBS_ROLL_LOG").ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) {
        let mut state = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.log = carried["log"].as_array().map(|steps| steps.iter().map(Done::from_json).collect()).unwrap_or_default();
        state.why = carried["why"].as_str().unwrap_or("").to_string();
        state.started = carried["started"].as_f64().unwrap_or(0.0);
        let ok = state.log.iter().filter(|step| step.ok).count();
        state.result = format!("done: {ok} processes and the supervisor replaced");
        wbs_log::information("roll", &format!("rolling upgrade done: {ok} processes and the supervisor (pid {}) run the new binary", std::process::id()));
    }
    let list = std::env::var("WBS_ADOPT").unwrap_or_default();
    for variable in ["WBS_ADOPT", "WBS_ROLL_GEN", "WBS_ROLL_LOG"] {
        std::env::remove_var(variable);
    }
    list.split(';')
        .filter_map(|child| {
            let fields: Vec<&str> = child.split(',').collect();
            let process_id = fields.get(1)?.parse().ok()?;
            let (life, output) = (fields.get(3)?.parse().ok()?, fields.get(4)?.parse().ok()?);
            let Some(planned) = plan::find(fields.first()?) else {
                // The new binary's plan has no such process: it stops, and nothing of it is left open.
                supervisor::stop_unplanned(process_id, life, output);
                return None;
            };
            Some((planned.name, process_id, fields.get(2)?.parse().ok()?, life, output))
        })
        .collect()
}

/// Gives the roll for /api/processes: `{state, why, gen, started, current, steps}`. Why: CM444 COMPUTER and a person
/// follow the upgrade; during the roll each process shows its own version too.
pub fn json() -> Value {
    let state = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let current = state.roll.as_ref().and_then(|roll| roll.step.as_ref()).map(|step| json!({"name": step.rack, "mode": if step.stop_first { "stop-first" } else { "overlap" }, "old_pid": step.old_process_id, "new_pid": step.new_process_id, "for_s": step.begun.elapsed().as_secs_f64()}));
    let left = state.roll.as_ref().map(|roll| roll.queue.len()).unwrap_or(0);
    json!({
        "state": if state.result.is_empty() { "none" } else { state.result.as_str() },
        "running": state.roll.is_some(),
        "why": state.why, "gen": generation(), "started": state.started, "current": current, "left": left, "steps": state.log.iter().map(Done::to_json).collect::<Vec<_>>(),
    })
}
