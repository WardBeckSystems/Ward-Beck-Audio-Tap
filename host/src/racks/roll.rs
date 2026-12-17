// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The rolling upgrade: when a new binary is installed while the split Tap runs, the supervisor replaces its children
//! one at a time, then runs the new binary itself in place. The port never closes.
//!
//! User, 2026-12-13: "when the installation of the new tap happens, each process should be replaced one at a time".
//!
//! Why a separate file: the upgrade is one job. supervisor.rs gives the parts (launch, ready, stop, hand over); this
//! file decides the order and each step. The monitor thread calls `tick` each 200 ms, so every child is started by
//! that one thread (PR_SET_PDEATHSIG follows the thread that started the child, and that thread survives the exec).
//!
//! - Start: `POST /api/processes/upgrade`, SIGHUP to the supervisor (install.sh does one of them after setcap), or the
//!   binary file has a new inode and has not changed for 5 s (WBS_ROLL_WATCH=0 turns this off).
//! - Order: the plan backwards: the worker processes (lines, panels, turrets) first, the engine (the audio core) last
//!   of the children, the supervisor after them.
//! - A step: the new process for the slot starts from a new hard link to the new binary, waits until it is ready, takes
//!   the routes (the table), and then the old one stops (1 s later, so its answers in flight end). A process of
//!   racks.toml `stop_first` (it holds a fixed port, the rings or a device) stops first, then its new one starts;
//!   requests to it wait meanwhile (forward.rs `starting`).
//! - A failure (the new process stops, or is not ready in 60 s): the new one stops, the old one keeps running (for a
//!   stop-first process: the new one stays under the monitor's restarts), and the roll stops there. The log says so.
//! - The supervisor last: the accept thread stops taking connections (they wait in the socket's queue), the answers in
//!   flight end, and the supervisor runs the new binary with exec (same PID, so systemd keeps it). It hands over the
//!   listening socket (WBS_LISTEN_FD), each child's pid, port, life line and stdout (WBS_ADOPT), the shared secret,
//!   the PID generation and this log. The children go on.
//! - PIDs: each roll is the next generation: the new process of slot n aims at 444000 + 100 × gen + n (plan.rs).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::supervisor::{self, Proc, Ready};
use super::{client, plan, table};

/// The wait for a new process to be ready. Why: a busy machine starts a process in seconds, not minutes.
const READY_WAIT: Duration = Duration::from_secs(60);

/// The generation of the processes: 0 at the first start, +1 for each roll. Why: the PID aim (plan::pid_for).
static GEN: AtomicU32 = AtomicU32::new(0);

/// Gives the generation of the processes. Why: supervisor.rs aims each new PID with it.
pub fn gen() -> u32 {
    GEN.load(Ordering::Acquire)
}

/// A roll was asked for (the API, SIGHUP, the watch). Why: `tick` starts it in the monitor thread.
static REQUEST: AtomicBool = AtomicBool::new(false);
/// The reason of the asked roll. Why: the log and /api/processes say why it ran.
static WHY: Mutex<String> = Mutex::new(String::new());

/// The raw fd of the main port's listening socket (-1: none). Why: the exec hands it to the new image.
static LISTENER: AtomicI32 = AtomicI32::new(-1);

/// Keeps the raw fd of the main port's listening socket. Why: see LISTENER; http.rs calls it after the bind.
pub fn keep_listener(fd: i32) {
    LISTENER.store(fd, Ordering::Release);
}

/// Tells if a roll runs now. Why: a lazy rack is not put to sleep while the roll replaces the processes.
pub fn running() -> bool {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).roll.is_some()
}

/// Asks for a rolling upgrade. Gives false when one runs already or the Tap is not split. Why: the API and SIGHUP.
pub fn request(why: &str) -> bool {
    if !super::is_supervisor() || STATE.lock().unwrap_or_else(|e| e.into_inner()).roll.is_some() {
        return false;
    }
    *WHY.lock().unwrap_or_else(|e| e.into_inner()) = why.to_string();
    REQUEST.store(true, Ordering::Release);
    true
}

