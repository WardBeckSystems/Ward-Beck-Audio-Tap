// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of TEST SIGNALS for the Tap host: the route /api/tsig, the four devices, the IS-12 parameters and the
//! poll of the functions.
//!
//! Why a separate file: the connection to the host is one job, apart from the controller (lib.rs). The host calls
//! `plug` (host/Cargo.toml, racks.toml line `tsig = ["wbs-x-tsig"]`: one process, so an install can leave it out).

use crate::{catalog, Tsig};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use wbs_plugin::params::Param;
use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The one controller of the Tap, its settings in tsig.json beside the Tap log.
fn tsig() -> &'static Tsig {
    static T: OnceLock<Tsig> = OnceLock::new();
    T.get_or_init(|| Tsig::load(wbs_log::log_path().with_file_name("tsig.json")))
}

/// True after the first `start`. Why: the host may call it more than once; one poll thread.
static STARTED: AtomicBool = AtomicBool::new(false);

/// The plugin. Why: the host finds the route, the devices and the start through the `Plugin` trait.
struct TsigPlugin;

impl Plugin for TsigPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "tsig"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        tsig().devices()
    }
    fn start(&self) {
        if STARTED.swap(true, Ordering::AcqRel) {
            return;
        }
        // Each second: the functions are read here, so that GET never waits on the network and the lamps (IS-07)
        // follow the functions with no page open.
        wbs_plugin::spawn_named("tsig-poll", || loop {
            tsig().refresh();
            std::thread::sleep(std::time::Duration::from_secs(1));
        });
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/tsig").then(|| Ok(json_reply(&tsig().status_json())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/tsig").then(|| {
            loads_obj(body).and_then(|d| tsig().post(&d, &|| wbs_plugin::services::mxl().scan_all_domains())).map(|v| json_reply(&v))
        })
    }
    fn check(&self) -> Result<String, String> {
        let st = tsig().status();
        let on = [st.links.player.online, st.links.avgen.online, st.links.avana.online].iter().filter(|b| **b).count();
        Ok(format!("TEST SIGNALS: {on} of 3 MXL functions answer"))
    }
}

/// Registers the plugin and its parameters with the host. Why: the Tap calls it once at the start.
pub fn plug() {
    wbs_plugin::register(&TsigPlugin);
    wbs_plugin::params::declare(params());
}

/// Gives every control of the four modules as an IS-12 parameter (and each bool an IS-07 tally): its path, label,
/// kind, where GET /api/tsig holds it and how POST /api/tsig sets it.
///
/// Why: XTM #185: "each control is an IS-12 parameter of its Tap plugin; each lamp an IS-07 tally".
pub fn params() -> Vec<Param> {
    const M: &str = "tsig";
    const A: &str = "/api/tsig";
    let w = |k: &str, f: &str| format!(r#"{{"{k}": {{"{f}": $v}}}}"#);
    vec![
        Param::options(M, "tsig/tsg/pattern", "X765 TSG · PATTERN", &catalog::pattern_ids()).read(A, "/tsg/pattern").write(A, w("tsg", "pattern")).on_air(),
        Param::text(M, "tsig/tsg/ident", "X765 TSG · IDENT").read(A, "/tsg/ident").write(A, w("tsg", "ident")).on_air(),
        Param::boolean(M, "tsig/tsg/on_air", "X765 TSG · ON AIR").read(A, "/tsg/on_air").write(A, w("tsg", "on_air")).on_air(),
        Param::options(M, "tsig/tsg/output", "X765 TSG · OUTPUT", &["1", "2"]).read(A, "/tsg/output").write(A, w("tsg", "output")),
        Param::options(M, "tsig/player/output", "X766 TEST PLAYER · OUTPUT", &["1", "2"]).read(A, "/player/output").write(A, w("player", "output")),
        Param::options(M, "tsig/player/format", "X766 TEST PLAYER · FORMAT", &catalog::FORMATS).read(A, "/player/format").write(A, w("player", "format")).on_air(),
        Param::options(M, "tsig/player/audio_channels", "X766 TEST PLAYER · AUDIO CH", &catalog::AUDIO_CHANNELS).read(A, "/player/audio_channels").write(A, w("player", "audio_channels")).on_air(),
        Param::text(M, "tsig/player/clip", "X766 TEST PLAYER · CLIP").read(A, "/player/clip").write(A, w("player", "clip")).on_air(),
        Param::boolean(M, "tsig/player/play", "X766 TEST PLAYER · PLAY").read(A, "/player/playing").write(A, w("player", "play")).on_air(),
        Param::boolean(M, "tsig/player/loop", "X766 TEST PLAYER · LOOP").read(A, "/player/loop").write(A, w("player", "loop")),
        Param::boolean(M, "tsig/avgen/generate", "X767 AV SYNC GEN · GENERATE").read(A, "/avgen/generate").write(A, w("avgen", "generate")).on_air(),
        Param::number(M, "tsig/avgen/offset_ms", "X767 AV SYNC GEN · OFFSET", -500.0, 500.0, "ms", 1.0).read(A, "/avgen/offset_ms").write(A, w("avgen", "offset_ms")).on_air(),
        Param::boolean(M, "tsig/avgen/muted", "X767 AV SYNC GEN · MUTE").read(A, "/avgen/muted").write(A, w("avgen", "muted")).on_air(),
        Param::options(M, "tsig/avgen/format", "X767 AV SYNC GEN · FORMAT", &catalog::AV_FORMATS).read(A, "/avgen/format").write(A, w("avgen", "format")).on_air(),
        Param::text(M, "tsig/avana/source", "X768 AV SYNC ANALYZER · ANALYZE").read(A, "/avana/source").write(A, w("avana", "source")),
        Param::number(M, "tsig/avana/offset_ms", "X768 AV SYNC ANALYZER · OFFSET", -1000.0, 1000.0, "ms", 0.1).read(A, "/avana/offset_ms"),
        Param::number(M, "tsig/avana/latency_ms", "X768 AV SYNC ANALYZER · LATENCY", -1000.0, 10000.0, "ms", 0.1).read(A, "/avana/latency_ms"),
        Param::options(M, "tsig/avana/grade", "X768 AV SYNC ANALYZER · GRADE", &["pass", "warn", "fail", "invalid", "off"]).read(A, "/avana/grade"),
        Param::boolean(M, "tsig/avana/pass", "X768 AV SYNC ANALYZER · PASS").read(A, "/avana/pass"),
    ]
}
