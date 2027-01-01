// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The proof of the lock order of the table of the transmitters (transmitters.rs): a status asks the plugins on the
//! signal path with the table released (WardBeckSystems/WBSps.ca-Site-building-tools#64).
//!
//! Why a separate file: it needs a plugin of its own with a lock of its own, and two threads.

use crate::control::{any_running, status};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The lock of the plugin of this test, as the rack lock of a mixer.
static OTHER_PLUGIN: Mutex<()> = Mutex::new(());
/// Set when the reader of this test is inside the signal path hop of the plugin.
static ENTERED: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Set on the reader thread of this test only. Why: the other tests of this program ask the same hop, and must not wait.
    static IS_THE_READER: Cell<bool> = const { Cell::new(false) };
}

/// The signal path hop of the plugin of this test: it takes the lock of the plugin, as a hop that reads its rack does.
fn hop(_flow: &str) -> Option<wbs_plugin::path::Hop> {
    if IS_THE_READER.with(Cell::get) {
        ENTERED.store(true, Ordering::Release);
        drop(OTHER_PLUGIN.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
    }
    None
}

/// A plugin holds its own lock and asks the AES67 plugin, while a status waits for that lock inside the hop of the
/// plugin. With the table held during the hop, neither ends: the status holds the table and waits for the plugin, and
/// the plugin waits for the table.
#[test]
fn a_status_asks_a_plugin_with_the_table_released() {
    wbs_plugin::path::provide(hop);
    let held = OTHER_PLUGIN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let reader = std::thread::spawn(|| {
        IS_THE_READER.with(|flag| flag.set(true));
        // A description that is fresh asks no plugin (two seconds, `Shown`): read until one is made again.
        let start = Instant::now();
        while !ENTERED.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(30) {
            status();
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let start = Instant::now();
    while !ENTERED.load(Ordering::Acquire) {
        assert!(start.elapsed() < Duration::from_secs(30), "the status asked no plugin");
        std::thread::sleep(Duration::from_millis(10));
    }
    // The reader is inside the hop now, and waits for the lock that this thread holds.
    let (answer_sender, answer_receiver) = mpsc::channel();
    std::thread::spawn(move || answer_sender.send(any_running()));
    let answer = answer_receiver.recv_timeout(Duration::from_secs(20));
    drop(held);
    assert!(answer.is_ok(), "the table of the transmitters is held while the status asks a plugin");
    reader.join().unwrap();
}
