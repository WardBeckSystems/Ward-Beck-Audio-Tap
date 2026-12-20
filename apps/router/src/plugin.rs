// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the router to the Tap host: /api/router, the router service and the signal-path step.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the router. The host calls `plug` when it
//! starts. The browser tab of the page (/api/ingest/browser-tab) is in wbs-browser, not here.

use wbs_plugin::reply::loads_obj;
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
        crate::devices()
    }

    /// Answers GET /api/router. Why: the XTM ROUTER polls it.
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/router" => Some(Ok(json_reply(&crate::status()))),
            _ => None,
        }
    }

    /// Answers POST /api/router. Why: the XTM ROUTER sets the routes with it.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/router" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// The application, as it declares itself (wbs_plugin::shape). Why: the router outputs and the insert returns are its flows.
static APP: wbs_plugin::shape::App = wbs_plugin::shape::App { name: "ROUTER", model: "POD02", domain: wbs_plugin::shape::Domain::Inputs, flows: &["wbs-router-"] };

/// Plugs the router into the host, offers the router service and the path step, and starts the router after 3 s.
/// Why: the host calls each crate's `plug` when it starts.
pub fn plug() {
    wbs_plugin::register(&RouterPlugin);
    wbs_plugin::services::provide_router(Box::new(RouterPlugin));
    wbs_plugin::path::provide(hop);
    wbs_plugin::shape::declare(&APP);
    // The outputs are written when the MXL engine is up.
    wbs_common::spawn_named("router-start", || {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}

/// Gives the signal-path step of a router destination (`wbs_plugin::path`): an output (OUT 1-12) or an insert return
/// (INS CH 1-128, INS SG 1-8), and the inputs that it sums.
/// Why: the signal-path view follows a flow back through the router. The insert returns are destinations too, so
/// they have a hop as well (else they show as islands on the signal map, XTM #25).
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    let n = (1..=crate::DESTS).find(|n| crate::out_id(*n) == flow)?;
    let st = crate::status();
    let o = &st["outputs"][n - 1];
    let mut h = Hop::new();
    let ins: Vec<&str> = o["inputs"].as_array()?.iter().filter_map(|v| v.as_str()).collect();
    for f in &ins {
        h = h.flow(*f);
    }
    let what = if ins.is_empty() { "nothing routed (silence)".to_string() } else { format!("{} summed at unity, at their own sample index (0 samples late)", ins.join(" + ")) };
    let name = match crate::dest_kind(n) {
        ("out", k) => format!("ROUTER OUT {k}"),
        ("ins_ch", k) => format!("ROUTER INS CH {k}"),
        (_, k) => format!("ROUTER INS SG {k}"),
    };
    let h = h.step(format!("{name}: {what}"));
    // Nothing routed: the destination waits for a source by design (idle on the signal map, XTM #25).
    Some(if ins.is_empty() { h.idle() } else { h })
}

/// The unit test of the devices.
#[cfg(test)]
mod tests {
    use wbs_plugin::Plugin;

    /// Checks that the devices start with the twelve outputs, then the routed insert returns.
    #[test]
    fn devices_list_the_twelve_outputs() {
        let d = super::RouterPlugin.devices();
        // The insert returns follow only while they are routed (the other tests route some).
        let ids: Vec<String> = d.iter().take(crate::OUTS).map(|d| d.id.clone()).collect();
        assert!(d[crate::OUTS..].iter().all(|d| d.kind == "insert-return" && d.on));
        assert_eq!(ids, (1..=crate::OUTS).map(|n| format!("rtr{n}")).collect::<Vec<_>>());
        assert_eq!((d[0].kind.as_str(), d[0].writes[0].as_str(), d[0].label.as_str()), ("router-output", "wbs-router-out-1", "ROUTER OUT 1"));
        assert!(!d[11].on && d[11].reads.is_empty());
    }

    /// Checks that an insert return has a hop: its routed input, or idle with nothing routed (XTM #25).
    #[test]
    fn insert_returns_have_a_hop() {
        let mut d = serde_json::Map::new();
        d.insert("ins_ch".into(), serde_json::json!(5));
        d.insert("inputs".into(), serde_json::json!(["wbs-rack-m404"]));
        crate::post(&d).unwrap();
        let h = super::hop("wbs-router-ins-ch-5").unwrap();
        assert_eq!(h.inputs, [wbs_plugin::path::Input::Flow("wbs-rack-m404".into())]);
        assert!(!h.idle && h.steps[0].starts_with("ROUTER INS CH 5: "));
        let h = super::hop("wbs-router-ins-sg-7").unwrap();
        assert!(h.idle && h.inputs.is_empty());
        assert!(super::hop("wbs-router-ins-sg-9").is_none());
    }

    #[test]
    fn the_app_declares_itself() {
        wbs_plugin::shape::declare(&super::APP);
        let a = wbs_plugin::shape::app_of("wbs-router-out-1").unwrap();
        assert_eq!((a.name, a.domain.name()), ("ROUTER", "INPUTS"), "wbs-router-out-1");
        let a = wbs_plugin::shape::app_of("wbs-router-ins-sg-8").unwrap();
        assert_eq!((a.name, a.domain.name()), ("ROUTER", "INPUTS"), "wbs-router-ins-sg-8");
    }
}
