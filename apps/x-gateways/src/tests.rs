// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of GATEWAYS against mock functions: small HTTP (HyperText Transfer Protocol) servers that answer as mxl-st2110-gateway (and its NMOS (Networked Media Open Specifications)
//! nodes), mxl-srt-gateway, mxl-decklink and mxl-talktome-bridge do (routes and fields from their sources), and log
//! what the Tap sent.
//!
//! Why: no test may start a container or touch the live Tap.

use crate::{Configuration, Environment, Gateways};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// One request the mock got: method, path, JSON (JavaScript Object Notation) body (Null when none).
type Seen = Arc<Mutex<Vec<(String, String, Value)>>>;

/// Starts a mock function; `answer(method, path, body)` gives the status and the reply.
fn mock(mut answer: impl FnMut(&str, &str, &Value) -> (u16, Value) + Send + 'static) -> (String, Seen) {
    let server = tiny_http::Server::http("127.0.0.1:0").expect("a mock port");
    let base = format!("http://{}", server.server_addr().to_ip().expect("ip"));
    let log: Seen = Arc::default();
    let log_writer = log.clone();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let mut text = String::new();
            let _ = request.as_reader().read_to_string(&mut text);
            let body = serde_json::from_str(&text).unwrap_or(Value::Null);
            let (method, path) = (request.method().to_string(), request.url().to_string());
            let (code, reply) = answer(&method, &path, &body);
            log_writer.lock().unwrap().push((method, path, body));
            let header = tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap();
            let _ = request.respond(tiny_http::Response::from_string(reply.to_string()).with_status_code(code).with_header(header));
        }
    });
    (base, log)
}

/// The leg P loss counter of the ST 2110 mock: it rises by 3 at each status read after the first.
static LOST: AtomicU64 = AtomicU64::new(0);

/// mxl-st2110-gateway: group 1 ingest (two legs, losing on P), group 2 egress; its MXL (Media eXchange Layer) node's receivers too.
fn st2110(method: &str, path: &str, _body: &Value) -> (u16, Value) {
    match (method, path) {
        ("GET", "/api/status") => {
            let lost = LOST.fetch_add(3, Ordering::SeqCst);
            (200, json!({"groups": [
                {"uid": "g1", "label": "CAM1", "direction": "ingest", "enabled": true, "essences": [
                    {"uid": "g1v", "type": "video", "state": "running", "flow_id": "f1f1f1f1-0000-5000-8000-000000000001",
                     "frames": {"complete": 100, "incomplete": 0, "dropped": 0}, "legs": [{"packets": 10, "lost": lost}, {"packets": 10, "lost": 0}]}]},
                {"uid": "g2", "label": "PGM", "direction": "egress", "enabled": false, "essences": [{"uid": "g2v", "type": "video", "state": "idle", "late_frames": 0}]},
            ]}))
        }
        ("GET", "/api/config") => (200, json!({"etag": "\"e1\"", "file": {"groups": [
            {"uid": "g1", "label": "CAM1", "direction": "ingest", "domain": "gw", "enabled": true, "redundancy": true, "video": [{}]},
            {"uid": "g2", "label": "PGM", "direction": "egress", "domain": "gw", "enabled": false, "redundancy": false, "video": [{}]},
        ]}})),
        ("PUT", p) if p.starts_with("/api/groups/") => (200, json!({"restart_required": false})),
        ("GET", "/x-nmos/node/v1.3/receivers") => (200, json!([{"id": "mxl-rx-pgm", "label": "PGM Video", "format": "urn:x-nmos:format:video"}])),
        ("PATCH", p) if p.ends_with("/staged") => (200, json!({})),
        _ => (404, json!({"error": "not found"})),
    }
}

