// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the question, with a catalogue of the test in the place of the real one.

use super::*;
use serde_json::json;
use std::sync::Mutex;
use wbs_plugin::{Plugin, RouteResult};

const ASSET: &str = "019b7212-0000-7000-8000-000000000001";
const OTHER: &str = "019b7212-0000-7000-8000-000000000002";

/// What the catalogue of the test answers, and what it was asked.
static ANSWER: Mutex<Option<Result<(u16, Value), String>>> = Mutex::new(None);
static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Catalogue;

impl Plugin for Catalogue {
    fn name(&self) -> &'static str {
        "catalogue"
    }

    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        assert_eq!(path, "/api/catalogue");
        ASKED.lock().unwrap().push(query.into());
        let answer = ANSWER.lock().unwrap().clone()?;
        Some(answer.map(|(status, body)| Reply::Json(status, body.to_string().into_bytes())))
    }
}

/// One test, as there is one catalogue for the program.
#[test]
fn only_a_plain_yes_lets_a_file_go() {
    let file = File { uuid: Some(ASSET), source: Some(OTHER), path: Some(Path::new("/a b/ü&x=1.wav")) };
    assert!(may_go(&file).unwrap_err().contains("does not run"), "no catalogue");
    wbs_plugin::register(&Catalogue);
    assert!(may_go(&file).unwrap_err().contains("does not run"));
    assert_eq!(ASKED.lock().unwrap()[0], format!("held={ASSET}&source={OTHER}&path=/a%20b/%C3%BC%26x%3D1.wav"));
    let yes = json!({"asset": ASSET, "may_go": true, "reason": null});
    for (answer, expected) in [
        (Err("cut off".to_string()), "does not answer: cut off"),
        (Ok((503, json!({"error": "the catalogue is damaged"}))), "the catalogue is damaged"),
        (Ok((503, json!({"answers": [yes]}))), "another form"),
        // An older catalogue gives its state for a question that it does not know.
        (Ok((200, json!({"state": "ready", "assets": 5}))), "another form"),
        (Ok((200, json!("yes"))), "another form"),
        (Ok((200, json!({"answers": []}))), "did not answer for it"),
        (Ok((200, json!({"answers": [{"asset": OTHER, "may_go": true}]}))), "did not answer for it"),
        (Ok((200, json!({"answers": [{"asset": ASSET}]}))), "under a legal hold"),
        (Ok((200, json!({"answers": [{"asset": ASSET, "may_go": "true"}]}))), "under a legal hold"),
        (Ok((200, json!({"answers": [{"asset": ASSET, "may_go": true, "reason": "held"}]}))), "held"),
        (Ok((200, json!({"answers": [{"asset": ASSET, "may_go": false, "reason": "the hold 7"}]}))), "the hold 7"),
    ] {
        *ANSWER.lock().unwrap() = Some(answer);
        let reason = may_go(&file).unwrap_err();
        assert!(reason.contains(expected), "{reason}");
        assert_eq!(which_may_go(&[ASSET.into()])[ASSET], Err(reason));
    }
    *ANSWER.lock().unwrap() = Some(Ok((200, json!({"answers": [yes, {"asset": "unknown", "may_go": true}]}))));
    assert_eq!((may_go(&file), may_go(&File::default())), (Ok(()), Ok(())));
    // Many assets are asked in parts, and one without an answer stays.
    ASKED.lock().unwrap().clear();
    let mut many: Vec<String> = (100..350).map(|number| format!("019b7212-0000-7000-8000-0000000{number:05}")).collect();
    many.push(ASSET.into());
    let results = which_may_go(&many);
    assert_eq!((ASKED.lock().unwrap().len(), results.len(), results.values().filter(|result| result.is_ok()).count()), (3, 251, 1));
}
