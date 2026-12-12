// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The router's outputs plug in /api/router; the page's browser tab comes in on /api/ingest/browser-tab (ingest.rs).

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, Reply, RouteResult};

struct RouterPlugin;

impl wbs_plugin::services::Router for RouterPlugin {
    fn status(&self) -> serde_json::Value {
        crate::status()
    }
}

impl Plugin for RouterPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "router"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/router" => Some(Ok(json_reply(&crate::status()))),
            "/api/ingest/browser-tab" => Some(Ok(json_reply(&crate::ingest::status()))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/router" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }

    fn post_bytes(&self, path: &str, body: &[u8]) -> Option<RouteResult> {
        match path {
            "/api/ingest/browser-tab" => Some(crate::ingest::post(body).map(|_| Reply::Empty(204))),
            _ => None,
        }
    }
}

/// Plug the router into the host.
pub fn plug() {
    wbs_plugin::register(&RouterPlugin);
    wbs_plugin::services::provide_router(Box::new(RouterPlugin));
    wbs_plugin::path::provide(hop);
    // the outputs are written once the MXL engine is up
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}

/// The signal path of a router output (wbs_plugin::path): the inputs it sums.
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    if flow == crate::ingest::TAB_FLOW {
        return Some(Hop::new().step("BROWSER TAB: the XTM page's shared tab, sent by the page (POST /api/ingest/browser-tab)"));
    }
    let n: usize = flow.strip_prefix("wbs-router-out-")?.parse().ok().filter(|n| (1..=crate::OUTS).contains(n))?;
    let st = crate::status();
    let o = &st["outputs"][n - 1];
    let mut h = Hop::new();
    let ins: Vec<&str> = o["inputs"].as_array()?.iter().filter_map(|v| v.as_str()).collect();
    for f in &ins {
        h = h.flow(*f);
    }
    let what = if ins.is_empty() { "nothing routed (silence)".to_string() } else { format!("{} summed at unity, at their own sample index (0 samples late)", ins.join(" + ")) };
    Some(h.step(format!("ROUTER OUT {n}: {what}")))
}

#[cfg(test)]
mod tests {
    use wbs_plugin::Plugin;

    #[test]
    fn devices_list_the_twelve_outputs() {
        let d = super::RouterPlugin.devices();
        // the insert returns follow only while routed (the other tests route some)
        let ids: Vec<String> = d.iter().take(crate::OUTS).map(|d| d.id.clone()).collect();
        assert!(d[crate::OUTS..].iter().all(|d| d.kind == "insert-return" && d.on));
        assert_eq!(ids, (1..=crate::OUTS).map(|n| format!("rtr{n}")).collect::<Vec<_>>());
        assert_eq!((d[0].kind.as_str(), d[0].writes[0].as_str(), d[0].label.as_str()), ("router-output", "wbs-router-out-1", "ROUTER OUT 1"));
        assert!(!d[11].on && d[11].reads.is_empty());
    }
}
