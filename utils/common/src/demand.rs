// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Demand: the Tap works only while something needs it (XTM (Ward-Beck XTM console) #36, "the Tap starts nothing unwanted").
//!
//! Why a separate file: the demand gate is one job. The host, wbs_mxl, wbs_rackio and the applications use it.
//!
//! - A `want` is the request of a page. The host calls [`want`] for each HTTP (Hypertext Transfer Protocol) request that it serves and each tick
//!   of an open stream (meters, flow, ingest).
//! - A `hold` is a want that lasts while something is on without a page: a LOGIC program that runs ([`hold`]), an
//!   AES67 transmitter that is on ([`provide`]: a check, asked at most two times each second).
//! - The Tap is [`awake`] while a hold is on, or until `WBS_IDLE_SECS` (20 seconds) after the last want. A new Tap sleeps
//!   until the first want.
//! - A `keyed want` ([`want_key`]) is the want of one thing (the meter of one source, Tap #26). A worker that only
//!   one view reads runs while [`wanted`] gives true for its key: until `WBS_IDLE_SECS` after the last keyed want.
//! - `WBS_IDLE_SECS=0` never sleeps (each worker runs from the start, as before).
//! - Only the daemon sleeps. Until the host calls [`enable`], all is awake (tests, tools, the plugins built from
//!   these crates).
//!
//! While the Tap sleeps, the captures (parec), meters and helpers wait in [`wait_awake`] or check [`awake`]. Each MXL (Media eXchange Layer)
//! ring writer parks in its write ([`may_write`], wbs_mxl): it runs one pass each second and writes nothing. Thus it
//! uses no CPU (central processing unit) and touches no ring page. The Tap always writes the house timecode (wbs-ltc-*): TC100 UTC (Coordinated Universal Time) is always on.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Gives the time in seconds that the Tap stays awake after the last want: WBS_IDLE_SECS (default 20; 0 = always awake).
/// Why: the user can set how fast the Tap sleeps, or turn the sleep off.
pub fn idle_seconds() -> u64 {
    static IDLE_SECONDS: OnceLock<u64> = OnceLock::new();
    *IDLE_SECONDS.get_or_init(|| std::env::var("WBS_IDLE_SECS").ok().and_then(|configured| configured.trim().parse().ok()).unwrap_or(20))
}

/// Gives the start time of the demand clock. Why: the wants are stored as milliseconds in an atomic.
fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// Gives the milliseconds since the epoch, plus 1 (so that 0 means "never"). Why: LAST_WANT and the checks use it.
fn now_milliseconds() -> u64 {
    epoch().elapsed().as_millis() as u64 + 1
}

/// True when the daemon turned demand on (host main). Off = always awake. Why: tests and tools never sleep.
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Turns demand on: from now on the Tap works only while something needs it (unless WBS_IDLE_SECS=0).
/// Why: only the daemon sleeps. main.rs calls it after the plugins boot.
pub fn enable() {
    ENABLED.store(idle_seconds() > 0, Ordering::Release);
}

/// The time of the last want, in milliseconds since the epoch (0 = never). Why: awake() compares it with WBS_IDLE_SECS.
static LAST_WANT: AtomicU64 = AtomicU64::new(0);
/// True while the Tap sleeps. Why: the log gets one line only when the state changes.
static ASLEEP: AtomicBool = AtomicBool::new(true);

/// The check of a hold: Some(on), or None when it cannot tell now (its lock is busy: the last answer stays).
/// Why: an application tells if it needs the Tap without a dependency on demand state.
type Check = fn() -> Option<bool>;

/// The named holds and the checks. Why: one lock holds both.
struct Holds {
    named: BTreeMap<String, ()>,
    checks: Vec<(&'static str, Check, bool)>,
    /// the time of the last ask of the checks (milliseconds)
    asked: u64,
}

/// Gives the holds of the process. Why: see Holds.
fn holds() -> &'static Mutex<Holds> {
    static HOLDS: OnceLock<Mutex<Holds>> = OnceLock::new();
    HOLDS.get_or_init(|| Mutex::new(Holds { named: BTreeMap::new(), checks: Vec::new(), asked: 0 }))
}