/// The SIGHUP flag of the supervisor. Why: install.sh can send SIGHUP; `tick` reads the flag.
static HUP: OnceLock<Arc<AtomicBool>> = OnceLock::new();

/// Makes SIGHUP ask for a roll (the supervisor only). Why: see HUP.
pub fn install_hup() {
    #[cfg(unix)]
    {
        let f = HUP.get_or_init(|| Arc::new(AtomicBool::new(false))).clone();
        if let Err(e) = signal_hook::flag::register(signal_hook::consts::SIGHUP, f) {
            wbs_log::warn("roll", &format!("no SIGHUP handler: {e}"));
        }
    }
}

/// One finished step, for the log and /api/processes. Why: a person sees what the roll did, in order.
#[derive(Clone, Debug)]
pub struct Done {
    pub name: String,
    pub mode: String,
    pub old_pid: Option<u32>,
    pub new_pid: Option<u32>,
    /// unix seconds of the step's start and end
    pub start: f64,
    pub end: f64,
    pub ok: bool,
    pub note: String,
}

impl Done {
    /// Gives the step as JSON. Why: /api/processes and the hand-over to the new image.
    fn to_json(&self) -> Value {
        json!({"name": self.name, "mode": self.mode, "old_pid": self.old_pid, "new_pid": self.new_pid, "start": self.start, "end": self.end, "ok": self.ok, "note": self.note})
    }
    /// Reads a step from its JSON. Why: the new image shows the log of the roll that started it.
    fn from_json(v: &Value) -> Done {
        let pid = |k: &str| v[k].as_u64().map(|p| p as u32);
        Done {
            name: v["name"].as_str().unwrap_or("").into(),
            mode: v["mode"].as_str().unwrap_or("").into(),
            old_pid: pid("old_pid"),
            new_pid: pid("new_pid"),
            start: v["start"].as_f64().unwrap_or(0.0),
            end: v["end"].as_f64().unwrap_or(0.0),
            ok: v["ok"].as_bool().unwrap_or(false),
            note: v["note"].as_str().unwrap_or("").into(),
        }
    }
}

/// The step that runs now. Why: `tick` moves it on.
struct Step {
    rack: &'static str,
    stop_first: bool,
    old_pid: Option<u32>,
    new_pid: Option<u32>,
    t0: Instant,
    start: f64,
}

/// A roll that runs. Why: `tick` works on it.
struct Roll {
    queue: VecDeque<&'static str>,
    step: Option<Step>,
}

/// The state of the rolls: the one that runs, the log of the last one and its result. Why: /api/processes shows it.
#[derive(Default)]
struct State {
    roll: Option<Roll>,
    log: Vec<Done>,
    result: String,
    why: String,
    started: f64,
    /// a binary that failed to roll is not tried again by the watch
    failed_ino: u64,
}

static STATE: Mutex<State> = Mutex::new(State { roll: None, log: Vec::new(), result: String::new(), why: String::new(), started: 0.0, failed_ino: 0 });

/// The new process of an overlap step, until it takes the routes. Why: supervisor.rs gives it its ready news, and
/// stop_all stops it.
struct Pending {
    rack: &'static str,
    proc: Option<Proc>,
    ready: Option<Ready>,
}

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);

/// Takes the ready news of `pid` when it is the roll's new process of `rack`. Gives true when taken. Why:
/// supervisor::apply_ready calls it for a ready child that the table does not know yet.
pub fn pending_ready(rack: &str, pid: u32, r: &Ready) -> bool {
    let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    match p.as_mut() {
        Some(x) if x.rack == rack && x.proc.as_ref().is_some_and(|q| q.pid == pid) => {
            x.ready = Some(r.clone());
            true
        }
        _ => false,
    }
}

/// Takes the roll's new process out (for stop_all). Why: the stop of the supervisor must leave no child.
pub fn take_pending() -> Option<(&'static str, Proc)> {
    let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let x = p.take()?;
    Some((x.rack, x.proc?))
}

