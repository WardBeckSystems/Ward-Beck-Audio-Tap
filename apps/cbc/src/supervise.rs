// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The supervision of the CBC (Canadian Broadcasting Corporation) test stack in the lab profile (gate `docker_extras`,
//! Tap issue 11).
//!
//! - At the start of the Tap, the supervision powers the stack on (the MXL (Media eXchange Layer) domain in /dev/shm is gone after a boot).
//! - Then it counts the stack's containers that run, each minute. When fewer run than after the last POWER on, it
//!   powers the stack on again, at most one time each minute. An application whose image could not be pulled thus
//!   does not start a loop.
//! - A POWER off from the user holds it until the next POWER on (stack.rs, `cbc-stack.stopped`).
//! - A machine that cannot run the stack (stack::refused) is never powered on.
//!
//! Why a separate file: the watch is one job, apart from the docker commands (stack.rs). plugin.rs calls `start`.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// The time between two checks, and the shortest time between two POWER ons. Why: a failing stack must not loop.
const EVERY: Duration = Duration::from_secs(60);
/// The compose project of docker-compose.mxl-demo.yml. Why: the count finds the stack's containers by its label.
const PROJECT: &str = "mxl-demo";

/// The POWER ons of the supervision after the first. Why: GET /api/cbc/status gives it as `restarts`.
static RESTARTS: AtomicU32 = AtomicU32::new(0);

/// Gives the POWER ons of the supervision after the first. Why: stack::state() shows it.
pub fn restarts() -> u32 {
    RESTARTS.load(Ordering::Relaxed)
}

/// Counts the stack's containers that run, or None when docker does not answer. Why: the check compares it.
fn running() -> Option<usize> {
    let label = format!("label=com.docker.compose.project={PROJECT}");
    let (out, code) = wbs_common::run_command_full(&["docker", "ps", "-q", "--filter", &label, "--filter", "status=running"], Duration::from_secs(10))?;
    (code == 0).then(|| out.lines().filter(|line| !line.trim().is_empty()).count())
}

/// Tells if the supervision powers the stack on now.
///
/// - `ok`: the lab gate is open, the machine can run the stack, the user did not power it off, and no command runs.
/// - `up`: the containers that ran after the last POWER on (None: no POWER on yet). `now`: the containers that run.
/// - `since`: the time from the last POWER on.
///
/// Why: one rule, which the watcher uses and the tests check.
fn should_power(ok: bool, up: Option<usize>, now: Option<usize>, since: Option<Duration>) -> bool {
    ok && since.is_none_or(|elapsed| elapsed >= EVERY) && match up {
        None => true,
        Some(up) => now.is_some_and(|running_now| running_now < up),
    }
}

/// Starts the watch thread. Why: the plugin's start calls it once; the watch acts only in the lab profile.
pub fn start() {
    wbs_common::spawn_named("cbc-supervise", || {
        let (mut last, mut up, mut checked): (Option<Instant>, Option<usize>, Option<Instant>) = (None, None, None);
        let mut was_busy = false;
        while !wbs_common::is_shutting_down() {
            std::thread::sleep(Duration::from_millis(500));
            let busy = crate::stack::busy();
            // After a POWER on (ours or the user's), keep how many containers came up.
            if was_busy && !busy && crate::stack::state()["state"] == "up" {
                up = running();
            }
            was_busy = busy;
            if checked.is_some_and(|time| time.elapsed() < EVERY) {
                continue;
            }
            checked = Some(Instant::now());
            let gate = wbs_common::profile::gates().docker_extras;
            let ok = gate && crate::stack::refused().is_none() && !crate::stack::stopped_by_user() && !busy && crate::stack::stack_folder().is_some();
            let now = if up.is_some() && ok { running() } else { None };
            if !should_power(ok, up, now, last.map(|time| time.elapsed())) {
                continue;
            }
            if last.is_some() {
                RESTARTS.fetch_add(1, Ordering::Relaxed);
                wbs_log::information("cbc", &format!("the lab profile powers the CBC stack on again ({} of {} containers ran)", now.unwrap_or(0), up.unwrap_or(0)));
            } else {
                wbs_log::information("cbc", "the lab profile powers the CBC stack on");
            }
            last = Some(Instant::now());
            if let Err(error) = crate::stack::start(true) {
                wbs_log::warn("cbc", &format!("CBC stack: {error}"));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supervision_rule() {
        assert!(should_power(true, None, None, None), "the first POWER on, at the start");
        assert!(!should_power(false, None, None, None), "not the lab, or held by the user");
        assert!(!should_power(true, Some(5), Some(5), Some(EVERY)), "all run");
        assert!(should_power(true, Some(5), Some(4), Some(EVERY)), "one stopped");
        assert!(!should_power(true, Some(5), Some(4), Some(Duration::from_secs(10))), "at most one time each minute");
        assert!(!should_power(true, Some(4), Some(4), Some(EVERY)), "an image that never pulled is no loop");
        assert!(!should_power(true, Some(5), None, Some(EVERY)), "docker does not answer");
    }
}
