// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of GATEWAYS for the Tap host: the route /api/gateways, the devices, the IS-12 parameters and the poll.
//!
//! Why a separate file: the connection to the host is one job, apart from the controller (lib.rs). The host calls
//! `plug` (host/Cargo.toml; racks.toml line `gateways = ["wbs-x-gateways"]`: one process an install can leave out).

use crate::{lists, Environment, Gateways};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use wbs_plugin::params::Parameter;
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, Reply, RouteResult};

/// The one controller of the Tap, its settings in gateways.json beside the Tap log.
fn gateways() -> &'static Gateways {
    static GATEWAYS: OnceLock<Gateways> = OnceLock::new();
    GATEWAYS.get_or_init(|| Gateways::load(wbs_log::log_path().with_file_name("gateways.json")))
}

/// True after the first `start`.
static STARTED: AtomicBool = AtomicBool::new(false);

/// Gives the SDP (Session Description Protocol) text of DISCOVERY's session `tag`, through the host's routes (DISCOVERY serves
/// /api/discovery/sdp/<tag>.sdp). Why: no crate depends on another; the host's registry joins them.
fn sdp_of(tag: &str) -> Option<String> {
    let reply = wbs_plugin::route_get(&format!("/api/discovery/sdp/{tag}.sdp"), "")?.ok()?;
    match reply {
        Reply::Raw(200, _, body) | Reply::Json(200, body) => String::from_utf8(body).ok().filter(|text| text.contains("v=0")),
        _ => None,
    }
}

/// The plugin.
struct GatewaysPlugin;

impl Plugin for GatewaysPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "gateways"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        gateways().devices()
    }
    fn start(&self) {
        if STARTED.swap(true, Ordering::AcqRel) {
            return;
        }
        wbs_plugin::spawn_named("gateways-poll", || loop {
            gateways().refresh();
            std::thread::sleep(std::time::Duration::from_secs(1));
        });
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/gateways").then(|| Ok(json_reply(&gateways().status_json())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/gateways").then(|| {
            let scan = || wbs_plugin::services::mxl().scan_all_domains();
            let environment = Environment { scan: &scan, sdp: &sdp_of };
            loads_object(body).and_then(|fields| gateways().post(&fields, &environment)).map(|answer| json_reply(&answer))
        })
    }
    fn check(&self) -> Result<String, String> {
        let links = gateways().status().links;
        let on = [links.st2110.online, links.srt.online, links.sdi.online, links.intercom.online].iter().filter(|online| **online).count();
        Ok(format!("GATEWAYS: {on} of 4 MXL functions answer"))
    }
}

/// Registers the plugin and its parameters with the host.
pub fn plug() {
    wbs_plugin::register(&GatewaysPlugin);
    wbs_plugin::params::declare(params());
}

