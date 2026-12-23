// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! CONDITIONING against running mxl-color-corrector (CC_CHANNELS=4) and mxl-frame-rate-converter containers, not
//! mocks. Skipped unless asked for:
//!
//!   WBS_REAL_CC_URL=http://host:8140 WBS_REAL_FRC_URL=http://host:8200 cargo test -p wbs-x-conditioning real -- --ignored
//!
//! Why: the mocks say what the module was written to expect; only the programs say what they take and answer. It
//! drives the engine as the sender and the poll do, without the Tap's saved state.

use crate::engine::{channels_of, frame_rate_converter_of, Engine};
use crate::http::{join, send};
use crate::types::parse;
use serde_json::{json, Value};

/// Applies each body and sends what it leaves to send; every send must be taken.
fn drive(engine: &mut Engine, bodies: &[Value]) {
    for body_value in bodies {
        let (body, unit) = parse(body_value).unwrap();
        engine.apply(&body, unit);
    }
    for request in engine.take_sends() {
        let result = send(request.method, &request.url, Some(&request.body));
        assert!(result.is_ok(), "{} {}: {result:?}", request.url, request.body);
        engine.sent(&request, &result);
    }
}

#[test]
#[ignore = "needs running mxl-color-corrector and mxl-frame-rate-converter: WBS_REAL_CC_URL, WBS_REAL_FRC_URL"]
fn real_functions_take_every_control() {
    let corrector = std::env::var("WBS_REAL_CC_URL").expect("WBS_REAL_CC_URL");
    let converter = std::env::var("WBS_REAL_FRC_URL").expect("WBS_REAL_FRC_URL");
    let mut engine = Engine::new(Default::default());
    drive(&mut engine, &[json!({"links": {"cc": corrector, "frc": converter}})]);
    drive(&mut engine, &[
        json!({"unit": "fs2", "set": {"gain": 104, "black": 3, "sat": 90, "bypass": false}}),
        json!({"unit": "cc1", "set": {"gain": 96, "pedestal": -2, "saturation": 110, "gamut_clip": true, "clip": "extended"}}),
        json!({"unit": "frc", "set": {"mode": "blend"}}),
    ]);
    let channels = send("GET", &join(&corrector, "/api/v1/channels"), None).unwrap();
    let of = |number: u64| channels.as_array().unwrap().iter().find(|channel| channel["channel"] == number).unwrap().clone();
    let (frame_sync, colour_correct) = (of(2), of(3));
    assert_eq!((frame_sync["gain"].as_f64(), frame_sync["pedestal"].as_f64(), frame_sync["saturation"].as_f64()), (Some(104.0), Some(3.0), Some(90.0)));
    assert_eq!((colour_correct["gain"].as_f64(), colour_correct["pedestal"].as_f64(), colour_correct["rgb_clip"].as_bool(), colour_correct["clip"].as_str()), (Some(96.0), Some(-2.0), Some(true), Some("extended")));
    assert_eq!(channels_of(&channels).len(), 4);
    let status = send("GET", &join(&converter, "/api/v1/status"), None).unwrap();
    let live = frame_rate_converter_of(&status);
    assert_eq!(status.pointer("/converter/mode").and_then(Value::as_str), Some("blend"), "{status}");
    assert!(!live.input_state.is_empty() && !live.output_format.is_empty() && !live.mode_effective.is_empty(), "{live:?}");
    assert!(!engine.reply().frame_rate_converter.restart, "MODE is taken at once");
    drive(&mut engine, &[json!({"unit": "frc", "set": {"rate": "59.94", "delay_ms": 80}})]);
    assert!(engine.reply().frame_rate_converter.restart, "TARGET RATE and DELAY ask for a restart");
}