/// The ST 2110 gateway's ST 2110 NMOS node (NMOS_PORT + 1).
fn st2110_node(method: &str, path: &str, _body: &Value) -> (u16, Value) {
    match (method, path) {
        ("GET", "/x-nmos/node/v1.3/receivers") => (200, json!([
            {"id": "rx-a", "label": "CAM1 Audio 1", "format": "urn:x-nmos:format:audio"},
            {"id": "rx-v", "label": "CAM1 Video", "format": "urn:x-nmos:format:video"},
        ])),
        ("PATCH", p) if p.ends_with("/staged") => (200, json!({})),
        _ => (404, json!({"error": "not found"})),
    }
}

/// mxl-srt-gateway: channel wbs-srt-1 exists (a connected listener), wbs-srt-2 does not.
fn srt(method: &str, path: &str, _body: &Value) -> (u16, Value) {
    match (method, path) {
        ("GET", "/api/v1/channels") => (200, json!({"channels": [
            {"id": "wbs-srt-1", "label": "WBS SRT 1", "direction": "ingest", "enabled": true,
             "srt": {"mode": "listener", "local_port": 9000, "latency_ms": 120, "passphrase_set": true}},
        ]})),
        ("GET", "/api/v1/status") => (200, json!({"ready": true, "channels": [
            {"id": "wbs-srt-1", "state": "running", "srt": {"connected": true, "bitrate_bps": 12_345_678}, "flows": {"video": "5f5f5f5f-0000-5000-8000-000000000001"}},
        ]})),
        ("POST", "/api/v1/channels") | ("PUT", _) => (200, json!({})),
        ("POST", p) if p.ends_with("/route") => (200, json!({})),
        _ => (404, json!({"error": "not found"})),
    }
}

/// mxl-decklink: channel 0 an input with signal, channel 1 an output.
fn sdi(method: &str, path: &str, _body: &Value) -> (u16, Value) {
    match (method, path) {
        ("GET", "/api/status") => (200, json!({"channels": [
            {"index": 0, "direction": "input", "state": "healthy", "signal_locked": true, "video_mode_setting": "auto", "active_video_mode": "HD1080i50", "active_video_flow_id": "d0d0d0d0-0000-5000-8000-000000000001"},
            {"index": 1, "direction": "output", "state": "healthy", "signal_locked": false, "video_mode_setting": "HD1080p50"},
        ]})),
        ("GET", "/api/config") => (200, json!({"values": {"CH0_MXL_ACTIVE": {"value": true}, "CH1_MXL_ACTIVE": {"value": false}}})),
        ("PUT", "/api/config") => (200, json!({"ok": true})),
        _ => (404, json!({"error": "not found"})),
    }
}

/// mxl-talktome-bridge: two user ports and a feed; DIRECTOR talking and heard, mapped to tally index 0 on programme.
fn intercom(method: &str, path: &str, _body: &Value) -> (u16, Value) {
    match (method, path) {
        ("GET", "/api/v1/status") => (200, json!({"ports": [
            {"id": "user-1", "kind": "user", "label": "DIRECTOR", "talking": true, "consumers": [{"active": true}]},
            {"id": "user-2", "kind": "user", "label": "A1 AUDIO", "talking": false, "consumers": []},
            {"id": "feed-1", "kind": "feed", "label": "PGM FEED"},
        ], "tally": {"production_id": 1, "mappings": [{"index": 0, "user": "DIRECTOR", "pgm": true, "prv": false}]}})),
        ("GET", "/api/v1/settings") => (200, json!({"tally": {"production_id": 1, "mappings": [{"index": 0, "user": "DIRECTOR"}]}})),
        ("PUT", "/api/v1/settings") => (200, json!({})),
        ("POST", p) if p.ends_with("/talk") => (200, json!({"ok": true})),
        _ => (404, json!({"error": "not found"})),
    }
}

