// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The dropout counts of the audio loops: late passes and live-edge jumps, per thread.
//!
//! - A **late pass**: the time from one pass to the next was longer than the loop's deadline. The audio still
//!   flows (the loop catches up), but the margin is gone.
//! - A **jump**: a reader was more than `MAX_BLOCK` behind its input and skipped to the live edge. That is a gap in
//!   the audio: a dropout. The loop also counts it on the flow that it writes (`MxlFlow::count_underrun`), in the
//!   shared ring header, where every process and GET /api/mxl see it.
//!
//! Each loop takes its counter once (`counter("router")`) and calls `tick` at the top of each pass and `jump` when it
//! skips. Nothing here allocates after the first `counter` call of a name. The log gets one line per thread at most
//! each `LOG_EVERY`, with the counts since the last line (CM444 COMPUTER and the Logging rack read the log).
//!
//! Why: before this, a reader that fell behind jumped in silence; `overrun_count` / `underrun_count` existed but
//! nothing counted (docs/ELASTIC-DSP.md R6, step 1). The growth of the console and the intercom must be proved to
//! cause no dropout, and that needs counts. Why a separate file: counting is one job, apart from the reader.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The shortest time between two log lines of one thread. Why: a loop in trouble drops each pass; the log must
/// not fill (the same rule as the COMPUTER bottlenecks, Tap #27).
pub const LOG_EVERY: Duration = Duration::from_secs(10);

/// The counts of one audio loop. Why: one per thread, kept for the life of the process.
pub struct Counts {
    name: &'static str,
    /// Passes counted.
    pub passes: AtomicU64,
    /// Passes later than the deadline.
    pub late: AtomicU64,
    /// Live-edge jumps (dropouts).
    pub jumps: AtomicU64,
    /// The longest time between two passes, in µs.
    pub worst_us: AtomicU64,
    /// The process clock (µs since `epoch`) of the last pass, and of the last log line.
    last_us: AtomicU64,
    logged_us: AtomicU64,
    /// The late passes and jumps at the last log line.
    logged: Mutex<(u64, u64)>,
}

/// The process's counters. Why: a loop registers once; `snapshot` lists them all.
static ALL: Mutex<Vec<&'static Counts>> = Mutex::new(Vec::new());

/// Gives the time since the first call, in µs. Why: one monotonic clock for every counter, in an atomic.
fn now_us() -> u64 {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
}

/// Gives the counter of thread `name`, made at the first call (one leak of a small struct per name).
///
/// Why: a loop keeps the `&'static` and counts with atomics, so a pass never takes a lock.
pub fn counter(name: &'static str) -> &'static Counts {
    let mut all = crate::lock(&ALL);
    if let Some(c) = all.iter().find(|c| c.name == name) {
        return c;
    }
    let c: &'static Counts = Box::leak(Box::new(Counts {
        name,
        passes: AtomicU64::new(0),
        late: AtomicU64::new(0),
        jumps: AtomicU64::new(0),
        worst_us: AtomicU64::new(0),
        last_us: AtomicU64::new(0),
        logged_us: AtomicU64::new(0),
        logged: Mutex::new((0, 0)),
    }));
    all.push(c);
    c
}

impl Counts {
    /// Counts one pass. A pass more than `deadline` after the last one counts as late. The first pass, and the first
    /// after `rest` (the loop slept on purpose: the demand gate), only set the clock.
    ///
    /// Why: a loop that is not run in time loses its margin before it drops audio.
    pub fn tick(&self, deadline: Duration) {
        let now = now_us();
        let last = self.last_us.swap(now, Ordering::Relaxed);
        self.passes.fetch_add(1, Ordering::Relaxed);
        if last == 0 {
            return;
        }
        let gap = now.saturating_sub(last);
        self.worst_us.fetch_max(gap, Ordering::Relaxed);
        if gap > deadline.as_micros() as u64 {
            self.late.fetch_add(1, Ordering::Relaxed);
            self.maybe_log(now);
        }
    }

    /// Marks that the loop slept on purpose (the Tap asleep, nothing routed): the next pass is not late.
    /// Why: a wait that the loop chose is no dropout.
    pub fn rest(&self) {
        self.last_us.store(0, Ordering::Relaxed);
    }

    /// Counts one live-edge jump, and an underrun on `out` (the flow that now has a gap), when given.
    /// Why: a jump is a dropout that the listener hears.
    pub fn jump(&self, out: Option<&wbs_mxl::MxlFlow>) {
        self.jumps.fetch_add(1, Ordering::Relaxed);
        if let Some(f) = out {
            f.count_underrun();
        }
        self.maybe_log(now_us());
    }

    /// Writes one log line with the counts since the last line, at most each `LOG_EVERY`.
    /// Why: the log is how the other racks and the COMPUTER see a dropout in this process.
    fn maybe_log(&self, now: u64) {
        let last = self.logged_us.load(Ordering::Relaxed);
        if last != 0 && now.saturating_sub(last) < LOG_EVERY.as_micros() as u64 {
            return;
        }
        if self.logged_us.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
            return;
        }
        let (late, jumps) = (self.late.load(Ordering::Relaxed), self.jumps.load(Ordering::Relaxed));
        let mut l = crate::lock(&self.logged);
        let (dl, dj) = (late - l.0, jumps - l.1);
        *l = (late, jumps);
        drop(l);
        let worst = self.worst_us.load(Ordering::Relaxed) as f64 / 1000.0;
        wbs_log::warn(
            "dropouts",
            &format!("{}: {dj} dropout(s) (live-edge jumps) and {dl} late pass(es) since the last line; worst gap {worst:.1} ms", self.name),
        );
    }
}

/// Gives each counter of this process: (thread, passes, late, jumps, worst gap in µs), in the order made.
/// Why: the API and the tests read them.
pub fn snapshot() -> Vec<(&'static str, u64, u64, u64, u64)> {
    crate::lock(&ALL)
        .iter()
        .map(|c| {
            let l = |a: &AtomicU64| a.load(Ordering::Relaxed);
            (c.name, l(&c.passes), l(&c.late), l(&c.jumps), l(&c.worst_us))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_pass_and_a_jump_are_counted() {
        let c = counter("test-loop");
        assert!(std::ptr::eq(c, counter("test-loop")), "one counter per name");
        c.tick(Duration::from_millis(50));
        c.tick(Duration::from_millis(50));
        assert_eq!(c.late.load(Ordering::Relaxed), 0);
        std::thread::sleep(Duration::from_millis(5));
        c.tick(Duration::from_millis(1));
        assert_eq!(c.late.load(Ordering::Relaxed), 1);
        assert!(c.worst_us.load(Ordering::Relaxed) >= 5000);
        c.rest();
        std::thread::sleep(Duration::from_millis(5));
        c.tick(Duration::from_millis(1));
        assert_eq!(c.late.load(Ordering::Relaxed), 1, "a chosen rest is not late");
        c.jump(None);
        let s = snapshot().into_iter().find(|s| s.0 == "test-loop").unwrap();
        assert_eq!((s.1, s.2, s.3), (4, 1, 1));
    }
}
