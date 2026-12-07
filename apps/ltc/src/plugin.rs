// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The LTC generators plug in /api/ltc.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct LtcPlugin;

impl Plugin for LtcPlugin {
    fn name(&self) -> &'static str {
        "ltc"
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/ltc" => Some(Ok(json_reply(&crate::status()))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/ltc" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// Plug the LTC generators into the host: they write once the MXL engine is up.
pub fn plug() {
    wbs_plugin::register(&LtcPlugin);
    wbs_plugin::path::provide(hop);
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}

/// The signal path of an LTC generator's flow (wbs_plugin::path): the clock it reads, the code it writes.
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    if !flow.starts_with("wbs-ltc-") {
        return None;
    }
    let st = crate::status();
    for r in st["rates"].as_array()? {
        for g in r["gens"].as_array()? {
            if g["flow_id"] != flow {
                continue;
            }
            let rf = g["ref"].as_str().unwrap_or("");
            let clock = match rf {
                "utc" => "the MXL clock (PTP / TAI), shown as UTC".to_string(),
                "computer" => "the MXL clock (PTP / TAI), at this computer's local time zone".to_string(),
                "tai" => "the MXL clock (PTP / TAI), TAI with no leap seconds".to_string(),
                _ => format!("the MXL clock (PTP / TAI), UTC offset {}", crate::offset_text(r["offset_s"].as_i64().unwrap_or(0))),
            };
            let model = r["model"].as_str().unwrap_or("");
            let name = r["name"].as_str().unwrap_or("");
            return Some(
                Hop::new().step(format!("{model} LTC generator: SMPTE 12M linear timecode at {name}, read off {clock}, mono 48 kHz")),
            );
        }
    }
    None
}
