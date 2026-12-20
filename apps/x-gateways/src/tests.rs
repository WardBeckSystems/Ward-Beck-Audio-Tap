// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of GATEWAYS against mock functions: small HTTP servers that answer as mxl-st2110-gateway (and its NMOS
//! nodes), mxl-srt-gateway, mxl-decklink and mxl-talktome-bridge do (routes and fields from their sources), and log
//! what the Tap sent.
//!
//! Why: no test may start a container or touch the live Tap.

use crate::{Configuration, Environment, Gateways};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// One request the mock got: method, path, JSON body (Null when none).
type Seen = Arc<Mutex<Vec<(String, String, Value)>>>;

/// Starts a mock function; `answer(method, path, body)` gives the status and the reply.
fn mock(answer: fn(&str, &str, &Value) -> (u16, Value)) -> (String, Seen) {
    let server = tiny_http::Server::http("127.0.0.1:0").expect("a mock port");
    let base = format!("http://{}", server.server_addr().to_ip().expect("ip"));
    let log: Seen = Arc::default();
    let l = log.clone();
    std::thread::spawn(move || {
        for mut rq in server.incoming_requests() {
            let mut text = String::new();
            let _ = rq.as_reader().read_to_string(&mut text);
            let body = serde_json::from_str(&text).unwrap_or(Value::Null);
            let (m, p) = (rq.method().to_string(), rq.url().to_string());
            let (code, reply) = answer(&m, &p, &body);
            l.lock().unwrap().push((m, p, body));
            let h = tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap();
            let _ = rq.respond(tiny_http::Response::from_string(reply.to_string()).with_status_code(code).with_header(h));
        }
    });
    (base, log)
}

/// The leg P loss counter of the ST 2110 mock: it rises by 3 at each status read after the first.
static LOST: AtomicU64 = AtomicU64::new(0);

