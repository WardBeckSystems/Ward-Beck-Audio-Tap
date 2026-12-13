// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The virtual buses of the TAP (PipeWire / PulseAudio null sinks): the names and channel maps.
//!
//! Why a separate file: the patchbay makes the buses, and the hardware grid sends HW 1 / HW 2 to the sound cards.
//! Both use the same names from here, so that neither depends on the other.

/// The first output of the TAP to hardware (Speakers). Why: the hardware grid sends it to any sound cards.
pub const HW1: &str = "wbs_hw1";
/// The second output of the TAP to hardware (Cue/HP). Why: the hardware grid sends it to any sound cards.
pub const HW2: &str = "wbs_hw2";

/// The WBS sinks: (name, description, short name). The patchbay makes them in this order.
///
/// Why: the sound menu of the desktop then shows the signal path. Apps play into "To Tap". The TAP sends HW 1 / HW 2
/// to the sound cards. The internal buses are last.
pub const WBS_SINKS: [(&str, &str, &str); 6] = [
    ("wbs_input_bus", "Ward-Beck TAP: To Tap (apps play here)", "To Tap"),
    ("wbs_hw1", "Ward-Beck TAP: HW 1 (Speakers)", "TAP HW 1 Speakers"),
    ("wbs_hw2", "Ward-Beck TAP: HW 2 (Cue/HP)", "TAP HW 2 Cue/HP"),
    ("wbs_insert_bus", "Ward-Beck TAP: internal Insert (not for apps)", "TAP internal Insert"),
    ("wbs_meter_tap", "Ward-Beck TAP: internal Meter Tap (not for apps)", "TAP internal Meter Tap"),
    ("wbs_test_point", "Ward-Beck TAP: internal Test Point (not for apps)", "TAP internal Test Point"),
];

/// The buses of the TAP that are not for apps ("internal" in their names). They are never the default output of the
/// desktop, and the TAP never keeps one as the picked output.
///
/// Why: found 2026-12-11: the default output had moved to wbs_insert_bus, and the TAP kept it across restarts.
pub const INTERNAL_SINKS: [&str; 3] = ["wbs_insert_bus", "wbs_meter_tap", "wbs_test_point"];

/// Tells if `sink` is one of the internal buses of the TAP (not for apps). Why: the output pick must skip them.
pub fn is_internal_sink(sink: &str) -> bool {
    INTERNAL_SINKS.contains(&sink)
}

/// The 5.1 buses: the routing, metering and monitoring points inside the TAP.
///
/// Why: user, 2026-12-03: "the system and sound cards think stereo, but each and all routing, metering and monitoring
/// points need to think 5.1". The input of the apps (wbs_input_bus) and the feeds of the sound cards (HW 1, HW 2)
/// stay stereo. PipeWire puts a stereo source on L / R. It folds 5.1 down to stereo where a stereo reader or sound
/// card takes it.
pub const SURROUND_SINKS: [&str; 3] = ["wbs_insert_bus", "wbs_meter_tap", "wbs_test_point"];
/// The 5.1 channel map, with the PipeWire names (SMPTE / ITU order: L R C LFE Ls Rs). Why: the patchbay makes the 5.1 sinks with it.
pub const MAP_51: &str = "front-left,front-right,front-center,lfe,rear-left,rear-right";
/// The 5.1 channels, as a meter labels them. Why: the meters and the API use the same labels.
pub const NAMES_51: [&str; 6] = ["L", "R", "C", "LFE", "Ls", "Rs"];

/// Folds 5.1 down to stereo at an edge, as ITU-R BS.775 (without LFE): L + 0.707 C + 0.707 Ls, and the same for R.
/// A stereo source (C, Ls, Rs silent) passes with no change.
///
/// Why: a stereo reader or sound card at the edge of the 5.1 system must get all the channels.
pub fn fold_51(l: f64, r: f64, c: f64, ls: f64, rs: f64) -> (f64, f64) {
    const K: f64 = std::f64::consts::FRAC_1_SQRT_2;
    ((l + K * c + K * ls).clamp(-1.0, 1.0), (r + K * c + K * rs).clamp(-1.0, 1.0))
}

/// Gives the number of channels that a reader takes from a TAP bus: six from the 5.1 points, else two.
/// Why: a reader opens each bus with the correct channel count.
pub fn bus_channels(bus: &str) -> usize {
    if SURROUND_SINKS.contains(&bus.trim_end_matches(".monitor")) { 6 } else { 2 }
}
