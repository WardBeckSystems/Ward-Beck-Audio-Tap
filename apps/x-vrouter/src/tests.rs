// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the VIDEO ROUTER against mock HTTP servers on 127.0.0.1 (an IS-05 Connection API and a fabrics
//! agent). Nothing here talks to a real node or to the live Tap.

use super::*;
use std::sync::Arc;

/// One request a mock saw: (method, path, body).
type Seen = Arc<Mutex<Vec<(String, String, String)>>>;
/// A mock's answer to (method, path, body): (status, body).
type Answer = Box<dyn Fn(&str, &str, &str) -> (u16, String) + Send>;

/// Starts a mock HTTP server on a free port. Gives its base URL and what it saw. Why: every network test uses one.
fn mock(answer: Answer) -> (String, Seen) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.server_addr().to_ip().unwrap());
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for mut rq in server.incoming_requests() {
            let mut body = String::new();
            let _ = rq.as_reader().read_to_string(&mut body);
            let path = rq.url().split('?').next().unwrap_or("").to_string();
            let method = rq.method().as_str().to_string();
            let (code, text) = answer(&method, &path, &body);
            log.lock().unwrap().push((method, path, body));
            let h = tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap();
            let _ = rq.respond(tiny_http::Response::from_string(text).with_status_code(code).with_header(h));
        }
    });
    (url, seen)
}

/// The tests change the one shared state: one at a time.
fn serial() -> MutexGuard<'static, ()> {
    static T: Mutex<()> = Mutex::new(());
    T.lock().unwrap_or_else(|e| e.into_inner())
}

/// Puts a facility into the state: a monitor wall device (video + audio receivers) and a domain of two flows.
fn facility(conn: &str) {
    let mut s = lock();
    let d = |id: &str, label: &str, kind: &str| Dest { id: id.into(), label: label.into(), room: "CONTROL ROOM".into(), device: "dev".into(), kind: kind.into(), conn: conn.into() };
    s.dests = vec![d("rv", "MON 1 Video", "video"), d("ra", "MON 1 Audio", "audio"), d("rx", "Spare", "data")];
    let f = |id: &str, label: &str, mt: &str| Source { flow_id: id.into(), domain_id: "dom".into(), label: label.into(), media_type: mt.into() };
    s.sources = vec![f("fv", "CAM 1 Video", "video/v210"), f("fa", "CAM 1 Audio", "audio/float32")];
    s.routed.clear();
    s.salvos = vec![None; SALVOS];
}

/// TAKE with FOLLOW: one PATCH for the video, one for its audio twin, both BCP-007-03 bodies, activated now.
#[test]
fn take_routes_video_and_audio_follow() {
    let _t = serial();
    let (url, seen) = mock(Box::new(|_, _, _| (200, "{}".into())));
    facility(&format!("{url}/x-nmos/connection/v1.1/"));
    let r = take("rv", "fv", true).unwrap();
    assert_eq!(r["audio"]["flow_id"], "fa", "{r}");
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].0, "PATCH");
    assert_eq!(seen[0].1, "/x-nmos/connection/v1.1/single/receivers/rv/staged");
    assert_eq!(seen[1].1, "/x-nmos/connection/v1.1/single/receivers/ra/staged");
    let b: Value = serde_json::from_str(&seen[0].2).unwrap();
    assert_eq!(b["transport_params"][0]["mxl_flow_id"], "fv");
    assert_eq!(b["transport_params"][0]["mxl_domain_id"], "dom");
    assert_eq!(b["activation"]["mode"], "activate_immediate");
    assert_eq!(lock().routed.get("ra").map(|x| x.1.clone()).as_deref(), Some("fa"));
}

