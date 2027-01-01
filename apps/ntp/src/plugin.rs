// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects NTP (Network Time Protocol) to the Tap host: the /api/ntp route, the NTP service and the start of the log threads.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the NTP reads. The host calls `plug`
//! when it starts. Other plugins get the NTP status through `services::Ntp`.

use serde_json::Value;
use wbs_plugin::{json_reply, services, Plugin, RouteResult};

/// NTP as a host plugin. Why: the host registers one value for each plugin.
struct Ntp;

impl Plugin for Ntp {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "ntp"
    }
    /// Starts the receipts thread and the standby probe thread. Why: the NTP log must fill with no page open.
    fn start(&self) {
        wbs_common::spawn_named("ntp-receipts", crate::receipts_loop);
        wbs_common::spawn_named("ntp-probes", crate::probes_loop);
        // which clock is followed, judged with no page open (XTM (Ward-Beck XTM console) issue 447)
        wbs_common::spawn_named("ntp-clock", crate::clock_source::looks_loop);
    }
    /// Answers GET /api/ntp. Why: the Timing tab polls it.
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/ntp" => Some(Ok(json_reply(&crate::report()))),
            "/api/clock-source" => Some(Ok(json_reply(&crate::clock_source::status()))),
            _ => None,
        }
    }
    /// Answers POST /api/clock-source: FIRST and RETURN. Why: the M319 and the parameters set them.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/clock-source").then(|| {
            let request = wbs_plugin::reply::loads_object(body)?;
            match crate::clock_source::post(&request) {
                Ok(shown) => Ok(json_reply(&shown)),
                // RETURN to a source that is not ready: 409, as the plan of the issue says
                Err((true, why)) => Ok(wbs_plugin::reply::refused(&why)),
                Err((false, why)) => Err(why),
            }
        })
    }
}

impl services::Ntp for Ntp {
    /// Gives the NTP status. Why: diagnostics and Sprockets read the NTP state through this service.
    fn status(&self) -> Value {
        crate::status()
    }
    /// Gives the clock source in use and its fall. Why: the fault list reads one alarm from it.
    fn clock_source(&self) -> Value {
        crate::clock_source::status()
    }
}

/// Plugs NTP into the host and offers the NTP service. Why: the host calls each crate's `plug` when it starts.
pub fn plug() {
    wbs_plugin::register(&Ntp);
    services::provide_ntp(Box::new(Ntp));
    wbs_plugin::params::declare(parameters());
}

/// The clock source as parameters (IS-12, IS-07, LOGIC, the control protocols). Why: XTM issue 447.
pub fn parameters() -> Vec<wbs_plugin::params::Parameter> {
    use wbs_plugin::params::Parameter;
    const ROUTE: &str = "/api/clock-source";
    vec![
        Parameter::options("ntp", "clock/source", "CLOCK · SOURCE IN USE", &["ptp", "reference_clock", "network_time", "internal", "unknown"]).read(ROUTE, "/in_use"),
        Parameter::text("ntp", "clock/words", "CLOCK · SOURCE IN USE, IN WORDS").read(ROUTE, "/words"),
        Parameter::boolean("ntp", "clock/fallen", "CLOCK · FALLEN").read(ROUTE, "/fallen"),
        Parameter::options("ntp", "clock/first", "CLOCK · FIRST SOURCE", &["ptp", "reference_clock", "network_time"]).read(ROUTE, "/first").write(ROUTE, r#"{"first": $v}"#).on_air(),
        Parameter::action("ntp", "clock/return", "CLOCK · RETURN TO THE FIRST SOURCE").write(ROUTE, r#"{"return": true}"#).on_air(),
    ]
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    /// Each parameter reads a value in GET /api/clock-source (also before the first look), and each write is JSON (JavaScript Object Notation).
    #[test]
    fn the_clock_parameters_read_and_write() {
        let status = crate::clock_source::status();
        assert_eq!((status["in_use"].as_str(), status["fallen"].as_bool()), (Some("unknown"), Some(false)));
        for parameter in super::parameters() {
            if let Some((_, pointer)) = &parameter.get {
                assert!(status.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
            }
            if let Some((_, body)) = &parameter.set {
                assert!(serde_json::from_str::<Value>(&body.replace("$v", "\"ptp\"")).is_ok(), "{}", parameter.path);
            }
        }
        assert_ne!(status["first"], json!("internal"));
    }
}
