// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A/V PLAYER (XTM (Ward-Beck XTM console) PLAYOUT): a playlist of media files with cue, play and next, and a short
//! memory-resident loop player, written as MXL (Media eXchange Layer) picture and sound that start on one frame.
//!
//! Why our own player and not an outside one: the owner chose it (WardBeckSystems/XTM.WBSps.ca#284, 2026-12-26). An
//! outside player with a web interface has no timed start, so it cannot put picture and sound on one frame.
//!
//! - timeline.rs: which samples belong to which frame.
//! - media.rs: the GStreamer child programs that decode the files; MATCH's loudness.
//! - channel.rs: one output: cue, take, loop and follow-on, frame by frame.
//! - player.rs: the playlist and the cue rules.
//! - output.rs: the playout thread and the MXL and engine flows.
//! - api.rs, plugin.rs: /api/avplayer and the parameters of every control protocol.

mod api;
mod channel;
mod library;
mod media;
mod output;
mod player;
mod plugin;
mod timeline;

pub use api::{post, status};
pub use output::{DOMAIN_FOLDER, PICTURE_FLOWS, SOUND_FLOWS};
pub use plugin::parameters;
pub use plugin::plug;
