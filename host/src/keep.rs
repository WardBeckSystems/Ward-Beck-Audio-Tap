// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! `--keep`: runs the Tap as a child and starts it again after each exit, but not after an ABANDON (exit 75).
//!
//! Why: on Linux, systemd does this (linux/ward-beck-audio-tap.service). The Windows Task Scheduler does not start a
//! task again that ended with exit 0, and it cannot tell exit 75 from the others. Thus the Windows task runs
//! `ward-beck-audio-tap --keep` (windows/install.ps1), and this file has the same rule as the service (Tap #41).

use crate::http::EXIT_ABANDON;
use std::collections::VecDeque;
use std::process::Command;
use std::time::{Duration, Instant};

/// The time between an exit and the next start. Why: RestartSec of the Linux service.
const PAUSE: Duration = Duration::from_secs(3);
/// The maximum number of starts in WINDOW. Why: StartLimitBurst of the Linux service.
const STARTS: usize = 5;
/// The time in which the starts count. Why: StartLimitIntervalSec of the Linux service.
const WINDOW: Duration = Duration::from_secs(60);

/// The times of the last starts. Why: a Tap that cannot start must not start again for ever.
#[derive(Default)]
struct Starts(VecDeque<Instant>);

impl Starts {
    /// Counts a start at `now`. It gives false, and does not count, when STARTS starts are in the last WINDOW.
    fn allow(&mut self, now: Instant) -> bool {
        while self.0.front().is_some_and(|started| now.duration_since(*started) >= WINDOW) {
            self.0.pop_front();
        }
        let ok = self.0.len() < STARTS;
        if ok {
            self.0.push_back(now);
        }
        ok
    }
}

/// Runs `tap` again and again: `clock` gives the time, `pause` waits, `tap` gives the exit code (None: killed, or it did
/// not start). It returns the exit code of the keeper: 0 after an ABANDON, 1 when the starts are used up.
fn keep(clock: impl Fn() -> Instant, pause: impl Fn(), mut tap: impl FnMut() -> Option<i32>) -> i32 {
    let mut starts = Starts::default();
    while starts.allow(clock()) {
        let code = tap();
        // The Tap writes the same log file: follow its size and its rotation.
        wbs_log::follow_file();
        if code == Some(EXIT_ABANDON) {
            wbs_log::info("keep", "the Tap was abandoned, or one already runs: it is not started again");
            return 0;
        }
        wbs_log::warn("keep", &format!("the Tap stopped ({}): starting it again", code.map_or("no exit code".into(), |exit_code| format!("exit {exit_code}"))));
        pause();
    }
    wbs_log::error("keep", &format!("{STARTS} starts in {} s: the Tap is not started again", WINDOW.as_secs()));
    1
}

/// Runs this binary with `arguments` (without `--keep`) and keeps it up. It returns the exit code of the keeper.
pub fn run(arguments: &[String]) -> i32 {
    let arguments: Vec<&String> = arguments.iter().filter(|argument| *argument != "--keep").collect();
    keep(Instant::now, || std::thread::sleep(PAUSE), || {
        let executable = std::env::current_exe().ok()?;
        // WBS_KEPT: a start that finds the same Tap running ends the keeper, not only itself (crate::instance).
        Command::new(executable).args(&arguments).env("WBS_KEPT", "1").status().ok()?.code()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Runs the keeper with these exit codes, each run `up` seconds long. Gives (the keeper's exit code, the starts).
    fn runs(codes: &[Option<i32>], up: u64) -> (i32, usize) {
        let (start, elapsed_seconds, start_count) = (Instant::now(), Cell::new(0), Cell::new(0));
        let add = |seconds: u64| elapsed_seconds.set(elapsed_seconds.get() + seconds);
        let code = keep(
            || start + Duration::from_secs(elapsed_seconds.get()),
            || add(PAUSE.as_secs()),
            || {
                add(up);
                start_count.set(start_count.get() + 1);
                codes[(start_count.get() - 1).min(codes.len() - 1)]
            },
        );
        (code, start_count.get())
    }

    #[test]
    fn every_exit_starts_it_again_but_an_abandon() {
        assert_eq!(runs(&[Some(0), Some(1), None, Some(EXIT_ABANDON)], 1), (0, 4));
        // A Tap that stops now and then comes back each time.
        let mut often = vec![Some(0); 50];
        often.push(Some(EXIT_ABANDON));
        assert_eq!(runs(&often, 20), (0, 51));
    }

    #[test]
    fn five_starts_in_a_minute_then_no_more() {
        assert_eq!(runs(&[Some(1)], 0), (1, 5));
    }
}
