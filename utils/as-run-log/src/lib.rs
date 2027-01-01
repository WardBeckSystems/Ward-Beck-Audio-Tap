// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The as-run log: what was really played, when, from which recording, on which output and for how long
//! (WardBeckSystems/WBSps.ca-Site-building-tools#169).
//!
//! - `writer.rs`: the thread that takes the notes of the players (`wbs_as_run`) and writes them. `identity.rs`: which
//!   recording a file is. `local_time.rs`: the clock of the station.
//! - `entry.rs`: what is written. The chain is that of the asset ledger (`wbs_asset_ledger::Chain`), in a folder of its own:
//!   a line that was changed or removed is found.
//! - `airing.rs`: the entries of a day, put together to one result for each airing.
//! - `compare.rs`: a planned log (`wbs_broadcast_log`) beside what was played, past midnight too. `pairing.rs`: which airing
//!   belongs to which line.
//! - `hand_over.rs`: the finished airings go to the publication history of the asset catalogue, by its public function.
//! - `plan.rs`: the recording of each planned line, by its house number, and the hand-over of the plan to the data type
//!   `planning` of the catalogue. It asks the catalogue through the `Catalogue` that the caller gives.
//! - `markers.rs`: the cue markers of a recording in the catalogue, and the short log that the cart rack plays with them.
//!
//! What nobody declared is absent. What was lost is counted and shown. It has no prices and makes no bills.

mod airing;
mod compare;
mod entry;
mod hand_over;
mod identity;
mod local_time;
mod markers;
mod pairing;
mod plan;
mod writer;

pub use airing::{day_of, Aired, Day};
pub use compare::{compare, Comparison, Row, RowState};
pub use entry::{Entry, EventKind};
pub use hand_over::{hand_over, HandedOver, Outlet};
pub use local_time::{BroadcastDay, LocalTime};
pub use markers::{cart_log, keep_markers, markers_of, CartLog, ItemLeftOut, MOST_ITEMS};
pub use plan::{hand_over_plan, resolve, Catalogue, LineNotTaken, PlanHandedOver, Resolved};
pub use writer::{folder, start, write_until, Pace};

/// The most seconds between the planned and the real start of an item, when nobody set another number. The owner has not
/// confirmed it.
pub const TOLERANCE_SECONDS: u32 = 1800;
