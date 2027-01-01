// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the racks to the Tap host: the /api/racks routes, the devices, the signal path and the
//! start.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the racks. The host calls `plug` when it
//! starts.

use crate::path::hop;
use wbs_plugin::reply::{loads_object, unquote_plus};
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
            "/api/racks/pairs" => Some(Ok(json_reply(&crate::pairs()))),
            "/api/racks/gang" => Some(Ok(json_reply(&crate::gang::status()))),
            "/api/racks/video" => Some(Ok(json_reply(&crate::video::sources()))),
            // One module by URL (the SDP's a=x-wbs-control): GET /api/racks/M462B.2?on=true&lf_gain_db=3 sets what the
            // query names (on, source, key, key_db; any other name is a setting) and gives the module.
            p if p.starts_with("/api/racks/") && p.len() > "/api/racks/".len() => Some(by_url(&p["/api/racks/".len()..], query)),
            _ => None,
        }
    }

    /// Answers POST /api/racks. Why: the face of each module sends its changes with it.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/racks" => Some(loads_object(body).and_then(|fields| crate::post(&fields)).map(|answer| json_reply(&answer))),
            "/api/racks/gang" => Some(loads_object(body).and_then(|fields| crate::gang::post(&fields)).map(|answer| json_reply(&answer))),
            _ => None,
        }
    }
}

/// Does GET /api/racks/<id>?<settings>: it reads the query as POST /api/racks takes it. "true"/"on" and
/// "false"/"off" are booleans, and numbers are numbers. With no settings it only reads the module.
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
            "source" | "key" | "use" | "copy_to" => { fields.insert(key, Value::String(value)); }
            "on" | "key_db" => { fields.insert(key, parsed); }
            _ => { set.insert(key, parsed); }
        }
    }
    if !set.is_empty() {
        fields.insert("settings".into(), Value::Object(set));
    }
    // No settings: the GET only reads. It gives the module that is made, and makes none
    // (WardBeckSystems/WBSps.ca-Site-building-tools#41).
    if fields.is_empty() {
        return Ok(match crate::read(&id) {
            Some(module) => json_reply(&module),
            None => wbs_plugin::reply::json_error(404, &format!("{id} is not made; a GET with no settings makes no module")),
        });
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
    crate::gang::plug();
    wbs_plugin::path::provide(hop);
    APPS_OF_THE_RACKS.iter().for_each(wbs_plugin::shape::declare);
    wbs_plugin::shape::declare(&CROSSOVER);
    // The racks' modules receive again when the MXL (Media eXchange Layer) engine is up.
    wbs_plugin::spawn_named("racks-start", || {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
        crate::gang::start();
    });
}

/// The racks, as they declare themselves (plugin/src/shape.rs): each module's output `wbs-rack-<model>-<n>`, and the
/// M418 Crossover's ways `wbs-xov-<n>-<way>`. One application, "RACKS", declared once for each domain its modules are in.
/// The longest prefix wins (shape::app_of), so FILTERS takes every module that no other line names.
///
/// Why: each application that makes MXL flows declares its name, model and domain (the SDP contract). The bucket the
/// XTM (Ward-Beck XTM console) shows a module in is its domain (user, 2026-12-25: "split into Filters and Dynamics. The
/// noise reduction should fall under filters"; the GANGED DELAY: "i mean timing rack").
static APPS_OF_THE_RACKS: [wbs_plugin::shape::App; 6] = {
    use wbs_plugin::shape::{App, Domain};
    [
        // equalisers, filters, the echo and feedback cancellers, the shuffler; the M466S Noise Reduction, whose id begins as the
        // M466 compressor's does
        App { name: "RACKS", model: "M404", domain: Domain::Filters, flows: &["wbs-rack-", "wbs-rack-m466s"] },
        // compressors, limiters, de-essers, gates, levelers, expanders, trim
        App { name: "RACKS", model: "M466", domain: Domain::Dynamics, flows: &["wbs-rack-m406", "wbs-rack-m466", "wbs-rack-m467", "wbs-rack-m425"] },
        // the REVERB racks and the LONG DELAY
        App {
            name: "RACKS",
            model: "M465S",
            domain: Domain::Effects,
            flows: &["wbs-rack-m423", "wbs-rack-dly-1k", "wbs-rack-rbx30", "wbs-rack-remt", "wbs-rack-m465", "wbs-rack-m426", "wbs-rack-m427", "wbs-rack-m428", "wbs-rack-rma-404", "wbs-rack-sonic"],
        },
        // the GANGED DELAY's eight engines, M423.201 … M423.208
        App {
            name: "RACKS",
            model: "M423G",
            domain: Domain::Timing,
            flows: &["wbs-rack-m423-201", "wbs-rack-m423-202", "wbs-rack-m423-203", "wbs-rack-m423-204", "wbs-rack-m423-205", "wbs-rack-m423-206", "wbs-rack-m423-207", "wbs-rack-m423-208"],
        },
        // the loudspeakers' graphic equaliser and ambient compensator
        App { name: "RACKS", model: "M417", domain: Domain::Monitoring, flows: &["wbs-rack-m402g", "wbs-rack-m417"] },
        App { name: "RACKS", model: "CM-14", domain: Domain::Analyzers, flows: &["wbs-rack-cm-1"] },
    ]
};
static CROSSOVER: wbs_plugin::shape::App = wbs_plugin::shape::App {
    name: "CROSSOVER",
    model: "M418",
    domain: wbs_plugin::shape::Domain::Monitoring,
    flows: &["wbs-xov-"],
};

