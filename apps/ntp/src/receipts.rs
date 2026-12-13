// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The receipts: a log of each NTP answer that the clock took, as the Tap saw it.
//!
//! Why a separate file: the receipts log is one job with its own thread and store. `plugin.rs` starts
//! `receipts_loop`; `report()` in lib.rs reads `RECEIPTS` for the Timing tab's NTP log.

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use crate::status;

/// The maximum number of receipts in the log. Why: the log must not grow without a limit.
const RECEIPTS_MAX: usize = 200;
/// The time between two reads of the daemon status. Why: the loop must find each new answer soon.
const RECEIPT_EVERY: Duration = Duration::from_secs(10);
/// The receipts, oldest first. Why: `report()` gives them to GET /api/ntp, newest first.
pub(crate) static RECEIPTS: Mutex<VecDeque<Value>> = Mutex::new(VecDeque::new());

/// Gives the key that changes when a new answer arrives: timesyncd's packet count or chrony's reference time.
///
/// Why: `receipts_loop` writes a receipt only when this key changes. `None` means that there is no answer yet.
pub fn receipt_key(st: &Value) -> Option<String> {
    let s = st.get("status")?;
    let k = s.get("packets").or_else(|| s.get("ref_time"))?;
    let k = match k { Value::String(v) => v.clone(), Value::Null => return None, v => v.to_string() };
    Some(format!("{}|{}", s.get("server").and_then(Value::as_str).unwrap_or(""), k))
}

/// Gives the receipt for a status: the time `t`, the server, and the values that the clock got from the answer.
///
/// Why: the NTP log shows one line for each answer. `first` marks the answer that was there when the Tap started.
pub fn receipt_of(st: &Value, t: f64, first: bool) -> Value {
    let s = &st["status"];
    let g = |k: &str| s.get(k).cloned().unwrap_or(Value::Null);
    json!({
        "t": t, "first": first, "server": g("server"), "stratum": g("stratum"),
        "offset": g("offset"), "delay": g("delay"), "jitter": g("jitter"),
        "poll": g("poll_interval"), "packets": g("packets"), "synchronized": st["synchronized"],
    })
}

/// Runs in the background: it reads the NTP daemon each 10 s and logs each new answer. It does not return.
///
/// Why: the Timing tab's NTP log must show each answer, also when no page is open.
pub fn receipts_loop() {
    let mut last: Option<String> = None;
    loop {
        let st = status();
        if let Some(key) = receipt_key(&st) {
            if last.as_deref() != Some(key.as_str()) {
                let r = receipt_of(&st, wbs_common::now_f64(), last.is_none());
                wbs_log::info(
                    "ntp",
                    &format!(
                        "{} {} offset {} delay {} (stratum {})",
                        if last.is_none() { "last answer" } else { "answer" },
                        r["server"].as_str().unwrap_or("?"),
                        r["offset"].as_str().unwrap_or("?"),
                        r["delay"].as_str().unwrap_or("?"),
                        r["stratum"].as_str().unwrap_or("?")
                    ),
                );
                let mut q = RECEIPTS.lock().unwrap_or_else(|e| e.into_inner());
                q.push_back(r);
                while q.len() > RECEIPTS_MAX {
                    q.pop_front();
                }
                last = Some(key);
            }
        }
        std::thread::sleep(RECEIPT_EVERY);
    }
}
