// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of GATEWAYS for the Tap host: the route /api/gateways, the devices, the IS-12 parameters and the poll.
//!
//! Why a separate file: the connection to the host is one job, apart from the controller (lib.rs). The host calls
//! `plug` (host/Cargo.toml; racks.toml line `gateways = ["wbs-x-gateways"]`: one process an install can leave out).

use crate::{lists, Environment, Gateways};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use wbs_plugin::params::Param;
use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, Reply, RouteResult};

/// The one controller of the Tap, its settings in gateways.json beside the Tap log.
fn gw() -> &'static Gateways {
    static G: OnceLock<Gateways> = OnceLock::new();
    G.get_or_init(|| Gateways::load(wbs_log::log_path().with_file_name("gateways.json")))
}

/// True after the first `start`.
static STARTED: AtomicBool = AtomicBool::new(false);

/// Gives the SDP text of DISCOVERY's session `tag`, through the host's routes (DISCOVERY serves
/// /api/discovery/sdp/<tag>.sdp). Why: no crate depends on another; the host's registry joins them.
fn sdp_of(tag: &str) -> Option<String> {
    let r = wbs_plugin::route_get(&format!("/api/discovery/sdp/{tag}.sdp"), "")?.ok()?;
    match r {
        Reply::Raw(200, _, body) | Reply::Json(200, body) => String::from_utf8(body).ok().filter(|t| t.contains("v=0")),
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
        gw().devices()
    }
    fn start(&self) {
        if STARTED.swap(true, Ordering::AcqRel) {
            return;
        }
        wbs_plugin::spawn_named("gateways-poll", || loop {
            gw().refresh();
            std::thread::sleep(std::time::Duration::from_secs(1));
        });
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/gateways").then(|| Ok(json_reply(&gw().status_json())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/gateways").then(|| {
            let scan = || wbs_plugin::services::mxl().scan_all_domains();
            let env = Environment { scan: &scan, sdp: &sdp_of };
            loads_obj(body).and_then(|d| gw().post(&d, &env)).map(|v| json_reply(&v))
        })
    }
    fn check(&self) -> Result<String, String> {
        let l = gw().status().links;
        let on = [l.st2110.online, l.srt.online, l.sdi.online, l.intercom.online].iter().filter(|b| **b).count();
        Ok(format!("GATEWAYS: {on} of 4 MXL functions answer"))
    }
}

/// Registers the plugin and its parameters with the host.
pub fn plug() {
    wbs_plugin::register(&GatewaysPlugin);
    wbs_plugin::params::declare(params());
}