/// The controller against the five mocks, and their logs: st2110, node, srt, sdi, intercom.
fn rig() -> (Gateways, [Seen; 5]) {
    let (st2110_base, st2110_log) = mock(st2110);
    let (node_base, node_log) = mock(st2110_node);
    let (srt_base, srt_log) = mock(srt);
    let (sdi_base, sdi_log) = mock(sdi);
    let (intercom_base, intercom_log) = mock(intercom);
    let configuration = Configuration { st2110: st2110_base, st2110_node: node_base, srt: srt_base, sdi: sdi_base, intercom: intercom_base, ..Configuration::default() };
    (Gateways::new(configuration, None), [st2110_log, node_log, srt_log, sdi_log, intercom_log])
}

/// The Tap side: one MXL domain with a video and its audio, one DISCOVERY SDP (Session Description Protocol).
fn scan() -> Value {
    json!({"Studio": {"id": "dom-1", "flows": [
        {"flow_id": "pgm-v", "domain_id": "dom-1", "label": "PGM video", "media_type": "video/v210"},
        {"flow_id": "pgm-a", "domain_id": "dom-1", "label": "PGM audio", "media_type": "audio/float32"},
    ]}})
}
fn sdp(tag: &str) -> Option<String> {
    (tag == "cam1").then(|| "v=0\r\no=- 1 1 IN IP4 10.0.0.1\r\ns=CAM 1 UHD\r\nm=video 5004 RTP/AVP 96\r\n".to_string())
}
fn environment() -> Environment<'static> {
    Environment { scan: &scan, sdp: &sdp }
}
fn body(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap()
}
fn find<'a>(log: &'a [(String, String, Value)], method: &str, path: &str) -> &'a Value {
    &log.iter().find(|(entry_method, entry_path, _)| entry_method == method && entry_path == path).unwrap_or_else(|| panic!("no {method} {path} in {log:?}")).2
}

/// The poll reads each function; the lamps and readouts follow; packet loss on leg P lights LOSS P.
#[test]
fn refresh_reads_every_function() {
    let (gateways, _) = rig();
    gateways.refresh();
    gateways.refresh();
    let status = gateways.status();
    assert!(status.links.st2110.online && status.links.srt.online && status.links.sdi.online && status.links.intercom.online);
    let st2110 = &status.st2110[0];
    assert_eq!((st2110.unique_id.as_str(), st2110.direction.as_str(), st2110.enable, st2110.red), ("g1", "ingest", true, true));
    assert!(st2110.loss_primary && !st2110.loss_redundant, "P lost packets since the poll before");
    assert_eq!(status.st2110[1].direction, "egress");
    let srt = &status.srt[0];
    assert!(srt.exists && srt.connected && srt.passphrase_set && srt.enable);
    assert_eq!((srt.mode.as_str(), srt.port, srt.latency_milliseconds, srt.bitrate_megabits_per_second), ("listener", 9000, 120, 12.35));
    assert!(!status.srt[1].exists);
    assert!(status.sdi[0].signal && status.sdi[0].enable && status.sdi[0].direction == "input");
    assert!(!status.sdi[1].enable && status.sdi[1].direction == "output");
    let intercom = &status.intercom;
    assert_eq!(intercom.talkers.len(), 2, "feeds are not talkers");
    assert!(intercom.talker.is_empty() && !intercom.talk);
}

