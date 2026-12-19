// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the VIDEO MEASURE bucket: the Prometheus reader on a real-shaped exposition, and a mock mxl-scopes
//! (tiny_http on a free port; its NMOS Connection API on the same port, as its /api/v1/info says) for the metrics,
//! the mode, the layout and the IS-05 route.
//!
//! Why: the scope is a C++ container; the bucket's contract with it is its HTTP API (SPECIFICATION §9–10).

use crate::scopes::{self, Input};
use crate::{apply, prom, sources_from, Source, Vm};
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
    let s = prom::parse(METRICS);
    assert_eq!(s.len(), 14);
    assert_eq!(prom::state(&s, "mxl_scopes_input_state", "state").as_deref(), Some("running"));
    assert_eq!(prom::gauge(&s, "mxl_scopes_luma_mean_code"), Some(502.0));
    assert_eq!(prom::gauge(&s, "mxl_scopes_update_rate_hz"), Some(25.0));
    let inf = s.iter().find(|x| x.label("le") == Some("+Inf")).unwrap();
    assert_eq!(inf.value, 1234.0);
    let w = s.iter().find(|x| x.name == "weird").unwrap();
    assert_eq!(w.label("note"), Some(r#"a "quoted", {braced} \ value"#));
    assert!(w.value.is_nan());
    assert_eq!(prom::gauge(&s, "weird"), None, "NaN is no reading");
    let info = s.iter().find(|x| x.name == "mxl_scopes_info").unwrap();
    assert_eq!((info.label("version"), info.label("simd")), (Some("1.4.0"), Some("avx2")));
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
        let mut m = MockScope { flow: String::new(), enable: false, mode: "luma".into(), layout: "single".into() };
        for mut rq in server.incoming_requests() {
            let method = rq.method().as_str().to_string();
            let path = rq.url().to_string();
            let mut text = String::new();
            let _ = rq.as_reader().read_to_string(&mut text);
            let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            log.lock().unwrap().push((method.clone(), path.clone(), body.clone()));
            let (code, out) = match (method.as_str(), path.as_str()) {
                ("GET", "/metrics") => {
                    let r = tiny_http::Response::from_string(if m.enable { METRICS } else { "mxl_scopes_input_state{state=\"not_routed\"} 1\n" });
                    let _ = rq.respond(r);
                    continue;
                }
                ("GET", "/api/v1/info") => (200, json!({"name": "mxl-scopes", "receiver_id": "rx-1", "ports": {"web": port, "nmos": port}})),
                ("GET", "/api/v1/input") => (200, json!({"state": if m.enable { "running" } else { "not_routed" },
                    "route": {"enable": m.enable, "domain_id": "dom", "flow_id": m.flow}, "label": "Cam 1", "width": 1920, "height": 1080,
                    "rate": "60000/1001", "interlaced": false})),
                ("GET", "/api/v1/scope") => (200, json!({"mode": m.mode, "layout": m.layout})),
                ("PATCH", "/api/v1/scope") => {
                    let ok = body.as_object().is_some_and(|o| o.keys().all(|k| k == "mode" || k == "layout"));
                    if ok {
                        if let Some(x) = body["mode"].as_str() {
                            m.mode = x.into();
                        }
                        if let Some(x) = body["layout"].as_str() {
                            m.layout = x.into();
                        }
                        (200, json!({"mode": m.mode, "layout": m.layout}))
                    } else {
                        (400, json!({"error": "unknown setting"}))
                    }
                }
                ("PATCH", "/x-nmos/connection/v1.2/single/receivers/rx-1/staged") => {
                    m.enable = body["master_enable"].as_bool().unwrap_or(false);
                    m.flow = body["transport_params"][0]["mxl_flow_id"].as_str().unwrap_or("").into();
                    (200, body.clone())
                }
                _ => (404, json!({"error": "not found"})),
            };
            let _ = rq.respond(tiny_http::Response::from_string(out.to_string()).with_status_code(code));
        }
    });
    (base, seen)
}

