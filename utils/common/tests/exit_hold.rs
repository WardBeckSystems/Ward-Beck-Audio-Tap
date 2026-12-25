// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The exit holds (src/exit_hold.rs). A file of its own: the wait sets the shutdown flag of the whole process.

use std::time::Duration;
use wbs_common::exit_hold::{hold_exit, stop_and_wait};

/// A held exit waits for the thread's drop; a hold that stays ends the wait at the limit.
#[test]
fn waits_for_the_holds() {
    let hold = hold_exit();
    let worker = std::thread::spawn(move || {
        while !wbs_common::is_shutting_down() {
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(hold);
    });
    assert!(stop_and_wait(Duration::from_secs(5)));
    worker.join().unwrap();
    let stuck = hold_exit();
    assert!(!stop_and_wait(Duration::from_millis(20)));
    drop(stuck);
    assert!(stop_and_wait(Duration::ZERO));
}