/// ST 2110: ENABLE and RED send the whole group with the one key changed; an IN takes an SDP by IS-05 on the
/// ST 2110 node; an OUT takes an MXL flow by IS-05 on the MXL node.
#[test]
fn st2110_controls() {
    let (gateways, [st2110_log, node_log, ..]) = rig();
    gateways.refresh();
    gateways.post(&body(json!({"st2110": {"n": 1, "red": false}})), &environment()).unwrap();
    gateways.post(&body(json!({"st2110": {"n": 2, "enable": true}})), &environment()).unwrap();
    gateways.post(&body(json!({"st2110": {"n": 1, "source": "rxs:cam1"}})), &environment()).unwrap();
    gateways.post(&body(json!({"st2110": {"n": 2, "source": "mxl:pgm-v"}})), &environment()).unwrap();
    let st2110_entries = st2110_log.lock().unwrap().clone();
    let group_1 = find(&st2110_entries, "PUT", "/api/groups/g1");
    assert_eq!((group_1["redundancy"].as_bool(), group_1["enabled"].as_bool(), group_1["domain"].as_str()), (Some(false), Some(true), Some("gw")));
    assert_eq!(find(&st2110_entries, "PUT", "/api/groups/g2")["enabled"], true);
    let out = find(&st2110_entries, "PATCH", "/x-nmos/connection/v1.2/single/receivers/mxl-rx-pgm/staged");
    assert_eq!((out["transport_params"][0]["mxl_flow_id"].as_str(), out["transport_params"][0]["mxl_domain_id"].as_str()), (Some("pgm-v"), Some("dom-1")));
    let node_entries = node_log.lock().unwrap().clone();
    let input = find(&node_entries, "PATCH", "/x-nmos/connection/v1.1/single/receivers/rx-v/staged");
    assert!(input["transport_file"]["data"].as_str().unwrap().contains("s=CAM 1 UHD"));
    assert_eq!(input["transport_file"]["type"], "application/sdp");
    let configuration = gateways.configuration();
    assert_eq!(configuration.st_source[0], ("rxs:cam1".to_string(), "CAM 1 UHD".to_string()));
    assert_eq!(configuration.st_source[1].1, "PGM video");
    assert!(gateways.post(&body(json!({"st2110": {"n": 1, "source": "mxl:pgm-v"}})), &environment()).is_err(), "an IN takes an SDP");
}

/// SRT (Secure Reliable Transport): a missing channel is made first; each control sends only its keys; SOURCE routes the video and its audio.
#[test]
fn srt_controls() {
    let (gateways, [_, _, srt_log, ..]) = rig();
    gateways.refresh();
    gateways.post(&body(json!({"srt": {"n": 2, "mode": "caller", "host": "203.0.113.5", "port": 9001}})), &environment()).unwrap();
    gateways.post(&body(json!({"srt": {"n": 1, "latency_ms": 500, "passphrase": "correct horse battery"}})), &environment()).unwrap();
    gateways.post(&body(json!({"srt": {"n": 1, "direction": "egress", "source": "mxl:pgm-v"}})), &environment()).unwrap();
    let srt_entries = srt_log.lock().unwrap().clone();
    let made = find(&srt_entries, "POST", "/api/v1/channels");
    assert_eq!((made["id"].as_str(), made["srt"]["local_port"].as_u64()), (Some("wbs-srt-2"), Some(9001)));
    let puts2: Vec<&Value> = srt_entries.iter().filter(|(method, path, _)| method == "PUT" && path == "/api/v1/channels/wbs-srt-2").map(|entry| &entry.2).collect();
    assert!(puts2.iter().any(|body_value| body_value["srt"]["mode"] == "caller"));
    assert!(puts2.iter().any(|body_value| body_value["srt"]["remote_host"] == "203.0.113.5"));
    let puts1: Vec<&Value> = srt_entries.iter().filter(|(method, path, _)| method == "PUT" && path == "/api/v1/channels/wbs-srt-1").map(|entry| &entry.2).collect();
    assert!(puts1.iter().any(|body_value| body_value["srt"]["latency_ms"] == 500));
    assert!(puts1.iter().any(|body_value| body_value["srt"]["passphrase"] == "correct horse battery"));
    assert!(puts1.iter().any(|body_value| body_value["direction"] == "egress"));
    let route = find(&srt_entries, "POST", "/api/v1/channels/wbs-srt-1/route");
    assert_eq!((route["video_flow"].as_str(), route["audio_flow"].as_str(), route["video_domain"].as_str()), (Some("pgm-v"), Some("pgm-a"), Some("dom-1")));
    assert!(gateways.post(&body(json!({"srt": {"n": 1, "passphrase": "short"}})), &environment()).is_err(), "libsrt wants 10 … 79");
    assert!(gateways.post(&body(json!({"srt": {"n": 3, "enable": true}})), &environment()).is_err());
}

