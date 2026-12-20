// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The client watchdog: a tone or a Bit Spitter that a closed or crashed page left on stops by itself.
//!
//! Why a separate file: the watchdog is one job, apart from the generators. Each browser request (it carries
//! Sec-Fetch-Mode) and each POST /api/heartbeat is a check-in. The XTM (Ward-Beck XTM console) polls each 4.5 s and the TAP page each 4 s, so
//! an open page always keeps the signal on. WBS_CLIENT_TIMEOUT=<seconds> changes the limit; 0 turns the watchdog off.
//! lib.rs re-exports the pub functions; plugin.rs starts `client_watchdog_loop`; the host calls `client_checkin`.

use crate::bitbuddy::stop_bit_buddy;
use crate::meters::stop_meter_captures;
use crate::tone::stop_test_tone;
use crate::topology::guard_default_sink;
use crate::{bitbuddy_active, test_tone_active};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};
use wbs_common::{demand, is_shutting_down, state_lock};

/// The time of the last check-in. Why: the watchdog measures the idle time from it.
static LAST_CLIENT: Mutex<Option<Instant>> = Mutex::new(None);

/// Records that a client is still there. Why: each browser request and each heartbeat calls it.
pub fn client_checkin() {
    if let Ok(mut last) = LAST_CLIENT.lock() {
        *last = Some(Instant::now());
    }
}

/// Gives the seconds since the last check-in (None before the first one). Why: the watchdog compares it with the limit.
pub fn client_idle_seconds() -> Option<f64> {
    LAST_CLIENT.lock().ok().and_then(|last| last.map(|instant| instant.elapsed().as_secs_f64()))
}

/// Gives the watchdog's limit in s: WBS_CLIENT_TIMEOUT, default 12. Why: POST /api/heartbeat tells the page the limit.
pub fn client_timeout_seconds() -> f64 {
    std::env::var("WBS_CLIENT_TIMEOUT").ok().and_then(|value| value.trim().parse::<f64>().ok()).unwrap_or(12.0)
}

/// Tells if the watchdog must stop the signals: a signal is on, and no client checked in within `limit` s.
///
/// Why: the rule is a separate function so that a test can check it.
pub fn watchdog_expired(signal_on: bool, idle: Option<f64>, limit: f64) -> bool {
    signal_on && limit > 0.0 && idle.is_none_or(|seconds| seconds > limit)
}

/// Runs the watchdog each 1 s until shutdown. It also stops the meter captures while the Tap sleeps, and each 10 s it
/// puts the default output back from an internal bus.
///
/// Why: a generator that no page shows must not play on.
pub fn client_watchdog_loop() {
    let mut tick: u64 = 0;
    while !is_shutting_down() {
        thread::sleep(Duration::from_secs(1));
        if !demand::awake() {
            stop_meter_captures();
        }
        // Each 10 s: the default output never stays on an internal bus.
        if tick.is_multiple_of(10) {
            guard_default_sink();
        }
        tick += 1;
        let limit = client_timeout_seconds();
        let (tone, bit_buddy) = (test_tone_active(), bitbuddy_active());
        if !watchdog_expired(tone || bit_buddy, client_idle_seconds(), limit) {
            continue;
        }
        let _state = state_lock();
        if test_tone_active() {
            println!("[WARD BECK TAP] No client for {limit:.0} s: stopping the test tone");
            stop_test_tone();
        }
        if bitbuddy_active() {
            println!("[WARD BECK TAP] No client for {limit:.0} s: stopping the Bit Spitter");
            stop_bit_buddy();
        }
    }
}
