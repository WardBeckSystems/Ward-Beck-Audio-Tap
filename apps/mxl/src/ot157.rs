// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tone flow of the M446 McCurdy OT157 oscillator (its face is on the XTM (Ward-Beck XTM console)): one sine, as set on its panel, in the flow
//! wbs-flow-ot157.
//!
//! Why: the oscillator played only in the browser; the router, the meters and the other listeners of the Tap need it as a
//! flow (WardBeckSystems/XTM.WBSps.ca#247).
//!
//! - It starts off: a panel switches it on (POST /api/mxl/ot157 {"on": true, "freq": hertz, "level_db": dBFS (decibels
//!   relative to full scale)}). While it is off the flow is silent.
//! - The engine's tone worker (workers.rs) writes it with the POD-33's reference tones, the same signal on all six
//!   channels.

use crate::reftones::ToneSettings;
use serde_json::{json, Value};
use std::sync::Mutex;

/// The flow id of the oscillator. Why: the engine, the path and the devices list name the flow with it.
pub const FLOW_ID: &str = "wbs-flow-ot157";
/// The flow label of the oscillator. Why: the router and the meters show it.
pub const LABEL: &str = "Ward-Beck M446 McCurdy OT157 Oscillator Flow (Float32 5.1)";
/// The frequencies of the panel, in hertz: the dial (2 … 20) times the range (10, 100, 1000). Why: a post is held to them.
pub(crate) const FREQUENCIES: (f64, f64) = (20.0, 20000.0);
/// The levels of the panel, in dBFS: −50 dBu (decibels relative to 0.775 volt) … +18 dBu with ±1 decibel of trim, 0 dBu
/// being −18 dBFS. Why: a post is held to them.
pub(crate) const LEVELS: (f64, f64) = (-69.0, 1.0);

/// What the oscillator plays, and whether it is on. Why: the API (Application Programming Interface) sets it, and the tone
/// worker reads it.
static PANEL: Mutex<(bool, f64, f64)> = Mutex::new((false, 1000.0, -18.0));

/// Gives the panel: on, frequency in hertz, level in dBFS. Why: the only reader of `PANEL`.
fn panel() -> (bool, f64, f64) {
    *PANEL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives true while the oscillator plays: it is on, and the install profile and TEST MODE let a test signal play. Why: the
/// devices list and the signal path show it.
pub fn is_on() -> bool {
    settings().is_some()
}

/// Gives the setting that the tone synthesizer plays (None: off, or held by the install profile or TEST MODE, which keep
/// the panel as it is, as for the Bit Spitters). Why: the tone worker fills the flow with it.
pub fn settings() -> Option<ToneSettings> {
    let (on, frequency, level_decibels) = panel();
    (on && wbs_common::profile::gates().test_signal()).then(|| ToneSettings { frequency, level_decibels, ..Default::default() })
}

/// Gives the state with its wire names. Why: GET and POST /api/mxl/ot157 answer it.
pub fn state() -> Value {
    let (on, frequency, level_decibels) = panel();
    json!({"on": on, "freq": frequency, "level_db": level_decibels, "flow_id": FLOW_ID, "refused": wbs_common::profile::refuse_test_signal()})
}

/// Takes a post: each field that is there changes, held to the range of the panel; the others stay.
/// Why: POST /api/mxl/ot157 sets the oscillator.
pub fn set(on: Option<bool>, frequency: Option<f64>, level_decibels: Option<f64>) {
    let mut current = PANEL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(on) = on { current.0 = on; }
    if let Some(frequency) = frequency.filter(|value| value.is_finite()) { current.1 = frequency.clamp(FREQUENCIES.0, FREQUENCIES.1); }
    if let Some(level) = level_decibels.filter(|value| value.is_finite()) { current.2 = level.clamp(LEVELS.0, LEVELS.1); }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that the oscillator starts off, plays what is posted and holds it to the panel's range. Why: a wrong post
    /// must not give a tone that the panel cannot give. The only test that sets `PANEL`.
    #[test]
    fn off_then_as_posted() {
        let _serial_guard = wbs_common::profile::serial();
        wbs_common::profile::set_unsaved(wbs_common::profile::Profile::Full); // the default profile transmits nothing
        wbs_common::profile::set_test_mode_unsaved(true);
        assert!(!is_on() && settings().is_none(), "off at the start");
        set(Some(true), Some(440.0), Some(-20.0));
        let playing = settings().expect("on");
        assert_eq!((playing.frequency, playing.level_decibels), (440.0, -20.0));
        let (mut left, mut right) = (vec![0.0; 4800], vec![0.0; 4800]);
        crate::reftones::ToneGenerator::new().fill_with(settings(), &mut left, &mut right);
        let peak = left.iter().fold(0f64, |peak_so_far, sample| peak_so_far.max(sample.abs()));
        assert!((peak - 0.1).abs() < 0.002, "-20 dBFS: {peak}");
        assert_eq!(left, right);
        // TEST MODE off silences it and keeps the panel; on again, it plays as it was.
        wbs_common::profile::set_test_mode_unsaved(false);
        assert!(!is_on() && settings().is_none() && state()["on"] == true && state()["refused"] == wbs_common::profile::TEST_MODE_OFF);
        crate::reftones::ToneGenerator::new().fill_with(settings(), &mut left, &mut right);
        assert!(left.iter().all(|sample| *sample == 0.0), "held: silence");
        wbs_common::profile::set_test_mode_unsaved(true);
        assert_eq!(settings().map(|playing| playing.frequency), Some(440.0));
        set(None, Some(96000.0), Some(30.0));
        assert_eq!(panel(), (true, 20000.0, 1.0));
        set(Some(false), None, None);
        crate::reftones::ToneGenerator::new().fill_with(settings(), &mut left, &mut right);
        assert!(left.iter().all(|sample| *sample == 0.0), "off: silence");
        // The routes: a post of the knobs alone keeps it off, and a read gives the state.
        use wbs_plugin::Plugin;
        let posted = crate::plugin::Mxl.post("/api/mxl/ot157", r#"{"freq": 100, "level_db": -30}"#);
        assert!(matches!(posted, Some(Ok(_))), "the post is answered");
        assert!(matches!(crate::plugin::Mxl.get("/api/mxl/ot157", ""), Some(Ok(_))), "the read is answered");
        assert_eq!(panel(), (false, 100.0, -30.0));
        // Each parameter of the registry: what its write posts, its read finds at its pointer (parameters.rs).
        let mut checked = 0;
        for parameter in crate::parameters::params() {
            let (route, pointer) = parameter.get.clone().expect("every parameter here can be read");
            if route != "/api/mxl/ot157" {
                continue;
            }
            let values = match parameter.kind.range() {
                Some((minimum, maximum)) => vec![json!(minimum), json!(maximum)],
                None => vec![json!(true), json!(false)],
            };
            for value in values {
                let (post_route, body) = parameter.body(&value).expect("a body");
                assert!(matches!(crate::plugin::Mxl.post(&post_route, &body.to_string()), Some(Ok(_))), "{}", parameter.path);
                let Some(Ok(answer)) = crate::plugin::Mxl.get(&route, "") else { panic!("the read is not answered") };
                let answer = wbs_plugin::params::reply_value(&Ok(answer)).expect("JSON");
                let read = answer.pointer(&pointer).unwrap_or_else(|| panic!("{} reads nothing at {pointer}", parameter.path));
                assert_eq!(parameter.coerce(read), parameter.coerce(&value), "{}", parameter.path);
            }
            checked += 1;
        }
        assert_eq!(checked, 3);
    }
}
