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
//!   shared ring header, where every process and GET /api/mxl (the API (Application Programming Interface) of the MXL (Media
//!   eXchange Layer) rings) see it.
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
/// Why: a resting source skipped over silence 10 times a second wrote 2,489 information lines in 8 hours (Tap #62).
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
    /// The longest time between two passes, in microseconds.
    pub worst_microseconds: AtomicU64,
    /// The process clock (microseconds since `epoch`) of the last pass, and of the last log line.
    last_microseconds: AtomicU64,
    logged_microseconds: AtomicU64,
    /// The quiet skips: jumps over silence alone.
    pub quiet: AtomicU64,
    /// The holds: the reader waited for a writer that went back.
    pub held: AtomicU64,
    /// The process clock (microseconds since `epoch`) of the last line of quiet skips alone.
    quiet_logged_microseconds: AtomicU64,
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
    /// The furthest that its writer was ahead of the reader (a late reader or a burst), in milliseconds.
    behind_milliseconds: f64,
    /// The furthest that its writer went back behind the reader (its head was set back), in milliseconds.
    back_milliseconds: f64,
}

/// How far a reader's writer is from it: `ahead` frames ahead in a ring of `ring_length`, at `rate` hertz. More than half
/// a ring ahead is a writer that went back: negative. In milliseconds.
///
/// Why: a ring position has no sign. A writer that is set back 10 milliseconds looks 9,990 milliseconds ahead (Tap #62).
pub fn distance_ms(ahead: usize, ring_length: usize, rate: u32) -> f64 {
    let signed_frames = if ahead > ring_length / 2 { ahead as f64 - ring_length as f64 } else { ahead as f64 };
    signed_frames * 1000.0 / rate.max(1) as f64
}

/// The process's counters. Why: a loop registers once; `snapshot` lists them all.
static ALL: Mutex<Vec<&'static Counts>> = Mutex::new(Vec::new());

/// Gives the time since the first call, in microseconds. Why: one monotonic clock for every counter, in an atomic.
fn now_microseconds() -> u64 {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
}

/// Gives the counter of thread `name`, made at the first call (one leak of a small struct per name).
///
/// Why: a loop keeps the `&'static` and counts with atomics, so a pass never takes a lock.
pub fn counter(name: &'static str) -> &'static Counts {
    let mut all = crate::lock(&ALL);
    if let Some(counts) = all.iter().find(|counts| counts.name == name) {
        return counts;
    }
    let counts: &'static Counts = Box::leak(Box::new(Counts {
        name,
        passes: AtomicU64::new(0),
        late: AtomicU64::new(0),
        jumps: AtomicU64::new(0),
        worst_microseconds: AtomicU64::new(0),
        last_microseconds: AtomicU64::new(0),
        logged_microseconds: AtomicU64::new(0),
        quiet: AtomicU64::new(0),
        held: AtomicU64::new(0),
        quiet_logged_microseconds: AtomicU64::new(0),
        logged: Mutex::new((0, 0, 0, 0)),
        inputs: Mutex::new(Vec::new()),
    }));
    all.push(counts);
    counts
}

impl Counts {
    /// Counts one pass. A pass more than `deadline` after the last one counts as late. The first pass, and the first
    /// after `rest` (the loop slept on purpose: the demand gate), only set the clock.
    ///
    /// Why: a loop that is not run in time loses its margin before it drops audio.
    pub fn tick(&self, deadline: Duration) {
        let now = now_microseconds();
        let last = self.last_microseconds.swap(now, Ordering::Relaxed);
        self.passes.fetch_add(1, Ordering::Relaxed);
        if last == 0 {
            return;
        }
        let gap = now.saturating_sub(last);
        self.worst_microseconds.fetch_max(gap, Ordering::Relaxed);
        if gap > deadline.as_micros() as u64 {
            self.late.fetch_add(1, Ordering::Relaxed);
            self.maybe_log(now);
        }
    }

    /// Marks that the loop slept on purpose (the Tap asleep, nothing routed): the next pass is not late.
    /// Why: a wait that the loop chose is no dropout.
    pub fn rest(&self) {
        self.last_microseconds.store(0, Ordering::Relaxed);
    }

    /// Counts one live-edge jump, and an underrun on `out` (the flow that now has a gap), when given.
    /// Why: a jump is a dropout that the listener hears.
    pub fn jump(&self, out: Option<&wbs_mxl::MxlFlow>) {
        self.jumps.fetch_add(1, Ordering::Relaxed);
        if let Some(flow) = out {
            flow.count_underrun();
        }
        self.maybe_log(now_microseconds());
    }

