// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Ingest: how a file from a card, a folder or an upload becomes an asset of a store
//! (WardBeckSystems/WBSps.ca-Site-building-tools#144).
//!
//! ```text
//!   source (only read) ► store/.wbs-import/<uuid>.partial ► read again, SHA-256 equal? ► headers.rs ► there already?
//!                                                          ► gates (hooks.rs) ► store/<name> + store/<name>.json
//!                                                                          └► store/Quarantine/<name> + its record
//! ```
//!
//! - The audio and every chunk stay as they are, byte for byte: the copy is the raw form, and the record (record.rs) says
//!   what each chunk holds and where it is. Nothing is converted.
//! - A file has its own name in the store only after its copy was read back from the disk and has the SHA-256 (Secure Hash
//!   Algorithm, 256 bits) of the source. What a stop leaves is in `.wbs-import` and goes when the store opens again.
//! - Every file is hostile input. Each size is checked against the file, each count has a limit, no link is followed, and
//!   only the folders that the owner named are read or written (folders.rs).
//! - The names in the iXML chunk and the checksum are those of the SPROCKETS recorder (M411, identity.rs). Why they are
//!   written here again: a library may not depend on a plugin crate (host/tests/modular.rs). README.md has the proposal
//!   for one crate, and a take made with the code of SPROCKETS is in the tests.
//!
//! Nothing here may run on an audio thread: every call waits for the disk.

mod bext;
mod copy;
mod folders;
mod give_back;
mod headers;
mod hooks;
mod id3;
mod index;
mod ixml;
mod markers;
mod names;
mod priority;
mod record;
mod release;
mod source;
mod store;
mod text;
mod upload;
mod wave;

#[cfg(test)]
mod tests;

pub use bext::{Bext, DeclaredLoudness};
pub use copy::{free_bytes, rename_new, settle_folder, Control, Failure};
pub use folders::Allowed;
pub use headers::{Audio, ChunkPlace, Container, Finding, FindingKind, Format, Headers, NamedText};
pub use hooks::{Follower, Gate, Guard, Hooks};
pub use index::Found;
pub use ixml::{Ixml, Track};
pub use markers::{Cue, Sampler, SamplerLoop};
pub use names::safe_name;
pub use priority::lower_this_thread;
pub use record::{Asset, IdentifierFrom, Origin, Override, Record, State, Way, SCHEMA};
pub use release::Permission;
pub use source::{waves_in, Source};
pub use store::{Outcome, Quarantined, Store, QUARANTINE_FOLDER};
pub use upload::Upload;
pub use wave::read_headers;
