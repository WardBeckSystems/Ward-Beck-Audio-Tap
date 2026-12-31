// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! IMPORT: audio files from a card, a folder or an upload go into a store
//! (WardBeckSystems/WBSps.ca-Site-building-tools#144). What one import does is in utils/ingest. Here are the queue and the
//! routes.
//!
//! - One file at a time, on one thread of its own with the lowest priority. A request only puts work in the queue.
//! - The folders are set where the Tap is started, and nowhere else: `WBS_IMPORT_SOURCES` and `WBS_IMPORT_STORES`, each a
//!   list of whole paths with `:` between them (`;` on Windows). Why not over the network: then who can reach the Tap could
//!   read every folder of the computer. Without them every import is refused.
//! - The gate checks (utils/asset-checks) and the parts that are told of each new file (follow.rs: the catalogue and the
//!   proxies) join in `Desk::from_environment` (wbs_ingest::Hooks).
//! - A watch folder (watch.rs): `WBS_IMPORT_WATCH`. A file in it is imported by itself when it stopped growing.
//! - Each file that came in, and each one that left the quarantine, is an entry of the asset ledger (trail.rs).
//!
//! ```text
//! GET  /api/import                 the folders, the stores, the watch folder and the jobs
//! GET  /api/import?find=<words>    the assets whose names and headers have every word
//! GET  /api/import?uuid=<uuid>     the record of an asset
//! GET  /api/import/file?uuid=<uuid>&from=<byte>   the file of an asset as it is, at most 4 mebibytes from that byte on
//! GET  /api/import?quarantine=1    the files in the quarantine of every open store, and the stores that are not open
//! POST /api/import                 {action: "import", store, files: [path] | folder: path} · {action: "stop", job?} ·
//!                                  {action: "upload", store, name, bytes, sha256?} ·
//!                                  {action: "override", store, file, by, why}: out of the quarantine
//! POST /api/ingest/import/<upload>/<offset>   one part of an upload, as it is (at most 4 mebibytes)
//! ```

mod desk;
mod follow;
mod job;
mod plugin;
mod watch;
#[cfg(test)]
mod tests;
mod trail;

pub use plugin::plug;