#[test]
fn the_meter_reads_the_scope_metrics() {
    let (base, _) = mock();
    let r = scopes::reading(&base).unwrap();
    assert_eq!(r.state, "not_routed");
    assert_eq!(r.mean, None, "no luma while not routed");
    scopes::route(&base, Some(("dom", "flow-1"))).unwrap();
    let r = scopes::reading(&base).unwrap();
    assert_eq!(r.state, "running");
    assert!((r.mean.unwrap() - 50.0).abs() < 1e-9);
    assert_eq!((r.min, r.max), (Some(0.0), Some(100.0)));
    assert!((r.below.unwrap() - 1.25).abs() < 1e-9);
    assert_eq!(r.rate_hz, Some(25.0));
}

#[test]
fn source_is_an_is05_route_on_the_scopes_own_receiver() {
    let (base, seen) = mock();
    scopes::route(&base, Some(("dom", "flow-1"))).unwrap();
    let (_, path, body) = seen.lock().unwrap().iter().find(|(m, _, _)| m == "PATCH").cloned().unwrap();
    assert_eq!(path, "/x-nmos/connection/v1.2/single/receivers/rx-1/staged");
    assert_eq!(body, json!({"sender_id": null, "master_enable": true, "activation": {"mode": "activate_immediate"},
        "transport_params": [{"mxl_domain_id": "dom", "mxl_flow_id": "flow-1"}]}));
    let i = scopes::input(&base).unwrap();
    assert_eq!(i, Input { state: "running".into(), flow_id: "flow-1".into(), label: "Cam 1".into(), format: "1080p59.94".into() });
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

/// Gives a JSON object as a Map.
fn obj(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap()
}

#[test]
fn settings_are_checked_before_anything_changes() {
    let mut v = Vm { sources: vec![Source { flow_id: "cam1".into(), domain_id: "dom".into(), label: "CAM 1".into() }], ..Vm::default() };
    v.meter.edits.feed(0.0, Some(10.0), 8.0);
    v.meter.edits.feed(1.0, Some(90.0), 8.0);
    assert!(apply(&mut v, &obj(json!({"meter": {"sens": 20}, "scope": {"mode": "waveform"}}))).is_err());
    assert_eq!((v.meter.sens, v.meter.edits.count), (8.0, 1), "a refused POST changed nothing");
    assert!(apply(&mut v, &obj(json!({"meter": {"source": "unknown"}}))).is_err());
    assert!(apply(&mut v, &obj(json!({"scope": {"base": "8170"}}))).is_err());
    let a = apply(&mut v, &obj(json!({"meter": {"sens": 99, "source": "cam1"}, "scope": {"mode": "vectorscope", "source": ""}}))).unwrap();
    assert_eq!(v.meter.sens, crate::SENS.1);
    assert_eq!(v.meter.edits.count, 0, "a new source starts the count again");
    assert_eq!(a.meter_route, Some(Some(("dom".into(), "cam1".into()))));
    assert_eq!(a.scope_route, Some(None));
    assert_eq!(a.scope_set, Some(json!({"mode": "vectorscope"})));
    let a = apply(&mut v, &obj(json!({"scope": {"source": "other", "domain": "d2", "layout": "split"}}))).unwrap();
    assert_eq!(a.scope_route, Some(Some(("d2".into(), "other".into()))));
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
    let s = sources_from(&scan);
    assert_eq!(s, [
        Source { flow_id: "cam1".into(), domain_id: "dom-a".into(), label: "CAM 1".into() },
        Source { flow_id: "mv".into(), domain_id: "dom-b".into(), label: "mv".into() },
    ]);
}

#[test]
fn the_reply_has_the_readouts() {
    let mut v = Vm::default();
    v.meter.reading.mean = Some(47.345);
    v.meter.edits.feed(0.0, Some(10.0), 8.0);
    v.meter.edits.feed(1.0, Some(60.0), 8.0);
    let s = crate::status_of(&v);
    assert_eq!(s["meter"]["avg_luma"], json!(47.3));
    assert_eq!(s["meter"]["edits"], 1);
    assert_eq!(s["meter"]["low"], json!(10.0));
    assert_eq!(s["scope"]["modes"][6], "vectorscope");
    assert_eq!(s["meter"]["model"], "X775");
}
