// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Layer 4, the AoIP network layer: Dante, RAVENNA / AES67, NMOS IS-04 and SAP, found with avahi-browse.
//!
//! Why a separate file: each layer of the report is one job. This layer also keeps a 15 s cache.
//! lib.rs (the full report) and plugin.rs (`services::Pipeline::inspect_aoip`) call `inspect_aoip`.

use crate::text::run;
use serde_json::{json, Value};
use std::sync::Mutex;
use wbs_common::now_f64;
use wbs_pyshim::text::{py_splitlines, py_strip};

/// The last AoIP report and the time (s) when it was made.
///
/// Why: avahi-browse takes up to 1.8 s for each service. The cache keeps page requests fast.
static AOIP_CACHE: Mutex<Option<(Value, f64)>> = Mutex::new(None);

/// Gives the text after the first `key` that has one or more characters before the next quote, as
/// `re.search(KEY + r'([^"]+)', txt)` does.
///
/// Why: an avahi TXT record holds "key=value" items in quotes. The Dante devices give mf=, router_info= and
/// router_vers= this way.
fn txt_value(txt: &str, key: &str) -> Option<String> {
    let mut pos = 0;
    while let Some(i) = txt[pos..].find(key) {
        let start = pos + i + key.len();
        let v: &str = match txt[start..].find('"') {
            Some(j) => &txt[start..start + j],
            None => &txt[start..],
        };
        if !v.is_empty() {
            return Some(v.to_string());
        }
        pos = pos + i + 1;
    }
    None
}

/// Gives the integer after the first `key` that has digits, as `re.search(KEY + r'(\d+)', txt)` does.
///
/// Why: a Dante channel gives its rate (rate=) and its bit depth (enc=) in its TXT record.
fn txt_int(txt: &str, key: &str) -> Option<i64> {
    let mut pos = 0;
    while let Some(i) = txt[pos..].find(key) {
        let start = pos + i + key.len();
        let d: String = txt[start..].chars().take_while(|c| c.is_ascii_digit()).collect();
        if !d.is_empty() {
            return d.parse().ok();
        }
        pos = pos + i + 1;
    }
    None
}

/// One resolved avahi-browse -p record (a "=" line with 9 or more fields).
///
/// Why: the four browse loops read the same fields (name, host, address, port, TXT) from it.
struct AvahiRec {
    parts: Vec<String>,
    port: i64,
}

impl AvahiRec {
    /// Gives the TXT part of the record (field 10 and after, joined with ";").
    ///
    /// Why: `txt_value` and `txt_int` read the TXT items from this text.
    fn txt(&self) -> String {
        if self.parts.len() > 9 { self.parts[9..].join(";") } else { String::new() }
    }
}

/// Reads `avahi-browse -r -t -p` output into resolved records. The parse skips a record whose port is not an integer
/// (the Python raised ValueError there).
///
/// Why: `browse` uses it. The parse is a separate function so that a test can check it.
pub(crate) fn parse_avahi(out: &str) -> Vec<(Vec<String>, i64)> {
    let mut recs = Vec::new();
    for line in py_splitlines(out) {
        let parts: Vec<String> = line.split(';').map(str::to_string).collect();
        if parts.len() >= 9 && parts[0] == "=" {
            if let Ok(port) = py_strip(&parts[8]).parse::<i64>() {
                recs.push((parts, port));
            }
        }
    }
    recs
}

/// Runs avahi-browse for one service type (time-out 1.8 s) and gives the resolved records.
///
/// Why: each AoIP protocol announces one mDNS service type. A missing avahi-browse gives no records.
fn browse(service: &str) -> Vec<AvahiRec> {
    let (code, out) = run(&["avahi-browse", "-r", "-t", "-p", service], 1.8);
    if code != 0 {
        return Vec::new();
    }
    parse_avahi(&out).into_iter().map(|(parts, port)| AvahiRec { parts, port }).collect()
}

