// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the ENCODE bucket, against stand-ins on free ports (a gateway, a monitor and its NMOS node, an OBS):
//! never a real far end, never the live Tap, never a real recording.

use crate::http::mock::{serve, Seen};
use crate::{encoder, monitor, obs, record, state};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// One test at a time (the shared state).
fn one() -> MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

/// A stand-in gateway: one egress channel "out1" calling 10.0.0.1:9000 and one ingest; its link state is `link`.
fn gateway(link: Arc<Mutex<String>>) -> (String, Seen) {
    serve(move |m, p, _| match (m, p) {
        ("GET", "/api/v1/channels") => (200, json!([
            {"id": "out1", "label": "CDN", "direction": "egress", "enabled": true, "srt": {"mode": "caller", "remote_host": "10.0.0.1", "remote_port": 9000, "latency_ms": 200}},
            {"id": "in1", "label": "FIELD", "direction": "ingest"}
        ])),
        ("GET", "/api/v1/channels/out1") => (200, json!({"id": "out1", "label": "CDN", "direction": "egress", "enabled": true, "srt": {"mode": "caller", "remote_host": "10.0.0.1", "remote_port": 9000}})),
        ("GET", "/api/v1/channels/out1/status") => (200, json!({"state": *link.lock().unwrap(), "srt": {"bitrate_bps": 15_040_000}})),
        _ => (200, json!({})),
    })
}

/// The changes the stand-in was sent (not the reads).
fn sent(seen: &Seen) -> Vec<(String, String, Value)> {
    seen.lock().unwrap().iter().filter(|(m, _, _)| m != "GET").cloned().collect()
}

/// The ENCODER reads the gateway: the egress channels only, the rate, ON AIR, no leg until the Tap knows the addresses.
#[test]
fn encoder_reads_the_gateway() {
    let _g = one();
    let (gw, _) = gateway(Arc::new(Mutex::new("connected".into())));
    state::reset(&gw, "http://127.0.0.1:9", "http://127.0.0.1:9", "ws://127.0.0.1:9");
    let s = encoder::status();
    assert!(s.link.online, "{}", s.link.error);
    assert_eq!(s.dests.len(), 1);
    assert_eq!((s.dests[0].label.as_str(), s.dests[0].peer.as_str()), ("CDN", "10.0.0.1:9000"));
    assert_eq!(s.egress_mbps, 15.0);
    assert!(s.connected && s.on_air && !s.drm);
    assert_eq!(s.leg, "");
    let s = encoder::post(&json!({"primary": "10.0.0.1:9000", "secondary": "10.0.0.2:9001"})).unwrap();
    assert_eq!((s.leg.as_str(), s.secondary.as_str()), ("primary", "10.0.0.2:9001"));
}

/// SECONDARY, DRM and ON AIR each send the channel's settings back whole, changed in one place; bad bodies send nothing.
#[test]
fn encoder_keys_edit_the_channel() {
    let _g = one();
    let (gw, seen) = gateway(Arc::new(Mutex::new("connected".into())));
    state::reset(&gw, "http://127.0.0.1:9", "http://127.0.0.1:9", "ws://127.0.0.1:9");
    for b in [json!({"leg": "tertiary"}), json!({"primary": "nohost"}), json!({"secondary": "h:99999"}), json!({"passphrase": "short"}), json!({"x": 1})] {
        assert!(encoder::post(&b).is_err(), "{b}");
    }
    assert!(encoder::post(&json!({"leg": "secondary"})).unwrap_err().contains("SECONDARY has no address"));
    assert!(encoder::post(&json!({"drm": true})).unwrap_err().contains("passphrase"));
    assert!(sent(&seen).is_empty());
    encoder::post(&json!({"secondary": "10.0.0.2:9001", "leg": "secondary"})).unwrap();
    encoder::post(&json!({"passphrase": "a-long-secret", "drm": true})).unwrap();
    encoder::post(&json!({"on_air": false})).unwrap();
    let s = sent(&seen);
    assert_eq!(s.len(), 3);
    assert_eq!((s[0].0.as_str(), s[0].1.as_str()), ("PUT", "/api/v1/channels/out1"));
    assert_eq!(s[0].2["srt"], json!({"mode": "caller", "remote_host": "10.0.0.2", "remote_port": 9001}));
    assert_eq!(s[1].2["srt"]["passphrase"], "a-long-secret");
    assert_eq!(s[1].2["srt"]["pbkeylen"], 32);
    assert_eq!(s[2].2["enabled"], false);
    let reply = serde_json::to_string(&encoder::status()).unwrap();
    assert!(!reply.contains("a-long-secret"), "the passphrase is never answered");
}

