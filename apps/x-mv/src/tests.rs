// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the MULTIVIEWER bucket against a mock mxl-multiviewer (its HTTP (Hypertext Transfer Protocol) API (Application Programming Interface) and its NMOS (Networked Media Open Specifications) Connection API) on
//! 127.0.0.1. Nothing here talks to a real multiviewer, a real node or the live Tap.

use super::*;
use std::sync::Arc;

/// One request the mock saw: (method, path, body).
type Seen = Arc<Mutex<Vec<(String, String, String)>>>;

/// The tests change the one shared state: one at a time.
fn serial() -> MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Starts a mock multiviewer: 4 inputs, one head on "2x2", a book with 2x2 and 1, TSL (Television Systems Limited tally protocol) on 8910. PUT changes its book,
/// its head and its settings. Gives its URL (Uniform Resource Locator) and what it saw.
fn mock_multiviewer() -> (String, Seen) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.server_addr().to_ip().unwrap());
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        let tile = |input_number: u32, left: f64, top: f64| json!({"id": format!("t{input_number}"), "content": "input", "input": input_number, "rect": {"x": left, "y": top, "w": 0.5, "h": 0.5}, "audio_bars": true});
        let mut book = json!({"active": "2x2", "layouts": [
            {"version": 1, "name": "2x2", "tiles": [tile(1, 0.0, 0.0), tile(2, 0.5, 0.0), tile(3, 0.0, 0.5), tile(4, 0.5, 0.5)]},
            {"version": 1, "name": "1", "tiles": [tile(1, 0.0, 0.0)]},
        ]});
        let mut head = "2x2".to_string();
        let mut settings = json!({"TSL_ENABLE": "true", "TSL_UDP_PORT": "8910", "TSL_TCP_PORT": "8911"});
        for mut request in server.incoming_requests() {
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let path = request.url().split('?').next().unwrap_or("").to_string();
            let method = request.method().as_str().to_string();
            log.lock().unwrap().push((method.clone(), path.clone(), body.clone()));
            let body_value: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let (code, text) = match (method.as_str(), path.as_str()) {
                ("GET", "/api/v1/info") => (200, json!({"label": "mv1", "max_inputs": 4, "outputs": 1, "receivers": (1..=4).map(|input| json!({"input": input, "video": format!("vrx-{input}"), "audio": format!("arx-{input}")})).collect::<Vec<_>>()})),
                ("GET", "/api/v1/outputs") => (200, json!({"outputs": [{"head": 1, "layout": head}]})),
                ("GET", "/api/v1/layouts") => (200, book.clone()),
                ("GET", "/api/v1/inputs") => (200, json!({"inputs": [
                    {"index": 1, "video": {"state": "running", "label": "CAM 1", "flow_id": "f1", "domain_id": "d"}, "tally": 1, "tsl_lh": 1, "tsl_rh": 0, "tsl_text": "TSL ONE", "alarms": {"no_signal": false, "freeze": true}},
                    {"index": 2, "video": {"state": "not_routed", "label": "", "flow_id": null, "domain_id": null}, "tally": 0, "tsl_text": "", "alarms": {}},
                ]})),
                ("GET", "/api/v1/config") => (200, json!({"settings": settings.as_object().unwrap().iter().map(|(key, value)| json!({"key": key, "value": value, "restart": true})).collect::<Vec<_>>()})),
                ("PUT", "/api/v1/outputs/1") => {
                    let layout_name = body_value["layout"].as_str().unwrap_or("").to_string();
                    if book["layouts"].as_array().unwrap().iter().any(|entry| entry["name"] == layout_name.as_str()) { head = layout_name; (200, json!({})) } else { (404, json!({"error": "layout not found"})) }
                }
                ("PUT", request_path) if request_path.starts_with("/api/v1/layouts/") => {
                    let name = body_value["name"].as_str().unwrap_or("").to_string();
                    let layouts = book["layouts"].as_array_mut().unwrap();
                    layouts.retain(|entry| entry["name"] != name.as_str());
                    layouts.push(body_value.clone());
                    (200, json!({}))
                }
                ("PUT", "/api/v1/config") => {
                    for (key, value) in body_value.as_object().unwrap() { settings[key] = value.clone(); }
                    (200, json!({"restart_required": true}))
                }
                ("PATCH", request_path) if request_path.starts_with("/x-nmos/connection/v1.1/single/receivers/") => (200, json!({})),
                _ => (404, json!({"error": "not found"})),
            };
            let header = tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap();
            let _ = request.respond(tiny_http::Response::from_string(text.to_string()).with_status_code(code).with_header(header));
        }
    });
    (url, seen)
}

