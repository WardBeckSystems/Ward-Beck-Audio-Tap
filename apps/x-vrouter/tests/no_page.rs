// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A take with no page open (the changeover's video follow): the router reads its lists first, and an ancillary data
//! flow goes to a data receiver. Stand-ins answer for the IS-04 rack, the MXL (Media eXchange Layer) engine and the receivers' node.

use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};
use wbs_plugin::{json_reply, Plugin, RouteResult};

static NODE: OnceLock<String> = OnceLock::new();
static PATCHED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Answers GET /api/is04 (two receivers) or GET /api/mxl (two flows), by its name.
struct StandIn(&'static str);

impl Plugin for StandIn {
    fn name(&self) -> &'static str {
        self.0
    }
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        let receiver = |id: &str| json!({"id": id, "label": id, "conn": NODE.get(), "device": "d", "transport": "mxl"});
        let answer = match (self.0, path) {
            ("is04", "/api/is04") if query.contains("open=") => {
                let kind = if query.contains("receivers/picture") { "video" } else { "data" };
                json!({"open": {"json": {"format": format!("urn:x-nmos:format:{kind}")}}})
            }
            ("is04", "/api/is04") if query.contains("kind=receivers") => json!({"kinds": {"receivers": {"rows": [receiver("picture"), receiver("captions")], "pages": 1}}}),
            ("is04", "/api/is04") => json!({"kinds": {}}),
            ("mxl", "/api/mxl") => json!({"domains": {"d0": {"flows": [{"flow_id": "v", "media_type": "video/v210"}, {"flow_id": "a", "media_type": "video/smpte291"}]}}}),
            _ => return None,
        };
        Some(Ok(json_reply(&answer)))
    }
}

#[test]
fn a_take_with_no_page_reads_the_lists_and_routes_ancillary_data() {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    NODE.set(format!("http://{}", server.server_addr().to_ip().unwrap())).unwrap();
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            if request.method().as_str() == "PATCH" {
                PATCHED.lock().unwrap().push(request.url().to_string());
            }
            let _ = request.respond(tiny_http::Response::from_string("{}"));
        }
    });
    static RACK: StandIn = StandIn("is04");
    static ENGINE: StandIn = StandIn("mxl");
    wbs_plugin::register(&RACK);
    wbs_plugin::register(&ENGINE);
    let taken: Value = wbs_x_vrouter::take("captions", "a", true).unwrap();
    assert!(taken["audio"].is_null() && taken["note"].is_null(), "ancillary data has no audio twin: {taken}");
    assert!(wbs_x_vrouter::take("picture", "a", false).unwrap_err().contains("NOT A DATA"));
    assert!(wbs_x_vrouter::take("captions", "v", false).unwrap_err().contains("NOT A VIDEO"));
    wbs_x_vrouter::take("picture", "v", false).unwrap();
    assert_eq!(*PATCHED.lock().unwrap(), ["/single/receivers/captions/staged", "/single/receivers/picture/staged"]);
}
