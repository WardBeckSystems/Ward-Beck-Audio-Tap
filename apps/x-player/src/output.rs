// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The playout: one frame at a time on the TAI (International Atomic Time) frame boundaries, each output written as an
//! MXL (Media eXchange Layer) picture flow and sound flow, and its sound also as a flow of the Tap's engine.
//!
//! Why: the frame index is the one clock. Picture grain F is written when frame F begins; the sound of frame F is
//! written when it has passed, at the samples of the same frame (timeline.rs), as a live source writes. So a take, a
//! loop and a follow-on are on a frame boundary with the sound on its sample.
//! - The MXL flows (through the official SDK (Software Development Kit), in the folder `domain-wbs-avplayer`) are for
//!   video receivers.
//! - The engine flows (`wbs-avplayer-1`, `wbs-avplayer-2`) are for the console: its router, its meters and AES67.
//!
//! The playout starts at the first cue and then writes black and silence while nothing is on air. It is a thread of its
//! own in the player's own process (host/racks.toml).
//!
//! Used by: player.rs (`start`), api.rs (`fault`, the flow identifiers).

/// The folder of the player's MXL domain under the MXL root.
pub const DOMAIN_FOLDER: &str = "domain-wbs-avplayer";
/// The picture flow of each output. Why: a fixed identifier, so a receiver stays connected over a restart.
pub const PICTURE_FLOWS: [&str; 2] = ["57425356-4156-4000-8000-000000000001", "57425356-4156-4000-8000-000000000002"];
/// The sound flow of each output.
pub const SOUND_FLOWS: [&str; 2] = ["57425356-4156-4000-8000-000000000011", "57425356-4156-4000-8000-000000000012"];
/// The names of the two outputs.
pub const LABELS: [&str; 2] = ["A/V PLAYER", "A/V LOOP PLAYER"];

/// The engine flow of output `channel`.
pub fn engine_flow(channel: usize) -> String {
    format!("wbs-avplayer-{}", channel + 1)
}

#[cfg(unix)]
pub use unix::start;

/// The MXL SDK is for Linux and macOS.
#[cfg(not(unix))]
pub fn start() {
    crate::player::player().output_fault = "NOT ON THIS SYSTEM".into();
}

#[cfg(unix)]
mod unix;