/// Gives every control of the bucket as an IS-12 parameter (each boolean also an IS-07 tally).
///
/// Why: XTM (Ward-Beck XTM console) #185: "each control is an IS-12 parameter of its Tap plugin; each lamp an IS-07 tally".
pub fn params() -> Vec<Parameter> {
    const MODULE: &str = "gateways";
    const API: &str = "/api/gateways";
    let write_body = |kind: &str, number: usize, field: &str| format!(r#"{{"{kind}": {{"n": {number}, "{field}": $v}}}}"#);
    let mut parameters = Vec::new();
    for number in 1..=lists::ST2110 {
        let (read_pointer, label_of) = (|field: &str| format!("/st2110/{}/{field}", number - 1), |control: &str| format!("X760 ST 2110 {number} · {control}"));
        parameters.push(Parameter::text(MODULE, format!("gateways/st2110/{number}/source"), label_of("SOURCE")).read(API, read_pointer("source")).write(API, write_body("st2110", number, "source")).on_air());
        parameters.push(Parameter::boolean(MODULE, format!("gateways/st2110/{number}/enable"), label_of("ENABLE")).read(API, read_pointer("enable")).write(API, write_body("st2110", number, "enable")).on_air());
        parameters.push(Parameter::boolean(MODULE, format!("gateways/st2110/{number}/red"), label_of("2022-7 RED")).read(API, read_pointer("red")).write(API, write_body("st2110", number, "red")));
        parameters.push(Parameter::boolean(MODULE, format!("gateways/st2110/{number}/loss_p"), label_of("LOSS P")).read(API, read_pointer("loss_p")));
        parameters.push(Parameter::boolean(MODULE, format!("gateways/st2110/{number}/loss_r"), label_of("LOSS R")).read(API, read_pointer("loss_r")));
    }
    for number in 1..=lists::SRT {
        let (read_pointer, label_of) = (|field: &str| format!("/srt/{}/{field}", number - 1), |control: &str| format!("X761 SRT {number} · {control}"));
        parameters.push(Parameter::options(MODULE, format!("gateways/srt/{number}/direction"), label_of("IN/OUT"), &["ingest", "egress"]).read(API, read_pointer("direction")).write(API, write_body("srt", number, "direction")).on_air());
        parameters.push(Parameter::options(MODULE, format!("gateways/srt/{number}/mode"), label_of("CALLER/LISTENER"), &["caller", "listener"]).read(API, read_pointer("mode")).write(API, write_body("srt", number, "mode")).on_air());
        parameters.push(Parameter::number(MODULE, format!("gateways/srt/{number}/port"), label_of("PORT"), 1.0, 65535.0, "", 1.0).read(API, read_pointer("port")).write(API, write_body("srt", number, "port")).on_air());
        parameters.push(Parameter::text(MODULE, format!("gateways/srt/{number}/host"), label_of("HOST")).read(API, read_pointer("host")).write(API, write_body("srt", number, "host")).on_air());
        parameters.push(Parameter::number(MODULE, format!("gateways/srt/{number}/latency_ms"), label_of("LATENCY"), 20.0, 8000.0, "ms", 1.0).read(API, read_pointer("latency_ms")).write(API, write_body("srt", number, "latency_ms")).on_air());
        parameters.push(Parameter::boolean(MODULE, format!("gateways/srt/{number}/enable"), label_of("ENABLE")).read(API, read_pointer("enable")).write(API, write_body("srt", number, "enable")).on_air());
        parameters.push(Parameter::text(MODULE, format!("gateways/srt/{number}/source"), label_of("SOURCE")).read(API, read_pointer("source")).write(API, write_body("srt", number, "source")).on_air());
        parameters.push(Parameter::boolean(MODULE, format!("gateways/srt/{number}/connected"), label_of("CONNECTED")).read(API, read_pointer("connected")));
        parameters.push(Parameter::number(MODULE, format!("gateways/srt/{number}/bitrate"), label_of("BITRATE"), 0.0, 100000.0, "Mb/s", 0.01).read(API, read_pointer("bitrate_mbps")));
    }
    for number in 1..=lists::SDI {
        let (read_pointer, label_of) = (|field: &str| format!("/sdi/{}/{field}", number - 1), |control: &str| format!("X762 SDI {number} · {control}"));
        parameters.push(Parameter::options(MODULE, format!("gateways/sdi/{number}/direction"), label_of("IN/OUT"), &["input", "output"]).read(API, read_pointer("direction")).write(API, write_body("sdi", number, "direction")).on_air());
        parameters.push(Parameter::options(MODULE, format!("gateways/sdi/{number}/format"), label_of("FORMAT"), &lists::SDI_FORMATS).read(API, read_pointer("format")).write(API, write_body("sdi", number, "format")).on_air());
        parameters.push(Parameter::boolean(MODULE, format!("gateways/sdi/{number}/enable"), label_of("ENABLE")).read(API, read_pointer("enable")).write(API, write_body("sdi", number, "enable")).on_air());
        parameters.push(Parameter::text(MODULE, format!("gateways/sdi/{number}/source"), label_of("SOURCE")).read(API, read_pointer("source")).write(API, write_body("sdi", number, "source")).on_air());
        parameters.push(Parameter::boolean(MODULE, format!("gateways/sdi/{number}/signal"), label_of("SIGNAL")).read(API, read_pointer("signal")));
    }
    let label_of = |control: &str| format!("X763 INTERCOM BRIDGE · {control}");
    parameters.push(Parameter::text(MODULE, "gateways/intercom/talker", label_of("TALKER")).read(API, "/intercom/talker").write(API, r#"{"intercom": {"talker": $v}}"#));
    parameters.push(Parameter::boolean(MODULE, "gateways/intercom/talk", label_of("TALK")).read(API, "/intercom/talk").write(API, r#"{"intercom": {"talk": $v}}"#).on_air());
    parameters.push(Parameter::boolean(MODULE, "gateways/intercom/listen", label_of("LISTEN")).read(API, "/intercom/listen"));
    parameters.push(Parameter::boolean(MODULE, "gateways/intercom/tally", label_of("TALLY OUT")).read(API, "/intercom/tally").write(API, r#"{"intercom": {"tally": $v}}"#));
    parameters.push(Parameter::number(MODULE, "gateways/intercom/tally_index", label_of("TALLY INDEX"), 0.0, 65534.0, "", 1.0).read(API, "/intercom/tally_index"));
    parameters
}