/// Locks the holds, also after a panic. Why: a panic in one thread must not stop the demand gate.
fn lock() -> std::sync::MutexGuard<'static, Holds> {
    holds().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Tells demand that a page (or any client) needs the Tap now. Why: the host calls it for each request and stream tick.
pub fn want() {
    LAST_WANT.store(now_milliseconds(), Ordering::Release);
    if ASLEEP.swap(false, Ordering::AcqRel) && ENABLED.load(Ordering::Acquire) {
        wbs_log::info("demand", "awake: wanted");
    }
}

/// The time of the last want of each key, in milliseconds since the epoch. Why: wanted() compares it with WBS_IDLE_SECS.
fn keyed() -> &'static Mutex<BTreeMap<String, u64>> {
    static KEYED: OnceLock<Mutex<BTreeMap<String, u64>>> = OnceLock::new();
    KEYED.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// Tells demand that a page reads the thing under `key` now (the meter of one source: "src-meter:<source>").
///
/// Why: a worker that only one view reads (a source meter's parec, Tap #26) must run only while that view is open,
/// not each time the Tap is awake. The reader of the thing calls it, in the process that runs the worker.
pub fn want_key(key: &str) {
    let now = now_milliseconds();
    let mut keyed_wants = keyed().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match keyed_wants.get_mut(key) {
        Some(wanted_at) => *wanted_at = now,
        None => {
            keyed_wants.insert(key.to_string(), now);
        }
    }
}

/// Tells if the thing under `key` was wanted in the last WBS_IDLE_SECS (always true until [`enable`], or with
/// WBS_IDLE_SECS=0). A hold does not want a key.
///
/// Why: the worker of a keyed thing asks it before and while it works (see [`want_key`]).
pub fn wanted(key: &str) -> bool {
    if !ENABLED.load(Ordering::Acquire) {
        return true;
    }
    let last = keyed().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get(key).copied().unwrap_or(0);
    last != 0 && now_milliseconds().saturating_sub(last) < idle_seconds() * 1000
}

/// Waits until the thing under `key` is wanted (or the Tap stops). Gives true if it waited.
/// Why: a keyed worker (a source meter's parec) starts within 100 milliseconds of the first read of its view.
pub fn wait_wanted(key: &str) -> bool {
    let mut waited = false;
    while !wanted(key) && !crate::is_shutting_down() {
        waited = true;
        std::thread::sleep(Duration::from_millis(100));
    }
    waited
}

/// Holds the Tap awake while `on` (a LOGIC program that runs …), under `name`.
/// Why: a program must run also when no page is open.
pub fn hold(name: &str, on: bool) {
    let mut holds = lock();
    if on {
        holds.named.insert(name.to_string(), ());
    } else {
        holds.named.remove(name);
    }
}

/// Adds a check, under `name`, that holds the Tap awake while it answers Some(true) (an AES67 transmitter on …).
/// Demand asks it at most two times each second, and never while it holds its own lock.
///
/// Why: a transmitter must send also when no page is open.
pub fn provide(name: &'static str, check: Check) {
    lock().checks.push((name, check, false));
}

/// Gives the name of the hold that keeps the Tap awake now, if any. Why: awake() and its log line use it.
fn held() -> Option<String> {
    let (named, checks, asked) = {
        let holds = lock();
        (holds.named.keys().next().cloned(), holds.checks.clone(), holds.asked)
    };
    if named.is_some() {
        return named;
    }
    let now = now_milliseconds();
    if asked == 0 || now.saturating_sub(asked) >= 500 {
        let answers: Vec<Option<bool>> = checks.iter().map(|(_, check, _)| check()).collect();
        let mut holds = lock();
        holds.asked = now;
        for ((_, _, on), answer) in holds.checks.iter_mut().zip(answers) {
            if let Some(answer) = answer {
                *on = answer;
            }
        }
        return holds.checks.iter().find(|entry| entry.2).map(|entry| entry.0.to_string());
    }
    checks.iter().find(|entry| entry.2).map(|entry| entry.0.to_string())
}

/// Gives the name of the hold that keeps this process awake now (a LOGIC program, a transmitter that is on), if any.
///
/// Why: in a Tap of one process per rack (Ward-Beck-Audio-Tap docs/PROCESSES.md), a hold in one rack must keep all
/// racks awake, as it did in one process: a transmitter in the engine rack sends the audio of a player in another
/// rack. The supervisor asks each rack for this, and wakes all racks while one holds.
pub fn held_by() -> Option<String> {
    held()
}

