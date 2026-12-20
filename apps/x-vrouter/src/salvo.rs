// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! SALVOS (X741): eight memories of routes. STORE keeps what every MXL receiver takes now; FIRE sends one staged PATCH
//! to each receiver, all with the same `activate_scheduled_absolute` TAI time, so they all switch together.
//!
//! Why: SPOG's Routes/Schedule and its routing-core `salvo()` (a named batch of takes applied in one shot), done the
//! NMOS way (issue #196: "one salvo = many staged PATCHes with one activate_scheduled_absolute").
//!
//! - The time is now + the SCHEDULE knob, and never less than LEAD_S, so the last PATCH lands before the time.
//! - A node that refuses a scheduled activation (HTTP 400 / 501: the Tap's own Discovery receivers do) gets the same
//!   route at once; the report counts those `immediate`.

use crate::catalog::Dest;
use crate::is05::{self, Tai};
use serde_json::{json, Value};

/// The memories. Why: eight salvo keys.
pub const SALVOS: usize = 8;
/// The least time between FIRE and the activation, in seconds. Why: every PATCH must land before the time.
pub const LEAD_S: f64 = 1.0;

/// One route kept in a salvo. Why: FIRE sends it again as it was.
#[derive(Clone, Debug, PartialEq)]
pub struct Take {
    pub rx: String,
    pub label: String,
    pub conn: String,
    pub domain: String,
    pub flow: String,
}

/// One salvo: its routes and when it was stored. Why: a salvo key lights when it holds one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Salvo {
    pub name: String,
    pub takes: Vec<Take>,
    /// Unix seconds
    pub stored_at: u64,
}

impl Take {
    /// Gives the take as JSON. Why: vrouter.json and the reply.
    pub fn json(&self) -> Value {
        json!({ "rx": self.rx, "label": self.label, "conn": self.conn, "domain": self.domain, "flow": self.flow })
    }
    /// Reads a take from JSON. Why: vrouter.json.
    pub fn from_json(v: &Value) -> Option<Take> {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let t = Take { rx: s("rx"), label: s("label"), conn: s("conn"), domain: s("domain"), flow: s("flow") };
        (!t.rx.is_empty() && !t.conn.is_empty() && !t.flow.is_empty()).then_some(t)
    }
}

impl Salvo {
    /// Gives the salvo as JSON (with its takes when `whole`). Why: the reply lists only names and counts.
    pub fn json(&self, whole: bool) -> Value {
        let mut v = json!({ "name": self.name, "takes": self.takes.len(), "stored_at": self.stored_at });
        if whole {
            v["routes"] = Value::Array(self.takes.iter().map(Take::json).collect());
        }
        v
    }
    /// Reads a salvo from JSON. Why: vrouter.json.
    pub fn from_json(v: &Value) -> Option<Salvo> {
        let takes: Vec<Take> = v["routes"].as_array()?.iter().filter_map(Take::from_json).collect();
        Some(Salvo { name: v["name"].as_str().unwrap_or("").to_string(), takes, stored_at: v["stored_at"].as_u64().unwrap_or(0) })
    }
}

/// Reads what each destination takes now (GET active). Gives the routes, and the receivers that could not be read.
///
/// Why: STORE keeps every MXL route of the facility that the X/Y sees, video and audio.
pub fn store(a: &ureq::Agent, dests: &[Dest]) -> (Vec<Take>, Vec<String>) {
    let mut takes = Vec::new();
    let mut failed = Vec::new();
    for d in dests {
        match is05::get_json(a, &is05::receiver_url(&d.conn, &d.id, "active")) {
            Ok(v) => {
                if let Some((domain, flow)) = is05::routed(&v) {
                    takes.push(Take { rx: d.id.clone(), label: d.label.clone(), conn: d.conn.clone(), domain, flow });
                }
            }
            Err(e) => failed.push(format!("{}: {e}", d.label)),
        }
    }
    (takes, failed)
}

/// Sends a salvo: each route staged for TAI `at`. A refusal of the schedule (400 / 501) is sent again at once.
///
/// Gives {at, at_unix_ms, sent, immediate, failed: [..]}. Why: FIRE and the SALVO n · FIRE parameter.
pub fn fire(a: &ureq::Agent, s: &Salvo, at: Tai) -> Value {
    let (mut sent, mut now, mut failed) = (0, 0, Vec::new());
    for t in &s.takes {
        let url = is05::receiver_url(&t.conn, &t.rx, "staged");
        match is05::patch(a, &url, &is05::route_body(&t.domain, &t.flow, Some(at))) {
            Ok(_) => sent += 1,
            Err((400 | 501, _)) => match is05::patch(a, &url, &is05::route_body(&t.domain, &t.flow, None)) {
                Ok(_) => now += 1,
                Err((_, e)) => failed.push(json!({ "rx": t.rx, "label": t.label, "error": e })),
            },
            Err((_, e)) => failed.push(json!({ "rx": t.rx, "label": t.label, "error": e })),
        }
    }
    json!({ "at": at.text(), "at_unix_ms": at.unix_milliseconds(), "sent": sent, "immediate": now, "failed": failed })
}
