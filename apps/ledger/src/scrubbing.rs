// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The thread of the scrubber: a pass soon after the start, one each day, and one when a person asks. A pass in which no interval
//! is over reads only the headers.

use crate::settings::{self, Settings};
use crate::{ledger, note_head, state_file};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use wbs_asset_ledger::{take_lowest_priority, Report, Result, Scrubber, SidecarList};

/// How long after the start the first pass begins. Why: the Tap is busy enough when it starts.
const AFTER_START: Duration = Duration::from_secs(600);
const BETWEEN_PASSES: Duration = Duration::from_secs(86_400);
/// How long after a failure the next pass begins.
const AFTER_FAILURE: Duration = Duration::from_secs(3600);

/// What the routes and the thread tell each other.
struct Shared {
    /// A pass that a person asked for. True: every file.
    asked: Option<bool>,
    running: bool,
    error: Option<String>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared { asked: None, running: false, error: None });
static WOKEN: Condvar = Condvar::new();
/// Ends the pass that runs.
static STOP: AtomicBool = AtomicBool::new(false);

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn is_running() -> bool {
    shared().running
}

/// Gives why the last pass ended before its time. None: it did not.
pub fn last_error() -> Option<String> {
    shared().error.clone()
}

/// Asks for a pass now.
pub fn ask(all: bool) {
    let mut shared = shared();
    shared.asked = Some(all || shared.asked == Some(true));
    WOKEN.notify_one();
}

/// Stops the pass that runs, and takes back one that was asked for.
pub fn stop() {
    shared().asked = None;
    STOP.store(true, Ordering::Relaxed);
}

/// A scrubber that was switched off stops.
pub fn settings_changed(settings: &Settings) {
    if !settings.scrub {
        stop();
    }
}

/// Waits until somebody asks, at most `longest`. Gives what was asked.
fn wait(longest: Duration) -> Option<bool> {
    let (mut shared, _) = WOKEN.wait_timeout_while(shared(), longest, |shared| shared.asked.is_none()).unwrap_or_else(PoisonError::into_inner);
    // A stop from before this moment was for the pass before.
    STOP.store(false, Ordering::Relaxed);
    shared.asked.take()
}

/// Works for ever.
pub fn run() {
    if let Err(reason) = take_lowest_priority() {
        wbs_log::warn("ledger", &format!("the scrubber runs with the usual priority: {reason}"));
    }
    let mut longest = AFTER_START;
    loop {
        let asked = wait(longest);
        longest = match pass(asked) {
            Ok(()) => BETWEEN_PASSES,
            Err(error) => {
                wbs_log::error("ledger", &format!("scrub: {error}"));
                AFTER_FAILURE
            }
        };
    }
}

/// Does a pass when somebody asked or the settings want it, and tells what it found.
pub fn pass(asked: Option<bool>) -> Result<()> {
    shared().running = true;
    let result = settings::read().and_then(|settings| if settings.scrub || asked.is_some() { scrub(&settings, asked == Some(true)) } else { Ok(()) });
    let mut shared = shared();
    shared.running = false;
    shared.error = result.as_ref().err().map(ToString::to_string);
    result
}

fn scrub(settings: &Settings, all: bool) -> Result<()> {
    let scrubber = Scrubber { ledger: ledger(), state_file: state_file(), settings: settings.scrubber() };
    let list = SidecarList { folders: settings.searched() };
    let report = scrubber.run(&list, all, &|| STOP.load(Ordering::Relaxed) || wbs_common::is_shutting_down())?;
    tell(&report);
    note_head(settings)?;
    Ok(())
}

/// Puts the result in the log, with the latest hash of the ledger: the log is another file, and goes to other places.
fn tell(report: &Report) {
    let Some(run) = &report.run else { return };
    let head = ledger().chain.head().ok().flatten().map_or("no entry yet".into(), |head| format!("entry {} has the hash {}", head.sequence, head.hash));
    let state = if run.finished.is_some() { "finished" } else { "stopped" };
    wbs_log::information("ledger", &format!("scrub {} {state}: {} files looked at, {} MB read; in the ledger {head}", run.number, run.looked_at, run.bytes / 1_000_000));
    for (count, what) in [(report.problems.len(), "recordings are changed, missing or unreadable"), (run.unread.len(), "folders or sidecars could not be read")] {
        if count > 0 {
            wbs_log::warn("ledger", &format!("scrub {}: {count} {what}: GET /api/ledger/scrub", run.number));
        }
    }
}
