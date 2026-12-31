// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the deliveries to the Tap host: /api/delivery.

use crate::desk::Desk;
use serde_json::Value;
use std::sync::OnceLock;
use wbs_plugin::reply::{json_error, loads_object};
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct DeliveryPlugin;

fn desk() -> &'static Desk {
    static DESK: OnceLock<Desk> = OnceLock::new();
    DESK.get_or_init(Desk::from_environment)
}

/// Gives the answer, or 400 with the reason.
fn answer(result: Result<Value, String>) -> RouteResult {
    Ok(result.map_or_else(|why| json_error(400, &why), |value| json_reply(&value)))
}

impl Plugin for DeliveryPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "delivery"
    }

    fn start(&self) {
        wbs_plugin::spawn_named("delivery", || desk().work());
    }

    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/delivery" => Some(answer(desk().get(query))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/delivery" => Some(answer(loads_object(body).and_then(|fields| desk().post(fields)))),
            _ => None,
        }
    }

    /// Keeps the bodies out of the log: a title or an audio model can have a name in it.
    fn quiet_post(&self, path: &str, _body: &str) -> bool {
        path == "/api/delivery"
    }
}

/// Plugs the deliveries into the host.
pub fn plug() {
    wbs_plugin::register(&DeliveryPlugin);
}
