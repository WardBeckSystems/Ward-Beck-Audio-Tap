// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The asset catalogue: what is known of each recording, apart from its audio
//! (WardBeckSystems/WBSps.ca-Site-building-tools#140).
//!
//! - The key of an asset is its UUID (Universally Unique Identifier), as the recorder wrote it into the file. A path is
//!   only the place where a file was last seen.
//! - Each value has its source, and text has its language. What nobody declared is absent.
//! - An edit is one transaction in the database: from then on it is found by the search. No edit writes to an audio file.
//! - A queue writes the metadata into export files that have an export profile, and only there (write_back.rs). An
//!   archived asset is never written to. It can have a sidecar beside it (sidecar.rs), when a person asked for that.
//! - The metadata follows EBUCore (EBU (European Broadcasting Union) Tech 3293): one file in types/ for each data type.
//!   README.md shows how to add one.
//!
//! Nothing here runs on an audio thread: every call may wait for the disk.

mod affected;
pub mod clip_parts;
mod ebucore;
mod entry;
mod error;
mod exchange;
pub mod fields;
mod history;
mod inheritance;
mod follow;
mod held_files;
mod holds;
mod lifecycle;
mod linked_data;
mod lineage;
mod markers;
mod migrations;
mod notes;
mod places;
mod propagation;
mod roles;
mod search;
pub mod shared;
mod sidecar;
mod sidecar_import;
pub mod sound_categories;
mod stack_compare;
mod stack_proposals;
mod stacks;
mod storage_tiers;
mod store;
pub mod take_search;
pub mod timeline;
pub mod types;
pub mod vocabularies;
mod wave;
pub mod whole;
mod write_back;
pub mod xml;

#[cfg(test)]
pub(crate) mod tests;

pub use ebucore::Imported;
/// The data types that are in the linked data of an asset, and those that are not (linked_data_groups.rs).
pub use linked_data::groups::{EXPORTED as LINKED_DATA_TYPES, NOT_EXPORTED as DATA_TYPES_NOT_LINKED};
pub use entry::{DataType, Entry, EntryRow, FileFacts, Tier};
pub use error::{Error, Result};
pub use propagation::Correction;
pub use roles::{Privilege, Roles, CALLERS};
pub use held_files::{Difference, Place};
pub use holds::{Covering, Declaration, Hold, Question, Through};
pub use notes::NoteChange;
pub use places::FilePlace;
pub use search::{Found, Search};
pub use sidecar_import::{Choice, SidecarImport};
pub use storage_tiers::{MoveState, MovedFile, Purpose, RecordingFacts, Speed, StorageMove, StorageTier};
pub use stack_compare::{AlignedBy, Comparison, Pair, Side};
pub use stacks::{fields_of_a_stack, Form, Member, Role, Stack};
pub use store::{Authority, Edit, Registered, Source, Store};
pub use write_back::Outcome;
