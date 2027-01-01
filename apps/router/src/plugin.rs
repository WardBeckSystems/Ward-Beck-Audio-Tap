// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the router to the Tap host: /api/router, the router service and the signal-path step.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the router. The host calls `plug` when it
//! starts. The browser tab of the page (/api/ingest/browser-tab) is in wbs-browser, not here.

use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The router as a host plugin. Why: the host registers one value for each plugin.
struct RouterPlugin;

impl wbs_plugin::services::Router for RouterPlugin {
    /// Gives the router status. Why: other plugins read the routes through this service.
    fn status(&self) -> serde_json::Value {
        crate::status()
    }
}

impl Plugin for RouterPlugin {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "router"
    }
    /// Gives the outputs and the routed insert returns. Why: GET /api/plugins lists them.
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        let mut devices = crate::devices();
        devices.extend(crate::source_routes::devices());
        devices
    }

    /// Answers GET /api/router. Why: the XTM (Ward-Beck XTM console) ROUTER polls it.
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/router" => Some(Ok(json_reply(&crate::status()))),
            // the named sources and the lists of the studios (source_routes.rs)
            "/api/sources" => Some(Ok(json_reply(&sources_status(query)))),
            _ => None,
        }
    }

    /// Answers POST /api/router. Why: the XTM ROUTER sets the routes with it.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/router" => Some(loads_object(body).and_then(|fields| crate::post(&fields)).map(|answer| json_reply(&answer))),
            "/api/sources" => Some(loads_object(body).and_then(|fields| crate::source_routes::post(&fields)).map(|answer| json_reply(&answer))),
            _ => None,
        }
    }
}

/// The application, as it declares itself (wbs_plugin::shape). Why: the router outputs and the insert returns are its flows.
static APP: wbs_plugin::shape::App = wbs_plugin::shape::App { name: "ROUTER", model: "POD02", domain: wbs_plugin::shape::Domain::Inputs, flows: &["wbs-router-", "wbs-source-"] };

/// Gives GET /api/sources, with the preview of USE when the query asks: `?preview=2&show=arena:hockey`.
fn sources_status(query: &str) -> serde_json::Value {
    let value_of = |key: &str| query.split('&').find_map(|pair| pair.strip_prefix(key).and_then(|rest| rest.strip_prefix('='))).map(wbs_plugin::reply::unquote_plus);
    match value_of("preview").and_then(|studio| studio.parse::<usize>().ok()) {
        Some(studio) => crate::source_routes::preview(&value_of("show").unwrap_or_default(), studio),
        None => crate::source_routes::status(),
    }
}