#[cfg(test)]
mod shape_tests {
    use wbs_plugin::shape::Domain;

    /// Each module's output is the racks', in the domain of its bucket; a crossover way is the crossover's.
    #[test]
    fn the_racks_declare_themselves() {
        super::APPS_OF_THE_RACKS.iter().for_each(wbs_plugin::shape::declare);
        wbs_plugin::shape::declare(&super::CROSSOVER);
        let of = |flow: &str| wbs_plugin::shape::app_of(flow).map(|app| (app.name, app.domain));
        let cases: [(Domain, &[&str]); 6] = [
            // the McCurdy filters and the noise reduction with them
            (Domain::Filters, &["M404", "M462P.1", "M462N", "M462D.2", "M462S", "M462T.4", "M402B", "M466S", "M466S.3", "M401F", "AEC-1.2", "CTC-1", "M468S"]),
            (Domain::Dynamics, &["M466", "M466.2", "M466C", "M466L.11", "M466X", "M466D", "M406B", "M406K", "M406L", "M467", "M467E", "M466R", "M425"]),
            (Domain::Effects, &["M423", "M423.2", "DLY-1K", "RBX30", "REMT", "M465M", "M465E", "M426", "M427", "M428", "RMA-404", "SONIC"]),
            (Domain::Timing, &["M423.201", "M423.208"]),
            (Domain::Monitoring, &["M402G", "M417"]),
            (Domain::Analyzers, &["CM-14", "CM-15"]),
        ];
        for (domain, models) in cases {
            for model in models {
                assert_eq!(of(&crate::out_flow_id(model)), Some(("RACKS", domain)), "{model}");
            }
        }
        assert_eq!(of(&crate::clerk::way_flow_id("M418.2", 3)), Some(("CROSSOVER", Domain::Monitoring)));
    }
}

#[cfg(test)]
mod address_tests {
    use wbs_plugin::Reply;

    /// A GET of a module address with no settings reads a module that is made and makes none; with settings it still
    /// sets, as the control address of a stream description does.
    #[test]
    fn a_get_with_no_settings_makes_no_module() {
        let status = |answer: wbs_plugin::RouteResult| match answer {
            Ok(Reply::Json(status, _)) => status,
            _ => 0,
        };
        assert!(crate::read("M462B.731").is_none());
        assert_eq!(status(super::by_url("M462B.731", "")), 404);
        assert!(crate::read("M462B.731").is_none(), "the GET made no module");
        assert_eq!(status(super::by_url("M462B.731", "on=false")), 200);
        assert!(crate::read("M462B.731").is_some(), "a GET with settings sets the module, as before");
        assert_eq!(status(super::by_url("M462B.731", "")), 200);
    }
}
