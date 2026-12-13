// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The discovery rows of a PTP source (the apk-ptp topic, or the built-in sniffer) to the clocks contract.
//!
//! Why a separate file: the two PTP sources give the same rows, and both need the same mapping. ptp_mqtt.rs and
//! ptp_apk.rs call `parse_ptp_discovery`.

use crate::py;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// Maps the discovery rows of apk-ptp to the clocks contract. Gives Err where the Python port raises an error (a row
/// that is not an object, a grandmaster that is not a string).
///
/// Why: the snapshot shows the clocks of the APK and MQTT sources in the same form as the clocks of the sockets.
/// The function finds the network (dante, ravenna/aes67, aes67, avb) from the variant and the vendor.
pub fn parse_ptp_discovery(rows: &Value) -> Result<Vec<Value>, String> {
    let num = |v: Option<&Value>| -> Value {
        let s = py::str_of(v.unwrap_or(&Value::Null));
        py::parse_int(&s).map(|n| json!(n)).unwrap_or(Value::Null)
    };
    let none_if_dash = |v: Option<&Value>| -> Value {
        match v {
            None | Some(Value::Null) => Value::Null,
            Some(Value::String(s)) if s == "-" => Value::Null,
            Some(x) => x.clone(),
        }
    };
    let or_none = |v: Option<&Value>| -> Value { v.filter(|x| py::truthy(x)).cloned().unwrap_or(Value::Null) };
    let mut out = Vec::new();
    let list = match rows.as_array() {
        Some(l) => l,
        None => return Ok(out),
    };
    for r in list {
        let r = r.as_object().ok_or("'row' object has no attribute 'get'")?;
        let variant = r.get("variant").map(py::str_of).unwrap_or_default();
        let vendor_v = r
            .get("vendor")
            .filter(|v| py::truthy(v))
            .or_else(|| r.get("manufacturer").filter(|v| py::truthy(v)));
        let vendor = vendor_v.map(py::str_of).unwrap_or_default();
        let vlow = variant.to_lowercase();
        let v1 = vlow.contains("v1");
        let sub = r.get("subdomain");
        let sub_ok = matches!(sub, Some(v) if !v.is_null() && v != &json!("-"));
        let domain = if v1 && sub_ok { sub.cloned().unwrap_or(Value::Null) } else { num(r.get("domain")) };
        let vl = vendor.to_lowercase();
        let network = if vlow == "gptp" {
            "avb (gPTP)"
        } else if v1 || ["presonus", "audinate", "focusrite", "yamaha"].iter().any(|k| vl.contains(k)) {
            "dante"
        } else if ["bridgeco", "archwave", "merging", "lawo", "alc networx", "digigram"].iter().any(|k| vl.contains(k)) {
            "ravenna/aes67"
        } else {
            "aes67"
        };
        let mut msgs: BTreeMap<String, i64> = BTreeMap::new();
        let mtext = r.get("messages").map(py::str_of).unwrap_or_default();
        for m in mtext.split(',') {
            if !m.contains('\u{00d7}') {
                continue;
            }
            let mut sp = m.split('\u{00d7}');
            let k = py::strip(sp.next().unwrap_or("")).to_string();
            let n = py::strip(sp.next().unwrap_or(""));
            if py::is_digits(n) {
                if let Ok(v) = n.parse::<i64>() {
                    msgs.insert(k, v);
                }
            }
        }
        let gm = match r.get("grandmaster") {
            Some(Value::String(s)) if s.is_empty() || s == "-" => Value::Null,
            Some(Value::String(s)) => json!(s.replace(':', "-")),
            Some(v) if py::truthy(v) => return Err("'grandmaster' has no attribute 'replace'".into()),
            _ => Value::Null,
        };
        let cid = r.get("clock_id").map(py::str_of).unwrap_or_default().replace(':', "-");
        let mget = |k: &str| msgs.get(k).copied().unwrap_or(0);
        let mut c = Map::new();
        c.insert("clock_identity".into(), json!(cid));
        c.insert("version".into(), json!(if v1 { 1 } else { 2 }));
        c.insert("variant".into(), json!(variant));
        c.insert("domain".into(), domain);
        c.insert("source_ip".into(), or_none(r.get("ip")));
        c.insert("network".into(), json!(network));
        c.insert("vendor".into(), if vendor.is_empty() { Value::Null } else { json!(vendor) });
        c.insert("grandmaster_identity".into(), gm);
        c.insert("is_grandmaster".into(), json!(r.get("role") == Some(&json!("grandmaster"))));
        c.insert("priority1".into(), num(r.get("priority1")));
        c.insert("priority2".into(), num(r.get("priority2")));
        c.insert("clock_class".into(), num(r.get("gm_class")));
        c.insert("clock_accuracy".into(), none_if_dash(r.get("gm_accuracy")));
        c.insert("steps_removed".into(), num(r.get("steps_removed")));
        c.insert("time_source".into(), none_if_dash(r.get("time_source")));
        c.insert("sync_health".into(), r.get("sync_health").cloned().unwrap_or(Value::Null));
        let online = r.get("_row_state") == Some(&json!("online")) || r.get("_presence") == Some(&json!("online"));
        c.insert("online".into(), json!(online));
        c.insert("sync_count".into(), json!(mget("Sync")));
        c.insert("follow_up_count".into(), json!(mget("Follow_Up")));
        c.insert("delay_req_count".into(), json!(mget("Delay_Req") + mget("Pdelay_Req")));
        c.insert("announce_count".into(), json!(mget("Announce")));
        c.insert("last_seen_text".into(), r.get("last_seen").cloned().unwrap_or(Value::Null));
        // PTP minus the clock of this host (which NTP sets), from the sniffer (the built-in sniffer only).
        c.insert("ptp_offset".into(), r.get("ptp_offset").filter(|v| v.is_object()).cloned().unwrap_or(Value::Null));
        // The NIC that the Tap heard the clock on (the built-in sniffer only).
        c.insert("interface".into(), r.get("interface").filter(|v| py::truthy(v)).cloned().unwrap_or(Value::Null));
        out.push(Value::Object(c));
    }
    Ok(out)
}
