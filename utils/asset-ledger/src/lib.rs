// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The asset ledger: what happened to each recording, in a record that shows when a line of it was changed or removed, and
//! the scrubber that reads the recordings again and finds audio that changed on the disk
//! (WardBeckSystems/WBSps.ca-Site-building-tools#154).
//!
//! - `chain.rs`: the files, one line for each entry, each with the hash of the line before. `line.rs`: one line as bytes.
//! - `verify.rs`: the check of the whole chain. `notes.rs`: the latest hash, noted in another place.
//! - `entry.rs`: the entries of an asset. No personal names. `shared` is the one ledger of the running Tap.
//! - `list.rs`: which files there are (`FileList`), for now from the sidecars of SPROCKETS, and which of them are
//!   new or changed (`ChangedList`). `wave.rs`: the audio of a file.
//! - `scrub.rs`: the scrubber. `state.rs`: what it remembers, and its report. `priority.rs`: behind everything else.
//!
//! Nothing here writes to a recording, and nothing here is for the audio thread. The README says what a hash chain does not
//! protect against.

mod chain;
mod entry;
mod error;
mod line;
mod list;
mod notes;
mod priority;
mod scrub;
mod state;
mod verify;
mod wave;

pub use chain::{Chain, Found, Head, SEGMENT_BYTES};
pub use entry::{folder_of_the_tap, place_of, shared, Actor, ActorKind, Entry, Event, Ledger, Outcome, TAKEN_AWAY};
pub use error::{Error, Result};
pub use line::{Interruption, Line, Missed, LONGEST_LINE, NOTHING_BEFORE};
pub use list::{recording_folders, ChangedList, FileList, KnownFile, Listing, SidecarList, Unread};
pub use notes::{note, read_notes, NOTES_NAME};
pub use priority::take_lowest_priority;
pub use scrub::{Scrubber, Settings};
pub use state::{report, FileState, Report, ReportedFile, Run};
pub use verify::{Problem, ProblemKind, Verification};
pub use wave::Wave;

#[cfg(test)]
mod tests;
