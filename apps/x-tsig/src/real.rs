// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! TEST SIGNALS against running mxl-test-player and mxl-avsync containers (generator and analyzer on one MXL (Media
//! eXchange Layer) directory), not mocks. Skipped unless asked for:
//!
//!   WBS_REAL_PLAYER_URL=… WBS_REAL_AVGEN_URL=… WBS_REAL_AVANA_URL=… WBS_REAL_AVANA_NMOS_URL=… \
//!   WBS_REAL_AVGEN_DOMAIN=<domain id of the generator> cargo test -p wbs-x-tsig real -- --ignored --nocapture
//!
//! Why: the mocks say what the module was written to expect; only the programs say what they answer. The player wants
//! one still or clip in its library.

use crate::{Settings, Tsig};
use serde_json::{json, Value};
use std::time::Duration;

/// Gives the environment value `name`. Why: the addresses of the running functions.
fn environment(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}"))
}

/// Posts one body (the flow scan `scan` for the analyzer's source) and reads the functions again after a moment.
fn post(tsig: &Tsig, scan: &Value, body: Value) {
    let fields = body.as_object().cloned().unwrap();
    tsig.post(&fields, &|| scan.clone()).unwrap_or_else(|error| panic!("{body}: {error}"));
    std::thread::sleep(Duration::from_millis(400));
    tsig.refresh();
}

#[test]
#[ignore = "needs running mxl-test-player and mxl-avsync: WBS_REAL_*"]
fn real_functions_answer_every_control() {
    let settings = Settings {
        player: environment("WBS_REAL_PLAYER_URL"),
        avgen: environment("WBS_REAL_AVGEN_URL"),
        avana: environment("WBS_REAL_AVANA_URL"),
        avana_nmos: environment("WBS_REAL_AVANA_NMOS_URL"),
        ..Settings::default()
    };
    let tsig = Tsig::new(settings, None);
    tsig.refresh();
    let state = tsig.status();
    assert!(state.links.player.online && state.links.avgen.online && state.links.avana.online, "{:?}", state.links);
    let nothing = json!({});
    // X765: every pattern of the ring, the ident, ON AIR.
    for pattern in crate::catalog::pattern_ids() {
        post(&tsig, &nothing, json!({"tsg": {"pattern": pattern}}));
    }
    post(&tsig, &nothing, json!({"tsg": {"ident": "CAM 1", "on_air": false}}));
    assert!(!tsig.status().tsg.on_air);
    post(&tsig, &nothing, json!({"tsg": {"on_air": true}}));
    let tsg = tsig.status().tsg;
    assert!(tsg.on_air && tsg.flow_label == "WBS TSG 1" && !tsg.flow_id.is_empty(), "{tsg:?}");
    // X766: format, audio channels, a library item, loop, play and stop.
    post(&tsig, &nothing, json!({"player": {"format": "720p50", "audio_channels": 8, "loop": true}}));
    let player = tsig.status().player;
    assert_eq!((player.format.as_str(), player.audio_channels, player.looping), ("720p50", 8, true), "{player:?}");
    let clip = player.clips.first().expect("one library item").id.clone();
    post(&tsig, &nothing, json!({"player": {"clip": clip, "play": true}}));
    let player = tsig.status().player;
    assert!(player.playing && player.clip == clip, "{player:?}");
    post(&tsig, &nothing, json!({"player": {"play": false}}));
    assert!(!tsig.status().player.playing);
    // X767: stop, start, offset, mute.
    post(&tsig, &nothing, json!({"avgen": {"generate": false}}));
    assert!(!tsig.status().avgen.generate);
    post(&tsig, &nothing, json!({"avgen": {"generate": true, "muted": true}}));
    assert!(tsig.status().avgen.generate && tsig.status().avgen.muted);
    post(&tsig, &nothing, json!({"avgen": {"muted": false, "offset_ms": 0}}));
    std::thread::sleep(Duration::from_secs(3));
    tsig.refresh();
    // X768: analyze the generator's own flows.
    let generator = tsig.status().avgen;
    let status: Value = crate::http::get(&crate::http::agent(), &tsig.settings().avgen, "/api/v1/status").unwrap();
    let domain = environment("WBS_REAL_AVGEN_DOMAIN");
    let scan = json!({domain.clone(): {"id": domain, "flows": [
        {"flow_id": generator.flow_id, "domain_id": domain, "label": "AVSync Video", "media_type": "video/v210"},
        {"flow_id": status["audio_flow"], "domain_id": domain, "label": "AVSync Audio", "media_type": "audio/float32"},
    ]}});
    post(&tsig, &scan, json!({"avana": {"source": generator.flow_id}}));
    let measured = |label: &str| {
        std::thread::sleep(Duration::from_secs(8));
        tsig.refresh();
        let analyzer = tsig.status().avana;
        println!("{label}: {analyzer:?}");
        analyzer
    };
    let aligned = measured("offset 0");
    assert!(aligned.offset_milliseconds.is_some(), "no measurement");
    post(&tsig, &scan, json!({"avgen": {"offset_ms": 200}}));
    let late = measured("offset 200");
    let moved = late.offset_milliseconds.unwrap() - aligned.offset_milliseconds.unwrap();
    assert!((moved.abs() - 200.0).abs() < 10.0, "OFFSET readout moved {moved}");
    // The grade stays "pass": the analyzer grades what the chain adds to the offset the generator says it sends.
    post(&tsig, &scan, json!({"avgen": {"offset_ms": 0}}));
    // FORMAT is read only: it is the raster the generator writes, and a POST of it is refused.
    let running = tsig.status().avgen.format;
    assert!(crate::catalog::AV_FORMATS.contains(&running.as_str()), "{running}");
    let asked = json!({"avgen": {"format": "720p50"}}).as_object().cloned().unwrap();
    assert!(tsig.post(&asked, &|| scan.clone()).is_err());
}