    /// Counts one live-edge jump of the input `input` (its name in the module and its flow), whose writer was `distance`
    /// milliseconds from the reader (`distance_ms`; negative: the writer went back). With `quiet`, all that was skipped is silence: it is
    /// counted apart, as a quiet skip. It allocates, but only at a jump.
    ///
    /// Why: 1,231 jumps in the log did not tell which of 50 inputs to look at (Tap #62).
    pub fn jump_on(&self, input: &str, distance: f64, quiet: bool) {
        (if quiet { &self.quiet } else { &self.jumps }).fetch_add(1, Ordering::Relaxed);
        self.note(input, distance, |jumped| *(if quiet { &mut jumped.quiet } else { &mut jumped.jumps }) += 1);
        self.maybe_log(now_microseconds());
    }

    /// Counts one hold of the input `input`: its writer went back `back_milliseconds` behind the reader, and the reader waits for
    /// it. A hold skips nothing and plays nothing twice: it is no live-edge jump, but the log line names it.
    ///
    /// Why: before, the reader jumped back and played that audio again, a jump each time (Tap #62).
    pub fn held_on(&self, input: &str, back_milliseconds: f64) {
        self.held.fetch_add(1, Ordering::Relaxed);
        self.note(input, -back_milliseconds.abs(), |jumped| jumped.held += 1);
        self.maybe_log(now_microseconds());
    }

    /// Notes one event of `input` at `distance` milliseconds in the list of the next log line. It allocates, but only
    /// then.
    fn note(&self, input: &str, distance: f64, count: impl FnOnce(&mut Jumped)) {
        let mut inputs = crate::lock(&self.inputs);
        let position = inputs.iter().position(|jumped| jumped.input == input).unwrap_or_else(|| {
            inputs.push(Jumped { input: input.to_string(), jumps: 0, quiet: 0, held: 0, behind_milliseconds: 0.0, back_milliseconds: 0.0 });
            inputs.len() - 1
        });
        let jumped = &mut inputs[position];
        count(jumped);
        jumped.behind_milliseconds = jumped.behind_milliseconds.max(distance);
        jumped.back_milliseconds = jumped.back_milliseconds.max(-distance);
    }

    /// Gives the inputs that jumped since the last log line, as text, and forgets them. Why: the end of the log line.
    fn take_inputs(&self) -> String {
        let mut text = String::new();
        for jumped in crate::lock(&self.inputs).drain(..) {
            text += &format!("; {}:", jumped.input);
            if jumped.jumps > 0 {
                text += &format!(" {}x", jumped.jumps);
            }
            if jumped.quiet > 0 {
                text += &format!(" {}x in silence", jumped.quiet);
            }
            if jumped.held > 0 {
                text += &format!(" held {}x", jumped.held);
            }
            if jumped.behind_milliseconds > 0.0 {
                text += &format!(" up to {:.0} ms behind", jumped.behind_milliseconds);
            }
            if jumped.back_milliseconds > 0.0 {
                text += &format!(" its writer went back up to {:.0} ms", jumped.back_milliseconds);
            }
        }
        text
    }

    /// Writes one log line with the counts since the last line, at most each `LOG_EVERY`.
    /// Why: the log is how the other racks and the COMPUTER see a dropout in this process.
    fn maybe_log(&self, now: u64) {
        let last = self.logged_microseconds.load(Ordering::Relaxed);
        if last != 0 && now.saturating_sub(last) < LOG_EVERY.as_micros() as u64 {
            return;
        }
        if self.logged_microseconds.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
            return;
        }
        let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        let (late, jumps, quiet, held) = (load(&self.late), load(&self.jumps), load(&self.quiet), load(&self.held));
        let mut logged = crate::lock(&self.logged);
        let (new_late, new_jumps, new_quiet, new_held) = (late - logged.0, jumps - logged.1, quiet - logged.2, held - logged.3);
        if new_jumps == 0 && new_late == 0 && new_held == 0 {
            // Skips over silence alone: no audio was lost. One line a minute at most, with all the skips since.
            let quiet_logged = self.quiet_logged_microseconds.load(Ordering::Relaxed);
            if new_quiet == 0 || (quiet_logged != 0 && now.saturating_sub(quiet_logged) < QUIET_EVERY.as_micros() as u64) {
                return;
            }
            self.quiet_logged_microseconds.store(now, Ordering::Relaxed);
            *logged = (late, jumps, quiet, held);
            drop(logged);
            let inputs = self.take_inputs();
            wbs_log::info("dropouts", &format!("{}: {new_quiet} skip(s) over silence since the last line{inputs}", self.name));
            return;
        }
        *logged = (late, jumps, quiet, held);
        drop(logged);
        let worst = load(&self.worst_microseconds) as f64 / 1000.0;
        let inputs = self.take_inputs();
        let holds = if new_held > 0 { format!(", {new_held} hold(s) for a writer that went back") } else { String::new() };
        wbs_log::warn(
            "dropouts",
            &format!(
                "{}: {new_jumps} dropout(s) (live-edge jumps) and {new_late} late pass(es){holds} since the last line; worst gap {worst:.1} ms{inputs}",
                self.name
            ),
        );
    }
}

