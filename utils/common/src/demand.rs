// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (1@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Demand: the Tap works only while something wants it (XTM #36, "the Tap starts nothing unwanted").
//!
//! A `want` is a page's request: the host calls [`want`] for every HTTP request it serves and every tick of an open
//! stream (meters, flow, ingest). A `hold` is a want that lasts while something is on without a page: a LOGIC program
//! running ([`hold`]), an AES67 transmitter on ([`provide`] — a check asked at most twice a second). The Tap is
//! [`awake`] while it holds, or until `WBS_IDLE_SECS` (20 s) after the last want; a fresh Tap is asleep until the
//! first. `WBS_IDLE_SECS=0` never sleeps (every worker runs from start, as before). Only the daemon sleeps: until
//! the host calls [`enable`], everything is awake (tests, tools, the plugins built from these crates).
//!
//! Asleep, the captures (parec), meters and helpers wait in [`wait_awake`] / check [`awake`], and every MXL ring
//! writer parks in its write ([`may_write`], wbs_mxl): once a second it runs one pass and writes nothing, so no CPU
//! is spent and no ring page is touched. The house timecode (wbs-ltc-*) is always written (TC100 UTC always on).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long the Tap stays awake after the last want: WBS_IDLE_SECS (default 20; 0 = always awake).
pub fn idle_secs() -> u64 {
    static S: OnceLock<u64> = OnceLock::new();
    *S.get_or_init(|| std::env::var("WBS_IDLE_SECS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(20))
}

fn epoch() -> Instant {
    static E: OnceLock<Instant> = OnceLock::new();
    *E.get_or_init(Instant::now)
}

fn now_ms() -> u64 {
    epoch().elapsed().as_millis() as u64 + 1
}

/// The daemon turned demand on (host main); off = always awake.
static ENABLED: AtomicBool = AtomicBool::new(false);

/// The daemon: from now on the Tap works only while wanted (unless WBS_IDLE_SECS=0).
pub fn enable() {
    ENABLED.store(idle_secs() > 0, Ordering::Release);
}

/// The last want, ms since the epoch (0 = never).
static LAST_WANT: AtomicU64 = AtomicU64::new(0);
/// What last woke the Tap, for the log (only the moment it wakes is logged).
static ASLEEP: AtomicBool = AtomicBool::new(true);

/// A hold's check: Some(on), or None when it cannot tell now (its lock is busy: the last answer stands).
type Check = fn() -> Option<bool>;

struct Holds {
    named: BTreeMap<String, ()>,
    checks: Vec<(&'static str, Check, bool)>,
    /// when the checks were last asked (ms)
    asked: u64,
}

fn holds() -> &'static Mutex<Holds> {
    static H: OnceLock<Mutex<Holds>> = OnceLock::new();
    H.get_or_init(|| Mutex::new(Holds { named: BTreeMap::new(), checks: Vec::new(), asked: 0 }))
}

fn lock() -> std::sync::MutexGuard<'static, Holds> {
    holds().lock().unwrap_or_else(|e| e.into_inner())
}

/// A page (or any client) wants the Tap now.
pub fn want() {
    LAST_WANT.store(now_ms(), Ordering::Release);
    if ASLEEP.swap(false, Ordering::AcqRel) && ENABLED.load(Ordering::Acquire) {
        wbs_log::info("demand", "awake: wanted");
    }
}

/// Hold the Tap awake while `on` (a LOGIC program running …), under `name`.
pub fn hold(name: &str, on: bool) {
    let mut h = lock();
    if on {
        h.named.insert(name.to_string(), ());
    } else {
        h.named.remove(name);
    }
}

/// A check, under `name`, that holds the Tap awake while it answers Some(true) (an AES67 transmitter on …): asked
/// at most twice a second, never with a lock of the demand held.
pub fn provide(name: &'static str, check: Check) {
    lock().checks.push((name, check, false));
}

/// What holds the Tap awake now, if anything.
fn held() -> Option<String> {
    let (named, checks, asked) = {
        let h = lock();
        (h.named.keys().next().cloned(), h.checks.clone(), h.asked)
    };
    if named.is_some() {
        return named;
    }
    let now = now_ms();
    if asked == 0 || now.saturating_sub(asked) >= 500 {
        let answers: Vec<Option<bool>> = checks.iter().map(|(_, c, _)| c()).collect();
        let mut h = lock();
        h.asked = now;
        for ((_, _, on), a) in h.checks.iter_mut().zip(answers) {
            if let Some(a) = a {
                *on = a;
            }
        }
        return h.checks.iter().find(|c| c.2).map(|c| c.0.to_string());
    }
    checks.iter().find(|c| c.2).map(|c| c.0.to_string())
}

/// True while something wants the Tap: a want within WBS_IDLE_SECS, a hold, or WBS_IDLE_SECS=0.
pub fn awake() -> bool {
    if !ENABLED.load(Ordering::Acquire) {
        return true;
    }
    let idle = idle_secs();
    let last = LAST_WANT.load(Ordering::Acquire);
    if last != 0 && now_ms().saturating_sub(last) < idle * 1000 {
        return true;
    }
    let by = held();
    let on = by.is_some();
    if ASLEEP.swap(!on, Ordering::AcqRel) == on {
        match by {
            Some(b) => wbs_log::info("demand", &format!("awake: held by {b}")),
            None => wbs_log::info("demand", &format!("asleep: nothing wanted for {idle} s")),
        }
    }
    on
}

/// Wait until something wants the Tap (or it shuts down). Returns true if it had to wait.
pub fn wait_awake() -> bool {
    let mut waited = false;
    while !awake() && !crate::is_shutting_down() {
        waited = true;
        std::thread::sleep(Duration::from_millis(100));
    }
    waited
}

thread_local! {
    /// Until when this thread's writes pass without parking again (the rest of the pass it parked in).
    static PASS_END: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// How long one park lasts at most (a want lets it go within 50 ms).
const PARK: Duration = Duration::from_secs(2);
/// After a park, the rest of the pass goes through without parking again (its writes dropped).
const PASS: Duration = Duration::from_millis(4);

/// A module's worker, asleep: park up to [`PARK`] (waking early on a want), once a pass. Returns true when awake.
/// Called where a worker reads its inputs (wbs_rackio), before it takes its own locks, and by [`may_write`].
pub fn park() -> bool {
    if awake() {
        return true;
    }
    PASS_END.with(|p| {
        let now = Instant::now();
        if p.get().is_some_and(|end| now < end) {
            return false;
        }
        let until = now + PARK;
        while Instant::now() < until && !crate::is_shutting_down() {
            if awake() {
                p.set(None);
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        p.set(Some(Instant::now() + PASS));
        false
    })
}

/// For a ring writer, before it writes: true = write. Asleep, the first park of a pass parks the thread up to two
/// seconds (waking early on a want) and the pass's writes are dropped; so a worker clocked at a few ms runs about
/// one pass every two seconds and touches no ring. A writer that holds a lock while it writes holds it while it
/// parks: a page's request wants first, so the thread is let go within 50 ms.
pub fn may_write() -> bool {
    park()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleeps_until_wanted_and_holds() {
        // one test: the state is process-wide
        assert!(awake(), "awake until the daemon enables demand");
        enable();
        assert!(idle_secs() > 0);
        assert!(!awake(), "a fresh Tap is asleep");
        hold("logic", true);
        assert!(awake());
        hold("logic", false);
        assert!(!awake());
        let t0 = Instant::now();
        assert!(!may_write(), "asleep: a write parks, then is dropped");
        assert!(t0.elapsed() >= PARK);
        assert!(!may_write(), "the rest of the pass is dropped without parking");
        assert!(t0.elapsed() < PARK + PASS + PARK / 2);
        want();
        assert!(awake());
        assert!(may_write());
        assert!(!wait_awake());
    }
}
