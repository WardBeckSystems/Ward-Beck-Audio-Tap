// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The virtual buses of the TAP (PipeWire / PulseAudio null sinks): the names and channel maps.
//!
//! Why a separate file: the patchbay makes the buses, and the hardware grid sends hardware outputs 1 and 2 to the
//! sound cards.
//! Both use the same names from here, so that neither depends on the other.

/// The first output of the TAP to hardware (Speakers). Why: the hardware grid sends it to any sound cards.
pub const HW1: &str = "wbs_hw1";
/// The second output of the TAP to hardware (Cue/HP). Why: the hardware grid sends it to any sound cards.
pub const HW2: &str = "wbs_hw2";

/// The WBS (Ward-Beck Systems) sinks: (name, description, short name). The patchbay makes them in this order.
///
/// Why: the sound menu of the desktop then shows the signal path. Apps play into "To Tap". The TAP sends hardware
/// outputs 1 and 2 to the sound cards. The internal buses are last. Each name is short and starts with WBS (user,
/// 2026-12-16: "all virtual sound cards should be WBS not Ward-Beck", "shorter"). The XTM (Ward-Beck XTM console) finds
/// `"HW 1 (Speakers)"` and `"HW 2 (Cue/HP)"`.
pub const WBS_SINKS: [(&str, &str, &str); 6] = [
    ("wbs_input_bus", "WBS TAP IN", "To Tap"),
    ("wbs_hw1", "WBS HW 1 (Speakers)", "WBS HW 1 Speakers"),
    ("wbs_hw2", "WBS HW 2 (Cue/HP)", "WBS HW 2 Cue/HP"),
    ("wbs_insert_bus", "WBS internal Insert", "WBS internal Insert"),
    ("wbs_meter_tap", "WBS internal Meter", "WBS internal Meter"),
    ("wbs_test_point", "WBS internal Test Point", "WBS internal Test Point"),
];

/// The buses of the TAP that are not for apps ("internal" in their names). They are never the default output of the
/// desktop, and the TAP never keeps one as the picked output.
///
/// Why: found 2026-12-11: the default output had moved to wbs_insert_bus, and the TAP kept it across restarts.
pub const INTERNAL_SINKS: [&str; 4] = ["wbs_insert_bus", "wbs_meter_tap", "wbs_test_point", OUT_CARD];

/// The card that carries MASTER, the SUBs and the AUXes to the named sound card inputs (wbs-patchbay outcards.rs).
pub const OUT_CARD: &str = "wbs_out_card";

/// Tells if `sink` is one of the internal buses of the TAP (not for apps). Why: the output pick must skip them.
pub fn is_internal_sink(sink: &str) -> bool {
    INTERNAL_SINKS.contains(&sink)
}

/// The 5.1 buses: the routing, metering and monitoring points inside the TAP.
///
/// Why: user, 2026-12-03: "the system and sound cards think stereo, but each and all routing, metering and monitoring
/// points need to think 5.1". The input of the apps (wbs_input_bus) and the feeds of the sound cards (hardware outputs 1 and 2)
/// stay stereo. PipeWire puts a stereo source on L / R. It folds 5.1 down to stereo where a stereo reader or sound
/// card takes it.
pub const SURROUND_SINKS: [&str; 3] = ["wbs_insert_bus", "wbs_meter_tap", "wbs_test_point"];
/// The 5.1 channel map, with the PipeWire names (SMPTE (Society of Motion Picture and Television Engineers) / ITU
/// (International Telecommunication Union) order: L R C LFE (Low-Frequency Effects) Ls Rs). Why: the patchbay makes the
/// 5.1 sinks with it.
pub const MAP_51: &str = "front-left,front-right,front-center,lfe,rear-left,rear-right";
/// The 5.1 channels, as a meter labels them. Why: the meters and the API (Application Programming Interface) use the
/// same labels.
pub const NAMES_51: [&str; 6] = ["L", "R", "C", "LFE", "Ls", "Rs"];

/// Folds 5.1 down to stereo at an edge, as ITU-R BS.775 (without LFE): left + 0.707 centre + 0.707 left surround, and
/// the same for the right.
/// A stereo source (C, Ls, Rs silent) passes with no change.
///
/// Why: a stereo reader or sound card at the edge of the 5.1 system must get all the channels.
pub fn fold_51(left: f64, right: f64, centre: f64, left_surround: f64, right_surround: f64) -> (f64, f64) {
    const MINUS_3_DECIBELS: f64 = std::f64::consts::FRAC_1_SQRT_2;
    (
        (left + MINUS_3_DECIBELS * centre + MINUS_3_DECIBELS * left_surround).clamp(-1.0, 1.0),
        (right + MINUS_3_DECIBELS * centre + MINUS_3_DECIBELS * right_surround).clamp(-1.0, 1.0),
    )
}

/// Gives the number of channels that a reader takes from a TAP bus: six from the 5.1 points, else two.
/// Why: a reader opens each bus with the correct channel count.
pub fn bus_channels(bus: &str) -> usize {
    if SURROUND_SINKS.contains(&bus.trim_end_matches(".monitor")) { 6 } else { 2 }
}