/// TAKE through POST with the presets; the refusals: no presets, an audio source, a non-video receiver, a node error.
#[test]
fn post_take_presets_and_refusals() {
    let _t = serial();
    let (url, seen) = mock(Box::new(|_, p, _| if p.contains("/rz/") { (400, r#"{"code":400,"error":"bad"}"#.into()) } else { (200, "{}".into()) }));
    facility(&format!("{url}/x-nmos/connection/v1.1"));
    let o = |v: Value| v.as_object().unwrap().clone();
    post(&o(json!({"dest": "", "source": ""}))).unwrap();
    assert!(post(&o(json!({"take": true}))).is_err());
    let r = post(&o(json!({"dest": "rv", "source": "mxl:fv", "follow": false, "take": true}))).unwrap();
    assert_eq!(r["result"]["video"]["rx"], "rv");
    assert!(r["result"]["audio"].is_null());
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert!(take("rv", "fa", false).unwrap_err().contains("VIDEO"));
    assert!(take("ra", "fv", false).unwrap_err().contains("NOT A VIDEO"));
    assert!(take("nope", "fv", false).is_err());
    let rx = Dest { id: "rz".into(), kind: "video".into(), conn: format!("{url}/c"), ..Default::default() };
    lock().dests.push(rx);
    assert!(take("rz", "fv", false).unwrap_err().contains("HTTP 400"));
    let r = post(&o(json!({"schedule_s": 99, "follow": true}))).unwrap();
    assert_eq!(r["schedule_s"], 60.0);
    assert!(post(&o(json!({"follow": "yes"}))).is_err());
}

/// STORE keeps the routed receivers; FIRE stages each for one TAI time, and a node that refuses the schedule gets
/// the route at once.
#[test]
fn salvo_store_and_fire_on_one_tai_time() {
    let _t = serial();
    let (url, seen) = mock(Box::new(|m, p, b| {
        if m == "GET" && p.ends_with("/rv/active") {
            return (200, r#"{"master_enable": true, "transport_params": [{"mxl_domain_id": "dom", "mxl_flow_id": "fv"}]}"#.into());
        }
        if m == "GET" && p.ends_with("/ra/active") {
            return (200, r#"{"master_enable": true, "transport_params": [{"mxl_domain_id": "dom", "mxl_flow_id": "fa"}]}"#.into());
        }
        if m == "GET" {
            return (200, r#"{"master_enable": false, "transport_params": [{}]}"#.into());
        }
        if p.ends_with("/ra/staged") && b.contains("scheduled") {
            return (501, r#"{"code":501,"error":"only activate_immediate"}"#.into());
        }
        (200, "{}".into())
    }));
    facility(&format!("{url}/x-nmos/connection/v1.1"));
    let o = |v: Value| v.as_object().unwrap().clone();
    let r = post(&o(json!({"store": 3, "name": "wide"}))).unwrap();
    assert_eq!(r["result"]["stored"], 2, "{r}");
    assert_eq!(r["salvos"][2]["name"], "WIDE");
    assert_eq!(r["salvos"][2]["takes"], 2);
    assert!(post(&o(json!({"fire": 4}))).unwrap_err().contains("EMPTY"));
    assert!(post(&o(json!({"fire": 9}))).is_err());
    seen.lock().unwrap().clear();
    post(&o(json!({"schedule_s": 5}))).unwrap();
    let before = is05::Tai::now();
    let r = post(&o(json!({"fire": 3}))).unwrap();
    assert_eq!(r["result"]["sent"], 1, "{r}");
    assert_eq!(r["result"]["immediate"], 1);
    let seen = seen.lock().unwrap().clone();
    let bodies: Vec<Value> = seen.iter().filter(|x| x.0 == "PATCH").map(|x| serde_json::from_str(&x.2).unwrap()).collect();
    assert_eq!(bodies.len(), 3, "rv scheduled, ra scheduled (refused), ra now");
    let times: Vec<&str> = bodies.iter().filter_map(|b| b["activation"]["requested_time"].as_str()).collect();
    assert_eq!(times.len(), 2);
    assert_eq!(times[0], times[1], "one TAI time for the whole salvo");
    let secs: u64 = times[0].split(':').next().unwrap().parse().unwrap();
    assert!(secs >= before.seconds + 4 && secs <= before.seconds + 6, "{secs} vs {}", before.seconds);
    assert_eq!(r["pending"]["salvo"], 3);
    let r = post(&o(json!({"clear": 3}))).unwrap();
    assert!(r["salvos"][2].is_null());
}

/// The agent's peers: LINK, the largest LAG, the mirror mode of each agent; MIRROR LAZY sends on-demand to the peer.
#[test]
fn fabric_rows_and_mirror_mode() {
    let _t = serial();
    let base = Arc::new(Mutex::new(String::new()));
    let b2 = base.clone();
    let (url, seen) = mock(Box::new(move |m, p, _| {
        let me = b2.lock().unwrap().clone();
        match (m, p) {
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
    let f = fabric::read(&url);
    assert_eq!(f["ok"], true, "{f}");
    let rows = f["rows"].as_array().unwrap();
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
        let mut s = lock();
        s.agent = url.clone();
        s.fabric = f;
    }
    let o = |v: Value| v.as_object().unwrap().clone();
    fabric_post(&o(json!({"mode": "lazy", "host_id": "node-b"}))).unwrap();
    let put = seen.lock().unwrap().iter().find(|x| x.0 == "PUT").cloned().unwrap();
    assert_eq!(put.1, "/b/api/v1/config");
    assert_eq!(serde_json::from_str::<Value>(&put.2).unwrap()["MIRROR_MODE"], "on-demand");
    assert!(fabric_post(&o(json!({"mode": "lazy", "host_id": "node-c"}))).is_err(), "no control URL");
    assert!(fabric_post(&o(json!({"mode": "lazy", "host_id": "node-z"}))).is_err());
    let r = fabric_post(&o(json!({"agent": "10.9.8.7"}))).unwrap();
    assert_eq!(r["agent"], "http://10.9.8.7:8095");
    assert_eq!(fabric::read("")["ok"], false);
}

/// The reply offers video sources only, with their audio twins, and the destinations with what they take.
#[test]
fn reply_offers_video_only() {
    let _t = serial();
    facility("http://127.0.0.1:9/x");
    lock().routed.insert("rv".into(), ("dom".into(), "fv".into()));
    let r = status();
    let srcs = r["sources"].as_array().unwrap();
    assert_eq!(srcs.len(), 1);
    assert_eq!(srcs[0]["twin"], "fa");
    let rv = r["dests"].as_array().unwrap().iter().find(|d| d["id"] == "rv").unwrap();
    assert_eq!(rv["routed"]["label"], "CAM 1 Video");
    assert_eq!(rv["twin"], "ra");
    assert_eq!(r["salvos"].as_array().unwrap().len(), SALVOS);
}
