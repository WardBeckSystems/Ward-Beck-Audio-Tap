// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The dropout counts of the audio loops: late passes and live-edge jumps, per thread.
//!
//! - A **late pass**: the time from one pass to the next was longer than the loop's deadline. The audio still
//!   flows (the loop catches up), but the margin is gone.
//! - A **jump**: a reader was more than `MAX_BLOCK` behind its input and skipped to the live edge. That is a gap in
//!   the audio: a dropout. `jump_on` also keeps the input that jumped and how far its writer was (Tap #62).
//! - A **quiet skip**: the same jump, but all that was skipped is silence. No audio is lost, so it is no dropout; the
//!   log names it all the same, in one line a minute at most (`QUIET_EVERY`).
//! - A **hold**: the writer's head went back behind the reader. The reader waits for it (no audio is skipped nor
//!   played twice); the log names the input and how far its writer went back.
//!
//! The loop also counts a jump on the flow that it writes (`MxlFlow::count_underrun`), in the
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

/// The shortest time between two lines of quiet skips alone (no dropout, no late pass, no hold).
///
/// Why: a resting source skipped over silence 10 times a second wrote 2,489 INFO lines in 8 h (Tap #62).
pub const QUIET_EVERY: Duration = Duration::from_secs(60);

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
    /// The quiet skips: jumps over silence alone.
    pub quiet: AtomicU64,
    /// The holds: the reader waited for a writer that went back.
    pub held: AtomicU64,
    /// The process clock (µs since `epoch`) of the last line of quiet skips alone.
    quiet_logged_us: AtomicU64,
    /// The late passes, jumps, quiet skips and holds at the last log line.
    logged: Mutex<(u64, u64, u64, u64)>,
    /// The inputs that jumped since the last log line.
    inputs: Mutex<Vec<Jumped>>,
}

/// One input that jumped since the last log line. Why: the count alone does not tell which input to look at (Tap #62).
struct Jumped {
    input: String,
    jumps: u32,
    quiet: u32,
    held: u32,
    /// The furthest that its writer was ahead of the reader (a late reader or a burst), in ms.
    behind_ms: f64,
    /// The furthest that its writer went back behind the reader (its head was set back), in ms.
    back_ms: f64,
}

