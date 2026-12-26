// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Video and ancillary data follow through the real VIDEO ROUTER to a stand-in IS-05 (NMOS (Networked Media Open
//! Specifications) connection management) receiver node: each take sends one PATCH for each, with the flow of the
//! source on air. Stand-ins answer for the IS-04 rack and the MXL (Media eXchange Layer) engine.

#![cfg(all(feature = "wbs-changeover", feature = "wbs-x-vrouter"))]

use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
use wbs_changeover::follow::Follower;
use wbs_plugin::{json_reply, Plugin, RouteResult};

static NODE: OnceLock<String> = OnceLock::new();
/// each PATCH to the node: (path, body)
static PATCHED: Mutex<Vec<(String, Value)>> = Mutex::new(Vec::new());

/// Answers GET /api/is04 (two receivers) or GET /api/mxl (four flows), by its name.
struct StandIn(&'static str);

impl Plugin for StandIn {
    fn name(&self) -> &'static str {
        self.0
    }
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        let receiver = |id: &str| json!({"id": id, "label": id, "conn": NODE.get(), "device": "d", "transport": "mxl"});
        let flow = |id: &str, media_type: &str| json!({"flow_id": id, "media_type": media_type});
        let answer = match (self.0, path) {
            ("is04", "/api/is04") if query.contains("open=") => {
                let kind = if query.contains("receivers/picture") { "video" } else { "data" };
                json!({"open": {"json": {"format": format!("urn:x-nmos:format:{kind}")}}})
            }
            ("is04", "/api/is04") if query.contains("kind=receivers") => json!({"kinds": {"receivers": {"rows": [receiver("picture"), receiver("captions")], "pages": 1}}}),
            ("is04", "/api/is04") => json!({"kinds": {}}),
            ("mxl", "/api/mxl") => json!({"domains": {"d0": {"flows": [flow("video-one", "video/v210"), flow("video-two", "video/v210"), flow("data-one", "video/smpte291"), flow("data-two", "video/smpte291")]}}}),
            _ => return None,
        };
        Some(Ok(json_reply(&answer)))
    }
}

fn post(value: Value) {
    wbs_changeover::post(value.as_object().unwrap()).unwrap();
}

/// Gives (receiver, flow) of the PATCHes since the last call.
fn patched() -> Vec<(String, String)> {
    std::mem::take(&mut *PATCHED.lock().unwrap())
        .into_iter()
        .map(|(path, body)| {
            let receiver = path.split('/').nth_back(1).unwrap_or("").to_string();
            (receiver, body["transport_params"][0]["mxl_flow_id"].as_str().unwrap_or("").to_string())
        })
        .collect()
}

#[test]
fn each_take_routes_video_and_ancillary_data_to_the_receivers() {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    NODE.set(format!("http://{}", server.server_addr().to_ip().unwrap())).unwrap();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            if request.method().as_str() == "PATCH" {
                let mut body = String::new();
                let _ = request.as_reader().read_to_string(&mut body);
                PATCHED.lock().unwrap().push((request.url().to_string(), serde_json::from_str(&body).unwrap_or_default()));
            }
            let _ = request.respond(tiny_http::Response::from_string("{}"));
        }
    });
    static RACK: StandIn = StandIn("is04");
    static ENGINE: StandIn = StandIn("mxl");
    wbs_plugin::register(&RACK);
    wbs_plugin::register(&ENGINE);
    wbs_x_vrouter::plug();
    post(json!({"source": "primary", "audio": "one", "video": "video-one", "ancillary": "data-one"}));
    post(json!({"source": "secondary", "audio": "two", "video": "video-two", "ancillary": "data-two"}));
    post(json!({"video_destination": "picture", "ancillary_destination": "captions"}));
    let mut follower = Follower::default();
    let pair = |video: &str, data: &str| vec![("picture".to_string(), video.to_string()), ("captions".to_string(), data.to_string())];
    post(json!({"take": "secondary"}));
    follower.step(Instant::now());
    assert_eq!(patched(), pair("video-two", "data-two"), "{}", wbs_changeover::status()["follow_error"]);
    post(json!({"take": "primary"}));
    follower.step(Instant::now());
    assert_eq!(patched(), pair("video-one", "data-one"), "{}", wbs_changeover::status()["follow_error"]);
}
