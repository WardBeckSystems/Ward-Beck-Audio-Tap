// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The camera model is set once for the PTZ (Pan-Tilt-Zoom) and the CCU (Camera Control Unit) buckets
//! (XTM.WBSps.ca#194): both plugins in one process, as in the host, with a stand-in camera address on the loopback.

use serde_json::{json, Value};

/// POSTs to a plugin and requires that it answers.
fn post(path: &str, body: Value) {
    assert!(matches!(wbs_plugin::route_post(path, &body.to_string()), Some(Ok(_))), "{path} {body}");
}

/// The reply of GET `path`.
fn get(path: &str) -> Value {
    match wbs_plugin::route_get(path, "") {
        Some(Ok(wbs_plugin::Reply::Json(_, bytes))) => serde_json::from_slice(&bytes).unwrap(),
        _ => panic!("no reply from {path}"),
    }
}

/// The models of PTZ camera 1 and CCU camera 2.
fn models() -> (String, String) {
    (get("/api/ptz")["cameras"]["1"]["model"].as_str().unwrap().into(), get("/api/ccu")["cams"][1]["link"]["model"].as_str().unwrap().into())
}

#[test]
fn a_model_set_in_one_bucket_is_set_in_the_other() {
    std::env::set_var("WBS_DRY_RUN", "1");
    wbs_ptz::plug();
    wbs_x_ccu::plug();
    // nothing listens at these ports: only the settings are under test
    post("/api/ptz", json!({"add": {"address": "127.0.0.1:59181"}}));
    post("/api/ccu", json!({"cam": 2, "link": {"visca": "127.0.0.1:59182"}}));
    // set on the CCU, it reaches the PTZ camera at the same host
    post("/api/ccu", json!({"cam": 2, "link": {"model": "sony-brc-x400"}}));
    assert_eq!(models(), ("sony-brc-x400".to_string(), "sony-brc-x400".to_string()));
    // set on the PTZ bucket, it reaches the CCU
    post("/api/ptz", json!({"camera": 1, "model": "sony-ilme-fr7"}));
    assert_eq!(models(), ("sony-ilme-fr7".to_string(), "sony-ilme-fr7".to_string()));
    // a camera added again with no model named takes the CCU's
    post("/api/ptz", json!({"remove": 1}));
    post("/api/ptz", json!({"add": {"address": "127.0.0.1:59181"}}));
    let cameras = get("/api/ptz")["cameras"].clone();
    assert!(cameras.as_object().unwrap().values().all(|camera| camera["model"] == "sony-ilme-fr7"), "{cameras}");
    // a CCU camera linked with no model named takes the PTZ camera's
    post("/api/ccu", json!({"cam": 3, "link": {"visca": "127.0.0.1:59183"}}));
    assert_eq!(get("/api/ccu")["cams"][2]["link"]["model"], "sony-ilme-fr7");
    // another host is another camera
    post("/api/ccu", json!({"cam": 4, "link": {"visca": "127.0.0.2:59184", "model": "sony-brc-x1000"}}));
    let cameras = get("/api/ptz")["cameras"].clone();
    assert!(cameras.as_object().unwrap().values().all(|camera| camera["model"] == "sony-ilme-fr7"), "{cameras}");
}
