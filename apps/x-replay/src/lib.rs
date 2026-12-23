// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! MXL (Media eXchange Layer) VIDEO ▸ REPLAY / `ISO` (isolated camera recording) (XTM.WBSps.ca#198, umbrella #185): instant replay and `ISO` record as keys and a lever.
//!
//! Three modules, three plugins of this one crate (one process line in host/racks.toml, so an install can leave the
//! bucket out):
//!
//!   X750 REPLAY CONTROL  plugin `x-replay`  /api/x-replay   channel, ANGLE, SPEED 25/50/75/100, POSITION lever with
//!                                                            its WINDOW (orange time knob), MARK IN/OUT, PLAY, LIVE,
//!                                                            TO AIR
//!   X751 `ISO` RECORD      plugin `x-iso`     /api/x-iso      `REC` per camera (red lamp), STOP ALL, DISK LEFT
//!   X752 CLIPS/PLAYLIST  plugin `x-clips`   /api/x-clips    CLIP ring, MAKE CLIP, SHOT, ADD TO LIST, PLAYLIST ring,
//!                                                            CUE, PLAY, NEXT
//!
//! The far end is mxl-replay (github.com/LeeO86/mxl-replay), which records the cameras and plays the LSM (`EVS` Live Slow Motion replay server) channels on
//! MXL. It is GPL-3.0: it runs as its own process (its container), and this crate talks to it ONLY over its HTTP (HyperText Transfer Protocol) API (Application Programming Interface)
//! (`/api/v1/…`, its README's table). Not one line of it is copied, linked or translated here. The address is
//! `WBS_MXL_REPLAY_URL`, else the saved `url` (POST /api/x-replay {"url": …}), else http://127.0.0.1:8150 (its
//! WEB_PORT default).
//!
//! Control only (#185): no picture, no preview. The replay keeps its own picture; these modules drive it.
//! Each control is an IS-12 parameter (`params()` of each plugin file); each boolean is an IS-07 tally through the
//! parameter registry.
//!
//! Files: http.rs (the client), state.rs (the shared settings and the cached status), replay.rs, iso.rs, clips.rs (the
//! three plugins), types.rs (the typed replies; their schemas in schema/).

mod clips;
mod commands;
mod http;
mod iso;
mod replay;
mod state;
pub mod types;

/// Registers the three plugins and their parameters with the host.
///
/// Why: the Tap calls this once at the start (host/build.rs finds it). Without it the REPLAY bucket has no Tap side.
pub fn plug() {
    replay::plug();
    iso::plug();
    clips::plug();
}

/// The LSM channels a REPLAY CONTROL can drive (mxl-replay REPLAY_CHANNELS, default 2: LSM A, LSM B).
pub const CHANNELS: [&str; 4] = ["A", "B", "C", "D"];
/// The SPEED keys, in percent (#198: 25/50/75/100 %).
pub const SPEEDS: [&str; 4] = ["25", "50", "75", "100"];
/// The most cameras the faces and parameters list (mxl-replay REPLAY_INPUTS: default 4, maximum 12).
pub const CAMERAS: usize = 8;

#[cfg(test)]
mod real;
#[cfg(test)]
mod tests;
