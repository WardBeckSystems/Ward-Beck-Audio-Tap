// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the ENCODE bucket, against stand-ins on free ports (a gateway, a monitor and its NMOS (Networked Media Open Specifications) node, an OBS (Open Broadcaster Software)):
//! never a real far end, never the live Tap, never a real recording.

use crate::http::mock::{serve, Seen};
use crate::{encoder, monitor, obs, record, state};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// One test at a time (the shared state).
fn one() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A stand-in gateway: one egress channel "out1" calling 10.0.0.1:9000 and one ingest; its link state is `link`.
fn gateway(link: Arc<Mutex<String>>) -> (String, Seen) {
    serve(move |method, path, _| match (method, path) {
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
    seen.lock().unwrap().iter().filter(|(method, _, _)| method != "GET").cloned().collect()
}

/// The ENCODER reads the gateway: the egress channels only, the rate, ON AIR, no leg until the Tap knows the addresses.
#[test]
fn encoder_reads_the_gateway() {
    let _guard = one();
    let (gateway_address, _) = gateway(Arc::new(Mutex::new("connected".into())));
    state::reset(&gateway_address, "http://127.0.0.1:9", "http://127.0.0.1:9", "ws://127.0.0.1:9");
    let reply = encoder::status();
    assert!(reply.link.online, "{}", reply.link.error);
    assert_eq!(reply.destinations.len(), 1);
    assert_eq!((reply.destinations[0].label.as_str(), reply.destinations[0].peer.as_str()), ("CDN", "10.0.0.1:9000"));
    assert_eq!(reply.egress_megabits_per_second, 15.0);
    assert!(reply.connected && reply.on_air && !reply.drm);
    assert_eq!(reply.leg, "");
    let reply = encoder::post(&json!({"primary": "10.0.0.1:9000", "secondary": "10.0.0.2:9001"})).unwrap();
    assert_eq!((reply.leg.as_str(), reply.secondary.as_str()), ("primary", "10.0.0.2:9001"));
}

/// SECONDARY, DRM (Digital Rights Management) and ON AIR each send the channel's settings back whole, changed in one place; bad bodies send nothing.
#[test]
fn encoder_keys_edit_the_channel() {
    let _guard = one();
    let (gateway_address, seen) = gateway(Arc::new(Mutex::new("connected".into())));
    state::reset(&gateway_address, "http://127.0.0.1:9", "http://127.0.0.1:9", "ws://127.0.0.1:9");
    for body in [json!({"leg": "tertiary"}), json!({"primary": "nohost"}), json!({"secondary": "h:99999"}), json!({"passphrase": "short"}), json!({"x": 1})] {
        assert!(encoder::post(&body).is_err(), "{body}");
    }
    assert!(encoder::post(&json!({"leg": "secondary"})).unwrap_err().contains("SECONDARY has no address"));
    assert!(encoder::post(&json!({"drm": true})).unwrap_err().contains("passphrase"));
    assert!(sent(&seen).is_empty());
    encoder::post(&json!({"secondary": "10.0.0.2:9001", "leg": "secondary"})).unwrap();
    encoder::post(&json!({"passphrase": "a-long-secret", "drm": true})).unwrap();
    encoder::post(&json!({"on_air": false})).unwrap();
    let changes = sent(&seen);
    assert_eq!(changes.len(), 3);
    assert_eq!((changes[0].0.as_str(), changes[0].1.as_str()), ("PUT", "/api/v1/channels/out1"));
    assert_eq!(changes[0].2["srt"], json!({"mode": "caller", "remote_host": "10.0.0.2", "remote_port": 9001}));
    assert_eq!(changes[1].2["srt"]["passphrase"], "a-long-secret");
    assert_eq!(changes[1].2["srt"]["pbkeylen"], 32);
    assert_eq!(changes[2].2["enabled"], false);
    let reply = serde_json::to_string(&encoder::status()).unwrap();
    assert!(!reply.contains("a-long-secret"), "the passphrase is never answered");
}

/// AUTO: PRIMARY down for FAILOVER seconds → SECONDARY, once; up, or AUTO off, nothing moves.
#[test]
fn auto_failover_moves_to_secondary() {
    let _guard = one();
    let link = Arc::new(Mutex::new("connected".to_string()));
    let (gateway_address, seen) = gateway(link.clone());
    state::reset(&gateway_address, "http://127.0.0.1:9", "http://127.0.0.1:9", "ws://127.0.0.1:9");
    encoder::post(&json!({"primary": "10.0.0.1:9000", "secondary": "10.0.0.2:9001", "failover_s": 2})).unwrap();
    let start = Instant::now();
    assert!(!encoder::tick(start), "AUTO off");
    encoder::post(&json!({"auto": true})).unwrap();
    assert!(!encoder::tick(start), "up");
    *link.lock().unwrap() = "connecting".into();
    state::stale();
    assert!(!encoder::tick(start));
    state::stale();
    assert!(!encoder::tick(start + Duration::from_millis(1500)));
    state::stale();
    assert!(encoder::tick(start + Duration::from_millis(2100)));
    let changes = sent(&seen);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].2["srt"]["remote_host"], "10.0.0.2");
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

/// The scan of a machine with a camera, a programme mix and an ANC (Ancillary data) flow.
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
    let _guard = one();
    let (monitor_address, seen) = monitor_mock();
    state::reset("http://127.0.0.1:9", &monitor_address, &monitor_address, "ws://127.0.0.1:9");
    *monitor::TEST_SCAN.lock().unwrap() = Some(scan());
    let reply = monitor::status();
    assert!(reply.link.online, "{}", reply.link.error);
    assert_eq!(reply.channel, 1);
    assert_eq!(reply.channels.len(), 2);
    assert!(reply.channels[0].video.live);
    assert_eq!(reply.channels[0].video.flow, "f-v");
    assert_eq!(reply.channels[0].audio.receiver, "ra1", "by place in the monitor's receiver list");
    assert_eq!((reply.channels[1].video.receiver.as_str(), reply.channels[1].label.as_str()), ("rv2", "ALPHA CAM"));
    assert_eq!(reply.sources.iter().map(|source| source.flow.as_str()).collect::<Vec<_>>(), ["f-v", "f-a"]);
    monitor::post(&json!({"source": "f-a"})).unwrap();
    monitor::post(&json!({"channel": 2, "source": "f-v"})).unwrap();
    monitor::post(&json!({"source": "", "leg": "video"})).unwrap();
    assert!(monitor::post(&json!({"source": "nope"})).is_err());
    assert!(monitor::post(&json!({"channel": 5})).is_err());
    assert!(monitor::post(&json!({"source": ""})).is_err());
    let reply = sent(&seen);
    assert_eq!(reply.len(), 3);
    assert_eq!((reply[0].0.as_str(), reply[0].1.as_str()), ("PATCH", "/x-nmos/connection/v1.2/single/receivers/ra1/staged"));
    assert_eq!(reply[0].2, json!({"master_enable": true, "activation": {"mode": "activate_immediate"}, "transport_params": [{"mxl_domain_id": "d-wbs", "mxl_flow_id": "f-a"}]}));
    assert_eq!(reply[1].1, "/x-nmos/connection/v1.2/single/receivers/rv2/staged");
    assert_eq!(reply[2].2, json!({"master_enable": false, "activation": {"mode": "activate_immediate"}}));
    *monitor::TEST_SCAN.lock().unwrap() = None;
}