/// SDI (Serial Digital Interface): IN/OUT, FORMAT, ENABLE as the DeckLink's flat CHx_ keys; an input gets the Tap's stable flow id.
#[test]
fn sdi_controls() {
    let (gateways, [_, _, _, sdi_log, _]) = rig();
    gateways.refresh();
    gateways.post(&body(json!({"sdi": {"n": 1, "direction": "input", "format": "HD1080p50", "enable": false}})), &environment()).unwrap();
    gateways.post(&body(json!({"sdi": {"n": 2, "source": "mxl:pgm-v"}})), &environment()).unwrap();
    let sdi_entries = sdi_log.lock().unwrap().clone();
    let sets: Vec<&Value> = sdi_entries.iter().filter(|(method, path, _)| method == "PUT" && path == "/api/config").map(|entry| &entry.2["set"]).collect();
    assert!(sets.iter().any(|set| set["CH0_DIRECTION"] == "input" && set["CH0_MXL_VIDEO_FLOW_ID"] == crate::lists::uuid_of("wbs-video-sdi-1") && set["CH0_SUBDEVICE_INDEX"] == 0));
    assert!(sets.iter().any(|entry| entry["CH0_VIDEO_MODE"] == "HD1080p50"));
    assert!(sets.iter().any(|entry| entry["CH0_MXL_ACTIVE"] == false));
    assert!(sets.iter().any(|entry| entry["CH1_MXL_VIDEO_FLOW_ID"] == "pgm-v"));
    assert!(gateways.post(&body(json!({"sdi": {"n": 2, "format": "auto"}})), &environment()).is_err(), "an output cannot detect");
    assert!(gateways.post(&body(json!({"sdi": {"n": 1, "source": "mxl:pgm-v"}})), &environment()).is_err(), "an input takes no source");
    // What the function wants of a fresh channel: an IN its own audio flow, an OUT unassigned flows.
    assert!(sets.iter().any(|set| set["CH0_AF0_FLOW_ID"] == crate::lists::uuid_of("wbs-audio-sdi-1") && set["CH0_AF0_MAP"] == "0,1"));
    gateways.post(&body(json!({"sdi": {"n": 2, "direction": "output"}})), &environment()).unwrap();
    let turned = sdi_log.lock().unwrap().iter().rev().find(|(method, _, _)| method == "PUT").unwrap().2["set"].clone();
    let nil = "00000000-0000-0000-0000-000000000000";
    assert_eq!((turned["CH1_MXL_VIDEO_FLOW_ID"].as_str(), turned["CH1_AF0_FLOW_ID"].as_str(), turned["CH1_VIDEO_MODE"].as_str()), (Some(nil), Some(nil), Some("HD1080p50")));
}

/// INTERCOM BRIDGE: TALK needs a talker; TALK on the talker's port; TALLY OUT maps the talker in the bridge's tally.
#[test]
fn intercom_controls() {
    let (gateways, [.., intercom_log]) = rig();
    gateways.refresh();
    assert!(gateways.post(&body(json!({"intercom": {"talk": true}})), &environment()).is_err(), "no talker yet");
    let answer = gateways.post(&body(json!({"intercom": {"talker": "user-2"}})), &environment()).unwrap();
    assert_eq!(answer["intercom"]["talker_label"], "A1 AUDIO");
    gateways.post(&body(json!({"intercom": {"talk": true, "tally": true}})), &environment()).unwrap();
    let intercom_entries = intercom_log.lock().unwrap().clone();
    assert_eq!(find(&intercom_entries, "POST", "/api/v1/ports/user-2/talk")["action"], "on");
    let maps = find(&intercom_entries, "PUT", "/api/v1/settings")["tally"]["mappings"].as_array().unwrap().clone();
    assert!(maps.iter().any(|mapping| mapping["user"] == "DIRECTOR"), "the others kept");
    assert!(maps.iter().any(|mapping| mapping["user"] == "A1 AUDIO" && mapping["index"] == 1));
    gateways.post(&body(json!({"intercom": {"talker": "user-1"}})), &environment()).unwrap();
    let intercom = gateways.status().intercom;
    assert!(intercom.talk && intercom.listen && intercom.tally && intercom.tally_programme);
}