/// How far a reader's writer is from it: `a` frames ahead in a ring of `len`, at `rate` Hz. More than half a ring ahead
/// is a writer that went back: negative. In ms.
///
/// Why: a ring position has no sign. A writer that is set back 10 ms looks 9,990 ms ahead (Tap #62).
pub fn distance_ms(a: usize, len: usize, rate: u32) -> f64 {
    let d = if a > len / 2 { a as f64 - len as f64 } else { a as f64 };
    d * 1000.0 / rate.max(1) as f64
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
        quiet: AtomicU64::new(0),
        held: AtomicU64::new(0),
        quiet_logged_us: AtomicU64::new(0),
        logged: Mutex::new((0, 0, 0, 0)),
        inputs: Mutex::new(Vec::new()),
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

    /// Counts one live-edge jump of the input `input` (its name in the module and its flow), whose writer was `ms` from
    /// the reader (`distance_ms`; negative: the writer went back). With `quiet`, all that was skipped is silence: it is
    /// counted apart, as a quiet skip. It allocates, but only at a jump.
    ///
    /// Why: 1,231 jumps in the log did not tell which of 50 inputs to look at (Tap #62).
    pub fn jump_on(&self, input: &str, ms: f64, quiet: bool) {
        (if quiet { &self.quiet } else { &self.jumps }).fetch_add(1, Ordering::Relaxed);
        self.note(input, ms, |j| *(if quiet { &mut j.quiet } else { &mut j.jumps }) += 1);
        self.maybe_log(now_us());
    }

    /// Counts one hold of the input `input`: its writer went back `back_ms` behind the reader, and the reader waits for
    /// it. A hold skips nothing and plays nothing twice: it is no live-edge jump, but the log line names it.
    ///
    /// Why: before, the reader jumped back and played that audio again, a jump each time (Tap #62).
    pub fn held_on(&self, input: &str, back_ms: f64) {
        self.held.fetch_add(1, Ordering::Relaxed);
        self.note(input, -back_ms.abs(), |j| j.held += 1);
        self.maybe_log(now_us());
    }

    /// Notes one event of `input` at distance `ms` in the list of the next log line. It allocates, but only then.
    fn note(&self, input: &str, ms: f64, count: impl FnOnce(&mut Jumped)) {
        let mut l = crate::lock(&self.inputs);
        let i = l.iter().position(|j| j.input == input).unwrap_or_else(|| {
            l.push(Jumped { input: input.to_string(), jumps: 0, quiet: 0, held: 0, behind_ms: 0.0, back_ms: 0.0 });
            l.len() - 1
        });
        let j = &mut l[i];
        count(j);
        j.behind_ms = j.behind_ms.max(ms);
        j.back_ms = j.back_ms.max(-ms);
    }

    /// Gives the inputs that jumped since the last log line, as text, and forgets them. Why: the end of the log line.
    fn take_inputs(&self) -> String {
        let mut s = String::new();
        for j in crate::lock(&self.inputs).drain(..) {
            s += &format!("; {}:", j.input);
            if j.jumps > 0 {
                s += &format!(" {}x", j.jumps);
            }
            if j.quiet > 0 {
                s += &format!(" {}x in silence", j.quiet);
            }
            if j.held > 0 {
                s += &format!(" held {}x", j.held);
            }
            if j.behind_ms > 0.0 {
                s += &format!(" up to {:.0} ms behind", j.behind_ms);
            }
            if j.back_ms > 0.0 {
                s += &format!(" its writer went back up to {:.0} ms", j.back_ms);
            }
        }
        s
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
        let ld = |a: &AtomicU64| a.load(Ordering::Relaxed);
        let (late, jumps, quiet, held) = (ld(&self.late), ld(&self.jumps), ld(&self.quiet), ld(&self.held));
        let mut l = crate::lock(&self.logged);
        let (dl, dj, dq, dh) = (late - l.0, jumps - l.1, quiet - l.2, held - l.3);
        if dj == 0 && dl == 0 && dh == 0 {
            // Skips over silence alone: no audio was lost. One line a minute at most, with all the skips since.
            let q = self.quiet_logged_us.load(Ordering::Relaxed);
            if dq == 0 || (q != 0 && now.saturating_sub(q) < QUIET_EVERY.as_micros() as u64) {
                return;
            }
            self.quiet_logged_us.store(now, Ordering::Relaxed);
            *l = (late, jumps, quiet, held);
            drop(l);
            let inputs = self.take_inputs();
            wbs_log::info("dropouts", &format!("{}: {dq} skip(s) over silence since the last line{inputs}", self.name));
            return;
        }
        *l = (late, jumps, quiet, held);
        drop(l);
        let worst = ld(&self.worst_us) as f64 / 1000.0;
        let inputs = self.take_inputs();
        let holds = if dh > 0 { format!(", {dh} hold(s) for a writer that went back") } else { String::new() };
        wbs_log::warn(
            "dropouts",
            &format!(
                "{}: {dj} dropout(s) (live-edge jumps) and {dl} late pass(es){holds} since the last line; worst gap {worst:.1} ms{inputs}",
                self.name
            ),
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

    /// Why: the log must name the input and tell a late reader from a writer that went back (Tap #62).
    #[test]
    fn a_jump_names_its_input_and_distance() {
        assert_eq!(distance_ms(5424, 480_000, 48_000), 113.0);
        assert!((distance_ms(480_000 - 566, 480_000, 48_000) + 11.8).abs() < 0.1);
        let c = counter("test-inputs");
        // The first jump writes a line at once; the next ones wait for the next line.
        c.jump_on("first", 101.0, false);
        c.jump_on("MXL67-1 (wbs-flow-master-stereo)", 113.0, false);
        c.jump_on("MXL67-1 (wbs-flow-master-stereo)", -11.8, false);
        c.jump_on("stn2", 105.4, true);
        assert_eq!((c.jumps.load(Ordering::Relaxed), c.quiet.load(Ordering::Relaxed)), (3, 1), "silence is no dropout");
        assert_eq!(c.take_inputs(), "; MXL67-1 (wbs-flow-master-stereo): 2x up to 113 ms behind its writer went back up to 12 ms; stn2: 1x in silence up to 105 ms behind");
        assert_eq!(c.take_inputs(), "");
        c.held_on("MXL67-5 (wbs-network-ams81)", 24.6);
        assert_eq!((c.jumps.load(Ordering::Relaxed), c.held.load(Ordering::Relaxed)), (3, 1), "a hold is no jump");
        assert_eq!(c.take_inputs(), "; MXL67-5 (wbs-network-ams81): held 1x its writer went back up to 25 ms");
    }

    /// Why: skips over silence alone write one line a minute at most; their count is kept for that line (Tap #62).
    #[test]
    fn quiet_skips_log_once_a_minute() {
        let c = counter("test-quiet");
        c.jump_on("cue1 (wbs-pod-pod16)", 63.0, true);
        let first = c.quiet_logged_us.load(Ordering::Relaxed);
        assert_ne!(first, 0, "the first quiet line is written");
        assert_eq!(*crate::lock(&c.logged), (0, 0, 1, 0));
        // 10 s later (the next LOG_EVERY): no new quiet line, the skips wait for the minute.
        c.jump_on("cue1 (wbs-pod-pod16)", 63.0, true);
        c.maybe_log(first + LOG_EVERY.as_micros() as u64 + 1);
        assert_eq!(c.quiet_logged_us.load(Ordering::Relaxed), first);
        assert_eq!(*crate::lock(&c.logged), (0, 0, 1, 0), "the skip waits for the next quiet line");
        // A minute after the first: one line with both.
        c.maybe_log(first + QUIET_EVERY.as_micros() as u64 + 1);
        assert_eq!(*crate::lock(&c.logged), (0, 0, 2, 0));
        assert_eq!(c.take_inputs(), "");
    }
}