/// Gives a POST body. Why: the tests post many.
fn body_of(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

/// Points the bucket at the mock and reads it.
fn at(url: &str) -> Value {
    let host = url.trim_start_matches("http://");
    post(&body_of(json!({"url": host, "nmos": format!("{url}/x-nmos/connection/v1.1"), "head": 1, "tile": 1}))).unwrap();
    refresh();
    status()
}

/// The reply: the layouts, the tiles with their UMD (Under-Monitor Display) (IS-04 label), bars, state, tally and alarm; TSL.
#[test]
fn reads_the_multiviewer() {
    let _serial = serial();
    let (url, _) = mock_multiviewer();
    let reply_value = at(&url);
    assert_eq!(reply_value["ok"], true, "{reply_value}");
    assert_eq!(reply_value["max_inputs"], 4);
    assert_eq!(reply_value["layouts"], json!(["2x2", "1"]));
    assert_eq!(reply_value["layout"], "2x2");
    assert_eq!(reply_value["tiles"].as_array().unwrap().len(), 4);
    assert_eq!(reply_value["tiles"][0]["umd"], "CAM 1");
    assert_eq!(reply_value["tiles"][0]["bars"], true);
    assert_eq!(reply_value["tiles"][0]["tally"], 1);
    assert_eq!(reply_value["tiles"][0]["alarm"], "FREEZE");
    assert_eq!(reply_value["tiles"][0]["alarms"], json!(["freeze"]));
    assert_eq!(reply_value["tiles"][1]["video"]["state"], "not_routed");
    assert_eq!(reply_value["tsl"], json!({"enable": true, "udp_port": 8910, "tcp_port": 8911}));
    assert_eq!(reply_value["memories"], json!(vec![false; 8]));
    assert!(post(&body_of(json!({"tile": 5}))).is_err(), "4 inputs");
    assert!(post(&body_of(json!({"head": 2}))).is_err(), "1 head");
}

/// LAYOUT sets the head; STORE copies its layout as WBS-n; RECALL puts WBS-n on the head; an empty memory refuses.
#[test]
fn layout_store_recall() {
    let _serial = serial();
    let (url, seen) = mock_multiviewer();
    at(&url);
    let reply_value = post(&body_of(json!({"layout": "1"}))).unwrap();
    assert_eq!(reply_value["layout"], "1");
    let reply_value = post(&body_of(json!({"store": 3}))).unwrap();
    assert_eq!(reply_value["memories"][2], true, "{reply_value}");
    let put = seen.lock().unwrap().iter().rev().find(|request| request.1.starts_with("/api/v1/layouts/")).cloned().unwrap();
    assert_eq!(put.1, "/api/v1/layouts/WBS-3");
    let layout_document: Value = serde_json::from_str(&put.2).unwrap();
    assert_eq!(layout_document["name"], "WBS-3");
    assert_eq!(layout_document["tiles"].as_array().unwrap().len(), 1, "a copy of layout 1");
    post(&body_of(json!({"layout": "2x2"}))).unwrap();
    let reply_value = post(&body_of(json!({"recall": 3}))).unwrap();
    assert_eq!(reply_value["layout"], "WBS-3");
    assert!(post(&body_of(json!({"recall": 4}))).unwrap_err().contains("EMPTY"));
    assert!(post(&body_of(json!({"layout": "nope"}))).unwrap_err().contains("404"));
}

/// A tile's source is an IS-05 PATCH of the multiviewer's video receiver n with the MXL (Media eXchange Layer) identifiers.
#[test]
fn tile_route_is_is05() {
    let _serial = serial();
    let (url, seen) = mock_multiviewer();
    at(&url);
    let reply_value = post(&body_of(json!({"route": {"tile": 3, "source": "mxl:cam-3", "domain": "dom-1"}}))).unwrap();
    assert_eq!(reply_value["result"]["rx"], "vrx-3", "{reply_value}");
    let patch = seen.lock().unwrap().iter().find(|request| request.0 == "PATCH").cloned().unwrap();
    assert_eq!(patch.1, "/x-nmos/connection/v1.1/single/receivers/vrx-3/staged");
    let body_value: Value = serde_json::from_str(&patch.2).unwrap();
    assert_eq!(body_value["transport_params"][0], json!({"mxl_domain_id": "dom-1", "mxl_flow_id": "cam-3"}));
    assert_eq!(body_value["activation"]["mode"], "activate_immediate");
    assert!(post(&body_of(json!({"route": {"tile": 2, "source": "unknown-flow"}}))).unwrap_err().contains("DOMAIN"));
}

/// UMD writes manual text on the tiles of that input in the head's layout (empty: back to IS-04); BARS the same.
#[test]
fn umd_and_bars_edit_the_layout() {
    let _serial = serial();
    let (url, seen) = mock_multiviewer();
    at(&url);
    post(&body_of(json!({"layout": "2x2", "tile": 2}))).unwrap();
    let reply_value = post(&body_of(json!({"umd": {"text": "wide shot"}}))).unwrap();
    assert_eq!(reply_value["tiles"][1]["umd"], "WIDE SHOT", "{reply_value}");
    assert_eq!(reply_value["tiles"][1]["umd_source"], "manual");
    let put = seen.lock().unwrap().iter().rev().find(|request| request.1 == "/api/v1/layouts/2x2").cloned().unwrap();
    let layout_document: Value = serde_json::from_str(&put.2).unwrap();
    assert_eq!(layout_document["tiles"][1]["umd_text"], "WIDE SHOT");
    assert!(layout_document["tiles"][0]["umd_text"].is_null(), "only input 2");
    let reply_value = post(&body_of(json!({"umd": {"text": "", "tile": 2}}))).unwrap();
    assert_eq!(reply_value["tiles"][1]["umd_source"], "is04");
    let reply_value = post(&body_of(json!({"bars": {"on": false, "tile": 4}}))).unwrap();
    assert_eq!(reply_value["tiles"][3]["bars"], false);
    assert_eq!(reply_value["tiles"][0]["bars"], true);
    post(&body_of(json!({"layout": "1"}))).unwrap();
    assert!(post(&body_of(json!({"bars": {"on": false, "tile": 4}}))).unwrap_err().contains("NOT ON LAYOUT"));
}

/// TSL ON and the port: strings in the multiviewer's settings, the TCP (Transmission Control Protocol) port one above; a restart is asked for.
#[test]
fn tsl_settings() {
    let _serial = serial();
    let (url, seen) = mock_multiviewer();
    at(&url);
    let reply_value = post(&body_of(json!({"tsl": false, "tsl_port": 9910}))).unwrap();
    assert_eq!(reply_value["restart"], true);
    assert_eq!(reply_value["tsl"], json!({"enable": false, "udp_port": 9910, "tcp_port": 9911}), "{reply_value}");
    let put = seen.lock().unwrap().iter().find(|request| request.1 == "/api/v1/config" && request.0 == "PUT").cloned().unwrap();
    assert_eq!(serde_json::from_str::<Value>(&put.2).unwrap(), json!({"TSL_ENABLE": "false", "TSL_UDP_PORT": "9910", "TSL_TCP_PORT": "9911"}));
    assert!(post(&body_of(json!({"tsl_port": 80}))).is_err());
    assert_eq!(keys()["tsl_port"], 9910);
}

/// No multiviewer: the reply says so, the keys still answer.
#[test]
fn no_multiviewer() {
    let _serial = serial();
    post(&body_of(json!({"url": "127.0.0.1:9"}))).unwrap();
    refresh();
    let reply_value = status();
    assert_eq!(reply_value["ok"], false);
    assert!(reply_value["error"].is_string());
    assert_eq!(reply_value["tiles"].as_array().unwrap().len(), 16);
    assert!(post(&body_of(json!({"store": 1}))).is_err());
}
