// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The state lock of the Tap (Python STATE_LOCK): a re-entrant lock, like Python's threading re-entrant lock (threading.RLock).
//!
//! Why a separate file: the lock is one job. The host and all applications take it through the re-exports in lib.rs.

use std::sync::{Condvar, Mutex};
use std::thread::{self, ThreadId};

/// A re-entrant lock: the thread that holds it can lock it again.
/// Why: the Python code took STATE_LOCK in nested calls. The port keeps that order.
pub struct ReentrantLock {
    state: Mutex<(Option<ThreadId>, usize)>,
    released: Condvar,
}

/// The guard of an ReentrantLock. The drop releases one level. Why: the lock is released at the end of the scope.
pub struct ReentrantLockGuard<'a>(&'a ReentrantLock);

impl ReentrantLock {
    /// Makes an unlocked ReentrantLock. Why: `const`, so that a static can hold it.
    pub const fn new() -> Self {
        ReentrantLock { state: Mutex::new((None, 0)), released: Condvar::new() }
    }
    /// Locks for this thread. It waits while another thread holds the lock. Why: see ReentrantLock.
    pub fn lock(&self) -> ReentrantLockGuard<'_> {
        let me = thread::current().id();
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            match state.0 {
                None => {
                    *state = (Some(me), 1);
                    break;
                }
                Some(owner) if owner == me => {
                    state.1 += 1;
                    break;
                }
                _ => state = self.released.wait(state).unwrap_or_else(|poisoned| poisoned.into_inner()),
            }
        }
        ReentrantLockGuard(self)
    }
}

impl Default for ReentrantLock {
    /// Makes an unlocked ReentrantLock. Why: clippy wants Default beside `new`.
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ReentrantLockGuard<'_> {
    /// Releases one level. At level 0 it frees the lock and wakes the waiting threads. Why: the end of the scope.
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.1 = state.1.saturating_sub(1);
        if state.1 == 0 {
            state.0 = None;
            self.0.released.notify_all();
        }
    }
}

/// The one state lock of the process. Why: see state_lock.
static STATE_LOCK: ReentrantLock = ReentrantLock::new();

/// Takes the state lock, as Python `with STATE_LOCK:`. Why: the routes and the meter stream read a consistent state.
pub fn state_lock() -> ReentrantLockGuard<'static> {
    STATE_LOCK.lock()
}
