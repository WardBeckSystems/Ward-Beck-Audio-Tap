// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The TAP's virtual buses (PipeWire / PulseAudio null sinks): shared vocabulary between the
//! patchbay (which makes them) and the hardware grid (which sends HW 1 / HW 2 to the cards).

/// The TAP's two outputs to hardware: the hardware grid sends each to any sound cards.
pub const HW1: &str = "wbs_hw1";
pub const HW2: &str = "wbs_hw2";

/// Made in this order, so the desktop's sound menu reads as the signal path: apps play
/// "To Tap", the TAP sends HW 1 / HW 2 to the sound cards; the internal buses come last.
pub const WBS_SINKS: [(&str, &str, &str); 6] = [
    ("wbs_input_bus", "Ward-Beck TAP: To Tap (apps play here)", "To Tap"),
    ("wbs_hw1", "Ward-Beck TAP: HW 1 (Speakers)", "TAP HW 1 Speakers"),
    ("wbs_hw2", "Ward-Beck TAP: HW 2 (Cue/HP)", "TAP HW 2 Cue/HP"),
    ("wbs_insert_bus", "Ward-Beck TAP: internal Insert (not for apps)", "TAP internal Insert"),
    ("wbs_meter_tap", "Ward-Beck TAP: internal Meter Tap (not for apps)", "TAP internal Meter Tap"),
    ("wbs_test_point", "Ward-Beck TAP: internal Test Point (not for apps)", "TAP internal Test Point"),
];

/// The TAP's own buses that are not for apps ("internal" in their names): never the desktop's default output, never
/// kept as the output picked (found 2026-12-11: the default output had moved to wbs_insert_bus and the TAP kept it
/// across restarts).
pub const INTERNAL_SINKS: [&str; 3] = ["wbs_insert_bus", "wbs_meter_tap", "wbs_test_point"];

/// Is `sink` one of the TAP's internal buses (not for apps)?
pub fn is_internal_sink(sink: &str) -> bool {
    INTERNAL_SINKS.contains(&sink)
}

/// The routing, metering and monitoring points inside the TAP are 5.1 (user, 2026-12-03: "the system and sound cards
/// think stereo, but each and all routing, metering and monitoring points need to think 5.1"). What apps play into
/// (wbs_input_bus) and the sound cards' feeds (HW 1, HW 2) stay stereo: PipeWire lays a stereo source on L / R and
/// folds 5.1 down to stereo wherever a stereo reader or sound card takes it.
pub const SURROUND_SINKS: [&str; 3] = ["wbs_insert_bus", "wbs_meter_tap", "wbs_test_point"];
/// The 5.1 channel map, PipeWire's names (SMPTE / ITU order: L R C LFE Ls Rs).
pub const MAP_51: &str = "front-left,front-right,front-center,lfe,rear-left,rear-right";
/// The 5.1 channels, as a meter labels them.
pub const NAMES_51: [&str; 6] = ["L", "R", "C", "LFE", "Ls", "Rs"];

/// ITU-R BS.775 fold-down of 5.1 to stereo at an edge (LFE dropped): L + 0.707 C + 0.707 Ls, likewise R. A stereo
/// source (C, Ls, Rs silent) passes unchanged.
pub fn fold_51(l: f64, r: f64, c: f64, ls: f64, rs: f64) -> (f64, f64) {
    const K: f64 = std::f64::consts::FRAC_1_SQRT_2;
    ((l + K * c + K * ls).clamp(-1.0, 1.0), (r + K * c + K * rs).clamp(-1.0, 1.0))
}

/// How many channels a reader takes from a TAP bus: six from the 5.1 points, else two.
pub fn bus_channels(bus: &str) -> usize {
    if SURROUND_SINKS.contains(&bus.trim_end_matches(".monitor")) { 6 } else { 2 }
}