/// Gives (inode, change time) of the installed binary. Why: the watch sees a new file, and waits until it is still.
fn binary_stamp() -> Option<(u64, i64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(supervisor::binary()?).ok()?;
        Some((m.ino(), m.ctime()))
    }
    #[cfg(not(unix))]
    None
}

/// Watches the binary each 2 s: a new inode that has not changed for 5 s asks for a roll. Why: an install that does
/// not call the API still gets the new binary into each process; the 5 s let setcap finish first.
fn watch() {
    static LAST: Mutex<Option<(Instant, Option<(u64, i64)>, Instant)>> = Mutex::new(None);
    static RUNNING: OnceLock<u64> = OnceLock::new();
    if std::env::var("WBS_ROLL_WATCH").is_ok_and(|v| v == "0") {
        return;
    }
    let running = *RUNNING.get_or_init(super::binary_id);
    let mut g = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if g.as_ref().is_some_and(|(t, _, _)| now.duration_since(*t) < Duration::from_secs(2)) {
        return;
    }
    let stamp = binary_stamp();
    let since = match g.as_ref() {
        Some((_, s, since)) if *s == stamp => *since,
        _ => now,
    };
    *g = Some((now, stamp, since));
    let Some((ino, _)) = stamp else { return };
    let failed = STATE.lock().unwrap_or_else(|e| e.into_inner()).failed_ino;
    if running != 0 && ino != running && ino != failed && now.duration_since(since) >= Duration::from_secs(5) {
        request("the installed binary is a new file");
    }
}

/// Moves the roll on by one step, or starts one that was asked for. Runs in the monitor thread. Why: see the file
/// comment.
pub fn tick() {
    if !super::is_supervisor() {
        return;
    }
    if HUP.get().is_some_and(|f| f.swap(false, Ordering::AcqRel)) {
        request("SIGHUP");
    }
    watch();
    if REQUEST.swap(false, Ordering::AcqRel) {
        begin();
    }
    // The step that runs, or the next one.
    let (rack, step_running) = {
        let st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(r) = st.roll.as_ref() else { return };
        match r.step.as_ref() {
            Some(s) => (Some(s.rack), true),
            None => (r.queue.front().copied(), false),
        }
    };
    match (rack, step_running) {
        (None, _) => finish(),
        (Some(rack), false) => start_step(rack),
        (Some(_), true) => progress(),
    }
}

/// Starts a roll: the next generation, every process in the plan backwards. Why: see the file comment.
fn begin() {
    let why = WHY.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if st.roll.is_some() {
        return;
    }
    GEN.fetch_add(1, Ordering::AcqRel);
    // A lazy rack that nobody wanted yet has no process to replace: it starts from the new binary on its want (#38).
    let asleep = |r: &&'static str| plan::is_lazy(r) && !supervisor::woken(r) && table::all().iter().any(|t| t.name == *r && t.pid.is_none());
    let mut queue: VecDeque<&'static str> = plan::racks().into_iter().filter(|r| !asleep(r)).collect();
    queue = queue.into_iter().rev().collect();
    st.roll = Some(Roll { queue, step: None });
    st.log.clear();
    st.result = "rolling".into();
    st.why = why.clone();
    st.started = wbs_common::now_f64();
    wbs_log::info("roll", &format!("rolling upgrade ({why}): {} processes one at a time, then the supervisor; PID generation {}", plan::racks().len(), gen()));
}