/// AUTO: PRIMARY down for FAILOVER seconds → SECONDARY, once; up, or AUTO off, nothing moves.
#[test]
fn auto_failover_moves_to_secondary() {
    let _g = one();
    let link = Arc::new(Mutex::new("connected".to_string()));
    let (gw, seen) = gateway(link.clone());
    state::reset(&gw, "http://127.0.0.1:9", "http://127.0.0.1:9", "ws://127.0.0.1:9");
    encoder::post(&json!({"primary": "10.0.0.1:9000", "secondary": "10.0.0.2:9001", "failover_s": 2})).unwrap();
    let t0 = Instant::now();
    assert!(!encoder::tick(t0), "AUTO off");
    encoder::post(&json!({"auto": true})).unwrap();
    assert!(!encoder::tick(t0), "up");
    *link.lock().unwrap() = "connecting".into();
    state::stale();
    assert!(!encoder::tick(t0));
    state::stale();
    assert!(!encoder::tick(t0 + Duration::from_millis(1500)));
    state::stale();
    assert!(encoder::tick(t0 + Duration::from_millis(2100)));
    let s = sent(&seen);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].2["srt"]["remote_host"], "10.0.0.2");
}

/// A stand-in monitor (`/api/v1/channels` and `/api/v1/nmos`, in the shapes of mxl-webrtc-monitor src/ops/api.cpp
/// `channelsJson` and src/nmos/node.cpp `summary`) that also takes the IS-05 PATCH of its NMOS node. The labels are
/// renamed ones, out of alphabetical order: the receiver is found by place, not by label.
fn monitor_mock() -> (String, Seen) {
    serve(|method, path, _| match (method, path) {
        ("GET", "/api/v1/channels") => (200, json!({"channels": [
            {"index": 1, "video_label": "ZOOM CAM", "audio_label": "ZOOM MIX", "video": {"state": "running", "mxl_flow_id": "f-v"}, "audio": {"state": "not_routed", "mxl_flow_id": null}},
            {"index": 2, "video_label": "ALPHA CAM", "audio_label": "ALPHA MIX", "video": {"state": "waiting", "mxl_flow_id": null}, "audio": {"state": "not_routed", "mxl_flow_id": null}}
        ]})),
        ("GET", "/api/v1/nmos") => (200, json!({"enabled": true, "receivers": [
            {"id": "rv1", "kind": "video", "label": "ZOOM CAM"},
            {"id": "ra1", "kind": "audio", "label": "ZOOM MIX"},
            {"id": "rv2", "kind": "video", "label": "ALPHA CAM"},
            {"id": "ra2", "kind": "audio", "label": "ALPHA MIX"}
        ]})),
        _ => (200, json!({})),
    })
}

/// The scan of a machine with a camera, a programme mix and an ANC flow.
fn scan() -> Value {
    json!({"cams": {"id": "d-cam", "flows": [
        {"id": "f-v", "label": "CAM 1", "format": "urn:x-nmos:format:video", "domain_id": "d-cam"},
        {"id": "f-anc", "label": "CAM 1 ANC", "format": "urn:x-nmos:format:data", "domain_id": "d-cam"}
    ]}, "wbs": {"id": "d-wbs", "flows": [
        {"flow_id": "f-a", "label": "MASTER", "format": "urn:x-nmos:format:audio", "domain_id": "d-wbs"}
    ]}})
}

