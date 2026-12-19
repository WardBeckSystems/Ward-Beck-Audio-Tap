// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the MULTIVIEWER bucket against a mock mxl-multiviewer (its HTTP API and its NMOS Connection API) on
//! 127.0.0.1. Nothing here talks to a real multiviewer, a real node or the live Tap.

use super::*;
use std::sync::Arc;

/// One request the mock saw: (method, path, body).
type Seen = Arc<Mutex<Vec<(String, String, String)>>>;

/// The tests change the one shared state: one at a time.
fn serial() -> MutexGuard<'static, ()> {
    static T: Mutex<()> = Mutex::new(());
    T.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts a mock multiviewer: 4 inputs, one head on "2x2", a book with 2x2 and 1, TSL on 8910. PUT changes its book,
/// its head and its settings. Gives its URL and what it saw.
fn mock_mv() -> (String, Seen) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.server_addr().to_ip().unwrap());
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        let tile = |n: u32, x: f64, y: f64| json!({"id": format!("t{n}"), "content": "input", "input": n, "rect": {"x": x, "y": y, "w": 0.5, "h": 0.5}, "audio_bars": true});
        let mut book = json!({"active": "2x2", "layouts": [
            {"version": 1, "name": "2x2", "tiles": [tile(1, 0.0, 0.0), tile(2, 0.5, 0.0), tile(3, 0.0, 0.5), tile(4, 0.5, 0.5)]},
            {"version": 1, "name": "1", "tiles": [tile(1, 0.0, 0.0)]},
        ]});
        let mut head = "2x2".to_string();
        let mut cfg = json!({"TSL_ENABLE": "true", "TSL_UDP_PORT": "8910", "TSL_TCP_PORT": "8911"});
        for mut rq in server.incoming_requests() {
            let mut body = String::new();
            let _ = rq.as_reader().read_to_string(&mut body);
            let path = rq.url().split('?').next().unwrap_or("").to_string();
            let method = rq.method().as_str().to_string();
            log.lock().unwrap().push((method.clone(), path.clone(), body.clone()));
            let b: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let (code, text) = match (method.as_str(), path.as_str()) {
                ("GET", "/api/v1/info") => (200, json!({"label": "mv1", "max_inputs": 4, "outputs": 1, "receivers": (1..=4).map(|i| json!({"input": i, "video": format!("vrx-{i}"), "audio": format!("arx-{i}")})).collect::<Vec<_>>()})),
                ("GET", "/api/v1/outputs") => (200, json!({"outputs": [{"head": 1, "layout": head}]})),
                ("GET", "/api/v1/layouts") => (200, book.clone()),
                ("GET", "/api/v1/inputs") => (200, json!({"inputs": [
                    {"index": 1, "video": {"state": "running", "label": "CAM 1", "flow_id": "f1", "domain_id": "d"}, "tally": 1, "tsl_lh": 1, "tsl_rh": 0, "tsl_text": "TSL ONE", "alarms": {"no_signal": false, "freeze": true}},
                    {"index": 2, "video": {"state": "not_routed", "label": "", "flow_id": null, "domain_id": null}, "tally": 0, "tsl_text": "", "alarms": {}},
                ]})),
                ("GET", "/api/v1/config") => (200, json!({"settings": cfg.as_object().unwrap().iter().map(|(k, v)| json!({"key": k, "value": v, "restart": true})).collect::<Vec<_>>()})),
                ("PUT", "/api/v1/outputs/1") => {
                    let l = b["layout"].as_str().unwrap_or("").to_string();
                    if book["layouts"].as_array().unwrap().iter().any(|x| x["name"] == l.as_str()) { head = l; (200, json!({})) } else { (404, json!({"error": "layout not found"})) }
                }
                ("PUT", p) if p.starts_with("/api/v1/layouts/") => {
                    let name = b["name"].as_str().unwrap_or("").to_string();
                    let ls = book["layouts"].as_array_mut().unwrap();
                    ls.retain(|x| x["name"] != name.as_str());
                    ls.push(b.clone());
                    (200, json!({}))
                }
                ("PUT", "/api/v1/config") => {
                    for (k, v) in b.as_object().unwrap() { cfg[k] = v.clone(); }
                    (200, json!({"restart_required": true}))
                }
                ("PATCH", p) if p.starts_with("/x-nmos/connection/v1.1/single/receivers/") => (200, json!({})),
                _ => (404, json!({"error": "not found"})),
            };
            let h = tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap();
            let _ = rq.respond(tiny_http::Response::from_string(text.to_string()).with_status_code(code).with_header(h));
        }
    });
    (url, seen)
}