/// The obs-websocket v5 authentication string (the protocol's own example).
#[test]
fn obs_authentication_is_version_five() {
    // password "supersecretpassword", salt and challenge from the obs-websocket protocol document
    assert_eq!(obs::authentication("supersecretpassword", "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=", "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY="), "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4=");
}

/// RECORD DESTINATION against a stand-in OBS with a password: the scenes top first, `REC`, the time, a scene pick, OBS's
/// own refusal in words, and a wrong password shown as offline.
#[test]
fn record_drives_obs() {
    let _guard = one();
    let (url, seen) = obs::mock::serve("pw-123");
    state::reset("http://127.0.0.1:9", "http://127.0.0.1:9", "http://127.0.0.1:9", &url);
    state::lock().obs_password = "pw-123".into();
    let reply = record::status();
    assert!(reply.link.online, "{}", reply.link.error);
    assert_eq!(reply.scenes.iter().map(|scene| scene.name.as_str()).collect::<Vec<_>>(), ["SLATE", "LIVE", "WIDE"]);
    assert_eq!((reply.scene, reply.recording, reply.timecode.as_str()), (1, false, ""));
    let reply = record::post(&json!({"key": "rec"})).unwrap();
    assert!(reply.recording);
    assert_eq!(reply.timecode, "00:01:02");
    // What SPROCKETS' A/V record key reads: the frame rate, the format (readable while it grows), the disk, the command time.
    assert!((reply.video_frames_per_second - 29.97).abs() < 0.01 && reply.command_milliseconds > 0.0);
    assert_eq!((reply.format.as_str(), reply.readable_while_recording, reply.disk_free_megabytes), ("mkv", true, 123456.0));
    assert!(record::post(&json!({"key": "rec"})).unwrap_err().contains("not now"));
    let reply = record::post(&json!({"scene": 0})).unwrap();
    assert_eq!(reply.scene, 0);
    assert_eq!(record::post(&json!({"key": "stop"})).unwrap().output_path, "/tmp/x.mkv", "STOP answers the file");
    let kinds: Vec<String> = seen.lock().unwrap().iter().map(|(kind, _)| kind.clone()).filter(|kind| !kind.starts_with("Get")).collect();
    assert_eq!(kinds, ["StartRecord", "StartRecord", "SetCurrentProgramScene", "StopRecord"]);
    assert!(record::post(&json!({"key": "eject"})).is_err());
    assert!(!serde_json::to_string(&record::status()).unwrap().contains("pw-123"), "the password is never answered");
    state::lock().obs_password = "wrong".into();
    state::stale();
    let reply = record::status();
    assert!(!reply.link.online);
    assert!(reply.link.error.contains("refused") || reply.link.error.contains("OBS"), "{}", reply.link.error);
}