/// MONITOR OUT: the channels with their legs (the receiver from the channel, else the node's), the SOURCE ring
/// (video first, no data), and a pick routed by IS-05 to the leg of its kind.
#[test]
fn monitor_routes_by_is05() {
    let _g = one();
    let (mon, seen) = monitor_mock();
    state::reset("http://127.0.0.1:9", &mon, &mon, "ws://127.0.0.1:9");
    *monitor::TEST_SCAN.lock().unwrap() = Some(scan());
    let s = monitor::status();
    assert!(s.link.online, "{}", s.link.error);
    assert_eq!(s.channel, 1);
    assert_eq!(s.channels.len(), 2);
    assert!(s.channels[0].video.live);
    assert_eq!(s.channels[0].video.flow, "f-v");
    assert_eq!(s.channels[0].audio.receiver, "ra1", "by place in the monitor's receiver list");
    assert_eq!((s.channels[1].video.receiver.as_str(), s.channels[1].label.as_str()), ("rv2", "ALPHA CAM"));
    assert_eq!(s.sources.iter().map(|x| x.flow.as_str()).collect::<Vec<_>>(), ["f-v", "f-a"]);
    monitor::post(&json!({"source": "f-a"})).unwrap();
    monitor::post(&json!({"channel": 2, "source": "f-v"})).unwrap();
    monitor::post(&json!({"source": "", "leg": "video"})).unwrap();
    assert!(monitor::post(&json!({"source": "nope"})).is_err());
    assert!(monitor::post(&json!({"channel": 5})).is_err());
    assert!(monitor::post(&json!({"source": ""})).is_err());
    let s = sent(&seen);
    assert_eq!(s.len(), 3);
    assert_eq!((s[0].0.as_str(), s[0].1.as_str()), ("PATCH", "/x-nmos/connection/v1.2/single/receivers/ra1/staged"));
    assert_eq!(s[0].2, json!({"master_enable": true, "activation": {"mode": "activate_immediate"}, "transport_params": [{"mxl_domain_id": "d-wbs", "mxl_flow_id": "f-a"}]}));
    assert_eq!(s[1].1, "/x-nmos/connection/v1.2/single/receivers/rv2/staged");
    assert_eq!(s[2].2, json!({"master_enable": false, "activation": {"mode": "activate_immediate"}}));
    *monitor::TEST_SCAN.lock().unwrap() = None;
}

/// The obs-websocket v5 authentication string (the protocol's own example).
#[test]
fn obs_auth_is_v5() {
    // password "supersecretpassword", salt and challenge from the obs-websocket protocol document
    assert_eq!(obs::auth("supersecretpassword", "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=", "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY="), "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4=");
}

/// RECORD DESTINATION against a stand-in OBS with a password: the scenes top first, REC, the time, a scene pick, OBS's
/// own refusal in words, and a wrong password shown as offline.
#[test]
fn record_drives_obs() {
    let _g = one();
    let (url, seen) = obs::mock::serve("pw-123");
    state::reset("http://127.0.0.1:9", "http://127.0.0.1:9", "http://127.0.0.1:9", &url);
    state::lock().obs_password = "pw-123".into();
    let s = record::status();
    assert!(s.link.online, "{}", s.link.error);
    assert_eq!(s.scenes.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["SLATE", "LIVE", "WIDE"]);
    assert_eq!((s.scene, s.recording, s.timecode.as_str()), (1, false, ""));
    let s = record::post(&json!({"key": "rec"})).unwrap();
    assert!(s.recording);
    assert_eq!(s.timecode, "00:01:02");
    assert!(record::post(&json!({"key": "rec"})).unwrap_err().contains("not now"));
    let s = record::post(&json!({"scene": 0})).unwrap();
    assert_eq!(s.scene, 0);
    record::post(&json!({"key": "stop"})).unwrap();
    let kinds: Vec<String> = seen.lock().unwrap().iter().map(|(k, _)| k.clone()).filter(|k| !k.starts_with("Get")).collect();
    assert_eq!(kinds, ["StartRecord", "StartRecord", "SetCurrentProgramScene", "StopRecord"]);
    assert!(record::post(&json!({"key": "eject"})).is_err());
    assert!(!serde_json::to_string(&record::status()).unwrap().contains("pw-123"), "the password is never answered");
    state::lock().obs_password = "wrong".into();
    state::stale();
    let s = record::status();
    assert!(!s.link.online);
    assert!(s.link.error.contains("refused") || s.link.error.contains("OBS"), "{}", s.link.error);
}

/// Every far end down: each module still answers, offline, with its error.
#[test]
fn offline_far_ends_answer_offline() {
    let _g = one();
    state::reset("http://127.0.0.1:9", "http://127.0.0.1:9", "http://127.0.0.1:9", "ws://127.0.0.1:9");
    assert!(!encoder::status().link.online);
    assert!(!monitor::status().link.online);
    let r = record::status();
    assert!(!r.link.online && r.link.error.contains("not reachable"), "{}", r.link.error);
}