/// Reads the AoIP layer: the Dante devices and channels, the RAVENNA streams, the NMOS nodes and the SAP entry.
///
/// Why: the pipeline inspector shows the network layer fourth, and the AoIP services ask for it.
/// With `use_cache`, a report younger than 15 s comes from the cache.
/// An older report also comes from the cache, and a background thread makes a new report.
/// The report lists only what avahi finds: no fixed hardware and no fixed SAP session (see `aoip_report`).
pub fn inspect_aoip(use_cache: bool) -> Value {
    let now = now_f64();
    if use_cache {
        if let Some((v, t)) = AOIP_CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let non_empty = v.as_object().map(|o| !o.is_empty()).unwrap_or(false);
            if non_empty && now - t < 15.0 {
                return v.clone();
            }
            // The report is old (for example, the Tap slept, see wbs_common::demand). Give the last report and
            // make a new one in the background. Thus a page's first request after a sleep does not wait for
            // avahi-browse.
            if non_empty {
                static LOOKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if !LOOKING.swap(true, std::sync::atomic::Ordering::AcqRel) {
                    wbs_common::spawn_named("pipeline-aoip", || {
                        inspect_aoip(false);
                        LOOKING.store(false, std::sync::atomic::Ordering::Release);
                    });
                }
                return v.clone();
            }
        }
    }

    let mut dante_devices: Vec<Value> = Vec::new();
    let mut dante_channels: Vec<Value> = Vec::new();
    let mut ravenna_streams: Vec<Value> = Vec::new();
    let mut nmos_nodes: Vec<Value> = Vec::new();

    // 1. The Dante devices.
    for r in browse("_netaudio-arc._udp") {
        let txt = r.txt();
        dante_devices.push(json!({
            "name": r.parts[3],
            "host": r.parts[6],
            "ip": r.parts[7],
            "port": r.port,
            "manufacturer": txt_value(&txt, "mf=").unwrap_or_else(|| "Audinate / OEM".into()),
            "engine": txt_value(&txt, "router_info=").unwrap_or_else(|| "DCM".into()),
            "version": txt_value(&txt, "router_vers=").unwrap_or_else(|| "4.0".into()),
        }));
    }

    // The Dante channels.
    for r in browse("_netaudio-chan._udp") {
        let txt = r.txt();
        dante_channels.push(json!({
            "channel": r.parts[3].replace("\\064", "@"),
            "sample_rate": txt_int(&txt, "rate=").unwrap_or(48000),
            "bit_depth": txt_int(&txt, "enc=").unwrap_or(24),
            "ip": r.parts[7],
        }));
    }

    // 2. The RAVENNA / RTSP streams.
    for r in browse("_rtsp._tcp") {
        let (sname, ip) = (&r.parts[3], &r.parts[7]);
        ravenna_streams.push(json!({
            "name": sname,
            "host": r.parts[6],
            "ip": ip,
            "port": r.port,
            "url": format!("rtsp://{}:{}/{}", ip, r.port, sname),
            "standard": "RAVENNA / AES67",
        }));
    }

    // 3. The NMOS IS-04 nodes.
    for r in browse("_nmos-node._tcp") {
        let ip = &r.parts[7];
        nmos_nodes.push(json!({
            "name": r.parts[3],
            "host": r.parts[6],
            "ip": ip,
            "port": r.port,
            "api": format!("http://{}:{}/x-nmos/node/v1.3/self", ip, r.port),
        }));
    }

    let result = aoip_report(dante_devices, dante_channels, ravenna_streams, nmos_nodes);
    *AOIP_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((result.clone(), now_f64()));
    result
}