/// Gives a POST body. Why: the tests post many.
fn o(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

/// Points the bucket at the mock and reads it.
fn at(url: &str) -> Value {
    let host = url.trim_start_matches("http://");
    post(&o(json!({"url": host, "nmos": format!("{url}/x-nmos/connection/v1.1"), "head": 1, "tile": 1}))).unwrap();
    refresh();
    status()
}

/// The reply: the layouts, the tiles with their UMD (IS-04 label), bars, state, tally and alarm; TSL.
#[test]
fn reads_the_multiviewer() {
    let _t = serial();
    let (url, _) = mock_mv();
    let r = at(&url);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["max_inputs"], 4);
    assert_eq!(r["layouts"], json!(["2x2", "1"]));
    assert_eq!(r["layout"], "2x2");
    assert_eq!(r["tiles"].as_array().unwrap().len(), 4);
    assert_eq!(r["tiles"][0]["umd"], "CAM 1");
    assert_eq!(r["tiles"][0]["bars"], true);
    assert_eq!(r["tiles"][0]["tally"], 1);
    assert_eq!(r["tiles"][0]["alarm"], "FREEZE");
    assert_eq!(r["tiles"][1]["video"]["state"], "not_routed");
    assert_eq!(r["tsl"], json!({"enable": true, "udp_port": 8910, "tcp_port": 8911}));
    assert_eq!(r["memories"], json!(vec![false; 8]));
    assert!(post(&o(json!({"tile": 5}))).is_err(), "4 inputs");
    assert!(post(&o(json!({"head": 2}))).is_err(), "1 head");
}

/// LAYOUT sets the head; STORE copies its layout as WBS-n; RECALL puts WBS-n on the head; an empty memory refuses.
#[test]
fn layout_store_recall() {
    let _t = serial();
    let (url, seen) = mock_mv();
    at(&url);
    let r = post(&o(json!({"layout": "1"}))).unwrap();
    assert_eq!(r["layout"], "1");
    let r = post(&o(json!({"store": 3}))).unwrap();
    assert_eq!(r["memories"][2], true, "{r}");
    let put = seen.lock().unwrap().iter().rev().find(|x| x.1.starts_with("/api/v1/layouts/")).cloned().unwrap();
    assert_eq!(put.1, "/api/v1/layouts/WBS-3");
    let doc: Value = serde_json::from_str(&put.2).unwrap();
    assert_eq!(doc["name"], "WBS-3");
    assert_eq!(doc["tiles"].as_array().unwrap().len(), 1, "a copy of layout 1");
    post(&o(json!({"layout": "2x2"}))).unwrap();
    let r = post(&o(json!({"recall": 3}))).unwrap();
    assert_eq!(r["layout"], "WBS-3");
    assert!(post(&o(json!({"recall": 4}))).unwrap_err().contains("EMPTY"));
    assert!(post(&o(json!({"layout": "nope"}))).unwrap_err().contains("404"));
}

