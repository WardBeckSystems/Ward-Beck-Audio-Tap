// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the VIDEO MEASURE bucket: the Prometheus reader on a real-shaped exposition, and a mock mxl-scopes
//! (tiny_http on a free port; its NMOS (Networked Media Open Specifications) Connection API (Application Programming Interface) on the same port, as its /api/v1/info says) for the metrics,
//! the mode, the layout and the IS-05 route.
//!
//! Why: the scope is a C++ container; the bucket's contract with it is its HTTP (HyperText Transfer Protocol) API (SPECIFICATION §9–10).

use crate::scopes::{self, Input};
use crate::{apply, prom, sources_from, Source, VideoMeasure};
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex};

/// A Prometheus exposition as the scope writes it (§10), with HELP / TYPE, a histogram and an escaped label.
const METRICS: &str = r#"# HELP mxl_scopes_info Build information.
# TYPE mxl_scopes_info gauge
mxl_scopes_info{version="1.4.0",mxl_revision="218ddaa",backend="cpu",simd="avx2"} 1
# TYPE mxl_scopes_input_state gauge
mxl_scopes_input_state{state="not_routed"} 0
mxl_scopes_input_state{state="running"} 1
mxl_scopes_input_state{state="no_signal"} 0
mxl_scopes_updates_total{mode="luma"} 1234
mxl_scopes_update_rate_hz 25
mxl_scopes_analyse_seconds_bucket{mode="luma",le="0.001"} 10
mxl_scopes_analyse_seconds_bucket{mode="luma",le="+Inf"} 1234
mxl_scopes_luma_min_code 64
mxl_scopes_luma_max_code 940
mxl_scopes_luma_mean_code 502
mxl_scopes_luma_below_legal_ratio 0.0125
mxl_scopes_luma_above_legal_ratio 0
weird{note="a \"quoted\", {braced} \\ value"} NaN 1700000000000
"#;

#[test]
fn prometheus_text_is_read() {
    let samples = prom::parse(METRICS);
    assert_eq!(samples.len(), 14);
    assert_eq!(prom::state(&samples, "mxl_scopes_input_state", "state").as_deref(), Some("running"));
    assert_eq!(prom::gauge(&samples, "mxl_scopes_luma_mean_code"), Some(502.0));
    assert_eq!(prom::gauge(&samples, "mxl_scopes_update_rate_hz"), Some(25.0));
    let infinite = samples.iter().find(|sample| sample.label("le") == Some("+Inf")).unwrap();
    assert_eq!(infinite.value, 1234.0);
    let weird = samples.iter().find(|sample| sample.name == "weird").unwrap();
    assert_eq!(weird.label("note"), Some(r#"a "quoted", {braced} \ value"#));
    assert!(weird.value.is_nan());
    assert_eq!(prom::gauge(&samples, "weird"), None, "NaN is no reading");
    let information = samples.iter().find(|sample| sample.name == "mxl_scopes_info").unwrap();
    assert_eq!((information.label("version"), information.label("simd")), (Some("1.4.0"), Some("avx2")));
    assert!(prom::parse("garbage{x=\"1\" 2\n\nlonely\n").is_empty());
}

/// The mock scope's state: its route and its settings, and the IS-05 bodies it got.
struct MockScope {
    flow: String,
    enable: bool,
    mode: String,
    layout: String,
}

/// Starts a mock mxl-scopes; gives its base and the (method, path, body) it saw.
fn mock() -> (String, Arc<Mutex<Vec<(String, String, Value)>>>) {
    let server = tiny_http::Server::http("127.0.0.1:0").expect("bind");
    let port = server.server_addr().to_ip().expect("ip").port();
    let base = format!("http://127.0.0.1:{port}");
    let seen: Arc<Mutex<Vec<(String, String, Value)>>> = Arc::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        let mut scope_state = MockScope { flow: String::new(), enable: false, mode: "luma".into(), layout: "single".into() };
        for mut request in server.incoming_requests() {
            let method = request.method().as_str().to_string();
            let path = request.url().to_string();
            let mut text = String::new();
            let _ = request.as_reader().read_to_string(&mut text);
            let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            log.lock().unwrap().push((method.clone(), path.clone(), body.clone()));
            let (code, out) = match (method.as_str(), path.as_str()) {
                ("GET", "/metrics") => {
                    let response = tiny_http::Response::from_string(if scope_state.enable { METRICS } else { "mxl_scopes_input_state{state=\"not_routed\"} 1\n" });
                    let _ = request.respond(response);
                    continue;
                }
                ("GET", "/api/v1/info") => (200, json!({"name": "mxl-scopes", "receiver_id": "rx-1", "ports": {"web": port, "nmos": port}})),
                ("GET", "/api/v1/input") => (200, json!({"state": if scope_state.enable { "running" } else { "not_routed" },
                    "route": {"enable": scope_state.enable, "domain_id": "dom", "flow_id": scope_state.flow}, "label": "Cam 1", "width": 1920, "height": 1080,
                    "rate": "60000/1001", "interlaced": false})),
                ("GET", "/api/v1/scope") => (200, json!({"mode": scope_state.mode, "layout": scope_state.layout})),
                ("PATCH", "/api/v1/scope") => {
                    let ok = body.as_object().is_some_and(|object| object.keys().all(|key| key == "mode" || key == "layout"));
                    if ok {
                        if let Some(value) = body["mode"].as_str() {
                            scope_state.mode = value.into();
                        }
                        if let Some(value) = body["layout"].as_str() {
                            scope_state.layout = value.into();
                        }
                        (200, json!({"mode": scope_state.mode, "layout": scope_state.layout}))
                    } else {
                        (400, json!({"error": "unknown setting"}))
                    }
                }
                ("PATCH", "/x-nmos/connection/v1.2/single/receivers/rx-1/staged") => {
                    scope_state.enable = body["master_enable"].as_bool().unwrap_or(false);
                    scope_state.flow = body["transport_params"][0]["mxl_flow_id"].as_str().unwrap_or("").into();
                    (200, body.clone())
                }
                _ => (404, json!({"error": "not found"})),
            };
            let _ = request.respond(tiny_http::Response::from_string(out.to_string()).with_status_code(code));
        }
    });
    (base, seen)
}

