// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the VIDEO ROUTER against mock HTTP (HyperText Transfer Protocol) servers on 127.0.0.1 (an IS-05 Connection API (Application Programming Interface) and a fabrics
//! agent). Nothing here talks to a real node or to the live Tap.

use super::*;
use std::sync::Arc;

/// One request a mock saw: (method, path, body).
type Seen = Arc<Mutex<Vec<(String, String, String)>>>;
/// A mock's answer to (method, path, body): (status, body).
type Answer = Box<dyn Fn(&str, &str, &str) -> (u16, String) + Send>;

/// Starts a mock HTTP server on a free port. Gives its base URL (Uniform Resource Locator) and what it saw. Why: every network test uses one.
fn mock(answer: Answer) -> (String, Seen) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.server_addr().to_ip().unwrap());
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let path = request.url().split('?').next().unwrap_or("").to_string();
            let method = request.method().as_str().to_string();
            let (code, text) = answer(&method, &path, &body);
            log.lock().unwrap().push((method, path, body));
            let header = tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap();
            let _ = request.respond(tiny_http::Response::from_string(text).with_status_code(code).with_header(header));
        }
    });
    (url, seen)
}

/// The tests change the one shared state: one at a time.
fn serial() -> MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Puts a facility into the state: a monitor wall device (video + audio receivers) and a domain of two flows.
fn facility(connection: &str) {
    let mut state = lock();
    let receiver_of = |id: &str, label: &str, kind: &str| Destination { id: id.into(), label: label.into(), room: "CONTROL ROOM".into(), device: "dev".into(), kind: kind.into(), connection: connection.into() };
    state.destinations = vec![receiver_of("rv", "MON 1 Video", "video"), receiver_of("ra", "MON 1 Audio", "audio"), receiver_of("rx", "Spare", "data")];
    let flow_of = |id: &str, label: &str, media_type: &str| Source { flow_id: id.into(), domain_id: "dom".into(), label: label.into(), media_type: media_type.into() };
    state.sources = vec![flow_of("fv", "CAM 1 Video", "video/v210"), flow_of("fa", "CAM 1 Audio", "audio/float32")];
    state.read_at = Some(Instant::now()); // as a face that looks: no read before a take
    state.routed.clear();
    state.salvos = vec![None; SALVOS];
}

/// TAKE with FOLLOW: one PATCH for the video, one for its audio twin, both BCP-007-03 bodies, activated now.
#[test]
fn take_routes_video_and_audio_follow() {
    let _serial = serial();
    let (url, seen) = mock(Box::new(|_, _, _| (200, "{}".into())));
    facility(&format!("{url}/x-nmos/connection/v1.1/"));
    let taken = take("rv", "fv", true).unwrap();
    assert_eq!(taken["audio"]["flow_id"], "fa", "{taken}");
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].0, "PATCH");
    assert_eq!(seen[0].1, "/x-nmos/connection/v1.1/single/receivers/rv/staged");
    assert_eq!(seen[1].1, "/x-nmos/connection/v1.1/single/receivers/ra/staged");
    let patch_body: Value = serde_json::from_str(&seen[0].2).unwrap();
    assert_eq!(patch_body["transport_params"][0]["mxl_flow_id"], "fv");
    assert_eq!(patch_body["transport_params"][0]["mxl_domain_id"], "dom");
    assert_eq!(patch_body["activation"]["mode"], "activate_immediate");
    assert_eq!(lock().routed.get("ra").map(|route| route.1.clone()).as_deref(), Some("fa"));
}

