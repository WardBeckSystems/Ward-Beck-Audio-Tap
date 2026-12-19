// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The API tests of CONDITIONING: the schemas are current, and the sends reach mock functions as their READMEs
//! document them (the corrector's PATCH controls, the converter's PUT config).
//!
//! After a meant change of types.rs: `WBS_SCHEMA_BLESS=1 cargo test -p wbs-x-conditioning schema_is_current`.

use crate::engine::Engine;
use crate::types::parse;
use serde_json::{json, Value};
use std::sync::mpsc;

/// Checks that a schema file is `now`, or writes it under `WBS_SCHEMA_BLESS=1`.
fn check_schema(file: &str, now: String) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schema").join(file);
    if std::env::var("WBS_SCHEMA_BLESS").is_ok_and(|v| v == "1") {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &now).unwrap();
        return;
    }
    let stored = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(stored == now, "{} is not current: WBS_SCHEMA_BLESS=1 cargo test -p wbs-x-conditioning schema_is_current", path.display());
}

#[test]
fn schema_is_current() {
    check_schema("conditioning.schema.json", serde_json::to_string_pretty(&schemars::schema_for!(crate::types::CondState)).unwrap() + "\n");
}

#[test]
fn post_schema_is_current() {
    let gen = schemars::gen::SchemaSettings::draft07().with(|s| s.option_add_null_type = false).into_generator();
    check_schema("conditioning-post.schema.json", serde_json::to_string_pretty(&gen.into_root_schema_for::<crate::types::CondPost>()).unwrap() + "\n");
}

/// A mock function on the loopback: answers each request with `reply(method, url)` and hands (method, url, body) back.
fn mock(n: usize, reply: fn(&str, &str) -> (u16, String)) -> (String, mpsc::Receiver<(String, String, Value)>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.server_addr().to_ip().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for _ in 0..n {
            let Ok(mut rq) = server.recv() else { return };
            let mut body = String::new();
            let _ = rq.as_reader().read_to_string(&mut body);
            let (m, u) = (rq.method().to_string(), rq.url().to_string());
            let (code, text) = reply(&m, &u);
            let _ = tx.send((m, u, serde_json::from_str(&body).unwrap_or(Value::Null)));
            let _ = rq.respond(tiny_http::Response::from_string(text).with_status_code(code));
        }
    });
    (base, rx)
}

/// FRAME SYNC and COLOUR CORRECT reach the corrector as PATCHes; FRAME RATE reaches the converter as a PUT, and its
/// "restart_required" lights RESTART.
#[test]
fn sends_reach_the_functions() {
    let (cc, cc_rx) = mock(1, |_, _| (200, "{}".into()));
    let (frc, frc_rx) = mock(1, |_, _| (200, r#"{"ok":true,"restart_required":true,"keys":["FRC_OUTPUT_RATE"]}"#.into()));
    let mut e = Engine::new(Default::default());
    let (b, u) = parse(&json!({"links": {"cc": cc, "frc": frc}})).unwrap();
    e.apply(&b, u);
    e.take_sends();
    for v in [json!({"unit": "cc1", "set": {"gamut_clip": true, "clip": "extended"}}), json!({"unit": "frc", "set": {"rate": "25"}})] {
        let (b, u) = parse(&v).unwrap();
        e.apply(&b, u);
    }
    for s in e.take_sends() {
        let r = crate::http::send(s.method, &s.url, Some(&s.body));
        e.sent(&s, &r);
    }
    let (m, url, body) = cc_rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
    assert_eq!((m.as_str(), url.as_str()), ("PATCH", "/api/v1/channels/3/controls"));
    assert_eq!(body["rgb_clip"], json!(true));
    assert_eq!(body["clip"], json!("extended"));
    let (m, url, body) = frc_rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
    assert_eq!((m.as_str(), url.as_str()), ("PUT", "/api/v1/config"));
    assert_eq!(body, json!({"FRC_OUTPUT_RATE": "25"}));
    assert!(e.reply().frc.restart);
}

/// A function that is not there is a fault on its unit, named.
#[test]
fn a_missing_function_is_a_fault() {
    let (cc, _rx) = mock(1, |_, _| (400, r#"{"error":"unknown channel"}"#.into()));
    let mut e = Engine::new(Default::default());
    let (b, u) = parse(&json!({"links": {"cc": cc}, "unit": "fs1", "set": {"cc_channel": 9}})).unwrap();
    e.apply(&b, u);
    let s = e.take_sends().into_iter().find(|s| s.url.contains("/channels/9/")).unwrap();
    let r = crate::http::send(s.method, &s.url, Some(&s.body));
    e.sent(&s, &r);
    assert!(e.reply().fs[0].fault.contains("unknown channel"), "{:?}", e.reply().fs[0].fault);
}

/// An old conditioning.json without the newer keys still loads over the defaults.
#[test]
fn old_files_load_over_the_defaults() {
    let mut base = serde_json::to_value(crate::model::Settings::default()).unwrap();
    crate::overlay(&mut base, json!({"fs": [{"gain": 104}], "frc": {"rate": "25"}}));
    let s: crate::model::Settings = serde_json::from_value(base).unwrap();
    assert_eq!(s.fs[0].gain, 104.0);
    assert_eq!(s.fs[0].sat, 100.0);
    assert_eq!(s.frc.rate, "25");
    assert_eq!(s.links.cc, "http://127.0.0.1:8140");
}