/// PAUSE is read back: an OBS that answers it and records on is an error and a `fault`; one that pauses is neither.
#[test]
fn pause_that_does_not_pause_is_reported() {
    let _guard = one();
    for pauses in [false, true] {
        let (url, _) = obs::mock::serve_pausing("pw-123", pauses);
        state::reset("http://127.0.0.1:9", "http://127.0.0.1:9", "http://127.0.0.1:9", &url);
        state::lock().obs_password = "pw-123".into();
        record::post(&json!({"key": "rec"})).unwrap();
        let pressed = record::post(&json!({"key": "pause"}));
        let reply = record::status();
        if pauses {
            assert!(pressed.unwrap().paused);
            assert_eq!(reply.fault, "");
        } else {
            assert!(pressed.unwrap_err().contains("DID NOT PAUSE"));
            assert!(reply.recording && !reply.paused && reply.fault.contains("DID NOT PAUSE"), "{}", reply.fault);
            // STOP clears it
            assert_eq!(record::post(&json!({"key": "stop"})).unwrap().fault, "");
        }
    }
}

/// Every far end down: each module still answers, offline, with its error.
#[test]
fn offline_far_ends_answer_offline() {
    let _guard = one();
    state::reset("http://127.0.0.1:9", "http://127.0.0.1:9", "http://127.0.0.1:9", "ws://127.0.0.1:9");
    assert!(!encoder::status().link.online);
    assert!(!monitor::status().link.online);
    let reply = record::status();
    assert!(!reply.link.online && reply.link.error.contains("not reachable"), "{}", reply.link.error);
}

