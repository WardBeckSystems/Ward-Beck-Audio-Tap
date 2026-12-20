// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The API (Application Programming Interface) tests of the CCU (Camera Control Unit): the schemas are current, and a change reaches a mock mxl-color-corrector as the PATCH
//! its README documents (`PATCH /api/v1/channels/{n}/controls`).
//!
//! After a meant change of types.rs: `WBS_SCHEMA_BLESS=1 cargo test -p wbs-x-ccu schema_is_current`.

use crate::engine::Engine;
use crate::types::parse;
use serde_json::{json, Value};
use std::sync::mpsc;

/// Checks that a schema file is `now`, or writes it under `WBS_SCHEMA_BLESS=1`.
fn check_schema(file: &str, now: String) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schema").join(file);
    if std::env::var("WBS_SCHEMA_BLESS").is_ok_and(|value| value == "1") {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &now).unwrap();
        return;
    }
    let stored = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(stored == now, "{} is not current: WBS_SCHEMA_BLESS=1 cargo test -p wbs-x-ccu schema_is_current", path.display());
}

/// schema/ccu.schema.json is the reply's schema now.
#[test]
fn schema_is_current() {
    check_schema("ccu.schema.json", serde_json::to_string_pretty(&schemars::schema_for!(crate::types::CcuState)).unwrap() + "\n");
}

/// schema/ccu-post.schema.json is the body's schema now (a key not sent is no change: no null type).
#[test]
fn post_schema_is_current() {
    let generator = schemars::gen::SchemaSettings::draft07().with(|settings| settings.option_add_null_type = false).into_generator();
    check_schema("ccu-post.schema.json", serde_json::to_string_pretty(&generator.into_root_schema_for::<crate::types::CcuPost>()).unwrap() + "\n");
}

/// Starts a mock corrector on the loopback that answers `request_count` requests 200 and hands each (method, url, body) back.
fn mock_corrector(request_count: usize, status: u16) -> (String, mpsc::Receiver<(String, String, Value)>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.server_addr().to_ip().unwrap());
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for _ in 0..request_count {
            let Ok(mut request) = server.recv() else { return };
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let _ = sender.send((request.method().to_string(), request.url().to_string(), serde_json::from_str(&body).unwrap_or(Value::Null)));
            let reply = if status == 200 { r#"{"channel":1}"#.to_string() } else { r#"{"error":"gain out of range"}"#.to_string() };
            let _ = request.respond(tiny_http::Response::from_string(reply).with_status_code(status));
        }
    });
    (base, receiver)
}

/// A paint change on a camera linked to the corrector arrives as one PATCH on its channel.
#[test]
fn paint_reaches_the_corrector() {
    let (base, receiver) = mock_corrector(1, 200);
    let mut engine = Engine::new(Default::default());
    engine.apply(&parse(&json!({"cam": 2, "link": {"cc": base, "cc_channel": 4}})).unwrap()).unwrap();
    engine.take_plans(); // the link's whole paint: not checked here
    engine.apply(&parse(&json!({"cam": 2, "set": {"m_black": 3, "g_gain": -5, "iris": 10}})).unwrap()).unwrap();
    let plans = engine.take_plans();
    assert_eq!(plans.len(), 1);
    crate::route::send(&plans[0].1, &plans[0].2).unwrap();
    let (method, url, body) = receiver.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
    assert_eq!((method.as_str(), url.as_str()), ("PATCH", "/api/v1/channels/4/controls"));
    assert_eq!(body, json!({"pedestal": 3.0, "white": {"g": -5.0}}));
}

/// The corrector's refusal comes back with its own error text.
#[test]
fn corrector_errors_are_named() {
    let (base, _receiver) = mock_corrector(1, 400);
    let link = crate::model::Link { cc: base, cc_channel: 1, ..Default::default() };
    let plan = crate::route::plan(&Default::default(), &link, &["m_gain"], false);
    let error = crate::route::send(&link, &plan).unwrap_err();
    assert!(error.contains("gain out of range"), "{error}");
}

/// GET has eight cameras and two RCPs.
#[test]
fn status_has_eight_cameras() {
    let state = serde_json::to_value(Engine::new(Default::default()).reply()).unwrap();
    assert_eq!(state["cams"].as_array().unwrap().len(), 8);
    assert_eq!(state["rcps"][1]["id"], "B");
    assert_eq!(state["cams"][0]["via"]["iris"], "held");
}

/// An old ccu.json without the newer keys still loads over the defaults.
#[test]
fn old_files_load_over_the_defaults() {
    let mut base = serde_json::to_value(crate::model::Ccu::default()).unwrap();
    crate::overlay(&mut base, json!({"cams": [{"paint": {"iris": 12}}], "rcp": [4]}));
    let ccu: crate::model::Ccu = serde_json::from_value(base).unwrap();
    assert_eq!(ccu.cams[0].paint.iris, 12.0);
    assert_eq!(ccu.cams[0].paint.saturation, 100.0);
    assert_eq!(ccu.rcp, vec![4, 2]);
    assert_eq!(ccu.cams[0].scenes.len(), 4);
}
