// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The IS-05 writer of the MXL VIDEO plugins (crate wbs-is05-writer): one PATCH of a receiver's `staged` with the MXL
//! transport (AMWA BCP-007-03: `transport_params` `mxl_domain_id`, `mxl_flow_id`), activated now or at one TAI time.
//!
//! Why a library: the Tap's IS-05 rack (NMOS-IS-05.WBSps.ca) only reads, by its own rule ("it never sends a PATCH"),
//! and the Discovery app serves PATCHes but sends none. The VIDEO ROUTER (x-vrouter: X/Y takes and salvos) and the
//! MULTIVIEWER (x-mv: its tiles' inputs) both write; a plugin must not depend on another plugin
//! (host/tests/modular.rs), so the one writer is a library that both use (XTM.WBSps.ca#197: before, each kept a copy).
//! It holds the URLs, the body, the TAI time and the two HTTP calls, small. The finding of receivers and their
//! Connection API stays the IS-04 rack's (each plugin asks /api/is04 through the plugin API).
//!
//! Users: apps/x-vrouter (`wbs_x_vrouter::is05`), apps/x-mv (`wbs_x_mv::is05`), both re-exported under that name.

use serde_json::{json, Value};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// TAI − UTC in seconds (since 2017-01-01). Why: IS-05 `requested_time` is TAI ("seconds:nanoseconds").
pub const TAI_UTC_S: u64 = 37;

/// Makes the HTTP agent (2 s to connect, 4 s for a reply). Why: a dead node must not stop a take for long.
pub fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(2)).timeout(Duration::from_secs(4)).build()
}

/// Gives `<conn>/single/receivers/<id>/<what>`. Why: `conn` is the device's sr-ctrl href, with or without its slash.
pub fn receiver_url(conn: &str, rx: &str, what: &str) -> String {
    format!("{}/single/receivers/{rx}/{what}", conn.trim_end_matches('/'))
}

/// One TAI instant, as IS-05 writes it. Why: a salvo activates every receiver at the same one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tai {
    pub secs: u64,
    pub nanos: u32,
}

impl Tai {
    /// Gives TAI now (the system clock + 37 s). Why: the time a scheduled activation counts from.
    pub fn now() -> Tai {
        let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        Tai { secs: d.as_secs() + TAI_UTC_S, nanos: d.subsec_nanos() }
    }
    /// Gives this instant `s` seconds later. Why: FIRE = now + the SCHEDULE knob.
    pub fn after(self, s: f64) -> Tai {
        let total = self.secs as f64 + self.nanos as f64 / 1e9 + s.max(0.0);
        let secs = total.floor();
        Tai { secs: secs as u64, nanos: (((total - secs) * 1e9).round() as u32).min(999_999_999) }
    }
    /// Gives "secs:nanos". Why: the `requested_time` of IS-05.
    pub fn text(self) -> String {
        format!("{}:{}", self.secs, self.nanos)
    }
    /// Gives the instant in Unix milliseconds (UTC). Why: the face counts down to it.
    pub fn unix_ms(self) -> u64 {
        (self.secs.saturating_sub(TAI_UTC_S)) * 1000 + (self.nanos / 1_000_000) as u64
    }
}

/// Gives the `activation` object: now, or at `at` (absolute, TAI). Why: a take is now; a salvo at one time.
pub fn activation(at: Option<Tai>) -> Value {
    match at {
        None => json!({ "mode": "activate_immediate", "requested_time": null }),
        Some(t) => json!({ "mode": "activate_scheduled_absolute", "requested_time": t.text() }),
    }
}

/// Gives the PATCH body that routes MXL flow `flow` of domain `domain` to a receiver (BCP-007-03).
///
/// Why: every route of this bucket is this one body; `sender_id` stays null (an MXL flow is found by its ids, and the
/// multiviewer's UMD looks a sender up by its flow id when it has none).
pub fn route_body(domain: &str, flow: &str, at: Option<Tai>) -> Value {
    json!({
        "sender_id": null,
        "master_enable": true,
        "activation": activation(at),
        "transport_params": [{ "mxl_domain_id": domain, "mxl_flow_id": flow }],
    })
}

