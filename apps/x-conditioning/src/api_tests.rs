// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The API (Application Programming Interface) tests of CONDITIONING: the schemas are current, and the sends reach mock functions as their READMEs
//! document them (the corrector's PATCH controls, the converter's PUT configuration).
//!
//! After a meant change of types.rs: `WBS_SCHEMA_BLESS=1 cargo test -p wbs-x-conditioning schema_is_current`.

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
    assert!(stored == now, "{} is not current: WBS_SCHEMA_BLESS=1 cargo test -p wbs-x-conditioning schema_is_current", path.display());
}

#[test]
fn schema_is_current() {
    check_schema("conditioning.schema.json", serde_json::to_string_pretty(&schemars::schema_for!(crate::types::ConditioningState)).unwrap() + "\n");
}

#[test]
fn post_schema_is_current() {
    let generator = schemars::gen::SchemaSettings::draft07().with(|settings| settings.option_add_null_type = false).into_generator();
    check_schema("conditioning-post.schema.json", serde_json::to_string_pretty(&generator.into_root_schema_for::<crate::types::ConditioningPost>()).unwrap() + "\n");
}

/// A mock function on the loopback: answers each request with `reply(method, url)` and hands (method, url, body) back.
fn mock(request_count: usize, reply: fn(&str, &str) -> (u16, String)) -> (String, mpsc::Receiver<(String, String, Value)>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.server_addr().to_ip().unwrap());
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for _ in 0..request_count {
            let Ok(mut request) = server.recv() else { return };
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let (method, url) = (request.method().to_string(), request.url().to_string());
            let (code, text) = reply(&method, &url);
            let _ = sender.send((method, url, serde_json::from_str(&body).unwrap_or(Value::Null)));
            let _ = request.respond(tiny_http::Response::from_string(text).with_status_code(code));
        }
    });
    (base, receiver)
}

/// FRAME SYNC and COLOUR CORRECT reach the corrector as PATCHes; FRAME RATE reaches the converter as a PUT, and its
/// "restart_required" lights RESTART.
#[test]
fn sends_reach_the_functions() {
    let (corrector_base, corrector_receiver) = mock(1, |_, _| (200, "{}".into()));
    let (converter_base, converter_receiver) = mock(1, |_, _| (200, r#"{"ok":true,"restart_required":true,"keys":["FRC_OUTPUT_RATE"]}"#.into()));
    let mut engine = Engine::new(Default::default());
    let (body, unit) = parse(&json!({"links": {"cc": corrector_base, "frc": converter_base}})).unwrap();
    engine.apply(&body, unit);
    engine.take_sends();
    for body_value in [json!({"unit": "cc1", "set": {"gamut_clip": true, "clip": "extended"}}), json!({"unit": "frc", "set": {"rate": "25"}})] {
        let (body, unit) = parse(&body_value).unwrap();
        engine.apply(&body, unit);
    }
    for request in engine.take_sends() {
        let result = crate::http::send(request.method, &request.url, Some(&request.body));
        engine.sent(&request, &result);
    }
    let (method, url, body) = corrector_receiver.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
    assert_eq!((method.as_str(), url.as_str()), ("PATCH", "/api/v1/channels/3/controls"));
    assert_eq!(body["rgb_clip"], json!(true));
    assert_eq!(body["clip"], json!("extended"));
    let (method, url, body) = converter_receiver.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
    assert_eq!((method.as_str(), url.as_str()), ("PUT", "/api/v1/config"));
    assert_eq!(body, json!({"FRC_OUTPUT_RATE": "25"}));
    assert!(engine.reply().frame_rate_converter.restart);
}

/// A function that is not there is a fault on its unit, named.
#[test]
fn a_missing_function_is_a_fault() {
    let (corrector_base, _receiver) = mock(1, |_, _| (400, r#"{"error":"unknown channel"}"#.into()));
    let mut engine = Engine::new(Default::default());
    let (body, unit) = parse(&json!({"links": {"cc": corrector_base}, "unit": "fs1", "set": {"cc_channel": 9}})).unwrap();
    engine.apply(&body, unit);
    let request = engine.take_sends().into_iter().find(|request| request.url.contains("/channels/9/")).unwrap();
    let result = crate::http::send(request.method, &request.url, Some(&request.body));
    engine.sent(&request, &result);
    assert!(engine.reply().frame_syncs[0].fault.contains("unknown channel"), "{:?}", engine.reply().frame_syncs[0].fault);
}

/// An old conditioning.json without the newer keys still loads over the defaults.
#[test]
fn old_files_load_over_the_defaults() {
    let mut base = serde_json::to_value(crate::model::Settings::default()).unwrap();
    crate::overlay(&mut base, json!({"fs": [{"gain": 104}], "frc": {"rate": "25"}}));
    let settings: crate::model::Settings = serde_json::from_value(base).unwrap();
    assert_eq!(settings.frame_syncs[0].gain, 104.0);
    assert_eq!(settings.frame_syncs[0].sat, 100.0);
    assert_eq!(settings.frame_rate_converter.rate, "25");
    assert_eq!(settings.links.cc, "http://127.0.0.1:8140");
}

/// APPLY runs the installer's program with the function and the corrector's start settings; a program that fails is
/// reported by its last line.
#[cfg(unix)]
#[test]
fn apply_runs_the_installers_program() {
    use std::os::unix::fs::PermissionsExt;
    let folder = std::env::temp_dir().join(format!("wbs-conditioning-apply-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let program = folder.join("apply.sh");
    let log = folder.join("log");
    std::fs::write(&program, format!("#!/bin/sh\necho \"$1 $CC_SIMD $CC_READ_OFFSET_GRAINS\" >> {}\n[ \"$1\" = color-corrector ] || {{ echo 'no such service' >&2; exit 1; }}\n", log.display())).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let corrector = crate::apply::Job { function: "color-corrector", environment: vec![("CC_READ_OFFSET_GRAINS", "5".into()), ("CC_SIMD", "avx2".into())] };
    assert_eq!(crate::apply::run(&program, &corrector), Ok(()));
    let converter = crate::apply::Job { function: "frame-rate-converter", environment: Vec::new() };
    assert_eq!(crate::apply::run(&program, &converter), Err("APPLY frame-rate-converter: no such service".to_string()));
    assert!(std::fs::read_to_string(&log).unwrap().starts_with("color-corrector avx2 5\n"));
    let _ = std::fs::remove_dir_all(folder);
}