/// Gives each counter of this process: (thread, passes, late, jumps, worst gap in microseconds), in the order
/// made. Why: the API and the tests read them.
pub fn snapshot() -> Vec<(&'static str, u64, u64, u64, u64)> {
    crate::lock(&ALL)
        .iter()
        .map(|counts| {
            let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
            (counts.name, load(&counts.passes), load(&counts.late), load(&counts.jumps), load(&counts.worst_microseconds))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_pass_and_a_jump_are_counted() {
        let counts = counter("test-loop");
        assert!(std::ptr::eq(counts, counter("test-loop")), "one counter per name");
        counts.tick(Duration::from_millis(50));
        counts.tick(Duration::from_millis(50));
        assert_eq!(counts.late.load(Ordering::Relaxed), 0);
        std::thread::sleep(Duration::from_millis(5));
        counts.tick(Duration::from_millis(1));
        assert_eq!(counts.late.load(Ordering::Relaxed), 1);
        assert!(counts.worst_microseconds.load(Ordering::Relaxed) >= 5000);
        counts.rest();
        std::thread::sleep(Duration::from_millis(5));
        counts.tick(Duration::from_millis(1));
        assert_eq!(counts.late.load(Ordering::Relaxed), 1, "a chosen rest is not late");
        counts.jump(None);
        let entry = snapshot().into_iter().find(|entry| entry.0 == "test-loop").unwrap();
        assert_eq!((entry.1, entry.2, entry.3), (4, 1, 1));
    }

    /// Why: the log must name the input and tell a late reader from a writer that went back (Tap #62).
    #[test]
    fn a_jump_names_its_input_and_distance() {
        assert_eq!(distance_ms(5424, 480_000, 48_000), 113.0);
        assert!((distance_ms(480_000 - 566, 480_000, 48_000) + 11.8).abs() < 0.1);
        let counts = counter("test-inputs");
        // The first jump writes a line at once; the next ones wait for the next line.
        counts.jump_on("first", 101.0, false);
        counts.jump_on("MXL67-1 (wbs-flow-master-stereo)", 113.0, false);
        counts.jump_on("MXL67-1 (wbs-flow-master-stereo)", -11.8, false);
        counts.jump_on("stn2", 105.4, true);
        assert_eq!((counts.jumps.load(Ordering::Relaxed), counts.quiet.load(Ordering::Relaxed)), (3, 1), "silence is no dropout");
        assert_eq!(counts.take_inputs(), "; MXL67-1 (wbs-flow-master-stereo): 2x up to 113 ms behind its writer went back up to 12 ms; stn2: 1x in silence up to 105 ms behind");
        assert_eq!(counts.take_inputs(), "");
        counts.held_on("MXL67-5 (wbs-network-ams81)", 24.6);
        assert_eq!((counts.jumps.load(Ordering::Relaxed), counts.held.load(Ordering::Relaxed)), (3, 1), "a hold is no jump");
        assert_eq!(counts.take_inputs(), "; MXL67-5 (wbs-network-ams81): held 1x its writer went back up to 25 ms");
    }

    /// Why: skips over silence alone write one line a minute at most; their count is kept for that line (Tap #62).
    #[test]
    fn quiet_skips_log_once_a_minute() {
        let counts = counter("test-quiet");
        counts.jump_on("cue1 (wbs-pod-pod16)", 63.0, true);
        let first = counts.quiet_logged_microseconds.load(Ordering::Relaxed);
        assert_ne!(first, 0, "the first quiet line is written");
        assert_eq!(*crate::lock(&counts.logged), (0, 0, 1, 0));
        // 10 seconds later (the next LOG_EVERY): no new quiet line, the skips wait for the minute.
        counts.jump_on("cue1 (wbs-pod-pod16)", 63.0, true);
        counts.maybe_log(first + LOG_EVERY.as_micros() as u64 + 1);
        assert_eq!(counts.quiet_logged_microseconds.load(Ordering::Relaxed), first);
        assert_eq!(*crate::lock(&counts.logged), (0, 0, 1, 0), "the skip waits for the next quiet line");
        // A minute after the first: one line with both.
        counts.maybe_log(first + QUIET_EVERY.as_micros() as u64 + 1);
        assert_eq!(*crate::lock(&counts.logged), (0, 0, 2, 0));
        assert_eq!(counts.take_inputs(), "");
    }
}
