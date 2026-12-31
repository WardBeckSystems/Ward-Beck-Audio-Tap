// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! ADM (the Audio Definition Model) in Broadcast WAVE, RF64 and BW64 files: read, described, checked, and added to a recording as a
//! new linked file (WardBeckSystems/WBSps.ca-Site-building-tools#179, and #196 step 1 with the data types of step 2).
//!
//! ```no_run
//! use wbs_audio_definition_model::{add_to_recording, Declaration, WaveFile};
//! let declaration: Declaration = serde_json::from_str(r#"{"sources": [
//!     {"name": "Stage", "audio": {"bed": {"pack": "AP_00010002", "tracks": [1, 2]}}, "dialogue": "music"},
//!     {"name": "Host", "audio": {"object": {"track": 3, "position": {"azimuth": 0, "elevation": 0}}}, "language": "fr", "dialogue": "commentary"}
//! ]}"#).map_err(|error| error.to_string())?;
//! let made = add_to_recording("take.wav".as_ref(), &declaration)?;
//! let document = WaveFile::open(&made.path)?.document()?;
//! # Ok::<(), String>(())
//! ```
//!
//! Files: container.rs (the chunks of the file), channel_allocation.rs (`chna`), document.rs (`axml`), elements.rs (the typed
//! elements), identifier.rs, time.rs, common_definitions.rs (ITU-R BS.2094), xml.rs (the tree that keeps what is not known),
//! check.rs, declaration.rs (beds and objects), summary.rs (what a model of any maker says, for a person), linked_file.rs and recording_identity.rs (the new file and its link).
//! Each says which recommendation its layout comes from. README.md has the list, and what is not here.

mod channel_allocation;
mod check;
pub mod common_definitions;
mod container;
mod declaration;
mod document;
mod elements;
mod identifier;
mod linked_file;
mod recording_identity;
mod summary;
mod time;
mod xml;

pub use channel_allocation::{ChannelAllocation, TrackEntry};
pub use check::{check, check_strictly, Finding, Severity};
pub use container::{lay_out, Chunk, ChunkName, FileLayout, Format, WaveFile};
pub use declaration::{AudioFacts, Declaration, Person, ProgrammeDeclaration, SourceAudio, SourceDeclaration};
pub use document::{AudioFormatExtended, Document};
pub use elements::{BlockFormat, ChannelFormat, Content, ContentKind, Object, PackFormat, Position, Programme, StreamFormat, TrackFormat, TrackUnique};
pub use identifier::{Identifier, IdentifierKind};
pub use linked_file::{add_to_recording, write_linked_file, ExistingModel, LinkedFile};
pub use summary::{describe, ModelSummary, ProgrammeSummary, SourceSummary};
pub use time::Time;
pub use xml::{Element, Node};
