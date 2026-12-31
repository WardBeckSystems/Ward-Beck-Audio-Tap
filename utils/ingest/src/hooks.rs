// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Where the other parts of asset management join the import.
//!
//! - **Gate checks** (WBSps.ca-Site-building-tools#145): a `Gate` looks at the verified copy and its record before the file
//!   gets its name. One reason is enough for the quarantine.
//! - **Profiling** (#146) and **the catalogue** (#140): a `Follower` is told of each new asset, after the file and its
//!   record are in the store. It keeps what it makes in its own place, by the UUID (Universally Unique Identifier) or the
//!   checksum of the audio, so nothing waits for it and the record is written once.
//!
//! The part that makes the `Hooks` (apps/import) takes them in. Each is called on the thread of the import, one at a time.

use crate::record::Record;
use std::path::Path;

/// A check that can send a file to the quarantine.
pub trait Gate: Send + Sync {
    /// Gives each reason against the file. `copy` is the verified copy. It has no name yet and must not be changed.
    fn reasons(&self, record: &Record, copy: &Path) -> Vec<String>;
}

/// A part that is told of new assets.
pub trait Follower: Send + Sync {
    /// `file` is in the store now, or in its quarantine (`record.state`). Long work goes to a queue of the follower.
    fn arrived(&self, record: &Record, file: &Path);
}

/// The parts that join.
#[derive(Default)]
pub struct Hooks {
    pub gates: Vec<Box<dyn Gate>>,
    pub followers: Vec<Box<dyn Follower>>,
}