/// Starts the step of `rack`: its new process beside the old one, or (stop-first) the old one stops and the new one
/// starts. Why: see the file comment.
fn start_step(rack: &'static str) {
    let stop_first = plan::stops_first(rack);
    let old_pid = table::all().iter().find(|r| r.name == rack).and_then(|r| r.pid);
    let mut step = Step { rack, stop_first, old_pid, new_pid: None, t0: Instant::now(), start: wbs_common::now_f64() };
    {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = st.roll.as_mut() {
            r.queue.pop_front();
        }
    }
    if stop_first {
        wbs_log::info("roll", &format!("{rack}: stop pid {} first (it holds a port, the rings or a device), then start the new one", old_pid.map(|p| p.to_string()).unwrap_or("-".into())));
        table::update(rack, |r| r.rolling = true);
        if let Some(a) = table::addr(rack) {
            client::forget(a);
        }
        table::update(rack, |r| {
            r.pid = None;
            r.port = None;
        });
        if let Some(old) = supervisor::take_proc(rack) {
            let e = supervisor::stop_proc(rack, old);
            wbs_log::info("roll", &format!("{rack}: old process stopped ({e})"));
        }
        match supervisor::spawn(rack) {
            Ok(()) => step.new_pid = table::all().iter().find(|r| r.name == rack).and_then(|r| r.pid),
            Err(e) => {
                table::update(rack, |r| r.rolling = false);
                return fail(step, &format!("cannot start: {e}"));
            }
        }
    } else {
        match supervisor::launch(rack) {
            Ok(p) => {
                step.new_pid = Some(p.pid);
                wbs_log::info("roll", &format!("{rack}: new process pid {} starts beside pid {}", p.pid, old_pid.map(|p| p.to_string()).unwrap_or("-".into())));
                let pid = p.pid;
                *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(Pending { rack, proc: Some(p), ready: None });
                supervisor::apply_ready(rack, pid);
            }
            Err(e) => return fail(step, &format!("cannot start: {e}")),
        }
    }
    STATE.lock().unwrap_or_else(|e| e.into_inner()).roll.as_mut().map(|r| r.step = Some(step));
}

/// Checks the step that runs: the new process ready (then it takes over), stopped or late (then the roll fails).
/// Why: see the file comment.
fn progress() {
    let step = {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        match st.roll.as_mut().and_then(|r| r.step.take()) {
            Some(s) => s,
            None => return,
        }
    };
    let rack = step.rack;
    if step.stop_first {
        let t = table::all().into_iter().find(|r| r.name == rack);
        if t.as_ref().is_some_and(|r| r.port.is_some() && r.pid == step.new_pid) {
            table::update(rack, |r| r.rolling = false);
            return done(step, true, "");
        }
        if step.t0.elapsed() > READY_WAIT {
            table::update(rack, |r| r.rolling = false);
            return fail(step, "the new process was not ready in 60 s (it stays under the restarts)");
        }
        return keep(step);
    }
    // Overlap: the new process is ready → it takes the routes, then the old one stops.
    let mut pend = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = pend.as_mut() else { return fail(step, "the new process is gone") };
    if let Some(r) = p.ready.take() {
        let newp = p.proc.take();
        *pend = None;
        drop(pend);
        let Some(newp) = newp else { return fail(step, "the new process is gone") };
        let new_pid = newp.pid;
        let old_addr = table::addr(rack);
        table::update(rack, |t| {
            t.pid = Some(new_pid);
            t.port = Some(r.port);
            t.plugins = r.plugins.clone();
            t.services = r.services.clone();
            t.version = r.version.clone();
            t.binary = r.binary;
            t.started = Some(Instant::now());
        });
        let old = supervisor::put_proc(rack, newp);
        if let Some(a) = old_addr {
            client::forget(a);
        }
        if let Some(old) = old {
            // 1 s for the answers in flight of the old process, then it stops (not counted as a restart).
            wbs_common::spawn_named("roll-stop", move || {
                std::thread::sleep(Duration::from_secs(1));
                let pid = old.pid;
                let e = supervisor::stop_proc(rack, old);
                wbs_log::info("roll", &format!("{rack}: old process pid {pid} stopped ({e})"));
            });
        }
        return done(step, true, "");
    }
    let ended = p.proc.as_mut().and_then(|q| q.try_exit());
    if ended.is_some() || step.t0.elapsed() > READY_WAIT {
        let why = ended.map(|e| format!("the new process stopped ({e})")).unwrap_or_else(|| "the new process was not ready in 60 s".into());
        let newp = p.proc.take();
        *pend = None;
        drop(pend);
        if let Some(q) = newp {
            supervisor::stop_proc(rack, q);
        }
        return fail(step, &format!("{why}; the old process keeps running"));
    }
    drop(pend);
    keep(step);
}