/// Each parameter's read pointer finds a value, and each write template makes a body its POST takes.
#[test]
fn every_parameter_reads_and_writes() {
    let _guard = one();
    let (gateway_address, _) = gateway(Arc::new(Mutex::new("connected".into())));
    let (monitor_address, _) = monitor_mock();
    let (obs_url, _) = obs::mock::serve("");
    state::reset(&gateway_address, &monitor_address, &monitor_address, &obs_url);
    let replies = [
        ("x-encoder", serde_json::to_value(encoder::status()).unwrap()),
        ("x-monitor-out", serde_json::to_value(monitor::status()).unwrap()),
    ];
    let params: Vec<_> = encoder::params().into_iter().chain(monitor::params()).chain(record::params()).collect();
    let record_reply = serde_json::to_value(crate::types::RecordState::default()).unwrap();
    for parameter in &params {
        let reply = replies.iter().find(|(module, _)| *module == parameter.module).map_or(&record_reply, |found| &found.1);
        if let Some((_, pointer)) = &parameter.get {
            // channels 3 and 4 are not there on a monitor of two
            if !(parameter.path.starts_with("x-monitor-out/3/") || parameter.path.starts_with("x-monitor-out/4/")) {
                assert!(reply.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
            }
        }
        if parameter.set.is_some() {
            let value = match &parameter.kind {
                wbs_plugin::params::Kind::Bool => json!(true),
                wbs_plugin::params::Kind::Number { min: minimum, .. } => json!(minimum.max(1.0)),
                wbs_plugin::params::Kind::Enum(options) => json!(options[0]),
                wbs_plugin::params::Kind::Text => json!("f-v"),
                _ => Value::Null,
            };
            let (_, body) = parameter.body(&value).unwrap();
            let ok = match parameter.module {
                "x-encoder" => serde_json::from_value::<crate::types::EncoderPost>(body.clone()).is_ok(),
                "x-monitor-out" => serde_json::from_value::<crate::types::MonitorPost>(body.clone()).is_ok(),
                _ => serde_json::from_value::<crate::types::RecordPost>(body.clone()).is_ok(),
            };
            assert!(ok, "{}: {body} is not a body its POST takes", parameter.path);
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

/// The JSON (JavaScript Object Notation) Schemas of the replies and bodies are the committed ones.
#[test]
fn schemas_are_current() {
    use crate::types::*;
    let pretty = |schema: schemars::schema::RootSchema| serde_json::to_string_pretty(&schema).unwrap() + "\n";
    let body = || schemars::gen::SchemaSettings::draft07().with(|settings| settings.option_add_null_type = false).into_generator();
    check_schema("x-encoder.schema.json", pretty(schemars::schema_for!(EncoderState)));
    check_schema("x-monitor-out.schema.json", pretty(schemars::schema_for!(MonitorState)));
    check_schema("x-record.schema.json", pretty(schemars::schema_for!(RecordState)));
    check_schema("x-encoder-post.schema.json", pretty(body().into_root_schema_for::<EncoderPost>()));
    check_schema("x-monitor-out-post.schema.json", pretty(body().into_root_schema_for::<MonitorPost>()));
    check_schema("x-record-post.schema.json", pretty(body().into_root_schema_for::<RecordPost>()));
}

/// An egress channel whose SRT (Secure Reliable Transport) link is up but has no picture ("waiting") is connected: AUTO stays on PRIMARY.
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

/// Gives the environment variable `name`, which the real far end tests need.
fn real(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}"))
}

/// Waits up to 20 seconds for `ready`, looking again each 500 milliseconds with fresh reads.
fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    loop {
        state::stale();
        if ready() {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "timed out: {what}");
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// The ENCODER against a real mxl-srt-gateway (run 2026-12-23 with release 1.5.6). WBS_REAL_SRT_GATEWAY: a gateway with one
/// egress channel "cdn" calling a listener. WBS_REAL_SRT_PEER_GATEWAY: a second gateway with the ingest listener
/// channels "field" (the PRIMARY port) and "backup" (the SECONDARY port). WBS_REAL_SRT_PRIMARY and
/// WBS_REAL_SRT_SECONDARY: "host:port" of the two listeners.
#[test]
#[ignore = "needs a running mxl-srt-gateway pair"]
fn real_srt_gateway() {
    let _guard = one();
    state::reset(&real("WBS_REAL_SRT_GATEWAY"), "http://127.0.0.1:9", "http://127.0.0.1:9", "ws://127.0.0.1:9");
    let primary = real("WBS_REAL_SRT_PRIMARY");
    let secondary = real("WBS_REAL_SRT_SECONDARY");
    encoder::post(&json!({"primary": primary, "secondary": secondary, "leg": "primary", "failover_s": 2})).unwrap();
    wait_for("PRIMARY connected, sending", || {
        let reply = encoder::status();
        reply.connected && reply.on_air && reply.leg == "primary" && reply.egress_megabits_per_second > 0.0 && !reply.drm
    });
    encoder::post(&json!({"passphrase": "a-long-secret", "drm": true})).unwrap();
    wait_for("DRM shown", || encoder::status().drm);
    encoder::post(&json!({"on_air": false})).unwrap();
    wait_for("off, the passphrase kept", || {
        let reply = encoder::status();
        !reply.on_air && !reply.connected && reply.drm
    });
    encoder::post(&json!({"drm": false})).unwrap();
    encoder::post(&json!({"on_air": true})).unwrap();
    wait_for("on air again, clear", || {
        let reply = encoder::status();
        reply.on_air && reply.connected && !reply.drm
    });
    encoder::post(&json!({"leg": "secondary"})).unwrap();
    wait_for("SECONDARY connected", || encoder::status().leg == "secondary" && encoder::status().connected);
    encoder::post(&json!({"leg": "primary"})).unwrap();
    wait_for("PRIMARY connected again", || encoder::status().leg == "primary" && encoder::status().connected);
    encoder::post(&json!({"auto": true})).unwrap();
    for _ in 0..8 {
        assert!(!encoder::tick(Instant::now()), "AUTO must stay on a good PRIMARY");
        std::thread::sleep(Duration::from_millis(500));
    }
    // PRIMARY's listener goes away
    let peer = crate::http::Far::new(&real("WBS_REAL_SRT_PEER_GATEWAY"));
    let mut listener = peer.get("/api/v1/channels/field").unwrap();
    listener["enabled"] = json!(false);
    peer.call("PUT", "/api/v1/channels/field", Some(&listener)).unwrap();
    wait_for("AUTO moves to SECONDARY", || encoder::tick(Instant::now()));
    wait_for("SECONDARY carries the link", || encoder::status().leg == "secondary" && encoder::status().connected);
    listener["enabled"] = json!(true);
    peer.call("PUT", "/api/v1/channels/field", Some(&listener)).unwrap();
}

/// MONITOR OUT against a real mxl-webrtc-monitor (run 2026-12-23 with release 1.4.3). WBS_REAL_MONITOR and
/// WBS_REAL_MONITOR_NMOS: its two addresses, with two channels or more. WBS_REAL_DOMAIN, WBS_REAL_VIDEO_FLOW and
/// WBS_REAL_AUDIO_FLOW: the ids of live flows the monitor reads.
#[test]
#[ignore = "needs a running mxl-webrtc-monitor and live flows"]
fn real_webrtc_monitor() {
    let _guard = one();
    let monitor_address = real("WBS_REAL_MONITOR");
    state::reset("http://127.0.0.1:9", &monitor_address, &real("WBS_REAL_MONITOR_NMOS"), "ws://127.0.0.1:9");
    let (domain, video, audio) = (real("WBS_REAL_DOMAIN"), real("WBS_REAL_VIDEO_FLOW"), real("WBS_REAL_AUDIO_FLOW"));
    *monitor::TEST_SCAN.lock().unwrap() = Some(json!({"real": {"flows": [
        {"id": video, "label": "VIDEO", "format": "urn:x-nmos:format:video", "domain_id": domain},
        {"id": audio, "label": "AUDIO", "format": "urn:x-nmos:format:audio", "domain_id": domain}
    ]}}));
    // labels out of alphabetical order: the receiver is found by its place
    let far = crate::http::Far::new(&monitor_address);
    far.call("PATCH", "/api/v1/channels/1", Some(&json!({"video_label": "ZOOM CAM"}))).unwrap();
    far.call("PATCH", "/api/v1/channels/2", Some(&json!({"video_label": "ALPHA CAM"}))).unwrap();
    for channel in [1, 2] {
        monitor::post(&json!({"channel": channel, "source": video})).unwrap();
        monitor::post(&json!({"source": audio})).unwrap();
        wait_for("both legs running on the channel picked", || {
            let reply = monitor::status();
            let picked = &reply.channels[channel - 1];
            picked.video.live && picked.audio.live && picked.video.flow == video && picked.audio.flow == audio
        });
        monitor::post(&json!({"source": "", "leg": "video"})).unwrap();
        monitor::post(&json!({"source": "", "leg": "audio"})).unwrap();
        wait_for("both legs off", || {
            let reply = monitor::status();
            !reply.channels[channel - 1].video.live && !reply.channels[channel - 1].audio.live
        });
    }
    *monitor::TEST_SCAN.lock().unwrap() = None;
}

/// RECORD DESTINATION against a real OBS (run 2026-12-23 with OBS 32.2.0). WBS_REAL_OBS: "ws://host:port" of a
/// throwaway OBS (it records!), WBS_REAL_OBS_PASSWORD: its obs-websocket password. Its Recording Quality must not be
/// "Same as stream" (OBS's default), or it cannot pause.
#[test]
#[ignore = "needs a throwaway OBS: it records"]
fn real_obs() {
    let _guard = one();
    let url = real("WBS_REAL_OBS");
    let password = real("WBS_REAL_OBS_PASSWORD");
    state::reset("http://127.0.0.1:9", "http://127.0.0.1:9", "http://127.0.0.1:9", &url);
    state::lock().obs_password = password.clone();
    let _ = obs::session(&url, &password, &[("CreateScene", json!({"sceneName": "WBS SECOND"}))]);
    let _ = obs::session(&url, &password, &[("StopRecord", Value::Null)]);
    wait_for("not recording at the start", || !record::status().recording);
    state::stale();
    let reply = record::status();
    assert!(reply.link.online, "{}", reply.link.error);
    assert!(reply.scenes.len() >= 2 && !reply.recording);
    for place in [1, 0] {
        record::post(&json!({"scene": place})).unwrap();
        wait_for("the scene picked", || record::status().scene == place);
    }
    record::post(&json!({"key": "rec"})).unwrap();
    wait_for("recording, the time running", || {
        let reply = record::status();
        reply.recording && reply.timecode.as_str() >= "00:00:02"
    });
    record::post(&json!({"key": "pause"})).unwrap();
    wait_for("paused", || record::status().paused);
    record::post(&json!({"key": "pause"})).unwrap();
    wait_for("resumed", || !record::status().paused);
    let stopped = record::post(&json!({"key": "stop"})).unwrap();
    wait_for("stopped", || !record::status().recording);
    // What the A/V record key needs of a real OBS.
    assert!(stopped.output_path.len() > 1 && stopped.command_milliseconds > 0.0, "{stopped:?}");
    let reply = record::status();
    assert!(reply.video_frames_per_second > 0.0 && reply.disk_free_megabytes > 0.0 && !reply.format.is_empty(), "{reply:?}");
}

// The A/V record key of SPROCKETS against a real OBS (real_record_tests.rs, XTM.WBSps.ca#283) is not compiled here: it
// needs the plugin wbs-sprockets, and a plugin must not depend on another plugin (host/tests/modular.rs). The file stays
// until the test is moved to the host, the only crate that may name two plugins.
