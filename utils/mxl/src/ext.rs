// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! `ExtFlow`: a flow that another writer owns, and its reader.
//!
//! Why a separate file: an external flow has a different layout (the CBC MXL continuous layout) from the flows that
//! this Tap writes (flow.rs). lib.rs re-exports it. Users: `Locate::external_flow` (apps/mxl), wbs-rackio `Reader`.

use super::*;

/// A flow that another writer owns (the CBC MXL continuous layout): a `data` header and a planar `channels` ring.
///
/// Why: a module can take its input from a flow of another process or another domain.
#[derive(Clone, Debug)]
pub struct ExtFlow {
    pub flow_id: String,
    pub label: String,
    pub domain_id: String,
    pub channel_count: usize,
    pub sample_rate: u32,
    pub quantum: usize,
    pub buffer_length: usize,
    pub dir: std::path::PathBuf,
}

impl ExtFlow {
    /// Gives the writer's absolute head index (the u64 at 0xC8 of `data`). Gives None when the flow is gone.
    ///
    /// Why: a reader must know how far the writer is.
    pub fn write_index(&self) -> Option<u64> {
        use std::io::{Seek, SeekFrom};
        let mut f = File::open(self.dir.join("data")).ok()?;
        f.seek(SeekFrom::Start(0xC8)).ok()?;
        let mut b = [0u8; 8];
        f.read_exact(&mut b).ok()?;
        Some(u64::from_le_bytes(b))
    }

    /// Gives the ring position of the writer's head: the absolute head index modulo the ring length.
    ///
    /// Why: a reader reads up to this position.
    pub fn write_head(&self) -> Option<usize> {
        Some((self.write_index()? % self.buffer_length as u64) as usize)
    }

    /// Reads `count` frames of each channel from ring position `start`, past the end of the ring to its start.
    /// A frame that cannot be read is 0.0. Gives no channels when the `channels` file cannot be opened.
    ///
    /// Why: a module reads an external flow with the same planar form as an engine flow.
    pub fn read_planar(&self, start: usize, count: usize) -> Vec<Vec<f32>> {
        use std::io::{Seek, SeekFrom};
        let l = self.buffer_length;
        let Ok(mut f) = File::open(self.dir.join("channels")) else { return Vec::new() };
        (0..self.channel_count)
            .map(|ch| {
                let mut out = Vec::with_capacity(count);
                let (mut pos, mut left) = (start % l, count.min(l));
                while left > 0 {
                    let take = left.min(l - pos);
                    let mut raw = vec![0u8; take * 4];
                    let ok = f.seek(SeekFrom::Start(((ch * l + pos) * 4) as u64)).is_ok() && f.read_exact(&mut raw).is_ok();
                    if !ok {
                        raw.iter_mut().for_each(|b| *b = 0);
                    }
                    out.extend(bytes_to_f32(&raw));
                    left -= take;
                    pos = 0;
                }
                out
            })
            .collect()
    }
}