/// Puts the step back: it is not finished. Why: the next tick looks again.
fn keep(step: Step) {
    if let Some(r) = STATE.lock().unwrap_or_else(|e| e.into_inner()).roll.as_mut() {
        r.step = Some(step);
    }
}

/// Logs a finished step. Why: the log and /api/processes.
fn done(step: Step, ok: bool, note: &str) {
    let d = Done {
        name: step.rack.to_string(),
        mode: if step.stop_first { "stop-first" } else { "overlap" }.into(),
        old_pid: step.old_pid,
        new_pid: step.new_pid,
        start: step.start,
        end: wbs_common::now_f64(),
        ok,
        note: note.to_string(),
    };
    if ok {
        wbs_log::info("roll", &format!("{}: replaced, pid {} → {} in {:.1} s", d.name, d.old_pid.map(|p| p.to_string()).unwrap_or("-".into()), d.new_pid.map(|p| p.to_string()).unwrap_or("-".into()), d.end - d.start));
    }
    STATE.lock().unwrap_or_else(|e| e.into_inner()).log.push(d);
}

/// Stops the roll at a failed step: the processes not yet replaced keep the old binary. Why: a broken new binary
/// must not take the whole Tap down.
fn fail(step: Step, why: &str) {
    let rack = step.rack;
    done(step, false, why);
    wbs_log::error("roll", &format!("rolling upgrade stopped at {rack}: {why}. The other processes keep their binary; install again or restart the Tap."));
    let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    st.roll = None;
    st.result = format!("failed at {rack}: {why}");
    st.failed_ino = binary_stamp().map(|s| s.0).unwrap_or(0);
}

/// Ends the roll of the children and runs the supervisor's new binary in place. Why: see the file comment.
fn finish() {
    let (log, why, started) = {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        st.roll = None;
        st.result = "children done; the supervisor runs its new binary".into();
        (st.log.clone(), st.why.clone(), st.started)
    };
    wbs_log::info("roll", &format!("all {} processes replaced; the supervisor runs its new binary now (same PID, same port)", log.len()));
    match exec_supervisor(&log, &why, started) {
        Ok(()) => {}
        Err(e) => {
            wbs_log::warn("roll", &format!("the supervisor keeps its binary: {e}"));
            STATE.lock().unwrap_or_else(|e| e.into_inner()).result = format!("done; the supervisor keeps its binary ({e})");
        }
    }
}

/// Clears close-on-exec of `fd`. Why: the fd must live on in the new image.
#[cfg(unix)]
fn inherit(fd: i32) {
    if fd >= 0 {
        // SAFETY: fcntl on an fd of this process.
        unsafe {
            libc::fcntl(fd, libc::F_SETFD, 0);
        }
    }
}

