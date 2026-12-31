// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the Console 1 surface: it plugs in /api/console1, declares the port choices as parameters and starts
//! the worker.

use crate::connection;
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct Console1;

impl Plugin for Console1 {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "console1"
    }
    fn start(&self) {
        connection::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/console1" => Some(Ok(json_reply(&connection::status()))),
            "/api/console1/claimed" => Some(Ok(json_reply(&connection::claimed()))),
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/console1").then(|| loads_object(body).and_then(|request| connection::control(&request)).map(|reply| json_reply(&reply)))
    }
}

/// Plugs the Console 1 surface into the host.
pub fn plug() {
    wbs_plugin::register(&Console1);
    wbs_plugin::params::declare(params());
}

/// Gives the four port choices as parameters.
fn params() -> Vec<wbs_plugin::params::Parameter> {
    use wbs_plugin::params::Parameter;
    const PATH: &str = "/api/console1";
    let mut list = Vec::new();
    for (unit, label) in [("strip", "CONSOLE 1"), ("fader", "CONSOLE 1 FADER")] {
        for (side, word) in [("in", "INPUT"), ("out", "OUTPUT")] {
            list.push(Parameter::text("console1", format!("console1/{unit}/{side}"), format!("{label} · {word}")).read(PATH, format!("/{unit}/{side}")).write(PATH, format!(r#"{{"unit": "{unit}", "{side}": $v}}"#)));
        }
    }
    list
}
