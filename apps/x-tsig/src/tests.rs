// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of TEST SIGNALS against mock functions: small HTTP (HyperText Transfer Protocol) servers that answer as mxl-test-player, mxl-avsync
//! and an NMOS (Networked Media Open Specifications) node do (their routes and fields from their sources), and log what the Tap sent.
//!
//! Why: no test may start a container or touch the live Tap; the mocks prove each control sends the right call.

use crate::{Settings, Tsig};
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex};

/// One request the mock got: method, path (with query), JSON (JavaScript Object Notation) body (Null when none).
type Seen = Arc<Mutex<Vec<(String, String, Value)>>>;

/// Starts a mock function on a free port; `answer(method, path, body)` gives the status and the JSON reply.
/// Gives its base URL (Uniform Resource Locator) and its log.
fn mock(answer: fn(&str, &str, &Value) -> (u16, Value)) -> (String, Seen) {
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

/// mxl-test-player: two outputs (output 1 plays bars, output 2 stopped), a library of a clip and a still.
fn player(method: &str, path: &str, _body: &Value) -> (u16, Value) {
    match (method, path) {
        ("GET", "/api/v1/outputs") => (200, json!([
            {"index": 0, "label": "WBS TSG 1", "format": "1080p50", "audio_channels": 16, "transport": "play", "loop": false,
             "master_video": true, "video_flow_id": "5e0c1b54-0000-5000-8000-000000000001", "source": {"type": "pattern", "pattern": "ebu_100_75"}},
            {"index": 1, "label": "Out 2", "format": "1080p25", "audio_channels": 8, "transport": "stop", "loop": true,
             "video_flow_id": "5e0c1b54-0000-5000-8000-000000000002", "remaining_s": 12.5, "source": {"type": "video", "item_id": "clip-1"}},
        ])),
        ("GET", "/api/v1/library") => (200, json!([{"id": "clip-1", "name": "Countdown", "type": "video"}, {"id": "still-1", "name": "Slate", "type": "still"}])),
        ("PUT", path) if path.ends_with("/source") => (200, json!({"index": 0})),
        ("PATCH", path) if path.starts_with("/api/v1/outputs/") => (200, json!({"index": 0})),
        ("POST", path) if path.ends_with("/transport") => (200, json!({"index": 0})),
        _ => (404, json!({"error": "not found"})),
    }
}

/// mxl-avsync, role generator.
fn avgen(method: &str, path: &str, _body: &Value) -> (u16, Value) {
    match (method, path) {
        ("GET", "/api/v1/generator") => (200, json!({"stopped": false, "format": "1080p50", "offset_ms": 0, "muted": false})),
        ("GET", "/api/v1/status") => (200, json!({"role": "generator", "video_flow": "a1a1a1a1-0000-5000-8000-000000000001"})),
        ("POST", "/api/v1/generator/start") => (200, json!({"stopped": false})),
        ("POST", "/api/v1/generator/stop") => (200, json!({"stopped": true})),
        ("PUT", "/api/v1/config") => (200, json!({"ok": true, "restart_required": []})),
        ("PATCH", "/api/v1/generator") => (200, json!({"ok": true})),
        _ => (404, json!({"error": "not a generator"})),
    }
}

/// mxl-avsync, role analyzer, with its NMOS node on the same mock (the Tap gets the two addresses apart).
fn avana(method: &str, path: &str, _body: &Value) -> (u16, Value) {
    match (method, path) {
        ("GET", "/api/v1/measurement") => (200, json!({"grade": "pass", "sentence": "in sync", "input_state": "running", "offset_ms": 3.2, "av_sync_ms": 3.2, "video_latency_ms": 21.5})),
        ("GET", "/x-nmos/node/v1.3/receivers") => (200, json!([
            {"id": "rx-v", "label": "AVSync In Video", "format": "urn:x-nmos:format:video"},
            {"id": "rx-a", "label": "AVSync In Audio", "format": "urn:x-nmos:format:audio"},
        ])),
        ("PATCH", path) if path.ends_with("/staged") => (200, json!({"master_enable": true})),
        _ => (404, json!({"error": "not found"})),
    }
}

/// A controller against the three mocks. Gives it and the three logs.
fn rig() -> (Tsig, Seen, Seen, Seen) {
    let (player_base, player_log) = mock(player);
    let (generator_base, generator_log) = mock(avgen);
    let (analyzer_base, analyzer_log) = mock(avana);
    let settings = Settings { player: player_base, avgen: generator_base, avana: analyzer_base.clone(), avana_nmos: analyzer_base, ..Settings::default() };
    (Tsig::new(settings, None), player_log, generator_log, analyzer_log)
}

/// Gives a body as the map POST hands over.
fn body(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap()
}

/// No MXL (Media eXchange Layer) scan. Why: only the analyzer's source reads it.
fn no_scan() -> Value {
    Value::Null
}

/// The poll reads each function, and GET shows the lamps and readouts from their replies.
#[test]
fn refresh_reads_every_function() {
    let (controller, ..) = rig();
    controller.refresh();
    let state = controller.status();
    assert!(state.links.player.online && state.links.avgen.online && state.links.avana.online);
    assert!(state.tsg.on_air, "output 1 plays: ON AIR lit");
    assert_eq!(state.tsg.flow_label, "WBS TSG 1");
    assert_eq!(state.player.output, 2);
    assert!(!state.player.playing && state.player.looping);
    assert_eq!((state.player.format.as_str(), state.player.audio_channels, state.player.clip.as_str()), ("1080p25", 8, "clip-1"));
    assert_eq!(state.player.clips.len(), 2);
    assert!(state.avgen.generate);
    assert_eq!(state.avgen.flow_id, "a1a1a1a1-0000-5000-8000-000000000001");
    assert_eq!((state.avana.offset_milliseconds, state.avana.latency_milliseconds, state.avana.pass), (Some(3.2), Some(21.5), true));
}

/// TSG (Test Signal Generator): the pattern goes out as the player's nearest pattern on output 1 (named WBS (Ward-Beck Systems) TSG 1 first when it is not),
/// the ident as a burn-in text, ON AIR as the transport.
#[test]
fn tsg_drives_output_one() {
    let (controller, player_log, ..) = rig();
    controller.post(&body(json!({"tsg": {"pattern": "testcard"}})), &no_scan).unwrap();
    controller.post(&body(json!({"tsg": {"ident": "cam 1"}})), &no_scan).unwrap();
    controller.post(&body(json!({"tsg": {"on_air": false}})), &no_scan).unwrap();
    let log = player_log.lock().unwrap().clone();
    let source = log.iter().find(|(method, path, _)| method == "PUT" && path == "/api/v1/outputs/0/source").expect("the source");
    assert_eq!(source.2["pattern"], "smpte_rp219");
    let burn_in = log.iter().find(|(method, path, _)| method == "PATCH" && path == "/api/v1/outputs/0/burnin").expect("the ident");
    assert_eq!(burn_in.2["texts"][0]["text"], "CAM 1");
    let transport = log.iter().find(|(method, path, _)| method == "POST" && path == "/api/v1/outputs/0/transport").expect("ON AIR");
    assert_eq!(transport.2["action"], "stop");
    assert_eq!(controller.settings().pattern, "testcard");
    assert_eq!(controller.settings().ident, "CAM 1");
}

/// TEST PLAYER: its controls go to the output it picks; a still goes as a still.
#[test]
fn player_controls_its_output() {
    let (controller, player_log, ..) = rig();
    controller.refresh();
    controller.post(&body(json!({"player": {"format": "1080p59.94", "audio_channels": "16", "loop": false}})), &no_scan).unwrap();
    controller.post(&body(json!({"player": {"clip": "still-1"}})), &no_scan).unwrap();
    controller.post(&body(json!({"player": {"output": 1}})), &no_scan).unwrap();
    controller.post(&body(json!({"player": {"play": true}})), &no_scan).unwrap();
    let log = player_log.lock().unwrap().clone();
    let patch: Vec<&Value> = log.iter().filter(|(method, path, _)| method == "PATCH" && path == "/api/v1/outputs/1").map(|entry| &entry.2).collect();
    assert!(patch.iter().any(|sent_body| sent_body["format"] == "1080p59.94"));
    assert!(patch.iter().any(|sent_body| sent_body["audio_channels"] == 16));
    assert!(patch.iter().any(|sent_body| sent_body["loop"] == false));
    assert!(patch.iter().any(|sent_body| sent_body["label"] == "WBS PLAYER 2"), "named before its clip");
    let source = log.iter().find(|(method, path, _)| method == "PUT" && path == "/api/v1/outputs/1/source").unwrap();
    assert_eq!((source.2["type"].as_str(), source.2["item_id"].as_str()), (Some("still"), Some("still-1")));
    let play = log.iter().find(|(method, path, _)| method == "POST" && path == "/api/v1/outputs/0/transport").expect("PLAY on output 1 after the pick");
    assert_eq!(play.2["action"], "play");
}

/// AV SYNC: GENERATE starts and stops the generator; FORMAT is a live configuration key; ANALYZE connects the analyzer's
/// two NMOS receivers to the picked video and the audio beside it.
#[test]
fn avsync_generates_and_analyzes() {
    let (controller, _, generator_log, analyzer_log) = rig();
    controller.post(&body(json!({"avgen": {"generate": false}})), &no_scan).unwrap();
    controller.post(&body(json!({"avgen": {"format": "720p50"}})), &no_scan).unwrap();
    controller.post(&body(json!({"avgen": {"offset_ms": -40, "muted": true}})), &no_scan).unwrap();
    assert!(controller.post(&body(json!({"avgen": {"offset_ms": 900}})), &no_scan).is_err());
    let generator_requests = generator_log.lock().unwrap().clone();
    assert!(generator_requests.iter().any(|(method, path, _)| method == "POST" && path == "/api/v1/generator/stop"));
    assert!(generator_requests.iter().any(|(method, path, sent_body)| method == "PUT" && path == "/api/v1/config" && sent_body["AVSYNC_VIDEO_FORMAT"] == "720p50"));
    assert!(generator_requests.iter().any(|(method, path, sent_body)| method == "PATCH" && path == "/api/v1/generator" && sent_body["offset_ms"] == -40.0));
    assert!(generator_requests.iter().any(|(method, path, sent_body)| method == "PATCH" && path == "/api/v1/generator" && sent_body["muted"] == true));
    let scan = || json!({"Studio": {"id": "dom-1", "flows": [
        {"flow_id": "vid-1", "domain_id": "dom-1", "label": "Out 1", "media_type": "video/v210"},
        {"flow_id": "aud-9", "domain_id": "dom-1", "label": "Other audio", "media_type": "audio/float32"},
        {"flow_id": "aud-1", "domain_id": "dom-1", "label": "Out 1 audio", "media_type": "audio/float32"},
    ]}});
    controller.post(&body(json!({"avana": {"source": "mxl:vid-1"}})), &scan).unwrap();
    let analyzer_requests = analyzer_log.lock().unwrap().clone();
    let video = analyzer_requests.iter().find(|(method, path, _)| method == "PATCH" && path.contains("/receivers/rx-v/staged")).expect("video");
    assert_eq!((video.2["transport_params"][0]["mxl_flow_id"].as_str(), video.2["transport_params"][0]["mxl_domain_id"].as_str()), (Some("vid-1"), Some("dom-1")));
    let audio = analyzer_requests.iter().find(|(method, path, _)| method == "PATCH" && path.contains("/receivers/rx-a/staged")).expect("audio");
    assert_eq!(audio.2["transport_params"][0]["mxl_flow_id"], "aud-1", "the audio of the same source");
    assert_eq!((controller.settings().av_source.as_str(), controller.settings().av_source_label.as_str()), ("vid-1", "Out 1"));
}

/// A wrong body changes nothing; a function that is down says so and is not on line.
#[test]
fn errors_change_nothing() {
    let (controller, player_log, ..) = rig();
    assert!(controller.post(&body(json!({"tsg": {"pattern": "nope"}})), &no_scan).is_err());
    assert!(controller.post(&body(json!({"tsg": {"on_air": true, "bogus": 1}})), &no_scan).is_err());
    assert!(controller.post(&body(json!({"player": {"format": "1080p51"}})), &no_scan).is_err());
    assert!(player_log.lock().unwrap().is_empty(), "nothing sent");
    let dead = Tsig::new(Settings { player: "http://127.0.0.1:9".into(), avgen: "http://127.0.0.1:9".into(), avana: "http://127.0.0.1:9".into(), ..Settings::default() }, None);
    dead.refresh();
    let state = dead.status();
    assert!(!state.links.player.online && !state.links.player.error.is_empty());
    assert_eq!(state.avana.grade, "off");
    assert!(dead.post(&body(json!({"tsg": {"on_air": true}})), &no_scan).is_err());
}

/// Each parameter reads a value in GET (with the functions up), and each body template is a body POST accepts.
#[test]
fn every_parameter_reads_and_writes() {
    let (controller, ..) = rig();
    controller.refresh();
    let state = controller.status_json();
    for parameter in super::plugin::params() {
        let (_, pointer) = parameter.get.as_ref().unwrap();
        assert!(state.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
        if parameter.set.is_some() {
            let value = state.pointer(pointer).cloned().unwrap();
            let value = if value.is_null() { json!("") } else { value };
            let (_, body_value) = parameter.body(&value).unwrap_or_else(|error| panic!("{}: {error}", parameter.path));
            if parameter.path != "tsig/avana/source" {
                assert!(super::parse(body_value.as_object().unwrap()).is_ok(), "{} sends a body POST refuses: {body_value}", parameter.path);
            }
        }
    }
}

/// The devices: ids the POOL MANAGER's V grouping holds, each with the flow its function writes.
#[test]
fn devices_are_video_sources() {
    let (controller, ..) = rig();
    controller.refresh();
    let devices = controller.devices();
    for id in ["wbs-tsg-1", "wbs-vgen-player-2", "wbs-vgen-avsync"] {
        let device = devices.iter().find(|device| device.id == id).unwrap_or_else(|| panic!("{id}"));
        assert!(device.id.starts_with("wbs-tsg-") || device.id.starts_with("wbs-vgen-"));
        assert_eq!(device.writes.len(), 1, "{id} writes its flow");
    }
}