/// Gives `list` with each repeated entry removed (the first one is kept, in order).
///
/// Why: avahi-browse gives the same service once for each network interface.
fn dedupe(list: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(list.len());
    for v in list {
        if !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

/// Puts the browsed Dante devices and channels, RAVENNA streams and NMOS nodes into the AoIP report.
///
/// Why: the report must list only what the network announces, so that a page does not show a device or a session
/// as live when it is not there. A device that is off is not in the report. The SAP announcements list is empty:
/// the heard SAP sessions are in `multicast.sap.sessions` and in /api/discovery. All the Dante channels are kept,
/// so that a page can count the channels of each device. avahi gives a record once for each interface: the same
/// record is kept once.
pub(crate) fn aoip_report(
    dante_devices: Vec<Value>,
    dante_channels: Vec<Value>,
    ravenna_streams: Vec<Value>,
    nmos_nodes: Vec<Value>,
) -> Value {
    let (dante_devices, dante_channels) = (dedupe(dante_devices), dedupe(dante_channels));
    let (ravenna_streams, nmos_nodes) = (dedupe(ravenna_streams), dedupe(nmos_nodes));
    let channel_count = dante_channels.len();
    json!({
        "status": "online",
        "dante": {
            "device_count": dante_devices.len(),
            "devices": dante_devices,
            "channel_count": channel_count,
            "channels": dante_channels,
        },
        "ravenna": {
            "stream_count": ravenna_streams.len(),
            "streams": ravenna_streams,
        },
        "nmos": {
            "node_count": nmos_nodes.len(),
            "nodes": nmos_nodes,
        },
        "aes67_sap": {
            "active_announcements": Vec::<Value>::new(),
            "sap_port": 9875,
            "sap_group": "239.255.255.255",
        },
        "likedotaudio_ecosystem": {
            "moip_buddy": "https://github.com/LikeDotAudio/APK.softapp.EDITORS.MoipBuddy",
            "dante_docker_plugin": "https://github.com/LikeDotAudio/APK.audio.Docker.PLUGIN.audio.DANTE",
            "supported_protocols": ["Dante", "Ravenna", "AES67", "SMPTE-ST-2110-30", "SAP", "SIP", "NMOS-IS04/05"],
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avahi_txt() {
        let out = "+;eth0;IPv4;x;_rtsp._tcp;local\n=;eth0;IPv4;Ch1\\064Dev;_netaudio-chan._udp;local;dev.local;10.0.0.1;4455;\"rate=96000\" \"enc=32\"\n";
        let recs = parse_avahi(out);
        assert_eq!(recs.len(), 1);
        let txt = recs[0].0[9..].join(";");
        assert_eq!(txt_int(&txt, "rate="), Some(96000));
        assert_eq!(txt_int(&txt, "enc="), Some(32));
        assert_eq!(txt_value("\"mf=\" \"mf=PreSonus\"", "mf=").as_deref(), Some("PreSonus"));
    }

    /// Why: XTM#96. When avahi finds nothing, the report must not add fixed hardware or a fixed SAP session.
    #[test]
    fn no_fixed_entries_when_avahi_finds_nothing() {
        let r = aoip_report(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        assert_eq!(r["dante"]["device_count"], 0);
        assert_eq!(r["dante"]["devices"], json!([]));
        assert_eq!(r["ravenna"]["streams"], json!([]));
        assert_eq!(r["nmos"]["nodes"], json!([]));
        assert_eq!(r["aes67_sap"]["active_announcements"], json!([]));
        assert!(!r.to_string().contains("Metro16"));
        assert!(!r.to_string().contains("Ward-Beck-AES67-Master"));
    }

    /// Why: the report keeps every Dante channel (a page counts them for each device), and a record that avahi
    /// gave for two interfaces is kept once.
    #[test]
    fn report_keeps_all_channels_once() {
        let mut ch: Vec<Value> = (1..=32).map(|i| json!({"channel": format!("Ch{i}@Dev")})).collect();
        ch.extend(ch.clone());
        let dev = json!({"name": "Dev"});
        let r = aoip_report(vec![dev.clone(), dev], ch, Vec::new(), Vec::new());
        assert_eq!(r["dante"]["channel_count"], 32);
        assert_eq!(r["dante"]["channels"].as_array().map(Vec::len), Some(32));
        assert_eq!(r["dante"]["device_count"], 1);
    }
}