/// TAKE through POST with the presets; the refusals: no presets, an audio source, a non-video receiver, a node error.
#[test]
fn post_take_presets_and_refusals() {
    let _serial = serial();
    let (url, seen) = mock(Box::new(|_, path, _| if path.contains("/rz/") { (400, r#"{"code":400,"error":"bad"}"#.into()) } else { (200, "{}".into()) }));
    facility(&format!("{url}/x-nmos/connection/v1.1"));
    let object_of = |value: Value| value.as_object().unwrap().clone();
    post(&object_of(json!({"dest": "", "source": ""}))).unwrap();
    assert!(post(&object_of(json!({"take": true}))).is_err());
    let answer = post(&object_of(json!({"dest": "rv", "source": "mxl:fv", "follow": false, "take": true}))).unwrap();
    assert_eq!(answer["result"]["video"]["rx"], "rv");
    assert!(answer["result"]["audio"].is_null());
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert!(take("rv", "fa", false).unwrap_err().contains("VIDEO"));
    assert!(take("ra", "fv", false).unwrap_err().contains("NOT A VIDEO"));
    assert!(take("nope", "fv", false).is_err());
    let spare = Destination { id: "rz".into(), kind: "video".into(), connection: format!("{url}/c"), ..Default::default() };
    lock().destinations.push(spare);
    assert!(take("rz", "fv", false).unwrap_err().contains("HTTP 400"));
    let answer = post(&object_of(json!({"schedule_s": 99, "follow": true}))).unwrap();
    assert_eq!(answer["schedule_s"], 60.0);
    assert!(post(&object_of(json!({"follow": "yes"}))).is_err());
}

/// STORE keeps the routed receivers; FIRE stages each for one TAI (International Atomic Time) time, and a node that refuses the schedule gets
/// the route at once.
#[test]
fn salvo_store_and_fire_on_one_tai_time() {
    let _serial = serial();
    let (url, seen) = mock(Box::new(|method, path, body| {
        if method == "GET" && path.ends_with("/rv/active") {
            return (200, r#"{"master_enable": true, "transport_params": [{"mxl_domain_id": "dom", "mxl_flow_id": "fv"}]}"#.into());
        }
        if method == "GET" && path.ends_with("/ra/active") {
            return (200, r#"{"master_enable": true, "transport_params": [{"mxl_domain_id": "dom", "mxl_flow_id": "fa"}]}"#.into());
        }
        if method == "GET" {
            return (200, r#"{"master_enable": false, "transport_params": [{}]}"#.into());
        }
        if path.ends_with("/ra/staged") && body.contains("scheduled") {
            return (501, r#"{"code":501,"error":"only activate_immediate"}"#.into());
        }
        (200, "{}".into())
    }));
    facility(&format!("{url}/x-nmos/connection/v1.1"));
    let object_of = |value: Value| value.as_object().unwrap().clone();
    let answer = post(&object_of(json!({"store": 3, "name": "wide"}))).unwrap();
    assert_eq!(answer["result"]["stored"], 2, "{answer}");
    assert_eq!(answer["salvos"][2]["name"], "WIDE");
    assert_eq!(answer["salvos"][2]["takes"], 2);
    assert!(post(&object_of(json!({"fire": 4}))).unwrap_err().contains("EMPTY"));
    assert!(post(&object_of(json!({"fire": 9}))).is_err());
    seen.lock().unwrap().clear();
    post(&object_of(json!({"schedule_s": 5}))).unwrap();
    let before = is05::Tai::now();
    let answer = post(&object_of(json!({"fire": 3}))).unwrap();
    assert_eq!(answer["result"]["sent"], 1, "{answer}");
    assert_eq!(answer["result"]["immediate"], 1);
    let seen = seen.lock().unwrap().clone();
    let bodies: Vec<Value> = seen.iter().filter(|request| request.0 == "PATCH").map(|request| serde_json::from_str(&request.2).unwrap()).collect();
    assert_eq!(bodies.len(), 3, "rv scheduled, ra scheduled (refused), ra now");
    let times: Vec<&str> = bodies.iter().filter_map(|patch_body| patch_body["activation"]["requested_time"].as_str()).collect();
    assert_eq!(times.len(), 2);
    assert_eq!(times[0], times[1], "one TAI time for the whole salvo");
    let seconds: u64 = times[0].split(':').next().unwrap().parse().unwrap();
    assert!(seconds >= before.seconds + 4 && seconds <= before.seconds + 6, "{seconds} vs {}", before.seconds);
    assert_eq!(answer["pending"]["salvo"], 3);
    let answer = post(&object_of(json!({"clear": 3}))).unwrap();
    assert!(answer["salvos"][2].is_null());
}

/// The agent's peers: LINK, the largest LAG, the mirror mode of each agent; MIRROR LAZY sends on-demand to the peer.
#[test]
fn fabric_rows_and_mirror_mode() {
    let _serial = serial();
    let base = Arc::new(Mutex::new(String::new()));
    let base_of_mock = base.clone();
    let (url, seen) = mock(Box::new(move |method, path, _| {
        let me = base_of_mock.lock().unwrap().clone();
        match (method, path) {
            ("GET", "/api/v1/info") => (200, r#"{"host_id": "node-a"}"#.into()),
            ("GET", "/api/v1/peers") => (200, format!(r#"[{{"host_id": "node-b", "control_url": "{me}/b/api/v1", "up": true, "link_up": false, "link_error": "carrier down"}}, {{"host_id": "node-c", "control_url": "", "up": false, "link_up": false}}]"#)),
            ("GET", "/api/v1/replications") => (200, r#"[{"peer": "node-b", "lag_ms": 3.5}, {"peer": "node-b", "lag_ms": 12.25}, {"peer": "node-c", "lag_ms": 1.0}]"#.into()),
            ("GET", "/api/v1/config") => (200, r#"{"config": {"MIRROR_MODE": "eager"}}"#.into()),
            ("GET", "/b/api/v1/config") => (200, r#"{"config": {"MIRROR_MODE": "on-demand"}}"#.into()),
            ("PUT", _) => (200, r#"{"restart_required": false}"#.into()),
            _ => (404, "{}".into()),
        }
    }));
    *base.lock().unwrap() = url.clone();
    let report = fabric::read(&url);
    assert_eq!(report["ok"], true, "{report}");
    let rows = report["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["host_id"], "node-a");
    assert_eq!(rows[0]["me"], true);
    assert_eq!(rows[0]["mode"], "eager");
    assert_eq!(rows[0]["lag_ms"], 12.25);
    assert_eq!(rows[1]["mode"], "lazy");
    assert_eq!(rows[1]["link_up"], false);
    assert_eq!(rows[1]["link_error"], "carrier down");
    assert_eq!(rows[1]["lag_ms"], 12.25);
    assert_eq!(rows[2]["lag_ms"], 1.0);
    assert_eq!(rows[2]["mode"], "");
    {
        let mut state = lock();
        state.agent = url.clone();
        state.fabric = report;
    }
    let object_of = |value: Value| value.as_object().unwrap().clone();
    fabric_post(&object_of(json!({"mode": "lazy", "host_id": "node-b"}))).unwrap();
    let put = seen.lock().unwrap().iter().find(|request| request.0 == "PUT").cloned().unwrap();
    assert_eq!(put.1, "/b/api/v1/config");
    assert_eq!(serde_json::from_str::<Value>(&put.2).unwrap()["MIRROR_MODE"], "on-demand");
    assert!(fabric_post(&object_of(json!({"mode": "lazy", "host_id": "node-c"}))).is_err(), "no control URL");
    assert!(fabric_post(&object_of(json!({"mode": "lazy", "host_id": "node-z"}))).is_err());
    let answer = fabric_post(&object_of(json!({"agent": "10.9.8.7"}))).unwrap();
    assert_eq!(answer["agent"], "http://10.9.8.7:8095");
    assert_eq!(fabric::read("")["ok"], false);
}

/// The reply offers video sources only, with their audio twins, and the destinations with what they take.
#[test]
fn reply_offers_video_only() {
    let _serial = serial();
    facility("http://127.0.0.1:9/x");
    lock().routed.insert("rv".into(), ("dom".into(), "fv".into()));
    let answer = status();
    let sources = answer["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0]["twin"], "fa");
    let rv = answer["dests"].as_array().unwrap().iter().find(|entry| entry["id"] == "rv").unwrap();
    assert_eq!(rv["routed"]["label"], "CAM 1 Video");
    assert_eq!(rv["twin"], "ra");
    assert_eq!(answer["salvos"].as_array().unwrap().len(), SALVOS);
}

#[test]
fn the_format_of_a_gone_receiver_is_forgotten() {
    let mut formats: HashMap<String, String> = ["a", "b"].map(|id| (id.to_string(), "video".to_string())).into();
    keep_listed(&mut formats, &[json!({"id": "b"}), json!({"id": "c"})]);
    assert_eq!(formats.keys().collect::<Vec<_>>(), ["b"]);
}

#[test]
fn an_agent_with_very_many_peers_is_read_in_part() {
    let peers: Vec<Value> = (0..500).map(|number| json!({"host_id": format!("node-{number}"), "up": true, "link_up": true})).collect();
    let (url, _) = mock(Box::new(move |_, path, _| match path {
        "/api/v1/info" => (200, r#"{"host_id": "me"}"#.into()),
        "/api/v1/peers" => (200, json!(peers).to_string()),
        "/api/v1/replications" => (200, "[]".into()),
        _ => (404, "{}".into()),
    }));
    let report = fabric::read(&url);
    assert_eq!(report["rows"].as_array().unwrap().len(), 65, "this host and 64 peers: {report}");
}
