// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Gives an asset of the store back, in parts, as it came in (WardBeckSystems/WBSps.ca-Site-building-tools#141).
//!
//! Why: a page that gave its sound to the Tap keeps only a copy for speed. When that copy is gone, it reads the file here.

use crate::copy::{disk_failure, Failure};
use crate::record::State;
use crate::store::Store;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use uuid::Uuid;

impl Store {
    /// Gives at most `most` bytes of the file of an asset, from byte `from` on. None: there is no such asset, or it is in the
    /// quarantine. Empty: the file ends before `from`.
    pub fn read_part(&self, uuid: &Uuid, from: u64, most: u64) -> Result<Option<Vec<u8>>, Failure> {
        let path = self.entries().iter().find(|entry| entry.uuid == *uuid && entry.state == State::Imported).map(|entry| self.path_of(entry));
        let Some(path) = path else { return Ok(None) };
        // A link that took the place of the file could lead out of the store.
        if !path.symlink_metadata().map_err(disk_failure(&path))?.is_file() {
            return Err(Failure::Failed(format!("{}: not a file", path.display())));
        }
        let (mut file, mut part) = (File::open(&path).map_err(disk_failure(&path))?, Vec::new());
        file.seek(SeekFrom::Start(from)).map_err(disk_failure(&path))?;
        file.take(most).read_to_end(&mut part).map_err(disk_failure(&path))?;
        Ok(Some(part))
    }
}
