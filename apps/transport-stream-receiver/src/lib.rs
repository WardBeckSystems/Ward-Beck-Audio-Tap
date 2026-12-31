// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! MOIP (Media Over Internet Protocol) TRANSPORT STREAM: receives an MPEG-TS (Moving Picture Experts Group Transport
//! Stream) over UDP (User Datagram Protocol) or RTP (Real-time Transport Protocol), unicast or multicast, and writes
//! every audio stream of it to an MXL (Media eXchange Layer) flow `wbs-transport-stream-<packet identifier>`
//! ([XTM.WBSps.ca#268](https://github.com/WardBeckSystems/XTM.WBSps.ca/issues/268)).
//!
//! - Protection: two paths (SMPTE (Society of Motion Picture and Television Engineers) ST 2022-7) and FEC (Forward
//!   Error Correction, ST 2022-1); see the `wbs-transport-stream` library's receive.rs.
//! - Audio: MPEG audio, AAC (Advanced Audio Coding), AC-3 (Audio Codec 3) and E-AC-3 through an FFmpeg child each;
//!   ST 302 unpacked here. Timed by the presentation times plus an offset.
//! - Meters: sample peak, true peak and BS.1770 loudness of each stream.
//! - Counters: TR 101 290 priority 1 and 2 (the library's monitor.rs), each a parameter of the tree, so every control
//!   protocol of the Tap has them.
//! - Video: not decoded here. The stream, in order and repaired, can be sent on to an outside function.
//! - Splice cues of SCTE (Society of Cable Telecommunications Engineers) 35: the last ones with their time in the stream
//!   are in GET (`cues`), and each new one is a line in the log. They are read, not acted on.
//! - Scrambled streams are counted and not read.
//!
//! API (Application Programming Interface): `GET /api/transport-stream`; `POST /api/transport-stream` with any of
//! `enabled`, `sdp`, `address`, `second_address`, `real_time_protocol`, `forward_error_correction`, `interface`,
//! `buffer_milliseconds`, `offset_milliseconds`, `program`, `packet_identifiers`, `video_output`,
//! `reset` (start the counters and meters again).
//!
//! Files: settings.rs, engine.rs (no sockets), cues.rs (the splice cues for GET and the log), decode.rs, loudness.rs, worker.rs (sockets and flows), plugin.rs.

pub mod cues;
pub mod decode;
pub mod engine;
/// The meters are in the library, so that the transport stream output measures with the same code.
pub use wbs_transport_stream::loudness;
pub mod settings;
pub mod worker;
mod plugin;

pub use plugin::plug;
pub use worker::{post, status};