/// A tile's source is an IS-05 PATCH of the multiviewer's video receiver n with the MXL ids.
#[test]
fn tile_route_is_is05() {
    let _t = serial();
    let (url, seen) = mock_mv();
    at(&url);
    let r = post(&o(json!({"route": {"tile": 3, "source": "mxl:cam-3", "domain": "dom-1"}}))).unwrap();
    assert_eq!(r["result"]["rx"], "vrx-3", "{r}");
    let p = seen.lock().unwrap().iter().find(|x| x.0 == "PATCH").cloned().unwrap();
    assert_eq!(p.1, "/x-nmos/connection/v1.1/single/receivers/vrx-3/staged");
    let b: Value = serde_json::from_str(&p.2).unwrap();
    assert_eq!(b["transport_params"][0], json!({"mxl_domain_id": "dom-1", "mxl_flow_id": "cam-3"}));
    assert_eq!(b["activation"]["mode"], "activate_immediate");
    assert!(post(&o(json!({"route": {"tile": 2, "source": "unknown-flow"}}))).unwrap_err().contains("DOMAIN"));
}

/// UMD writes manual text on the tiles of that input in the head's layout (empty: back to IS-04); BARS the same.
#[test]
fn umd_and_bars_edit_the_layout() {
    let _t = serial();
    let (url, seen) = mock_mv();
    at(&url);
    post(&o(json!({"layout": "2x2", "tile": 2}))).unwrap();
    let r = post(&o(json!({"umd": {"text": "wide shot"}}))).unwrap();
    assert_eq!(r["tiles"][1]["umd"], "WIDE SHOT", "{r}");
    assert_eq!(r["tiles"][1]["umd_source"], "manual");
    let put = seen.lock().unwrap().iter().rev().find(|x| x.1 == "/api/v1/layouts/2x2").cloned().unwrap();
    let doc: Value = serde_json::from_str(&put.2).unwrap();
    assert_eq!(doc["tiles"][1]["umd_text"], "WIDE SHOT");
    assert!(doc["tiles"][0]["umd_text"].is_null(), "only input 2");
    let r = post(&o(json!({"umd": {"text": "", "tile": 2}}))).unwrap();
    assert_eq!(r["tiles"][1]["umd_source"], "is04");
    let r = post(&o(json!({"bars": {"on": false, "tile": 4}}))).unwrap();
    assert_eq!(r["tiles"][3]["bars"], false);
    assert_eq!(r["tiles"][0]["bars"], true);
    post(&o(json!({"layout": "1"}))).unwrap();
    assert!(post(&o(json!({"bars": {"on": false, "tile": 4}}))).unwrap_err().contains("NOT ON LAYOUT"));
}

/// TSL ON and the port: strings in the multiviewer's settings, the TCP port one above; a restart is asked for.
#[test]
fn tsl_settings() {
    let _t = serial();
    let (url, seen) = mock_mv();
    at(&url);
    let r = post(&o(json!({"tsl": false, "tsl_port": 9910}))).unwrap();
    assert_eq!(r["restart"], true);
    assert_eq!(r["tsl"], json!({"enable": false, "udp_port": 9910, "tcp_port": 9911}), "{r}");
    let put = seen.lock().unwrap().iter().find(|x| x.1 == "/api/v1/config" && x.0 == "PUT").cloned().unwrap();
    assert_eq!(serde_json::from_str::<Value>(&put.2).unwrap(), json!({"TSL_ENABLE": "false", "TSL_UDP_PORT": "9910", "TSL_TCP_PORT": "9911"}));
    assert!(post(&o(json!({"tsl_port": 80}))).is_err());
    assert_eq!(keys()["tsl_port"], 9910);
}

/// No multiviewer: the reply says so, the keys still answer.
#[test]
fn no_multiviewer() {
    let _t = serial();
    post(&o(json!({"url": "127.0.0.1:9"}))).unwrap();
    refresh();
    let r = status();
    assert_eq!(r["ok"], false);
    assert!(r["error"].is_string());
    assert_eq!(r["tiles"].as_array().unwrap().len(), 16);
    assert!(post(&o(json!({"store": 1}))).is_err());
}