/// Gives every control of the bucket as an IS-12 parameter (each bool also an IS-07 tally).
///
/// Why: XTM #185: "each control is an IS-12 parameter of its Tap plugin; each lamp an IS-07 tally".
pub fn params() -> Vec<Param> {
    const M: &str = "gateways";
    const A: &str = "/api/gateways";
    let w = |k: &str, n: usize, f: &str| format!(r#"{{"{k}": {{"n": {n}, "{f}": $v}}}}"#);
    let mut p = Vec::new();
    for n in 1..=lists::ST2110 {
        let (r, l) = (|f: &str| format!("/st2110/{}/{f}", n - 1), |c: &str| format!("X760 ST 2110 {n} · {c}"));
        p.push(Param::text(M, format!("gateways/st2110/{n}/source"), l("SOURCE")).read(A, r("source")).write(A, w("st2110", n, "source")).on_air());
        p.push(Param::boolean(M, format!("gateways/st2110/{n}/enable"), l("ENABLE")).read(A, r("enable")).write(A, w("st2110", n, "enable")).on_air());
        p.push(Param::boolean(M, format!("gateways/st2110/{n}/red"), l("2022-7 RED")).read(A, r("red")).write(A, w("st2110", n, "red")));
        p.push(Param::boolean(M, format!("gateways/st2110/{n}/loss_p"), l("LOSS P")).read(A, r("loss_p")));
        p.push(Param::boolean(M, format!("gateways/st2110/{n}/loss_r"), l("LOSS R")).read(A, r("loss_r")));
    }
    for n in 1..=lists::SRT {
        let (r, l) = (|f: &str| format!("/srt/{}/{f}", n - 1), |c: &str| format!("X761 SRT {n} · {c}"));
        p.push(Param::options(M, format!("gateways/srt/{n}/direction"), l("IN/OUT"), &["ingest", "egress"]).read(A, r("direction")).write(A, w("srt", n, "direction")).on_air());
        p.push(Param::options(M, format!("gateways/srt/{n}/mode"), l("CALLER/LISTENER"), &["caller", "listener"]).read(A, r("mode")).write(A, w("srt", n, "mode")).on_air());
        p.push(Param::number(M, format!("gateways/srt/{n}/port"), l("PORT"), 1.0, 65535.0, "", 1.0).read(A, r("port")).write(A, w("srt", n, "port")).on_air());
        p.push(Param::text(M, format!("gateways/srt/{n}/host"), l("HOST")).read(A, r("host")).write(A, w("srt", n, "host")).on_air());
        p.push(Param::number(M, format!("gateways/srt/{n}/latency_ms"), l("LATENCY"), 20.0, 8000.0, "ms", 1.0).read(A, r("latency_ms")).write(A, w("srt", n, "latency_ms")).on_air());
        p.push(Param::boolean(M, format!("gateways/srt/{n}/enable"), l("ENABLE")).read(A, r("enable")).write(A, w("srt", n, "enable")).on_air());
        p.push(Param::text(M, format!("gateways/srt/{n}/source"), l("SOURCE")).read(A, r("source")).write(A, w("srt", n, "source")).on_air());
        p.push(Param::boolean(M, format!("gateways/srt/{n}/connected"), l("CONNECTED")).read(A, r("connected")));
        p.push(Param::number(M, format!("gateways/srt/{n}/bitrate"), l("BITRATE"), 0.0, 100000.0, "Mb/s", 0.01).read(A, r("bitrate_mbps")));
    }
    for n in 1..=lists::SDI {
        let (r, l) = (|f: &str| format!("/sdi/{}/{f}", n - 1), |c: &str| format!("X762 SDI {n} · {c}"));
        p.push(Param::options(M, format!("gateways/sdi/{n}/direction"), l("IN/OUT"), &["input", "output"]).read(A, r("direction")).write(A, w("sdi", n, "direction")).on_air());
        p.push(Param::options(M, format!("gateways/sdi/{n}/format"), l("FORMAT"), &lists::SDI_FORMATS).read(A, r("format")).write(A, w("sdi", n, "format")).on_air());
        p.push(Param::boolean(M, format!("gateways/sdi/{n}/enable"), l("ENABLE")).read(A, r("enable")).write(A, w("sdi", n, "enable")).on_air());
        p.push(Param::text(M, format!("gateways/sdi/{n}/source"), l("SOURCE")).read(A, r("source")).write(A, w("sdi", n, "source")).on_air());
        p.push(Param::boolean(M, format!("gateways/sdi/{n}/signal"), l("SIGNAL")).read(A, r("signal")));
    }
    let l = |c: &str| format!("X763 INTERCOM BRIDGE · {c}");
    p.push(Param::text(M, "gateways/intercom/talker", l("TALKER")).read(A, "/intercom/talker").write(A, r#"{"intercom": {"talker": $v}}"#));
    p.push(Param::boolean(M, "gateways/intercom/talk", l("TALK")).read(A, "/intercom/talk").write(A, r#"{"intercom": {"talk": $v}}"#).on_air());
    p.push(Param::boolean(M, "gateways/intercom/listen", l("LISTEN")).read(A, "/intercom/listen"));
    p.push(Param::boolean(M, "gateways/intercom/tally", l("TALLY OUT")).read(A, "/intercom/tally").write(A, r#"{"intercom": {"tally": $v}}"#));
    p
}
