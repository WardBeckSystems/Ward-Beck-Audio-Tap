// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the route. The work itself is tested in utils/audio-proxies.

use super::*;

/// Gives the status and the body of an answer.
fn answer(result: Option<RouteResult>) -> (u16, Value) {
    match result.expect("a route of this plugin").unwrap() {
        Reply::Json(status, body) => (status, serde_json::from_slice(&body).unwrap()),
        _ => panic!("not JSON"),
    }
}

/// The one test that uses the proxies of the Tap: with a cache folder of its own, and no recording.
#[test]
fn each_question_gets_its_status() {
    let folder = std::env::temp_dir().join(format!("wbs-proxies-route-{}", std::process::id()));
    std::env::set_var("WBS_PROXY_CACHE_DIR", &folder);
    let get = |path: &str, query: &str| answer(ProxiesPlugin.get(path, query));
    let post = |body: &str| answer(ProxiesPlugin.post("/api/proxies", body));
    let unknown = "uuid=0192e4a0-0000-7000-8000-000000000001";
    let (status, state) = get("/api/proxies", "");
    assert_eq!((status, &state["cache"]["recordings"]), (200, &json!(0)));
    for path in ["/api/proxies", "/api/proxies/peaks", "/api/proxies/picture", "/api/proxies/listening"] {
        assert_eq!(get(path, unknown).0, 404, "{path}");
        assert_eq!(get(path, "uuid=../../secret").0, 400, "{path}");
    }
    assert_eq!(get("/api/proxies/peaks", "").0, 400);
    assert_eq!(get("/api/proxies/peaks", &format!("{unknown}&from=-1")).0, 400);
    assert_eq!(get("/api/proxies/peaks", &format!("{unknown}&samples_per_point=300")).0, 400);
    assert_eq!(post("{}").0, 400);
    assert_eq!(post(r#"{"path": "/no/such/file.wav"}"#).0, 400);
    assert_eq!(post(r#"{"make": 5}"#).0, 400);
    assert_eq!(post(r#"{"make": "0192e4a0-0000-7000-8000-000000000001"}"#).0, 404);
    assert_eq!(post(r#"{"cancel": "0192e4a0-0000-7000-8000-000000000001"}"#), (200, json!({"cancelled": false})));
    assert_eq!(post(r#"{"clear": true}"#).0, 200);
    assert!(ProxiesPlugin.get("/api/proxies/other", "").is_none());
    assert!(!folder.exists(), "a question makes no folder");
}

#[test]
fn the_catalogue_has_every_route() {
    let paths: Vec<String> = ProxiesPlugin.endpoints().into_iter().map(|endpoint| endpoint.path).collect();
    for path in ["/api/proxies", "/api/proxies/peaks", "/api/proxies/picture", "/api/proxies/listening"] {
        assert!(paths.iter().any(|known| known == path), "{path} is not in {paths:?}");
    }
}
