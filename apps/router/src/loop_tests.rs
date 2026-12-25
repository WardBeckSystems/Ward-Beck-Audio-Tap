// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The test of the loop refusal: a module that takes a router destination cannot feed that destination
//! (Ward-Beck-Audio-Tap#118).

use crate::{lock, post, router};
use serde_json::{json, Map, Value};
use wbs_plugin::path::Hop;

/// The paths of two modules: the first takes ROUTER OUT 6, the second takes ROUTER OUT 7.
/// Why: the POST asks the signal paths what feeds an input.
fn modules(flow: &str) -> Option<Hop> {
    match flow {
        "test-module-after-out-6" => Some(Hop::new().flow("wbs-router-out-6")),
        "test-module-after-out-7" => Some(Hop::new().flow("wbs-router-out-7")),
        _ => None,
    }
}

fn fields(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

/// Checks router to module to router, with one crosspoint, with the whole list, and through a second output.
#[test]
fn a_router_output_cannot_come_back_through_a_module() {
    wbs_plugin::path::provide(modules);
    wbs_plugin::path::provide(crate::plugin::hop);

    let refusal = post(&fields(json!({"out": 6, "flow": "test-module-after-out-6"}))).unwrap_err();
    assert_eq!(refusal, "test-module-after-out-6: not routed to ROUTER OUT 6, because it is already fed by ROUTER OUT 6 (a loop: feedback)");
    assert!(post(&fields(json!({"out": 6, "inputs": ["test-tone", "test-module-after-out-6"]}))).is_err());
    assert!(lock(router()).outputs[5].inputs.is_empty(), "a refused list changes nothing");

    // OUT 6 → module → OUT 7 is a straight path; OUT 7 → module → OUT 6 would then close the loop.
    post(&fields(json!({"out": 7, "flow": "test-module-after-out-6"}))).unwrap();
    assert!(post(&fields(json!({"out": 6, "flow": "test-module-after-out-7"}))).is_err());
    post(&fields(json!({"out": 7, "flow": "test-module-after-out-6", "on": false}))).unwrap();
    post(&fields(json!({"out": 6, "flow": "test-module-after-out-7"}))).unwrap();

    // A loop made from the module side is there already: it does not stop a change of the rest of the list.
    lock(router()).outputs[5].inputs = vec!["test-module-after-out-6".into()];
    post(&fields(json!({"out": 6, "inputs": ["test-module-after-out-6", "test-tone"]}))).unwrap();
}
