// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the racks to the Tap host: the /api/racks routes, the devices, the signal path and the
//! start.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the racks. The host calls `plug` when it
//! starts.

use crate::path::hop;
use wbs_plugin::reply::{loads_obj, unquote_plus};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The racks as a host plugin. Why: the host registers one value for each plugin.
struct RacksPlugin;

impl Plugin for RacksPlugin {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "racks"
    }
    /// Gives each rack module. Why: GET /api/plugins lists them.
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }

    /// Answers GET /api/racks, /api/racks/flows and /api/racks/<id>?<settings>.
    ///
    /// Why: the FILTERS and COMPRESSOR tabs read the racks, and the SDP (Session Description Protocol)'s control URL (Uniform Resource Locator) sets a module.
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/racks" => Some(Ok(json_reply(&crate::status()))),
            "/api/racks/flows" => Some(Ok(json_reply(&crate::flows()))),
            // One module by URL (the SDP's a=x-wbs-control): GET /api/racks/M462B.2?on=true&lf_gain_db=3 sets what the
            // query names (on, source, key, key_db; any other name is a setting) and gives the module.
            p if p.starts_with("/api/racks/") && p.len() > "/api/racks/".len() => Some(by_url(&p["/api/racks/".len()..], query)),
            _ => None,
        }
    }

    /// Answers POST /api/racks. Why: the face of each module sends its changes with it.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/racks" => Some(loads_obj(body).and_then(|fields| crate::post(&fields)).map(|answer| json_reply(&answer))),
            _ => None,
        }
    }
}

/// Does GET /api/racks/<id>?<settings>: it reads the query as POST /api/racks takes it. "true"/"on" and
/// "false"/"off" are booleans, and numbers are numbers.
///
/// Why: the SDP's control URL (a=x-wbs-control) must set a module with a GET only.
fn by_url(id: &str, query: &str) -> RouteResult {
    use serde_json::{Map, Value};
    let id = unquote_plus(id);
    let mut fields = Map::new();
    let mut set = Map::new();
    for part in query.split('&').filter(|part| !part.is_empty()) {
        let (key, value) = part.split_once('=').unwrap_or((part, ""));
        let (key, value) = (unquote_plus(key), unquote_plus(value));
        let parsed = match value.as_str() {
            "true" | "on" => Value::Bool(true),
            "false" | "off" => Value::Bool(false),
            _ => value.parse::<f64>().ok().and_then(|number| serde_json::Number::from_f64(number).map(Value::Number)).unwrap_or(Value::String(value.clone())),
        };
        match key.as_str() {
            "source" | "key" => { fields.insert(key, Value::String(value)); }
            "on" | "key_db" => { fields.insert(key, parsed); }
            _ => { set.insert(key, parsed); }
        }
    }
    if !set.is_empty() {
        fields.insert("settings".into(), Value::Object(set));
    }
    fields.insert("id".into(), Value::String(id));
    crate::post(&fields).map(|answer| json_reply(&answer))
}

/// Plugs the racks into the host: the routes, the signal path, and the start of the saved modules 3 s later.
///
/// Why: the host calls each crate's `plug` when it starts.
pub fn plug() {
    wbs_plugin::register(&RacksPlugin);
    crate::params::declare_models();
    wbs_plugin::path::provide(hop);
    wbs_plugin::shape::declare(&APP);
    wbs_plugin::shape::declare(&CROSSOVER);
    // The racks' modules receive again when the MXL (Media eXchange Layer) engine is up.
    wbs_plugin::spawn_named("racks-start", || {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}

/// The racks, as they declare themselves (plugin/src/shape.rs): each module's output `wbs-rack-<model>-<n>`, and the
/// M418 Crossover's ways `wbs-xov-<n>-<way>`.
///
/// Why: each application that makes MXL flows declares its name, model and domain (the SDP contract). The racks hold
/// many models; the FILTERS rack's first, the M404, names them.
static APP: wbs_plugin::shape::App = wbs_plugin::shape::App {
    name: "RACKS",
    model: "M404",
    domain: wbs_plugin::shape::Domain::Processing,
    flows: &["wbs-rack-"],
};
static CROSSOVER: wbs_plugin::shape::App = wbs_plugin::shape::App {
    name: "CROSSOVER",
    model: "M418",
    domain: wbs_plugin::shape::Domain::Processing,
    flows: &["wbs-xov-"],
};

#[cfg(test)]
mod shape_tests {
    /// A module's output and a crossover way are the racks'.
    #[test]
    fn the_racks_declare_themselves() {
        wbs_plugin::shape::declare(&super::APP);
        wbs_plugin::shape::declare(&super::CROSSOVER);
        let of = |flow: &str| wbs_plugin::shape::app_of(flow).map(|app| (app.name, app.domain));
        assert_eq!(of(&crate::out_flow_id("M462P.1")), Some(("RACKS", wbs_plugin::shape::Domain::Processing)));
        // the McCurdy filters (EQ155A, EQ155D, EQ150, three-band) are rack modules too: Processing, declared by the racks
        for model in ["M462N", "M462D.2", "M462S", "M462T.4"] {
            assert_eq!(of(&crate::out_flow_id(model)), Some(("RACKS", wbs_plugin::shape::Domain::Processing)), "{model}");
        }
        assert_eq!(of(&crate::worker::way_flow_id("M418.2", 3)), Some(("CROSSOVER", wbs_plugin::shape::Domain::Processing)));
    }
}
