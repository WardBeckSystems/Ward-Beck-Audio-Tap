// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The state lock of the Tap (Python STATE_LOCK): a re-entrant lock, like threading.RLock.
//!
//! Why a separate file: the lock is one job. The host and all applications take it through the re-exports in lib.rs.

use std::sync::{Condvar, Mutex};
use std::thread::{self, ThreadId};

/// A re-entrant lock: the thread that holds it can lock it again.
/// Why: the Python code took STATE_LOCK in nested calls. The port keeps that order.
pub struct RLock {
    st: Mutex<(Option<ThreadId>, usize)>,
    cv: Condvar,
}

/// The guard of an RLock. The drop releases one level. Why: the lock is released at the end of the scope.
pub struct RLockGuard<'a>(&'a RLock);

impl RLock {
    /// Makes an unlocked RLock. Why: `const`, so that a static can hold it.
    pub const fn new() -> Self {
        RLock { st: Mutex::new((None, 0)), cv: Condvar::new() }
    }
    /// Locks for this thread. It waits while another thread holds the lock. Why: see RLock.
    pub fn lock(&self) -> RLockGuard<'_> {
        let me = thread::current().id();
        let mut g = self.st.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match g.0 {
                None => {
                    *g = (Some(me), 1);
                    break;
                }
                Some(owner) if owner == me => {
                    g.1 += 1;
                    break;
                }
                _ => g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner()),
            }
        }
        RLockGuard(self)
    }
}

impl Default for RLock {
    /// Makes an unlocked RLock. Why: clippy wants Default beside `new`.
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for RLockGuard<'_> {
    /// Releases one level. At level 0 it frees the lock and wakes the waiting threads. Why: the end of the scope.
    fn drop(&mut self) {
        let mut g = self.0.st.lock().unwrap_or_else(|e| e.into_inner());
        g.1 = g.1.saturating_sub(1);
        if g.1 == 0 {
            g.0 = None;
            self.0.cv.notify_all();
        }
    }
}

/// The one state lock of the process. Why: see state_lock.
static STATE_LOCK: RLock = RLock::new();

/// Takes the state lock, as Python `with STATE_LOCK:`. Why: the routes and the meter stream read a consistent state.
pub fn state_lock() -> RLockGuard<'static> {
    STATE_LOCK.lock()
}
