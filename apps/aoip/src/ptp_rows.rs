// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The discovery rows of a PTP (Precision Time Protocol) source (the apk-ptp topic, or the built-in sniffer) to the clocks contract.
//!
//! Why a separate file: the two PTP sources give the same rows, and both need the same mapping. ptp_mqtt.rs and
//! ptp_apk.rs call `parse_ptp_discovery`.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// Maps the discovery rows of apk-ptp to the clocks contract. Gives Err where the Python port raises an error (a row
/// that is not an object, a grandmaster that is not a string).
///
/// Why: the snapshot shows the clocks of the APK (APK.audio (the two-rack APK.audio layout and site)) and MQTT (Message Queuing Telemetry Transport) sources in the same form as the clocks of the sockets.
/// The function finds the network (dante, ravenna/aes67, aes67, avb) from the variant and the vendor.
pub fn parse_ptp_discovery(rows: &Value) -> Result<Vec<Value>, String> {
    let number_of = |value: Option<&Value>| -> Value {
        let text = wbs_values::text_of(value.unwrap_or(&Value::Null));
        text.trim().parse::<i64>().map(|number| json!(number)).unwrap_or(Value::Null)
    };
    let none_if_dash = |value: Option<&Value>| -> Value {
        match value {
            None | Some(Value::Null) => Value::Null,
            Some(Value::String(text)) if text == "-" => Value::Null,
            Some(other) => other.clone(),
        }
    };
    let or_none = |value: Option<&Value>| -> Value { value.filter(|other| wbs_values::is_switched_on(other)).cloned().unwrap_or(Value::Null) };
    let mut out = Vec::new();
    let list = match rows.as_array() {
        Some(list_items) => list_items,
        None => return Ok(out),
    };
    for row in list {
        let row = row.as_object().ok_or("'row' object has no attribute 'get'")?;
        let variant = row.get("variant").map(wbs_values::text_of).unwrap_or_default();
        let vendor_value = row
            .get("vendor")
            .filter(|value| wbs_values::is_switched_on(value))
            .or_else(|| row.get("manufacturer").filter(|value| wbs_values::is_switched_on(value)));
        let vendor = vendor_value.map(wbs_values::text_of).unwrap_or_default();
        let variant_lowercase = variant.to_lowercase();
        let is_version_1 = variant_lowercase.contains("v1");
        let subdomain = row.get("subdomain");
        let subdomain_set = matches!(subdomain, Some(value) if !value.is_null() && value != &json!("-"));
        let domain = if is_version_1 && subdomain_set { subdomain.cloned().unwrap_or(Value::Null) } else { number_of(row.get("domain")) };
        let vendor_lowercase = vendor.to_lowercase();
        let network = if variant_lowercase == "gptp" {
            "avb (gPTP)"
        } else if is_version_1 || ["presonus", "audinate", "focusrite", "yamaha"].iter().any(|name| vendor_lowercase.contains(name)) {
            "dante"
        } else if ["bridgeco", "archwave", "merging", "lawo", "alc networx", "digigram"].iter().any(|name| vendor_lowercase.contains(name)) {
            "ravenna/aes67"
        } else {
            "aes67"
        };
        let mut message_counts: BTreeMap<String, i64> = BTreeMap::new();
        let messages_text = row.get("messages").map(wbs_values::text_of).unwrap_or_default();
        for item in messages_text.split(',') {
            if !item.contains('\u{00d7}') {
                continue;
            }
            let mut parts = item.split('\u{00d7}');
            let name = parts.next().unwrap_or("").trim().to_string();
            let number = parts.next().unwrap_or("").trim();
            if number.parse::<u32>().is_ok() {
                if let Ok(value) = number.parse::<i64>() {
                    message_counts.insert(name, value);
                }
            }
        }
        let grandmaster = match row.get("grandmaster") {
            Some(Value::String(text)) if text.is_empty() || text == "-" => Value::Null,
            Some(Value::String(text)) => json!(text.replace(':', "-")),
            Some(value) if wbs_values::is_switched_on(value) => return Err("'grandmaster' has no attribute 'replace'".into()),
            _ => Value::Null,
        };
        let clock_identity = row.get("clock_id").map(wbs_values::text_of).unwrap_or_default().replace(':', "-");
        let message_count = |name: &str| message_counts.get(name).copied().unwrap_or(0);
        let mut clock = Map::new();
        clock.insert("clock_identity".into(), json!(clock_identity));
        clock.insert("version".into(), json!(if is_version_1 { 1 } else { 2 }));
        clock.insert("variant".into(), json!(variant));
        clock.insert("domain".into(), domain);
        clock.insert("source_ip".into(), or_none(row.get("ip")));
        clock.insert("network".into(), json!(network));
        clock.insert("vendor".into(), if vendor.is_empty() { Value::Null } else { json!(vendor) });
        clock.insert("grandmaster_identity".into(), grandmaster);
        clock.insert("is_grandmaster".into(), json!(row.get("role") == Some(&json!("grandmaster"))));
        clock.insert("priority1".into(), number_of(row.get("priority1")));
        clock.insert("priority2".into(), number_of(row.get("priority2")));
        clock.insert("clock_class".into(), number_of(row.get("gm_class")));
        clock.insert("clock_accuracy".into(), none_if_dash(row.get("gm_accuracy")));
        clock.insert("steps_removed".into(), number_of(row.get("steps_removed")));
        clock.insert("time_source".into(), none_if_dash(row.get("time_source")));
        clock.insert("sync_health".into(), row.get("sync_health").cloned().unwrap_or(Value::Null));
        let online = row.get("_row_state") == Some(&json!("online")) || row.get("_presence") == Some(&json!("online"));
        clock.insert("online".into(), json!(online));
        clock.insert("sync_count".into(), json!(message_count("Sync")));
        clock.insert("follow_up_count".into(), json!(message_count("Follow_Up")));
        clock.insert("delay_req_count".into(), json!(message_count("Delay_Req") + message_count("Pdelay_Req")));
        clock.insert("announce_count".into(), json!(message_count("Announce")));
        clock.insert("last_seen_text".into(), row.get("last_seen").cloned().unwrap_or(Value::Null));
        // PTP minus the clock of this host (which NTP (Network Time Protocol) sets), from the sniffer (the built-in sniffer only).
        clock.insert("ptp_offset".into(), row.get("ptp_offset").filter(|value| value.is_object()).cloned().unwrap_or(Value::Null));
        // The NIC (Network Interface Card) that the Tap heard the clock on (the built-in sniffer only).
        clock.insert("interface".into(), row.get("interface").filter(|value| wbs_values::is_switched_on(value)).cloned().unwrap_or(Value::Null));
        out.push(Value::Object(clock));
    }
    Ok(out)
}
