// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Exit holds: a thread that owes a last word on the wire keeps the exit waiting until it has said it.
//!
//! Why: the Tap ends with `std::process::exit`, which runs no `Drop` of another thread. A sender of sACN (streaming
//! Architecture for Control Networks) must send "stream terminated" first, else the lights hold their last colour
//! until the receiver's time-out (Ward-Beck-Audio-Tap#120).
//!
//! A thread takes a hold before it starts, leaves its loop when `is_shutting_down()`, ends its streams and drops the
//! hold. Each exit path calls `stop_and_wait`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The holds that are not dropped yet.
static HELD: AtomicUsize = AtomicUsize::new(0);

/// One hold on the exit; its drop (also in a panic) releases it.
pub struct ExitHold(());

/// Takes a hold on the exit.
pub fn hold_exit() -> ExitHold {
    HELD.fetch_add(1, Ordering::SeqCst);
    ExitHold(())
}

impl Drop for ExitHold {
    fn drop(&mut self) {
        HELD.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Sets the shutdown flag and waits until no hold is left, at most `limit`. Gives false when a hold is left: the exit
/// goes on, so that a stuck thread cannot keep the Tap from stopping.
pub fn stop_and_wait(limit: Duration) -> bool {
    crate::shutdown_flag().store(true, Ordering::SeqCst);
    let end = Instant::now() + limit;
    while HELD.load(Ordering::SeqCst) > 0 {
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}
