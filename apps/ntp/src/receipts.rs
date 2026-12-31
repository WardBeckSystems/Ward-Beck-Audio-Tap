// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The receipts: a log of each NTP (Network Time Protocol) answer that the clock took, as the Tap saw it.
//!
//! Why a separate file: the receipts log is one job with its own thread and store. `plugin.rs` starts
//! `receipts_loop`; `report()` in lib.rs reads `RECEIPTS` for the Timing tab's NTP log.

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use crate::status;

/// The maximum number of receipts in the log. Why: the log must not grow without a limit.
const RECEIPTS_MAXIMUM: usize = 200;
/// The time between two reads of the daemon status. Why: the loop must find each new answer soon.
const RECEIPT_EVERY: Duration = Duration::from_secs(10);
/// The receipts, oldest first. Why: `report()` gives them to GET /api/ntp, newest first.
pub(crate) static RECEIPTS: Mutex<VecDeque<Value>> = Mutex::new(VecDeque::new());

/// Gives the key that changes when a new answer arrives: timesyncd's packet count or chrony's reference time.
///
/// Why: `receipts_loop` writes a receipt only when this key changes. `None` means that there is no answer yet.
pub fn receipt_key(daemon_status: &Value) -> Option<String> {
    let status = daemon_status.get("status")?;
    let key = status.get("packets").or_else(|| status.get("ref_time"))?;
    let key_text = match key { Value::String(text) => text.clone(), Value::Null => return None, value => value.to_string() };
    Some(format!("{}|{}", status.get("server").and_then(Value::as_str).unwrap_or(""), key_text))
}

/// Gives the receipt for a status: the time `t`, the server, and the values that the clock got from the answer.
///
/// Why: the NTP log shows one line for each answer. `first` marks the answer that was there when the Tap started.
pub fn receipt_of(daemon_status: &Value, time: f64, first: bool) -> Value {
    let status = &daemon_status["status"];
    let field = |key: &str| status.get(key).cloned().unwrap_or(Value::Null);
    json!({
        "t": time, "first": first, "server": field("server"), "stratum": field("stratum"),
        "offset": field("offset"), "delay": field("delay"), "jitter": field("jitter"),
        "poll": field("poll_interval"), "packets": field("packets"), "synchronized": daemon_status["synchronized"],
    })
}

/// Runs in the background: it reads the NTP daemon each 10 s and logs each new answer. It does not return.
///
/// Why: the Timing tab's NTP log must show each answer, also when no page is open.
pub fn receipts_loop() {
    let mut last: Option<String> = None;
    loop {
        let daemon_status = status();
        if let Some(key) = receipt_key(&daemon_status) {
            if last.as_deref() != Some(key.as_str()) {
                let receipt = receipt_of(&daemon_status, wbs_common::now_seconds(), last.is_none());
                wbs_log::information(
                    "ntp",
                    &format!(
                        "{} {} offset {} delay {} (stratum {})",
                        if last.is_none() { "last answer" } else { "answer" },
                        receipt["server"].as_str().unwrap_or("?"),
                        receipt["offset"].as_str().unwrap_or("?"),
                        receipt["delay"].as_str().unwrap_or("?"),
                        receipt["stratum"].as_str().unwrap_or("?")
                    ),
                );
                let mut receipts = RECEIPTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                receipts.push_back(receipt);
                while receipts.len() > RECEIPTS_MAXIMUM {
                    receipts.pop_front();
                }
                last = Some(key);
            }
        }
        std::thread::sleep(RECEIPT_EVERY);
    }
}