#[test]
fn the_meter_reads_the_scope_metrics() {
    let (base, _) = mock();
    let reading = scopes::reading(&base).unwrap();
    assert_eq!(reading.state, "not_routed");
    assert_eq!(reading.mean, None, "no luma while not routed");
    scopes::route(&base, Some(("dom", "flow-1"))).unwrap();
    let reading = scopes::reading(&base).unwrap();
    assert_eq!(reading.state, "running");
    assert!((reading.mean.unwrap() - 50.0).abs() < 1e-9);
    assert_eq!((reading.minimum, reading.maximum), (Some(0.0), Some(100.0)));
    assert!((reading.below.unwrap() - 1.25).abs() < 1e-9);
    assert_eq!(reading.rate_hertz, Some(25.0));
}

#[test]
fn source_is_an_is05_route_on_the_scopes_own_receiver() {
    let (base, seen) = mock();
    scopes::route(&base, Some(("dom", "flow-1"))).unwrap();
    let (_, path, body) = seen.lock().unwrap().iter().find(|(method, _, _)| method == "PATCH").cloned().unwrap();
    assert_eq!(path, "/x-nmos/connection/v1.2/single/receivers/rx-1/staged");
    assert_eq!(body, json!({"sender_id": null, "master_enable": true, "activation": {"mode": "activate_immediate"},
        "transport_params": [{"mxl_domain_id": "dom", "mxl_flow_id": "flow-1"}]}));
    let input = scopes::input(&base).unwrap();
    assert_eq!(input, Input { state: "running".into(), flow_id: "flow-1".into(), label: "Cam 1".into(), format: "1080p59.94".into() });
    scopes::route(&base, None).unwrap();
    assert_eq!(scopes::input(&base).unwrap().flow_id, "", "unrouted");
}

#[test]
fn mode_and_split_are_set_on_the_scope() {
    let (base, _) = mock();
    scopes::set_scope(&base, &json!({"mode": "rgb-parade", "layout": "split"})).unwrap();
    assert_eq!(scopes::scope(&base).unwrap(), ("rgb-parade".into(), "split".into()));
    assert!(scopes::set_scope(&base, &json!({"bogus": 1})).unwrap_err().starts_with("HTTP 400"));
    assert!(scopes::reading("http://127.0.0.1:9").unwrap_err().starts_with("no answer"));
}

/// Gives a JSON (JavaScript Object Notation) object as a Map.
fn object_of(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap()
}