/// PATCHes `url` with `body`. Gives the node's answer, or "HTTP <code>: <error>". Why: take and fire send through it.
pub fn patch(a: &ureq::Agent, url: &str, body: &Value) -> Result<Value, (u16, String)> {
    match a.request("PATCH", url).set("Content-Type", "application/json").send_string(&body.to_string()) {
        Ok(r) => Ok(r.into_string().ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)),
        Err(ureq::Error::Status(code, r)) => {
            let t = r.into_string().unwrap_or_default();
            let why = serde_json::from_str::<Value>(&t).ok().and_then(|v| v["error"].as_str().or(v["debug"].as_str()).map(str::to_string)).unwrap_or(t);
            Err((code, format!("HTTP {code}: {}", why.chars().take(160).collect::<String>())))
        }
        Err(e) => Err((0, e.to_string())),
    }
}

/// GETs `url` as JSON. Why: the active state of a receiver and the agents' lists are read through it.
pub fn get_json(a: &ureq::Agent, url: &str) -> Result<Value, String> {
    let t = a.get(url).call().map_err(|e| e.to_string())?.into_string().map_err(|e| e.to_string())?;
    serde_json::from_str(&t).map_err(|e| e.to_string())
}

/// Gives (domain, flow) of an active (or staged) document when it is enabled and on the MXL transport, else None.
/// Why: the X/Y shows what each monitor takes, and STORE keeps it.
pub fn routed(doc: &Value) -> Option<(String, String)> {
    if doc["master_enable"].as_bool() != Some(true) {
        return None;
    }
    let tp = &doc["transport_params"][0];
    let flow = tp["mxl_flow_id"].as_str().filter(|s| !s.is_empty() && *s != "auto")?;
    Some((tp["mxl_domain_id"].as_str().unwrap_or("").to_string(), flow.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The body is BCP-007-03's: enabled, the two MXL ids, the activation.
    #[test]
    fn body_is_bcp_007_03() {
        let b = route_body("d0", "f0", None);
        assert_eq!(b["transport_params"][0]["mxl_domain_id"], "d0");
        assert_eq!(b["transport_params"][0]["mxl_flow_id"], "f0");
        assert_eq!(b["master_enable"], true);
        assert_eq!(b["activation"]["mode"], "activate_immediate");
        let t = Tai { secs: 100, nanos: 5 };
        let s = route_body("d", "f", Some(t));
        assert_eq!(s["activation"]["mode"], "activate_scheduled_absolute");
        assert_eq!(s["activation"]["requested_time"], "100:5");
    }

    /// TAI adds whole and part seconds, and its Unix time takes the 37 s back off.
    #[test]
    fn tai_arithmetic() {
        let t = Tai { secs: 1000, nanos: 900_000_000 }.after(0.25);
        assert_eq!(t, Tai { secs: 1001, nanos: 150_000_000 });
        assert_eq!(Tai { secs: 1037, nanos: 500_000_000 }.unix_ms(), 1_000_500);
        let now = Tai::now();
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        assert!(now.secs >= unix + 37 && now.secs <= unix + 38);
    }

    /// The URL takes the href with or without its slash; `routed` reads only an enabled MXL leg.
    #[test]
    fn urls_and_routed() {
        assert_eq!(receiver_url("http://h:1/x-nmos/connection/v1.1/", "r", "staged"), "http://h:1/x-nmos/connection/v1.1/single/receivers/r/staged");
        assert_eq!(receiver_url("http://h:1/x-nmos/connection/v1.1", "r", "active"), "http://h:1/x-nmos/connection/v1.1/single/receivers/r/active");
        let on = json!({"master_enable": true, "transport_params": [{"mxl_domain_id": "d", "mxl_flow_id": "f"}]});
        assert_eq!(routed(&on), Some(("d".into(), "f".into())));
        let off = json!({"master_enable": false, "transport_params": [{"mxl_domain_id": "d", "mxl_flow_id": "f"}]});
        assert_eq!(routed(&off), None);
        let rtp = json!({"master_enable": true, "transport_params": [{"multicast_ip": "239.1.1.1"}]});
        assert_eq!(routed(&rtp), None);
    }
}
