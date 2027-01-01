// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The map of the audio groups in one wide flow (WardBeckSystems/WBSps.ca-Site-building-tools#168): which channels are
//! the main programme, which are the described video, in which language, and for which loudspeakers.
//!
//! The words are those of SMPTE (Society of Motion Picture and Television Engineers): ST 377-41 for the content and the
//! use, ST 2110-30 and ST 377-42 for the layout. A map is declared by a person or read from a record. It is never
//! guessed from the number of channels or from the name of a file.
//!
//! Each channel of the flow is in one group, and in one only. This crate opens no file and touches no sound.

mod content;
mod layout;
mod outputs;
mod record;
mod written;

pub use content::{Content, StreamPurpose, Use};
pub use layout::Layout;
pub use outputs::{NotRouted, Outputs, Routed};
pub use record::{AudioGroups, Group};
pub use written::Refusal;

/// The version of the record that this crate writes, and the newest that it reads.
pub const SCHEMA_VERSION: u32 = 1;
/// The most channels of a flow.
pub const MOST_CHANNELS: u16 = 16;
/// The longest written record, in bytes.
pub const MOST_TEXT: usize = 1 << 20;