/// A bridge that keeps its tally mappings: the status and the settings give what was last written.
fn tally_bridge(mappings: Arc<Mutex<Vec<Value>>>) -> (String, Seen) {
    mock(move |method, path, body| {
        let mut kept = mappings.lock().unwrap();
        match (method, path) {
            ("GET", "/api/v1/status") => (200, json!({"ports": [
                {"id": "user-1", "kind": "user", "label": "DIRECTOR"},
                {"id": "user-2", "kind": "user", "label": "A1 AUDIO"},
                {"id": "user-3", "kind": "user", "label": "SHADER"},
            ], "tally": {"mappings": kept.clone()}})),
            ("GET", "/api/v1/settings") => (200, json!({"tally": {"production_id": 1, "mappings": kept.clone()}})),
            ("PUT", "/api/v1/settings") => {
                *kept = body["tally"]["mappings"].as_array().unwrap().clone();
                (200, json!({}))
            }
            _ => (404, json!({"error": "not found"})),
        }
    })
}

/// TALLY OUT never gives a talker an index a mapping made by hand has, keeps each talker's index over OFF, ON and a
/// restart, and gives way when a mapping made by hand takes it later.
#[test]
fn tally_indexes_are_never_shared_with_mappings_made_by_hand() {
    // made by hand: at the places TALKER ring positions 0 and 1 once took
    let mappings = Arc::new(Mutex::new(vec![json!({"index": 0, "user": "CAMERA"}), json!({"index": 1, "user": "DIRECTOR"})]));
    let (base, log) = tally_bridge(mappings.clone());
    let save = std::env::temp_dir().join(format!("wbs-gateways-tally-{}.json", std::process::id()));
    let dead = String::from("http://127.0.0.1:1");
    let configuration = Configuration { st2110: dead.clone(), st2110_node: dead.clone(), srt: dead.clone(), sdi: dead, intercom: base, ..Configuration::default() };
    let gateways = Gateways::new(configuration, Some(save.clone()));
    let tally = |gateways: &Gateways, talker: &str, on: bool| {
        gateways.post(&body(json!({"intercom": {"talker": talker, "tally": on}})), &environment()).unwrap()["intercom"]["tally_index"].clone()
    };
    let index_of = |user: &str| mappings.lock().unwrap().iter().filter(|mapping| mapping["user"] == user).map(|mapping| mapping["index"].as_u64().unwrap()).collect::<Vec<_>>();

    // the first change of a fresh Tap: no poll has run yet
    assert_eq!(tally(&gateways, "user-2", true), 2);
    assert_eq!(tally(&gateways, "user-3", true), 3);
    assert_eq!(tally(&gateways, "user-2", false), 2, "still shown: kept for the talker");
    assert!(index_of("A1 AUDIO").is_empty());
    assert_eq!(tally(&gateways, "user-2", true), 2);

    // a mapping made by hand is left as it is
    let written = log.lock().unwrap().iter().filter(|(method, _, _)| method == "PUT").count();
    assert_eq!(tally(&gateways, "user-1", true), 1);
    assert_eq!(log.lock().unwrap().iter().filter(|(method, _, _)| method == "PUT").count(), written);

    // the hand takes the Tap's index 2: the next poll moves the Tap's mapping, not the hand's
    mappings.lock().unwrap().push(json!({"index": 2, "user": "REPLAY"}));
    gateways.refresh();
    assert_eq!((index_of("REPLAY"), index_of("A1 AUDIO"), index_of("SHADER")), (vec![2], vec![4], vec![3]));
    assert_eq!(index_of("DIRECTOR"), vec![1]);

    // the index is kept over a restart
    let restarted = Gateways::load(save.clone());
    restarted.refresh();
    tally(&restarted, "user-3", false);
    mappings.lock().unwrap().retain(|mapping| mapping["user"] == "A1 AUDIO");
    assert_eq!(tally(&restarted, "user-3", true), 3, "not the lowest free: its own");
    let _ = std::fs::remove_file(save);
}