/// Plugs the router into the host, offers the router service and the path step, and starts the router after 3 s.
/// Why: the host calls each crate's `plug` when it starts.
pub fn plug() {
    wbs_plugin::register(&RouterPlugin);
    wbs_plugin::services::provide_router(Box::new(RouterPlugin));
    wbs_plugin::path::provide(hop);
    wbs_plugin::params::declare(crate::source_routes::parameters());
    wbs_plugin::shape::declare(&APP);
    // The outputs are written when the MXL (Media eXchange Layer) engine is up.
    wbs_common::spawn_named("router-start", || {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}

/// Gives the signal-path step of a router destination (`wbs_plugin::path`): an output (OUT 1-12) or an insert return
/// (insert channel 1-128, insert SG 1-8, `PRE EQ` and POST FADER insert
/// channel 1-128), and the inputs that it sums.
/// Why: the signal-path view follows a flow back through the router. The insert returns are destinations too, so
/// they have a hop as well (else they show as islands on the signal map, XTM #25).
pub(crate) fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    if flow.starts_with("wbs-source-") {
        return crate::source_routes::hop(flow);
    }
    let destination = (1..=crate::DESTINATIONS).find(|candidate| crate::output_flow_id(*candidate) == flow)?;
    let state = crate::status();
    let output = &state["outputs"][destination - 1];
    let mut hop = Hop::new();
    let inputs: Vec<&str> = output["inputs"].as_array()?.iter().filter_map(|value| value.as_str()).collect();
    for flow in &inputs {
        hop = hop.flow(*flow);
    }
    let what = if inputs.is_empty() { "nothing routed (silence)".to_string() } else { format!("{} summed at unity, at their own sample index (0 samples late)", inputs.join(" + ")) };
    let name = match crate::destination_kind(destination) {
        ("out", number) => format!("ROUTER OUT {number}"),
        ("ins_ch", number) => format!("ROUTER INS CH {number}"),
        ("ins_pre_eq", number) => format!("ROUTER PRE EQ INS CH {number}"),
        ("ins_post", number) => format!("ROUTER POST INS CH {number}"),
        (_, number) => format!("ROUTER INS SG {number}"),
    };
    let gain = output["gain_decibels"].as_f64().filter(|decibels| *decibels != 0.0).map(|decibels| format!(", then {decibels:+} dB")).unwrap_or_default();
    let hop = hop.step(format!("{name}: {what}{gain}"));
    // Nothing routed: the destination waits for a source by design (idle on the signal map, XTM #25).
    Some(if inputs.is_empty() { hop.idle() } else { hop })
}

/// The unit test of the devices.
#[cfg(test)]
mod tests {
    use wbs_plugin::Plugin;

    /// Checks that the devices start with the twelve outputs, then the routed insert returns.
    #[test]
    fn devices_list_the_twelve_outputs() {
        let device_list = super::RouterPlugin.devices();
        // The insert returns follow only while they are routed (the other tests route some).
        let ids: Vec<String> = device_list.iter().take(crate::OUTPUTS).map(|device| device.id.clone()).collect();
        // the named sources follow the returns (source_routes.rs; another test declares some)
        assert!(device_list[crate::OUTPUTS..].iter().all(|device| (device.kind == "insert-return" && device.on) || device.kind == "named-source"));
        assert_eq!(ids, (1..=crate::OUTPUTS).map(|number| format!("rtr{number}")).collect::<Vec<_>>());
        assert_eq!((device_list[0].kind.as_str(), device_list[0].writes[0].as_str(), device_list[0].label.as_str()), ("router-output", "wbs-router-out-1", "ROUTER OUT 1"));
        assert!(!device_list[11].on && device_list[11].reads.is_empty());
    }

    /// Checks that an insert return has a hop: its routed input, or idle with nothing routed (XTM #25).
    #[test]
    fn insert_returns_have_a_hop() {
        let mut fields = serde_json::Map::new();
        fields.insert("ins_ch".into(), serde_json::json!(5));
        fields.insert("inputs".into(), serde_json::json!(["wbs-rack-m404"]));
        crate::post(&fields).unwrap();
        let hop = super::hop("wbs-router-ins-ch-5").unwrap();
        assert_eq!(hop.inputs, [wbs_plugin::path::Input::Flow("wbs-rack-m404".into())]);
        assert!(!hop.idle && hop.steps[0].starts_with("ROUTER INS CH 5: "));
        let hop = super::hop("wbs-router-ins-sg-7").unwrap();
        assert!(hop.idle && hop.inputs.is_empty());
        assert!(super::hop("wbs-router-ins-sg-9").is_none());
    }

    #[test]
    fn the_app_declares_itself() {
        wbs_plugin::shape::declare(&super::APP);
        let app = wbs_plugin::shape::app_of("wbs-router-out-1").unwrap();
        assert_eq!((app.name, app.domain.name()), ("ROUTER", "INPUTS"), "wbs-router-out-1");
        let app = wbs_plugin::shape::app_of("wbs-router-ins-sg-8").unwrap();
        assert_eq!((app.name, app.domain.name()), ("ROUTER", "INPUTS"), "wbs-router-ins-sg-8");
    }
}