#[test]
fn settings_are_checked_before_anything_changes() {
    let mut measure = VideoMeasure { sources: vec![Source { flow_id: "cam1".into(), domain_id: "dom".into(), label: "CAM 1".into() }], ..VideoMeasure::default() };
    measure.meter.edits.feed(0.0, Some(10.0), 8.0);
    measure.meter.edits.feed(1.0, Some(90.0), 8.0);
    assert!(apply(&mut measure, &object_of(json!({"meter": {"sens": 20}, "scope": {"mode": "waveform"}}))).is_err());
    assert_eq!((measure.meter.sens, measure.meter.edits.count), (8.0, 1), "a refused POST changed nothing");
    assert!(apply(&mut measure, &object_of(json!({"meter": {"source": "unknown"}}))).is_err());
    assert!(apply(&mut measure, &object_of(json!({"scope": {"base": "8170"}}))).is_err());
    let actions = apply(&mut measure, &object_of(json!({"meter": {"sens": 99, "source": "cam1"}, "scope": {"mode": "vectorscope", "source": ""}}))).unwrap();
    assert_eq!(measure.meter.sens, crate::SENS.1);
    assert_eq!(measure.meter.edits.count, 0, "a new source starts the count again");
    assert_eq!(actions.meter_route, Some(Some(("dom".into(), "cam1".into()))));
    assert_eq!(actions.scope_route, Some(None));
    assert_eq!(actions.scope_set, Some(json!({"mode": "vectorscope"})));
    let actions = apply(&mut measure, &object_of(json!({"scope": {"source": "other", "domain": "d2", "layout": "split"}}))).unwrap();
    assert_eq!(actions.scope_route, Some(Some(("d2".into(), "other".into()))));
}

#[test]
fn only_video_flows_are_sources() {
    let scan = json!({
        "WBS": {"id": "dom-a", "flows": [
            {"flow_id": "aud", "label": "TONE", "format": "urn:x-nmos:format:audio"},
            {"flow_id": "cam1", "label": "CAM 1", "format": "urn:x-nmos:format:video", "_def_domain_id": "dom-a"},
        ]},
        "OTHER": {"id": "dom-b", "flows": [{"flow_id": "mv", "label": "", "media_type": "video/v210"}, {"flow_id": "cam1", "format": "urn:x-nmos:format:video"}]},
    });
    let sources = sources_from(&scan);
    assert_eq!(sources, [
        Source { flow_id: "cam1".into(), domain_id: "dom-a".into(), label: "CAM 1".into() },
        Source { flow_id: "mv".into(), domain_id: "dom-b".into(), label: "mv".into() },
    ]);
}

#[test]
fn the_reply_has_the_readouts() {
    let mut measure = VideoMeasure::default();
    measure.meter.reading.mean = Some(47.345);
    measure.meter.edits.feed(0.0, Some(10.0), 8.0);
    measure.meter.edits.feed(1.0, Some(60.0), 8.0);
    let reply = crate::status_of(&measure);
    assert_eq!(reply["meter"]["avg_luma"], json!(47.3));
    assert_eq!(reply["meter"]["edits"], 1);
    assert_eq!(reply["meter"]["low"], json!(10.0));
    assert_eq!(reply["scope"]["modes"][6], "vectorscope");
    assert_eq!(reply["meter"]["model"], "X775");
}

#[test]
fn the_format_is_read_from_both_rate_texts() {
    assert_eq!(scopes::format_of(1080, "50", false), "1080p50");
    assert_eq!(scopes::format_of(1080, "60000/1001", true), "1080i59.94");
    assert_eq!(scopes::format_of(1080, "", false), "1080");
    assert_eq!(scopes::format_of(0, "50", false), "");
}

#[test]
fn a_condition_alarms_after_its_hold_and_clears_after_its_return() {
    let mut latch = crate::probe::Latch::default();
    latch.step(Some(true), 0.0, 2.0, 1.0);
    latch.step(Some(true), 1.9, 2.0, 1.0);
    assert!(!latch.alarm, "not yet held");
    latch.step(Some(false), 1.95, 2.0, 1.0);
    latch.step(Some(true), 2.0, 2.0, 1.0);
    latch.step(Some(true), 3.9, 2.0, 1.0);
    assert!(!latch.alarm, "a break starts the hold again");
    latch.step(Some(true), 4.0, 2.0, 1.0);
    assert!(latch.alarm);
    latch.step(None, 9.0, 2.0, 1.0);
    assert!(latch.alarm, "a read that cannot tell keeps the alarm");
    latch.step(Some(false), 10.0, 2.0, 1.0);
    latch.step(Some(false), 10.9, 2.0, 1.0);
    assert!(latch.alarm);
    latch.step(Some(false), 11.0, 2.0, 1.0);
    assert!(!latch.alarm);
}

