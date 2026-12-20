// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The lists of the TEST SIGNALS rings: the TSG (Test Signal Generator) patterns, the formats and the audio channel counts.
//!
//! Why a separate file: the lists are data, apart from the calls (lib.rs). The TSG pattern ring carries the names of
//! SPOG's (Like.audio SPOG) catalogue (APK.softapp.SPOG `src/domain/tsg/patterns/*.ts`: its stable `id` and routable `label`; XTM (Ward-Beck XTM console) #201),
//! each sent to mxl-test-player as the nearest of its own patterns (`src/pattern.cpp`). mxl-test-player draws BT.709
//! v210 only, so the HEADER names go out as their nearest SDR (Standard Dynamic Range) picture and say so (`exact: false`).

/// One pattern of the TSG ring.
pub struct Pattern {
    /// SPOG's stable id (never renamed: it is the IS-12 value)
    pub id: &'static str,
    /// SPOG's routable label (the list and the API (Application Programming Interface) card)
    pub label: &'static str,
    /// SDR or HDR (High Dynamic Range) (SPOG's gallery group)
    pub group: &'static str,
    /// the two rows of the red screen, 8 characters each
    pub screen: [&'static str; 2],
    /// the mxl-test-player pattern that draws it
    pub player: &'static str,
    /// true: the player draws this very pattern; false: its nearest picture
    pub exact: bool,
}

/// The 18 patterns, in SPOG's order (its `order` key). Why: the ring of the X765.
pub const PATTERNS: [Pattern; 18] = [
    Pattern { id: "testcard", label: "TEST CARD (RP 219)", group: "SDR", screen: ["TEST", "RP 219"], player: "smpte_rp219", exact: true },
    Pattern { id: "ebubars", label: "EBU BARS", group: "SDR", screen: ["EBU", "BARS"], player: "ebu_100_75", exact: true },
    Pattern { id: "alignment", label: "ALIGNMENT GRID", group: "SDR", screen: ["ALIGN", "GRID"], player: "grid", exact: true },
    Pattern { id: "greyramp", label: "GREY RAMP", group: "SDR", screen: ["GREY", "RAMP"], player: "grey_ramp_h", exact: true },
    Pattern { id: "black", label: "BLACK 100%", group: "SDR", screen: ["BLACK", "100%"], player: "black", exact: true },
    Pattern { id: "white", label: "WHITE 100%", group: "SDR", screen: ["WHITE", "100%"], player: "white", exact: true },
    Pattern { id: "red", label: "RED 100%", group: "SDR", screen: ["RED", "100%"], player: "red", exact: true },
    Pattern { id: "green", label: "GREEN 100%", group: "SDR", screen: ["GREEN", "100%"], player: "green", exact: true },
    Pattern { id: "blue", label: "BLUE 100%", group: "SDR", screen: ["BLUE", "100%"], player: "blue", exact: true },
    Pattern { id: "plasma", label: "PLASMA (BURN-IN)", group: "SDR", screen: ["PLASMA", "BURN-IN"], player: "zone_plate_moving", exact: false },
    Pattern { id: "plasma-smpte", label: "PLASMA SMPTE", group: "SDR", screen: ["PLASMA", "SMPTE"], player: "motion", exact: false },
    Pattern { id: "sweep", label: "COLOUR SWEEP", group: "SDR", screen: ["COLOUR", "SWEEP"], player: "sweep", exact: false },
    Pattern { id: "sweepgrid", label: "COLOUR SWEEP + GRID", group: "SDR", screen: ["SWEEP", "+ GRID"], player: "zone_plate", exact: false },
    Pattern { id: "bt2111hlg", label: "BT.2111 HLG", group: "HDR", screen: ["BT.2111", "HLG SDR"], player: "ebu_100_100", exact: false },
    Pattern { id: "bt2111pq", label: "BT.2111 PQ", group: "HDR", screen: ["BT.2111", "PQ SDR"], player: "bars_75", exact: false },
    Pattern { id: "pqramp", label: "PQ RAMP", group: "HDR", screen: ["PQ RAMP", "SDR"], player: "grey_ramp_v", exact: false },
    Pattern { id: "pqsteps", label: "PQ GREY STEPS", group: "HDR", screen: ["PQ STEP", "SDR"], player: "luma_steps", exact: false },
    Pattern { id: "nit1000", label: "1000-NIT WINDOW", group: "HDR", screen: ["1000NIT", "SDR"], player: "circle", exact: false },
];

/// Gives the pattern of SPOG id `id`. Why: a POST names the id.
pub fn pattern(id: &str) -> Option<&'static Pattern> {
    PATTERNS.iter().find(|candidate| candidate.id == id)
}

/// Gives the SPOG ids of the ring. Why: the IS-12 enum of tsig/tsg/pattern.
pub fn pattern_ids() -> Vec<&'static str> {
    PATTERNS.iter().map(|pattern| pattern.id).collect()
}

/// The formats of mxl-test-player (`src/format.cpp`: {720|1080|2160}p{rate}, 1080i25 / 1080i29.97), the usual ones.
/// Why: the FORMAT ring of the X766.
pub const FORMATS: [&str; 17] = [
    "720p50", "720p59.94", "720p60", "1080i25", "1080i29.97", "1080p23.98", "1080p24", "1080p25", "1080p29.97", "1080p30",
    "1080p50", "1080p59.94", "1080p60", "2160p25", "2160p50", "2160p59.94", "2160p60",
];

/// The audio channel counts of an output (2 … 64 in mxl-test-player). Why: the AUDIO CHANNEL ring of the X766.
pub const AUDIO_CHANNELS: [&str; 6] = ["2", "4", "8", "16", "32", "64"];

/// The formats of the mxl-avsync generator (`core/src/plan.cpp`). Why: the FORMAT ring of the X767.
pub const AV_FORMATS: [&str; 8] = ["1080p50", "1080p25", "1080p59.94", "1080i25", "2160p50", "720p60", "720p50", "540p25"];

#[cfg(test)]
mod tests {
    /// Each SPOG id once; each screen row fits the 8-character screen.
    #[test]
    fn the_ring_is_spogs_eighteen() {
        let ids = super::pattern_ids();
        let mut unique_ids = ids.clone();
        unique_ids.sort();
        unique_ids.dedup();
        assert_eq!(unique_ids.len(), 18);
        assert!(super::PATTERNS.iter().all(|pattern| pattern.screen.iter().all(|row| row.len() <= 8)));
        assert_eq!(super::pattern("ebubars").unwrap().player, "ebu_100_75");
        assert!(super::PATTERNS.iter().filter(|pattern| pattern.group == "HDR").all(|pattern| !pattern.exact), "the player is SDR only");
    }
}