/// Runs the new binary in this process (exec, from its named link), with the listening socket and the children
/// handed over. Returns only when it cannot. Why: see the file comment.
fn exec_supervisor(log: &[Done], why: &str, started: f64) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let listener = LISTENER.load(Ordering::Acquire);
        if listener < 0 {
            return Err("no listening socket to hand over".into());
        }
        let bin = supervisor::binary().ok_or("no binary")?;
        let link = supervisor::named_link(&bin, "supervisor").unwrap_or_else(|| bin.clone());
        let ports: std::collections::HashMap<&str, u16> = table::all().iter().filter_map(|r| Some((r.name, r.port?))).collect();
        let mut adopt = Vec::new();
        for (rack, pid, life, out) in supervisor::handover() {
            inherit(life);
            inherit(out);
            adopt.push(format!("{rack},{pid},{},{life},{out}", ports.get(rack).copied().unwrap_or(0)));
        }
        let addr: std::net::SocketAddr = supervisor::own_addr().parse().map_err(|e| format!("{e}"))?;
        // The port drains: new connections wait in the socket's queue for the new image.
        if !crate::server::drain(addr, Duration::from_secs(3)) {
            wbs_log::warn("roll", "answers still in flight after 3 s: the supervisor runs its new binary anyway");
        }
        inherit(listener);
        let carried = json!({"log": log.iter().map(Done::to_json).collect::<Vec<_>>(), "why": why, "started": started});
        let err = std::process::Command::new(&link)
            .arg0(plan::exe_name("supervisor"))
            .args(std::env::args_os().skip(1))
            .env("WBS_TAP_BINARY", &bin)
            .env("WBS_LISTEN_FD", listener.to_string())
            .env("WBS_ADOPT", adopt.join(";"))
            .env("WBS_ROLL_GEN", gen().to_string())
            .env("WBS_ROLL_LOG", carried.to_string())
            .env("WBS_RACK_TOKEN", super::token())
            .exec();
        crate::server::undrain();
        Err(format!("exec {}: {err}", link.display()))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (log, why, started);
        Err("in place only on Linux".into())
    }
}

/// Reads what the earlier image handed over (WBS_ADOPT, WBS_ROLL_GEN, WBS_ROLL_LOG) and gives the children to take
/// over: (rack, pid, port, life fd, stdout fd). Why: supervisor.rs takes them over at its start.
pub fn adopted() -> Vec<(&'static str, u32, u16, i32, i32)> {
    if let Some(g) = std::env::var("WBS_ROLL_GEN").ok().and_then(|g| g.parse().ok()) {
        GEN.store(g, Ordering::Release);
    }
    if let Some(v) = std::env::var("WBS_ROLL_LOG").ok().and_then(|l| serde_json::from_str::<Value>(&l).ok()) {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        st.log = v["log"].as_array().map(|a| a.iter().map(Done::from_json).collect()).unwrap_or_default();
        st.why = v["why"].as_str().unwrap_or("").to_string();
        st.started = v["started"].as_f64().unwrap_or(0.0);
        let ok = st.log.iter().filter(|d| d.ok).count();
        st.result = format!("done: {ok} processes and the supervisor replaced");
        wbs_log::info("roll", &format!("rolling upgrade done: {ok} processes and the supervisor (pid {}) run the new binary", std::process::id()));
    }
    let list = std::env::var("WBS_ADOPT").unwrap_or_default();
    for k in ["WBS_ADOPT", "WBS_ROLL_GEN", "WBS_ROLL_LOG"] {
        std::env::remove_var(k);
    }
    list.split(';')
        .filter_map(|e| {
            let f: Vec<&str> = e.split(',').collect();
            let rack = plan::find(f.first()?)?.name;
            Some((rack, f.get(1)?.parse().ok()?, f.get(2)?.parse().ok()?, f.get(3)?.parse().ok()?, f.get(4)?.parse().ok()?))
        })
        .collect()
}

/// Gives the roll for /api/processes: {state, why, gen, started, current, steps}. Why: CM444 COMPUTER and a person
/// follow the upgrade; during the roll each process shows its own version too.
pub fn json() -> Value {
    let st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let current = st.roll.as_ref().and_then(|r| r.step.as_ref()).map(|s| json!({"name": s.rack, "mode": if s.stop_first { "stop-first" } else { "overlap" }, "old_pid": s.old_pid, "new_pid": s.new_pid, "for_s": s.t0.elapsed().as_secs_f64()}));
    let left = st.roll.as_ref().map(|r| r.queue.len()).unwrap_or(0);
    json!({
        "state": if st.result.is_empty() { "none" } else { st.result.as_str() },
        "running": st.roll.is_some(),
        "why": st.why, "gen": gen(), "started": st.started, "current": current, "left": left, "steps": st.log.iter().map(Done::to_json).collect::<Vec<_>>(),
    })
}
