// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The thread of the write-back queue. It has a connection of its own, so an edit never waits for the copy of a file.

use crate::{file, open};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;
use wbs_asset_catalogue::{Error, Outcome, Store};

/// The longest sleep. Why: another program on this computer can put a file into the queue without waking this thread.
const LONGEST_SLEEP: Duration = Duration::from_secs(60);

/// True: something may be in the queue.
static WORK: Mutex<bool> = Mutex::new(false);
static WOKEN: Condvar = Condvar::new();

/// Tells the thread that something may be in the queue.
pub fn wake() {
    *WORK.lock().unwrap_or_else(PoisonError::into_inner) = true;
    WOKEN.notify_one();
}

/// Waits until `wake`, at most `longest`.
fn sleep(longest: Duration) {
    let work = WORK.lock().unwrap_or_else(PoisonError::into_inner);
    let (mut work, _) = WOKEN.wait_timeout_while(work, longest, |work| !*work).unwrap_or_else(PoisonError::into_inner);
    *work = false;
}

/// Tells the log what came of one file.
fn tell(outcome: &Outcome) {
    match &outcome.message {
        None => wbs_log::information("catalogue", &format!("wrote the metadata into {}", outcome.path.display())),
        Some(message) => wbs_log::warn("catalogue", &format!("metadata not written into {} ({}): {message}", outcome.path.display(), outcome.state)),
    }
}

/// Writes every file that is due: the exports, then the sidecars. Gives how long it is until the next one.
pub fn run_all(store: &Store) -> Result<Duration, Error> {
    while let Some(outcome) = store.run_write_back()? {
        tell(&outcome);
        if outcome.state == "done" {
            crate::trail::written(&outcome.path);
        }
    }
    while let Some(outcome) = store.run_sidecar()? {
        tell(&outcome);
    }
    let next = store.next_write_back()?.into_iter().chain(store.next_sidecar()?).min();
    Ok(next.map_or(LONGEST_SLEEP, |wait| wait.clamp(Duration::from_secs(1), LONGEST_SLEEP)))
}

/// Works through the queue for ever. It makes no database: before the first asset there is nothing to do.
pub fn run() {
    let mut store = None;
    loop {
        if store.is_none() && file().exists() {
            // The routes tell why the database does not open. Here it is only tried again.
            store = open().ok();
        }
        let wait = match store.as_ref().map(run_all) {
            Some(Ok(wait)) => wait,
            Some(Err(error)) => {
                wbs_log::log_limited(wbs_log::Level::Warn, "catalogue", "queue", Duration::from_secs(600), &format!("write-back: {error}"));
                store = None;
                LONGEST_SLEEP
            }
            None => LONGEST_SLEEP,
        };
        sleep(wait);
    }
}
