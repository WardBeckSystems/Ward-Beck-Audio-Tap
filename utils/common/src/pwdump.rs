// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The answer of `pw-dump`: the objects of the PipeWire graph.
//!
//! Why a separate file: the receivers and the pipeline inspector both read it, and its form has one trap (below).

use serde_json::Value;

/// Gives the objects of a `pw-dump` answer, each id once, as it was last. Empty when the text has no JSON (JavaScript Object Notation) array.
///
/// Why: when the graph changes while `pw-dump` runs (a stream starts, a module loads), it writes more than one array,
/// one after the other: the whole graph, and before or after it a short array for each change. A removed object comes
/// again as `{"id": n, "info": null}`. Read as one JSON value, the whole answer was refused, and a point said
/// "PipeWire did not answer" (Ward-Beck-Audio-Tap#55).
pub fn parse_pipewire_dump(text: &str) -> Vec<Value> {
    let mut objects: Vec<Value> = Vec::new();
    let mut at = std::collections::HashMap::new();
    // A cut or bad array ends the read; the arrays before it count.
    for array in serde_json::Deserializer::from_str(text).into_iter::<Vec<Value>>().map_while(Result::ok) {
        for object in array {
            let id = object["id"].as_i64();
            match at.get(&id) {
                Some(&index) => objects[index] = object,
                None => {
                    at.insert(id, objects.len());
                    objects.push(object);
                }
            }
        }
    }
    objects.retain(|object| !object["info"].is_null());
    objects
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_graph_that_changes_during_the_dump_is_read() {
        let text = r#"[ { "id": 7, "info": null } ]
[ { "id": 1, "info": {"n": 1} }, { "id": 2, "info": {"n": 2} }, { "id": 3, "info": {"n": 3} } ]
[ { "id": 2, "info": null } ]
[ { "id": 3, "info": {"n": 4} }, { "id": 5, "info": {"n": 5} } ]
"#;
        let got: Vec<(i64, i64)> = parse_pipewire_dump(text).iter().map(|object| (object["id"].as_i64().unwrap(), object["info"]["n"].as_i64().unwrap())).collect();
        assert_eq!(got, vec![(1, 1), (3, 4), (5, 5)]);
        assert!(parse_pipewire_dump("").is_empty());
        assert!(parse_pipewire_dump("can't connect: Host is down").is_empty());
    }
}
