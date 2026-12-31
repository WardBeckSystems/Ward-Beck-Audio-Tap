// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The confirm page (host/web/confirm.html) in a browser, against the real routes in the test process: no Tap starts.
//!
//! Why ignored: it needs Node and Chrome, and it sets the Tap port of the whole test process, so it runs alone:
//! `cargo test -p ward-beck-audio-tap --bins -- --ignored the_confirm_page_in_a_browser`.

use super::*;
use std::sync::Mutex;

/// The applications of the held routes: it does nothing and keeps each POST.
struct StandIn(Mutex<Vec<serde_json::Value>>);

static STAND_IN: StandIn = StandIn(Mutex::new(Vec::new()));

impl wbs_plugin::Plugin for StandIn {
    fn name(&self) -> &'static str {
        "stand-in"
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/stand-in").then(|| Ok(wbs_plugin::json_reply(&serde_json::json!(*self.0.lock().unwrap()))))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        ["/api/companions", "/api/site/update", "/api/settings", "/api/profile"].contains(&path).then(|| {
            self.0.lock().unwrap().push(serde_json::json!({"path": path, "body": body}));
            Ok(wbs_plugin::json_reply(&serde_json::json!({"stand_in": true})))
        })
    }
}

#[test]
#[ignore = "needs Node and Chrome, and runs alone"]
fn the_confirm_page_in_a_browser() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let test_port = listener.local_addr().unwrap().port();
    assert_ne!(test_port, 8467);
    // The routes compare the port of the connection with it.
    std::env::set_var("WBS_PORT", test_port.to_string());
    wbs_plugin::register(&STAND_IN);
    std::thread::spawn(move || serve(listener));
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/confirm-page.mjs");
    let done = std::process::Command::new("node").arg(script).arg(test_port.to_string()).status().expect("node runs");
    assert!(done.success(), "{script} failed: see its lines above");
}
