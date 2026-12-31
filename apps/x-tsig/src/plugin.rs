// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of TEST SIGNALS for the Tap host: the route /api/tsig, the four devices, the IS-12 parameters and the
//! poll of the functions.
//!
//! Why a separate file: the connection to the host is one job, apart from the controller (lib.rs). The host calls
//! `plug` (host/Cargo.toml, racks.toml line `tsig = ["wbs-x-tsig"]`: one process, so an install can leave it out).

use crate::{catalog, Tsig};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use wbs_plugin::params::Parameter;
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The one controller of the Tap, its settings in tsig.json beside the Tap log.
fn tsig() -> &'static Tsig {
    static CONTROLLER: OnceLock<Tsig> = OnceLock::new();
    CONTROLLER.get_or_init(|| Tsig::load(wbs_log::log_path().with_file_name("tsig.json")))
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
            loads_object(body).and_then(|fields| tsig().post(&fields, &|| wbs_plugin::services::mxl().scan_all_domains())).map(|answer| json_reply(&answer))
        })
    }
    fn check(&self) -> Result<String, String> {
        let state = tsig().status();
        let on = [state.links.player.online, state.links.avgen.online, state.links.avana.online].iter().filter(|online| **online).count();
        Ok(format!("TEST SIGNALS: {on} of 3 MXL functions answer"))
    }
}

/// Registers the plugin and its parameters with the host. Why: the Tap calls it once at the start.
pub fn plug() {
    wbs_plugin::register(&TsigPlugin);
    wbs_plugin::params::declare(params());
}

/// Gives every control of the four modules as an IS-12 parameter (and each boolean an IS-07 tally): its path, label,
/// kind, where GET /api/tsig holds it and how POST /api/tsig sets it.
///
/// Why: XTM (Ward-Beck XTM console) #185: "each control is an IS-12 parameter of its Tap plugin; each lamp an IS-07 tally".
pub fn params() -> Vec<Parameter> {
    const MODULE: &str = "tsig";
    const API_PATH: &str = "/api/tsig";
    let write_body = |section: &str, field: &str| format!(r#"{{"{section}": {{"{field}": $v}}}}"#);
    vec![
        Parameter::options(MODULE, "tsig/tsg/pattern", "X765 TSG · PATTERN", &catalog::pattern_ids()).read(API_PATH, "/tsg/pattern").write(API_PATH, write_body("tsg", "pattern")).on_air(),
        Parameter::text(MODULE, "tsig/tsg/ident", "X765 TSG · IDENT").read(API_PATH, "/tsg/ident").write(API_PATH, write_body("tsg", "ident")).on_air(),
        Parameter::boolean(MODULE, "tsig/tsg/on_air", "X765 TSG · ON AIR").read(API_PATH, "/tsg/on_air").write(API_PATH, write_body("tsg", "on_air")).on_air(),
        Parameter::options(MODULE, "tsig/tsg/output", "X765 TSG · OUTPUT", &["1", "2"]).read(API_PATH, "/tsg/output").write(API_PATH, write_body("tsg", "output")),
        Parameter::options(MODULE, "tsig/player/output", "X766 TEST PLAYER · OUTPUT", &["1", "2"]).read(API_PATH, "/player/output").write(API_PATH, write_body("player", "output")),
        Parameter::options(MODULE, "tsig/player/format", "X766 TEST PLAYER · FORMAT", &catalog::FORMATS).read(API_PATH, "/player/format").write(API_PATH, write_body("player", "format")).on_air(),
        Parameter::options(MODULE, "tsig/player/audio_channels", "X766 TEST PLAYER · AUDIO CH", &catalog::AUDIO_CHANNELS).read(API_PATH, "/player/audio_channels").write(API_PATH, write_body("player", "audio_channels")).on_air(),
        Parameter::text(MODULE, "tsig/player/clip", "X766 TEST PLAYER · CLIP").read(API_PATH, "/player/clip").write(API_PATH, write_body("player", "clip")).on_air(),
        Parameter::boolean(MODULE, "tsig/player/play", "X766 TEST PLAYER · PLAY").read(API_PATH, "/player/playing").write(API_PATH, write_body("player", "play")).on_air(),
        Parameter::boolean(MODULE, "tsig/player/loop", "X766 TEST PLAYER · LOOP").read(API_PATH, "/player/loop").write(API_PATH, write_body("player", "loop")),
        Parameter::boolean(MODULE, "tsig/avgen/generate", "X767 AV SYNC GEN · GENERATE").read(API_PATH, "/avgen/generate").write(API_PATH, write_body("avgen", "generate")).on_air(),
        Parameter::number(MODULE, "tsig/avgen/offset_ms", "X767 AV SYNC GEN · OFFSET", -500.0, 500.0, "ms", 1.0).read(API_PATH, "/avgen/offset_ms").write(API_PATH, write_body("avgen", "offset_ms")).on_air(),
        Parameter::boolean(MODULE, "tsig/avgen/muted", "X767 AV SYNC GEN · MUTE").read(API_PATH, "/avgen/muted").write(API_PATH, write_body("avgen", "muted")).on_air(),
        Parameter::options(MODULE, "tsig/avgen/format", "X767 AV SYNC GEN · FORMAT", &catalog::AV_FORMATS).read(API_PATH, "/avgen/format"),
        Parameter::text(MODULE, "tsig/avana/source", "X768 AV SYNC ANALYZER · ANALYZE").read(API_PATH, "/avana/source").write(API_PATH, write_body("avana", "source")),
        Parameter::number(MODULE, "tsig/avana/offset_ms", "X768 AV SYNC ANALYZER · OFFSET", -1000.0, 1000.0, "ms", 0.1).read(API_PATH, "/avana/offset_ms"),
        Parameter::number(MODULE, "tsig/avana/latency_ms", "X768 AV SYNC ANALYZER · LATENCY", -1000.0, 10000.0, "ms", 0.1).read(API_PATH, "/avana/latency_ms"),
        Parameter::options(MODULE, "tsig/avana/grade", "X768 AV SYNC ANALYZER · GRADE", &["pass", "warn", "fail", "invalid", "off"]).read(API_PATH, "/avana/grade"),
        Parameter::boolean(MODULE, "tsig/avana/pass", "X768 AV SYNC ANALYZER · PASS").read(API_PATH, "/avana/pass"),
    ]
}