/// Each parameter's read pointer finds a value, and each write template makes a body its POST takes.
#[test]
fn every_parameter_reads_and_writes() {
    let _g = one();
    let (gw, _) = gateway(Arc::new(Mutex::new("connected".into())));
    let (mon, _) = monitor_mock();
    let (obs_url, _) = obs::mock::serve("");
    state::reset(&gw, &mon, &mon, &obs_url);
    let replies = [
        ("x-encoder", serde_json::to_value(encoder::status()).unwrap()),
        ("x-monitor-out", serde_json::to_value(monitor::status()).unwrap()),
    ];
    let params: Vec<_> = encoder::params().into_iter().chain(monitor::params()).chain(record::params()).collect();
    let rec = serde_json::to_value(crate::types::RecordState::default()).unwrap();
    for p in &params {
        let reply = replies.iter().find(|(m, _)| *m == p.module).map_or(&rec, |r| &r.1);
        if let Some((_, ptr)) = &p.get {
            // channels 3 and 4 are not there on a monitor of two
            if !(p.path.starts_with("x-monitor-out/3/") || p.path.starts_with("x-monitor-out/4/")) {
                assert!(reply.pointer(ptr).is_some(), "{} reads nothing at {ptr}", p.path);
            }
        }
        if p.set.is_some() {
            let v = match &p.kind {
                wbs_plugin::params::Kind::Bool => json!(true),
                wbs_plugin::params::Kind::Number { min, .. } => json!(min.max(1.0)),
                wbs_plugin::params::Kind::Enum(o) => json!(o[0]),
                wbs_plugin::params::Kind::Text => json!("f-v"),
                _ => Value::Null,
            };
            let (_, body) = p.body(&v).unwrap();
            let ok = match p.module {
                "x-encoder" => serde_json::from_value::<crate::types::EncoderPost>(body.clone()).is_ok(),
                "x-monitor-out" => serde_json::from_value::<crate::types::MonitorPost>(body.clone()).is_ok(),
                _ => serde_json::from_value::<crate::types::RecordPost>(body.clone()).is_ok(),
            };
            assert!(ok, "{}: {body} is not a body its POST takes", p.path);
        }
    }
}

/// Checks a schema file against `text`, or writes it with WBS_SCHEMA_BLESS=1.
fn check_schema(name: &str, text: String) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schema").join(name);
    if std::env::var("WBS_SCHEMA_BLESS").is_ok() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &text).unwrap();
        return;
    }
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(old, text, "schema/{name} is stale: WBS_SCHEMA_BLESS=1 cargo test -p wbs-x-encode schemas_are_current");
}

/// The JSON Schemas of the replies and bodies are the committed ones.
#[test]
fn schemas_are_current() {
    use crate::types::*;
    let pretty = |s: schemars::schema::RootSchema| serde_json::to_string_pretty(&s).unwrap() + "\n";
    let body = || schemars::gen::SchemaSettings::draft07().with(|s| s.option_add_null_type = false).into_generator();
    check_schema("x-encoder.schema.json", pretty(schemars::schema_for!(EncoderState)));
    check_schema("x-monitor-out.schema.json", pretty(schemars::schema_for!(MonitorState)));
    check_schema("x-record.schema.json", pretty(schemars::schema_for!(RecordState)));
    check_schema("x-encoder-post.schema.json", pretty(body().into_root_schema_for::<EncoderPost>()));
    check_schema("x-monitor-out-post.schema.json", pretty(body().into_root_schema_for::<MonitorPost>()));
    check_schema("x-record-post.schema.json", pretty(body().into_root_schema_for::<RecordPost>()));
}

/// An egress channel whose SRT link is up but has no picture ("waiting") is connected: AUTO stays on PRIMARY.
#[test]
fn a_link_without_a_picture_is_connected() {
    let _guard = one();
    let (gateway_address, seen) = serve(|method, path, _| match (method, path) {
        ("GET", "/api/v1/channels") => (200, json!({"channels": [{"id": "out1", "label": "CDN", "direction": "egress", "enabled": true, "srt": {"mode": "caller", "remote_host": "10.0.0.1", "remote_port": 9000, "passphrase_set": false}}]})),
        ("GET", "/api/v1/channels/out1/status") => (200, json!({"state": "waiting", "srt": {"connected": true, "bitrate_bps": 0}})),
        _ => (200, json!({})),
    });
    state::reset(&gateway_address, "http://127.0.0.1:9", "http://127.0.0.1:9", "ws://127.0.0.1:9");
    encoder::post(&json!({"primary": "10.0.0.1:9000", "secondary": "10.0.0.2:9001", "failover_s": 1, "auto": true})).unwrap();
    assert!(encoder::status().connected);
    let start = Instant::now();
    assert!(!encoder::tick(start));
    state::stale();
    assert!(!encoder::tick(start + Duration::from_secs(5)));
    assert!(sent(&seen).is_empty());
}
