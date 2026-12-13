// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! UPSTREAM: the Tap hears itself (owner, 2026-12-11: "hear itself and filter itself out. hearing itself green
//! lights upstream").
//!
//! Why a separate file: the UPSTREAM lamp is one job, apart from the profile gates (profile.rs). profile.rs uses
//! `upstream` in its summaries and re-exports this file. The listeners call `heard_self`.

use super::{announce, quiet_reason};
use serde_json::{json, Map, Value};
use std::sync::{Mutex, OnceLock};

/// The window of the lamp, in s: two SAP intervals (30 s each) and a margin. Why: one lost announcement does not
/// turn the lamp off.
pub const UPSTREAM_WINDOW_S: f64 = 65.0;

/// Gives the time of the last echo of each kind. Why: heard_self writes it and upstream reads it.
fn heard() -> &'static Mutex<Vec<(&'static str, std::time::Instant)>> {
    static H: OnceLock<Mutex<Vec<(&'static str, std::time::Instant)>>> = OnceLock::new();
    H.get_or_init(Default::default)
}

/// Records that the Tap heard its own announcement come back ("sap", "ravenna", "nmos"): the network path works.
/// The listener that heard it keeps it out of its list of the devices on the network.
///
/// Why: the listeners (SAP, RAVENNA, NMOS) call it when they hear the Tap itself.
pub fn heard_self(kind: &'static str) {
    let mut h = heard().lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    match h.iter_mut().find(|(k, _)| *k == kind) {
        Some(e) => e.1 = now,
        None => h.push((kind, now)),
    }
}

/// Gives the UPSTREAM lamp from the echoes: (kind, seconds ago) of each kind, the announce state and its reason.
/// Why: `upstream` calls it with the live values, and the tests with their own.
pub fn upstream_of(heard: &[(&str, f64)], announcing: bool, quiet: Option<String>) -> Value {
    let fresh = heard.iter().filter(|(_, age)| *age <= UPSTREAM_WINDOW_S).min_by(|a, b| a.1.total_cmp(&b.1));
    let lit = fresh.is_some();
    let reason = if lit {
        None
    } else if !announcing {
        Some(format!("{}: nothing announced, nothing to hear back", quiet.unwrap_or_else(|| "quiet".into())))
    } else {
        match heard.iter().map(|(_, a)| *a).reduce(f64::min) {
            Some(age) => Some(format!("own announcement not heard back for {age:.0} s")),
            None => Some("own announcement not heard back yet".into()),
        }
    };
    let mut by_kind = Map::new();
    for (k, age) in heard {
        by_kind.insert((*k).into(), json!((age * 10.0).round() / 10.0));
    }
    json!({"lit": lit, "by": fresh.map(|(k, _)| *k), "heard_s_ago": by_kind, "reason": reason, "window_s": UPSTREAM_WINDOW_S})
}

/// Gives {lit, by, heard_s_ago: {sap, ravenna, nmos}, reason}: green when the Tap heard itself in the window.
/// Why: /api/profile, /api/status and the diagnostics show the lamp.
pub fn upstream() -> Value {
    let h: Vec<(&str, f64)> = heard().lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(k, t)| (*k, t.elapsed().as_secs_f64())).collect();
    upstream_of(&h, announce(), quiet_reason())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstream_lamp() {
        let lit = upstream_of(&[("sap", 12.0), ("ravenna", 300.0)], true, None);
        assert_eq!((lit["lit"].as_bool(), lit["by"].as_str()), (Some(true), Some("sap")));
        assert!(lit["reason"].is_null());
        let stale = upstream_of(&[("sap", 90.0)], true, None);
        assert_eq!(stale["lit"], false);
        assert!(stale["reason"].as_str().unwrap().contains("90 s"));
        let never = upstream_of(&[], true, None);
        assert!(never["reason"].as_str().unwrap().contains("not heard back yet"));
        let quiet = upstream_of(&[], false, Some("profile listen: no announcements".into()));
        assert_eq!(quiet["lit"], false);
        assert!(quiet["reason"].as_str().unwrap().starts_with("profile listen"));
    }
}
