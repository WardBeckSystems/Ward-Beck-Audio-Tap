// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! MOIP (Media Over Internet Protocol) TRANSPORT STREAM OUTPUT: console flows go out as the audio streams of an
//! MPEG-TS (Moving Picture Experts Group Transport Stream) over UDP (User Datagram Protocol) or RTP (Real-time
//! Transport Protocol), unicast or multicast, at a constant rate on the clock of the console
//! ([XTM.WBSps.ca#275](https://github.com/WardBeckSystems/XTM.WBSps.ca/issues/275)).
//!
//! - Audio: each stream takes channels of one MXL (Media eXchange Layer) flow and is coded as MPEG-1 Layer II, AAC
//!   (Advanced Audio Coding) or AC-3 (Audio Codec 3) by an FFmpeg child, or packed as ST 302 here.
//! - Meters: sample peak, true peak and BS.1770 loudness of each stream, before the coder.
//! - Lip-sync: presentation times come from the sample count; the delay of each coder is taken out.
//! - Video: an outside encoder's transport stream (H.264 or H.265) on a UDP port is put into the programme.
//! - Splice cues of SCTE (Society of Cable Telecommunications Engineers) 35: those of the outside encoder pass with their
//!   picture and get the same change of time; one of our own goes out for each request, never by itself.
//! - Protection: FEC (Forward Error Correction) of SMPTE (Society of Motion Picture and Television Engineers) ST 2022-1.
//!
//! API (Application Programming Interface): `GET /api/transport-stream-output`; `POST` with any of `enabled`,
//! `address`, `interface`, `time_to_live`, `real_time_protocol`, `forward_error_correction`, `columns`, `rows`,
//! `bits_per_second` (0: chosen from the streams), `delay_milliseconds`, `program_number`, `name`, `streams`,
//! `video_input`, `video_offset_milliseconds`, `pass_cues`, `insert_cues`, `reset`. `POST /api/transport-stream-output/cue`
//! sends one splice cue (insertion.rs has the keys).
//!
//! Files: settings.rs, encode.rs (the coders), engine.rs (no sockets, no flows), cues.rs (splice cues, passed
//! on and inserted), insertion.rs (the request for one), worker.rs, plugin.rs.

pub mod cues;
pub mod encode;
pub mod engine;
pub mod insertion;
pub mod settings;
pub mod worker;
mod plugin;

pub use plugin::plug;
pub use worker::{insert_cue, post, status};