#[test]
fn black_freeze_and_loss_come_from_the_scope_and_the_multiviewer() {
    use crate::probe::{inputs, Evidence, Seen};
    let running = Evidence { online: true, state: "running", luma: Some(1.0), multiviewer: None };
    assert_eq!(inputs(&running, 3.0), [Some(true), None, Some(false)]);
    let still = Evidence { luma: Some(40.0), multiviewer: Some(Seen { freeze: true, no_signal: false }), ..running };
    assert_eq!(inputs(&still, 3.0), [Some(false), Some(true), Some(false)]);
    let stopped = Evidence { state: "no_signal", ..running };
    assert_eq!(inputs(&stopped, 3.0), [Some(false), None, Some(true)]);
    let blind = Evidence { online: false, ..running };
    assert_eq!(inputs(&blind, 3.0), [None, None, None]);
    let blind_but_seen = Evidence { multiviewer: Some(Seen { freeze: false, no_signal: true }), ..blind };
    assert_eq!(inputs(&blind_but_seen, 3.0), [None, Some(false), Some(true)]);
}

/// The whole probe: a black picture, the list with an audio alarm, a scope that stops answering, a new source.
#[test]
fn the_probe_raises_and_lists_the_alarms() {
    let mut measure = VideoMeasure::default();
    measure.meter.online = true;
    measure.meter.reading.state = "running".into();
    measure.meter.reading.mean = Some(0.0);
    measure.meter.input = Input { state: "running".into(), flow_id: "cam1".into(), label: "CAM 1".into(), format: String::new() };
    crate::step_probe(&mut measure, 0.0);
    crate::step_probe(&mut measure, 2.0);
    measure.probe.audio = crate::probe::audio_alarms(&json!({"detectors": [
        {"n": 1, "label": "PGM", "dead_air": true, "clip": false},
        {"n": 2, "label": "", "flow_label": "MIC 2", "phase": true},
    ]}));
    let reply = crate::status_of(&measure);
    assert_eq!(reply["probe"]["black"]["alarm"], true);
    assert_eq!(reply["probe"]["loss"]["alarm"], false);
    assert_eq!(reply["probe"]["alarm_count"], 3);
    assert_eq!(reply["probe"]["alarm_list"], "CAM 1 BLACK, PGM DEAD AIR, MIC 2 PHASE");
    assert_eq!(reply["probe"]["alarms"][0], json!({"medium": "video", "source": "CAM 1", "condition": "black"}));
    measure.meter.online = false;
    measure.meter.input = Input::default();
    crate::step_probe(&mut measure, 20.0);
    assert!(measure.probe.latches[0].alarm, "a scope that stops answering clears nothing");
    measure.meter.online = true;
    measure.meter.input.flow_id = "cam2".into();
    crate::step_probe(&mut measure, 21.0);
    assert!(!measure.probe.latches[0].alarm, "a new source starts again");
    measure.meter.reading.state = "not_routed".into();
    crate::step_probe(&mut measure, 22.0);
    assert_eq!(measure.probe.flow_id, "");
}

#[test]
fn the_multiviewer_is_read_for_the_probed_flow() {
    use crate::probe::{multiviewer_seen, Seen};
    let reply = json!({"ok": true, "tiles": [
        {"input": 1, "video": {"flow_id": "cam1"}, "alarms": ["black", "freeze"]},
        {"input": 2, "video": null, "alarms": []},
    ]});
    assert_eq!(multiviewer_seen(&reply, "cam1"), Some(Seen { freeze: true, no_signal: false }));
    assert_eq!(multiviewer_seen(&reply, "cam2"), None, "no input carries it");
    assert_eq!(multiviewer_seen(&json!({"ok": false}), "cam1"), None);
}

#[test]
fn the_probe_knobs_are_checked_and_kept_in_range() {
    let mut measure = VideoMeasure::default();
    assert!(apply(&mut measure, &object_of(json!({"probe": {"black_percent": "low"}}))).is_err());
    apply(&mut measure, &object_of(json!({"probe": {"black_percent": 99, "loss_hold_seconds": 5, "return_seconds": -1}}))).unwrap();
    assert_eq!((measure.probe.settings.black_percent, measure.probe.settings.hold_seconds[2], measure.probe.settings.return_seconds), (20.0, 5.0, 0.0));
    assert_eq!(crate::probe_json(&measure.probe.settings)["loss_hold_seconds"], 5.0);
}