/// Each parameter reads a value in GET, and each body template is a body POST accepts.
#[test]
fn every_parameter_reads_and_writes() {
    let (gateways, _) = rig();
    gateways.refresh();
    let status = gateways.status_json();
    for parameter in super::plugin::params() {
        let (_, pointer) = parameter.get.as_ref().unwrap();
        let value = status.pointer(pointer).unwrap_or_else(|| panic!("{} reads nothing at {pointer}", parameter.path)).clone();
        if parameter.set.is_some() {
            let sent = match (&parameter.kind, value) {
                (_, Value::Null) => json!(""),
                (wbs_plugin::params::Kind::Enum(options), Value::String(text)) if text.is_empty() => json!(options[0]),
                (_, other) => other,
            };
            let (_, request_body) = parameter.body(&sent).unwrap_or_else(|error| panic!("{}: {error}", parameter.path));
            if !parameter.path.ends_with("/source") && !parameter.path.ends_with("/host") && !parameter.path.ends_with("/talker") {
                assert!(super::parse(request_body.as_object().unwrap()).is_ok(), "{} sends a body POST refuses: {request_body}", parameter.path);
            }
        }
    }
}

/// The devices: ids the POOL MANAGER's V grouping holds; an input writes its flow, an output reads its source.
#[test]
fn devices_are_video_gateways() {
    let (gateways, _) = rig();
    gateways.refresh();
    let device_list = gateways.devices();
    let device = |id: &str| device_list.iter().find(|candidate| candidate.id == id).unwrap_or_else(|| panic!("{id}"));
    assert_eq!(device("wbs-video-st2110-1").writes, ["f1f1f1f1-0000-5000-8000-000000000001"]);
    assert_eq!(device("wbs-video-srt-1").writes, ["5f5f5f5f-0000-5000-8000-000000000001"]);
    assert_eq!(device("wbs-video-sdi-1").writes, [crate::lists::uuid_of("wbs-video-sdi-1")]);
    assert!(device_list.iter().filter(|device_entry| device_entry.kind == "video-gateway").all(|device_entry| device_entry.id.starts_with("wbs-video-")));
}

/// A function that is down: off line, its error kept, a control refused.
#[test]
fn a_dead_function_says_so() {
    let dead = "http://127.0.0.1:9".to_string();
    let gateways = Gateways::new(Configuration { st2110: dead.clone(), st2110_node: dead.clone(), srt: dead.clone(), sdi: dead.clone(), intercom: dead, ..Configuration::default() }, None);
    gateways.refresh();
    let status = gateways.status();
    assert!(!status.links.srt.online && !status.links.srt.error.is_empty());
    assert!(gateways.post(&body(json!({"srt": {"n": 1, "enable": true}})), &environment()).is_err());
    assert!(gateways.post(&body(json!({"st2110": {"n": 1, "enable": true}})), &environment()).is_err());
}

/// A lamp lights when a counter rose since the last poll, and a group that is gone leaves nothing behind.
#[test]
fn the_loss_counters_of_a_gone_group_are_forgotten() {
    let status = |name: &str, lost: u64| json!({"groups": [{"uid": name, "essences": [{"legs": [{"lost": lost}, {"lost": 0}]}]}]});
    let mut seen = crate::Seen::default();
    seen.count_losses(&status("a", 1));
    seen.count_losses(&status("a", 2));
    assert_eq!(seen.loss["a"], (true, false));
    for number in 0..100 {
        seen.count_losses(&status(&format!("group {number}"), 1));
    }
    assert_eq!((seen.counters.len(), seen.loss.len()), (1, 1));
}