/// mxl-st2110-gateway: group 1 ingest (two legs, losing on P), group 2 egress; its MXL node's receivers too.
fn st2110(m: &str, p: &str, _b: &Value) -> (u16, Value) {
    match (m, p) {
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
fn st2110_node(m: &str, p: &str, _b: &Value) -> (u16, Value) {
    match (m, p) {
        ("GET", "/x-nmos/node/v1.3/receivers") => (200, json!([
            {"id": "rx-a", "label": "CAM1 Audio 1", "format": "urn:x-nmos:format:audio"},
            {"id": "rx-v", "label": "CAM1 Video", "format": "urn:x-nmos:format:video"},
        ])),
        ("PATCH", p) if p.ends_with("/staged") => (200, json!({})),
        _ => (404, json!({"error": "not found"})),
    }
}

/// mxl-srt-gateway: channel wbs-srt-1 exists (a connected listener), wbs-srt-2 does not.
fn srt(m: &str, p: &str, _b: &Value) -> (u16, Value) {
    match (m, p) {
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
fn sdi(m: &str, p: &str, _b: &Value) -> (u16, Value) {
    match (m, p) {
        ("GET", "/api/status") => (200, json!({"channels": [
            {"index": 0, "direction": "input", "state": "healthy", "signal_locked": true, "video_mode_setting": "auto", "active_video_mode": "HD1080i50", "active_video_flow_id": "d0d0d0d0-0000-5000-8000-000000000001"},
            {"index": 1, "direction": "output", "state": "healthy", "signal_locked": false, "video_mode_setting": "HD1080p50"},
        ]})),
        ("GET", "/api/config") => (200, json!({"values": {"CH0_MXL_ACTIVE": {"value": true}, "CH1_MXL_ACTIVE": {"value": false}}})),
        ("PUT", "/api/config") => (200, json!({"ok": true})),
        _ => (404, json!({"error": "not found"})),
    }
}

/// mxl-talktome-bridge: two user ports and a feed; DIRECTOR talking and heard, mapped to tally index 0 on PGM.
fn intercom(m: &str, p: &str, _b: &Value) -> (u16, Value) {
    match (m, p) {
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
    let (a, al) = mock(st2110);
    let (b, bl) = mock(st2110_node);
    let (c, cl) = mock(srt);
    let (d, dl) = mock(sdi);
    let (e, el) = mock(intercom);
    let cfg = Configuration { st2110: a, st2110_node: b, srt: c, sdi: d, intercom: e, ..Configuration::default() };
    (Gateways::new(cfg, None), [al, bl, cl, dl, el])
}

/// The Tap side: one MXL domain with a video and its audio, one DISCOVERY SDP.
fn scan() -> Value {
    json!({"Studio": {"id": "dom-1", "flows": [
        {"flow_id": "pgm-v", "domain_id": "dom-1", "label": "PGM video", "media_type": "video/v210"},
        {"flow_id": "pgm-a", "domain_id": "dom-1", "label": "PGM audio", "media_type": "audio/float32"},
    ]}})
}
fn sdp(tag: &str) -> Option<String> {
    (tag == "cam1").then(|| "v=0\r\no=- 1 1 IN IP4 10.0.0.1\r\ns=CAM 1 UHD\r\nm=video 5004 RTP/AVP 96\r\n".to_string())
}
fn env() -> Environment<'static> {
    Environment { scan: &scan, sdp: &sdp }
}
fn body(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap()
}
fn find<'a>(l: &'a [(String, String, Value)], m: &str, p: &str) -> &'a Value {
    &l.iter().find(|(a, b, _)| a == m && b == p).unwrap_or_else(|| panic!("no {m} {p} in {l:?}")).2
}

/// The poll reads each function; the lamps and readouts follow; packet loss on leg P lights LOSS P.
#[test]
fn refresh_reads_every_function() {
    let (g, _) = rig();
    g.refresh();
    g.refresh();
    let s = g.status();
    assert!(s.links.st2110.online && s.links.srt.online && s.links.sdi.online && s.links.intercom.online);
    let st = &s.st2110[0];
    assert_eq!((st.unique_id.as_str(), st.direction.as_str(), st.enable, st.red), ("g1", "ingest", true, true));
    assert!(st.loss_primary && !st.loss_redundant, "P lost packets since the poll before");
    assert_eq!(s.st2110[1].direction, "egress");
    let r = &s.srt[0];
    assert!(r.exists && r.connected && r.passphrase_set && r.enable);
    assert_eq!((r.mode.as_str(), r.port, r.latency_milliseconds, r.bitrate_mbps), ("listener", 9000, 120, 12.35));
    assert!(!s.srt[1].exists);
    assert!(s.sdi[0].signal && s.sdi[0].enable && s.sdi[0].direction == "input");
    assert!(!s.sdi[1].enable && s.sdi[1].direction == "output");
    let ic = &s.intercom;
    assert_eq!(ic.talkers.len(), 2, "feeds are not talkers");
    assert!(ic.talker.is_empty() && !ic.talk);
}

/// ST 2110: ENABLE and RED send the whole group with the one key changed; an IN takes an SDP by IS-05 on the
/// ST 2110 node; an OUT takes an MXL flow by IS-05 on the MXL node.
#[test]
fn st2110_controls() {
    let (g, [al, bl, ..]) = rig();
    g.refresh();
    g.post(&body(json!({"st2110": {"n": 1, "red": false}})), &env()).unwrap();
    g.post(&body(json!({"st2110": {"n": 2, "enable": true}})), &env()).unwrap();
    g.post(&body(json!({"st2110": {"n": 1, "source": "rxs:cam1"}})), &env()).unwrap();
    g.post(&body(json!({"st2110": {"n": 2, "source": "mxl:pgm-v"}})), &env()).unwrap();
    let a = al.lock().unwrap().clone();
    let g1 = find(&a, "PUT", "/api/groups/g1");
    assert_eq!((g1["redundancy"].as_bool(), g1["enabled"].as_bool(), g1["domain"].as_str()), (Some(false), Some(true), Some("gw")));
    assert_eq!(find(&a, "PUT", "/api/groups/g2")["enabled"], true);
    let out = find(&a, "PATCH", "/x-nmos/connection/v1.1/single/receivers/mxl-rx-pgm/staged");
    assert_eq!((out["transport_params"][0]["mxl_flow_id"].as_str(), out["transport_params"][0]["mxl_domain_id"].as_str()), (Some("pgm-v"), Some("dom-1")));
    let b = bl.lock().unwrap().clone();
    let inp = find(&b, "PATCH", "/x-nmos/connection/v1.1/single/receivers/rx-v/staged");
    assert!(inp["transport_file"]["data"].as_str().unwrap().contains("s=CAM 1 UHD"));
    assert_eq!(inp["transport_file"]["type"], "application/sdp");
    let c = g.configuration();
    assert_eq!(c.st_source[0], ("rxs:cam1".to_string(), "CAM 1 UHD".to_string()));
    assert_eq!(c.st_source[1].1, "PGM video");
    assert!(g.post(&body(json!({"st2110": {"n": 1, "source": "mxl:pgm-v"}})), &env()).is_err(), "an IN takes an SDP");
}

/// SRT: a missing channel is made first; each control sends only its keys; SOURCE routes the video and its audio.
#[test]
fn srt_controls() {
    let (g, [_, _, cl, ..]) = rig();
    g.refresh();
    g.post(&body(json!({"srt": {"n": 2, "mode": "caller", "host": "203.0.113.5", "port": 9001}})), &env()).unwrap();
    g.post(&body(json!({"srt": {"n": 1, "latency_ms": 500, "passphrase": "correct horse battery"}})), &env()).unwrap();
    g.post(&body(json!({"srt": {"n": 1, "direction": "egress", "source": "mxl:pgm-v"}})), &env()).unwrap();
    let l = cl.lock().unwrap().clone();
    let made = find(&l, "POST", "/api/v1/channels");
    assert_eq!((made["id"].as_str(), made["srt"]["local_port"].as_u64()), (Some("wbs-srt-2"), Some(9001)));
    let puts2: Vec<&Value> = l.iter().filter(|(m, p, _)| m == "PUT" && p == "/api/v1/channels/wbs-srt-2").map(|x| &x.2).collect();
    assert!(puts2.iter().any(|b| b["srt"]["mode"] == "caller"));
    assert!(puts2.iter().any(|b| b["srt"]["remote_host"] == "203.0.113.5"));
    let puts1: Vec<&Value> = l.iter().filter(|(m, p, _)| m == "PUT" && p == "/api/v1/channels/wbs-srt-1").map(|x| &x.2).collect();
    assert!(puts1.iter().any(|b| b["srt"]["latency_ms"] == 500));
    assert!(puts1.iter().any(|b| b["srt"]["passphrase"] == "correct horse battery"));
    assert!(puts1.iter().any(|b| b["direction"] == "egress"));
    let route = find(&l, "POST", "/api/v1/channels/wbs-srt-1/route");
    assert_eq!((route["video_flow"].as_str(), route["audio_flow"].as_str(), route["video_domain"].as_str()), (Some("pgm-v"), Some("pgm-a"), Some("dom-1")));
    assert!(g.post(&body(json!({"srt": {"n": 1, "passphrase": "short"}})), &env()).is_err(), "libsrt wants 10 … 79");
    assert!(g.post(&body(json!({"srt": {"n": 3, "enable": true}})), &env()).is_err());
}

/// SDI: IN/OUT, FORMAT, ENABLE as the DeckLink's flat CHx_ keys; an input gets the Tap's stable flow id.
#[test]
fn sdi_controls() {
    let (g, [_, _, _, dl, _]) = rig();
    g.refresh();
    g.post(&body(json!({"sdi": {"n": 1, "direction": "input", "format": "HD1080p50", "enable": false}})), &env()).unwrap();
    g.post(&body(json!({"sdi": {"n": 2, "source": "mxl:pgm-v"}})), &env()).unwrap();
    let l = dl.lock().unwrap().clone();
    let sets: Vec<&Value> = l.iter().filter(|(m, p, _)| m == "PUT" && p == "/api/config").map(|x| &x.2["set"]).collect();
    assert!(sets.iter().any(|s| s["CH0_DIRECTION"] == "input" && s["CH0_MXL_VIDEO_FLOW_ID"] == crate::lists::uuid_of("wbs-video-sdi-1") && s["CH0_SUBDEVICE_INDEX"] == 0));
    assert!(sets.iter().any(|s| s["CH0_VIDEO_MODE"] == "HD1080p50"));
    assert!(sets.iter().any(|s| s["CH0_MXL_ACTIVE"] == false));
    assert!(sets.iter().any(|s| s["CH1_MXL_VIDEO_FLOW_ID"] == "pgm-v"));
    assert!(g.post(&body(json!({"sdi": {"n": 2, "format": "auto"}})), &env()).is_err(), "an output cannot detect");
    assert!(g.post(&body(json!({"sdi": {"n": 1, "source": "mxl:pgm-v"}})), &env()).is_err(), "an input takes no source");
}

/// INTERCOM BRIDGE: TALK needs a talker; TALK on the talker's port; TALLY OUT maps the talker in the bridge's tally.
#[test]
fn intercom_controls() {
    let (g, [.., el]) = rig();
    g.refresh();
    assert!(g.post(&body(json!({"intercom": {"talk": true}})), &env()).is_err(), "no talker yet");
    let s = g.post(&body(json!({"intercom": {"talker": "user-2"}})), &env()).unwrap();
    assert_eq!(s["intercom"]["talker_label"], "A1 AUDIO");
    g.post(&body(json!({"intercom": {"talk": true, "tally": true}})), &env()).unwrap();
    let l = el.lock().unwrap().clone();
    assert_eq!(find(&l, "POST", "/api/v1/ports/user-2/talk")["action"], "on");
    let maps = find(&l, "PUT", "/api/v1/settings")["tally"]["mappings"].as_array().unwrap().clone();
    assert!(maps.iter().any(|m| m["user"] == "DIRECTOR"), "the others kept");
    assert!(maps.iter().any(|m| m["user"] == "A1 AUDIO" && m["index"] == 1));
    g.post(&body(json!({"intercom": {"talker": "user-1"}})), &env()).unwrap();
    let s = g.status().intercom;
    assert!(s.talk && s.listen && s.tally && s.tally_programme);
}

/// Each parameter reads a value in GET, and each body template is a body POST accepts.
#[test]
fn every_parameter_reads_and_writes() {
    let (g, _) = rig();
    g.refresh();
    let st = g.status_json();
    for p in super::plugin::params() {
        let (_, ptr) = p.get.as_ref().unwrap();
        let v = st.pointer(ptr).unwrap_or_else(|| panic!("{} reads nothing at {ptr}", p.path)).clone();
        if p.set.is_some() {
            let v = match (&p.kind, v) {
                (_, Value::Null) => json!(""),
                (wbs_plugin::params::Kind::Enum(o), Value::String(s)) if s.is_empty() => json!(o[0]),
                (_, v) => v,
            };
            let (_, b) = p.body(&v).unwrap_or_else(|e| panic!("{}: {e}", p.path));
            if !p.path.ends_with("/source") && !p.path.ends_with("/host") && !p.path.ends_with("/talker") {
                assert!(super::parse(b.as_object().unwrap()).is_ok(), "{} sends a body POST refuses: {b}", p.path);
            }
        }
    }
}

/// The devices: ids the POOL MANAGER's V grouping holds; an input writes its flow, an output reads its source.
#[test]
fn devices_are_video_gateways() {
    let (g, _) = rig();
    g.refresh();
    let d = g.devices();
    let v = |id: &str| d.iter().find(|x| x.id == id).unwrap_or_else(|| panic!("{id}"));
    assert_eq!(v("wbs-video-st2110-1").writes, ["f1f1f1f1-0000-5000-8000-000000000001"]);
    assert_eq!(v("wbs-video-srt-1").writes, ["5f5f5f5f-0000-5000-8000-000000000001"]);
    assert_eq!(v("wbs-video-sdi-1").writes, [crate::lists::uuid_of("wbs-video-sdi-1")]);
    assert!(d.iter().filter(|x| x.kind == "video-gateway").all(|x| x.id.starts_with("wbs-video-")));
}

/// A function that is down: off line, its error kept, a control refused.
#[test]
fn a_dead_function_says_so() {
    let dead = "http://127.0.0.1:9".to_string();
    let g = Gateways::new(Configuration { st2110: dead.clone(), st2110_node: dead.clone(), srt: dead.clone(), sdi: dead.clone(), intercom: dead, ..Configuration::default() }, None);
    g.refresh();
    let s = g.status();
    assert!(!s.links.srt.online && !s.links.srt.error.is_empty());
    assert!(g.post(&body(json!({"srt": {"n": 1, "enable": true}})), &env()).is_err());
    assert!(g.post(&body(json!({"st2110": {"n": 1, "enable": true}})), &env()).is_err());
}
