// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The loudness of finished recordings and imported files, measured in the background and stored where MATCH of the recording
//! players looks for it (WardBeckSystems/WBSps.ca-Site-building-tools#146). The crate wbs-audio-profile measures; this one has
//! the queue, the thread and the routes. A recording is only read.
//!
//! ```text
//! GET  /api/audio-profiles               {state, paused, waiting, running, failed, old, unfinished, measured, to_tell, unread, error,
//!                                        automatic_since}: numbers, and no paths. state: idle, waiting, measuring or paused
//! GET  /api/audio-profiles?list=1        {running, waiting: [{path, uuid, asked}], failed: [{path, uuid, reason, at}], unread},
//!                                        at most 1000 of each
//! GET  /api/audio-profiles?uuid=<uuid>   {files: [{path, state, reason?}]}: measured, waiting, measuring, failed, old or
//!                                        unfinished
//! POST /api/audio-profiles {"action": "measure", "uuid" | "path"}   one recording, also one that failed: {queued, measured}
//!                          {"action": "measure_old"}                all recordings from before the first start: {queued}
//!                          {"action": "stop"}                       takes back what was asked for: {removed}
//! ```
//!
//! - `queue.rs`: what waits, what failed and what is known, in a file that a restart reads. `keeper.rs`: the looks into the
//!   folders and the measurements. `pause.rs`: when they wait. `plugin.rs`: the thread and the host.
//! - `finished.rs`: each recording that a look found finished is also registered in the asset catalogue, and its proxies are
//!   queued (docs/PAM-DESIGN.md, section 8). `to_tell` in the status counts those that wait for it.
//!
//! 400: a wrong request. 404: a recording that is in no known folder.

mod finished;
mod keeper;
mod pause;
mod plugin;
mod queue;

pub use plugin::plug;

#[cfg(test)]
mod tests;
