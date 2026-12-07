// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! MICROCOM plugs in /api/microcom (the engine's operator sessions over HTTP).

use serde_json::{json, Value};
use wbs_plugin::reply::{json_error, loads_obj, qs_first};
use wbs_plugin::{Plugin, Reply, RouteResult};

struct Microcom;

/// 200 with compact JSON (snapshots are large).
fn reply(v: &Value) -> Reply {
    Reply::Json(200, serde_json::to_vec(v).unwrap_or_default())
}

fn no_such(id: u64) -> Reply {
    json_error(404, &format!("no MicroCOM connection {id}: open a new one"))
}

fn id_of(v: Option<&Value>) -> Option<u64> {
    match v? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

impl Plugin for Microcom {
    fn name(&self) -> &'static str {
        "microcom"
    }
    fn start(&self) {
        crate::start();
    }
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/microcom" => Some(Ok(reply(&crate::host().status()))),
            "/api/microcom/poll" => Some(Ok(match qs_first(query, "id").and_then(|s| s.trim().parse::<u64>().ok()) {
                None => json_error(400, "poll needs ?id=<connection>"),
                Some(id) => match crate::host().poll(id) {
                    Some(msgs) => reply(&json!({"msgs": msgs})),
                    None => no_such(id),
                },
            })),
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        if !matches!(path, "/api/microcom/open" | "/api/microcom/send" | "/api/microcom/close") {
            return None;
        }
        let o = match loads_obj(body) {
            Ok(o) => o,
            Err(e) => return Some(Ok(json_error(400, &e))),
        };
        Some(Ok(match path {
            "/api/microcom/open" => {
                let (id, msgs) = crate::host().open();
                reply(&json!({"id": id, "msgs": msgs}))
            }
            _ => match id_of(o.get("id")) {
                None => json_error(400, "send {\"id\": <connection>, ...}"),
                Some(id) if path.ends_with("/close") => {
                    crate::host().close(id);
                    reply(&json!({"ok": true}))
                }
                Some(id) => match o.get("data") {
                    None => json_error(400, "send {\"id\": n, \"data\": <message>}"),
                    Some(data) => match crate::host().send(id, data) {
                        Some(msgs) => reply(&json!({"msgs": msgs})),
                        None => no_such(id),
                    },
                },
            },
        }))
    }
}

/// Plug the MicroCOM matrix engine into the host.
pub fn plug() {
    wbs_plugin::register(&Microcom);
}