/// Tells if something needs the Tap: a want in WBS_IDLE_SECS, a hold, or WBS_IDLE_SECS=0.
/// Why: each worker asks it before it does work.
pub fn awake() -> bool {
    if !ENABLED.load(Ordering::Acquire) {
        return true;
    }
    let idle = idle_seconds();
    let last = LAST_WANT.load(Ordering::Acquire);
    if last != 0 && now_milliseconds().saturating_sub(last) < idle * 1000 {
        return true;
    }
    let by = held();
    let on = by.is_some();
    if ASLEEP.swap(!on, Ordering::AcqRel) == on {
        match by {
            Some(holder) => wbs_log::info("demand", &format!("awake: held by {holder}")),
            None => wbs_log::info("demand", &format!("asleep: nothing wanted for {idle} s")),
        }
    }
    on
}

/// Waits until something needs the Tap (or the Tap stops). Gives true if it waited.
/// Why: the captures and helpers stop while the Tap sleeps.
pub fn wait_awake() -> bool {
    let mut waited = false;
    while !awake() && !crate::is_shutting_down() {
        waited = true;
        std::thread::sleep(Duration::from_millis(100));
    }
    waited
}

thread_local! {
    /// The time until which the writes of this thread pass without a new park (the rest of the pass that parked).
    static PASS_END: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// The maximum time of one park (a want releases it in 50 milliseconds). Why: a sleeping worker runs one pass each 2
/// seconds.
const PARK: Duration = Duration::from_secs(2);
/// After a park, the rest of the pass goes through without a new park (its writes are dropped).
/// Why: one pass parks one time, not one time for each write.
const PASS: Duration = Duration::from_millis(4);

/// Parks the worker of a module while the Tap sleeps: at most [`PARK`] (a want ends it early), one time for each pass.
/// Gives true when the Tap is awake.
///
/// Why: a sleeping worker must use no CPU (central processing unit). wbs_rackio calls it where a worker reads its inputs, before the worker
/// takes its own locks. [`may_write`] also calls it.
pub fn park() -> bool {
    if awake() {
        return true;
    }
    PASS_END.with(|pass_end| {
        let now = Instant::now();
        if pass_end.get().is_some_and(|end| now < end) {
            return false;
        }
        let until = now + PARK;
        while Instant::now() < until && !crate::is_shutting_down() {
            if awake() {
                pass_end.set(None);
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        pass_end.set(Some(Instant::now() + PASS));
        false
    })
}

/// Tells a ring writer, before it writes, if it can write (true = write).
///
/// While the Tap sleeps, the first park of a pass parks the thread for at most two seconds (a want ends it early). The
/// writes of that pass are dropped. Thus a worker with a clock of a few milliseconds runs approximately one pass each two seconds
/// and touches no ring. A writer that holds a lock while it writes also holds it while it parks. The request of a
/// page is a want first, so the thread continues in 50 milliseconds.
///
/// Why: wbs_mxl calls it in each ring write.
pub fn may_write() -> bool {
    park()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleeps_until_wanted_and_holds() {
        // One test, because the state is for the full process.
        assert!(awake(), "awake until the daemon enables demand");
        enable();
        assert!(idle_seconds() > 0);
        assert!(!awake(), "a fresh Tap is asleep");
        assert!(!wanted("src-meter:a"), "a key nobody read is not wanted");
        want_key("src-meter:a");
        assert!(wanted("src-meter:a"));
        assert!(!wanted("src-meter:b"), "a keyed want wants only its key");
        assert!(!awake(), "a keyed want alone does not wake the Tap (the host's want does)");
        hold("logic", true);
        assert!(awake());
        assert!(!wanted("src-meter:b"), "a hold wants no key");
        hold("logic", false);
        assert!(!awake());
        let started = Instant::now();
        assert!(!may_write(), "asleep: a write parks, then is dropped");
        assert!(started.elapsed() >= PARK);
        assert!(!may_write(), "the rest of the pass is dropped without parking");
        assert!(started.elapsed() < PARK + PASS + PARK / 2);
        want();
        assert!(awake());
        assert!(may_write());
        assert!(!wait_awake());
    }
}
