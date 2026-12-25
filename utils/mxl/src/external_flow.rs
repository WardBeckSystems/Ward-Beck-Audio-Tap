// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! `ExtFlow`: a flow that another writer owns, and its reader.
//!
//! Why a separate file: an external flow has a different layout (the CBC (Canadian Broadcasting Corporation) MXL (Media eXchange Layer) continuous layout) from the flows that
//! this Tap writes (write.rs). A Ward-Beck ring (ring.header + ring.data) that another process of the Tap writes (one
//! process per rack, docs/PROCESSES.md) is read here too. lib.rs re-exports it. Users: `Locate::external_flow` (apps/mxl), wbs-rackio `Reader`.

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
    /// Opens a Ward-Beck ring that another process writes (ring.header + ring.data in `dir`). Gives None when the
    /// folder has no ring.header with the MXL1 magic or the ring is empty.
    ///
    /// Why: with one process per rack, a flow of one rack (a PL400 player, a fader output) is read by another rack
    /// (the AES67 transmitters, the router) straight from shared memory: no copy of the audio.
    pub fn native(flow_id: &str, label: &str, domain_id: &str, folder: std::path::PathBuf) -> Option<ExtFlow> {
        let mut header_bytes = [0u8; HEADER_SIZE];
        File::open(folder.join("ring.header")).ok()?.read_exact(&mut header_bytes).ok()?;
        let header = unpack_header(&header_bytes);
        if header.magic != HEADER_MAGIC || header.buffer_length == 0 {
            return None;
        }
        Some(ExtFlow {
            flow_id: flow_id.to_string(),
            label: label.to_string(),
            domain_id: domain_id.to_string(),
            channel_count: (header.channel_count as usize).max(1),
            sample_rate: header.sample_rate,
            quantum: (header.quantum as usize).clamp(1, 48000),
            buffer_length: header.buffer_length as usize,
            dir: folder,
        })
    }

    /// Gives the facts of a listed, unborn flow of another process (its flow_def.json with `"unborn": true`, no ring
    /// yet; WBS_RINGS_LISTED). None when `def` is not such a listing. Its reads give nothing until the flow is born.
    ///
    /// Why: in a split Tap a flow of another process is listed (its channels, rate, label) before its first want, as
    /// the engine lists its own unborn flows; the finder that gives it also asks its writer for the ring
    /// (`want_remote`), and the next look reads the ring.
    pub fn unborn(flow_id: &str, definition: &Value, domain_id: &str, folder: std::path::PathBuf) -> Option<ExtFlow> {
        if definition.get("unborn") != Some(&Value::Bool(true)) {
            return None;
        }
        let number_of = |key: &str| definition.get(key).and_then(Value::as_u64);
        Some(ExtFlow {
            flow_id: flow_id.to_string(),
            label: definition.get("label").and_then(Value::as_str).unwrap_or(flow_id).to_string(),
            domain_id: domain_id.to_string(),
            channel_count: number_of("channel_count").unwrap_or(1).max(1) as usize,
            sample_rate: number_of("sample_rate").unwrap_or(48000) as u32,
            quantum: number_of("quantum").unwrap_or(256).clamp(1, 48000) as usize,
            buffer_length: number_of("buffer_length").unwrap_or(0) as usize,
            dir: folder,
        })
        .filter(|flow| flow.buffer_length > 0)
    }

    /// Gives true while the folder has the flow's flow_def.json (born or a listing). Why: a cache keeps a listed, unborn
    /// flow a short time (it has no ring files for `exists`).
    pub fn listed(&self) -> bool {
        self.dir.join("flow_def.json").exists()
    }

    /// Gives true for a Ward-Beck ring (ring.header, no `data`). Why: the two layouts keep the head and the samples
    /// in different files.
    pub fn is_native(&self) -> bool {
        !self.dir.join("data").exists() && self.dir.join("ring.header").exists()
    }

    /// Gives true while the flow's files are there. Why: a cache of flows drops a flow that its writer removed.
    pub fn exists(&self) -> bool {
        self.dir.join("data").exists() || self.dir.join("ring.header").exists()
    }

    /// Gives the writer's absolute head index (the u64 at 0xC8 of `data`). Gives None when the flow is gone, and for
    /// a Ward-Beck ring (its header has the ring position only, as an engine flow).
    ///
    /// Why: a reader must know how far the writer is.
    pub fn write_index(&self) -> Option<u64> {
        use std::io::{Seek, SeekFrom};
        let mut data_file = File::open(self.dir.join("data")).ok()?;
        data_file.seek(SeekFrom::Start(0xC8)).ok()?;
        let mut bytes = [0u8; 8];
        data_file.read_exact(&mut bytes).ok()?;
        Some(u64::from_le_bytes(bytes))
    }

    /// Gives the ring position of the writer's head: the absolute head index modulo the ring length.
    ///
    /// Why: a reader reads up to this position.
    ///
    /// A Ward-Beck ring whose shape (length, rate, channels) is no longer the one this reader opened gives None: its
    /// writer made it again (an unborn listing at 48 kHz born at 88.2 kHz, a new rate). The reader then opens it again.
    /// Why: COMS read wbs-pod-pod16 (88.2 kHz, 882,000 frames) with the 48 kHz, 480,000-frame shape it opened at start;
    /// at each wrap of the real ring the head went 1.7 s ahead: one dropout every 10 s (Ward-Beck-Audio-Tap#62).
    pub fn write_head(&self) -> Option<usize> {
        if self.is_native() {
            let mut header_bytes = [0u8; HEADER_SIZE];
            File::open(self.dir.join("ring.header")).ok()?.read_exact(&mut header_bytes).ok()?;
            let header = unpack_header(&header_bytes);
            if !self.same_shape(&header) {
                return None;
            }
            return Some(header.write_head as usize % self.buffer_length.max(1));
        }
        Some((self.write_index()? % self.buffer_length as u64) as usize)
    }

    /// Tells if a ring.header still has this flow's shape: its length, rate and channels. Why: see `write_head`.
    pub fn same_shape(&self, header: &RingHeader) -> bool {
        header.magic == HEADER_MAGIC
            && header.buffer_length as usize == self.buffer_length
            && header.sample_rate == self.sample_rate
            && (header.channel_count as usize).max(1) == self.channel_count
    }

    /// Tells if the ring on disk still has this flow's shape (true for a ring that has no ring.header: nothing to
    /// compare). Why: a cache of flows must not give a reader the shape of a ring that its writer made again.
    pub fn ring_unchanged(&self) -> bool {
        let mut header_bytes = [0u8; HEADER_SIZE];
        match File::open(self.dir.join("ring.header")).and_then(|mut header_file| header_file.read_exact(&mut header_bytes)) {
            Ok(()) => self.same_shape(&unpack_header(&header_bytes)),
            Err(_) => true,
        }
    }

    /// Reads `count` frames of each channel from ring position `start`, past the end of the ring to its start.
    /// A frame that cannot be read is 0.0. Gives no channels when the `channels` (or ring.data) file cannot be
    /// opened. Both layouts are planar: channel 0's ring, then channel 1's …
    ///
    /// Why: a module reads an external flow with the same planar form as an engine flow.
    pub fn read_planar(&self, start: usize, count: usize) -> Vec<Vec<f32>> {
        use std::io::{Seek, SeekFrom};
        let buffer_length = self.buffer_length;
        let file = if self.is_native() { "ring.data" } else { "channels" };
        let Ok(mut ring_file) = File::open(self.dir.join(file)) else { return Vec::new() };
        (0..self.channel_count)
            .map(|channel| {
                let mut out = Vec::with_capacity(count);
                let (mut position, mut left) = (start % buffer_length, count.min(buffer_length));
                while left > 0 {
                    let take = left.min(buffer_length - position);
                    let mut raw = vec![0u8; take * 4];
                    let ok = ring_file.seek(SeekFrom::Start(((channel * buffer_length + position) * 4) as u64)).is_ok() && ring_file.read_exact(&mut raw).is_ok();
                    if !ok {
                        raw.iter_mut().for_each(|byte| *byte = 0);
                    }
                    out.extend(bytes_to_samples(&raw));
                    left -= take;
                    position = 0;
                }
                out
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Ward-Beck ring that one process writes is read by another as an ExtFlow: format, head and samples.
    /// Why: one process per rack reads the flows of the other racks this way (docs/PROCESSES.md §3).
    #[test]
    fn a_native_ring_reads_as_an_external_flow() {
        let base = std::env::temp_dir().join(format!("wbs-mxl-native-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let flow = MxlFlow::new(&base.to_string_lossy(), "dom", "wbs-flow-rack", "RACK", 48000, 2, 4800, 256, "generator");
        flow.set_clock_locked(false);
        flow.birth();
        write_planar(&flow, &[vec![0.25; 120], vec![-0.5; 120]]);
        let external = ExtFlow::native("wbs-flow-rack", "RACK", "dom", std::path::PathBuf::from(flow.flow_dir())).expect("ring.header");
        assert!(external.is_native() && external.exists());
        assert_eq!((external.channel_count, external.sample_rate, external.buffer_length), (2, 48000, 4800));
        assert_eq!(external.write_head(), Some(120));
        assert_eq!(external.write_index(), None);
        let planar = external.read_planar(0, 120);
        assert!(planar[0].iter().all(|&sample| sample == 0.25) && planar[1].iter().all(|&sample| sample == -0.5));
        assert!(ExtFlow::native("x", "x", "dom", base.join("none")).is_none());
        let _ = fs::remove_dir_all(&base);
    }

    /// A reader that opened a ring of one shape gets no head once the writer made the ring again with another shape
    /// (Ward-Beck-Audio-Tap#62: 48 kHz at start, 88.2 kHz after): it opens the flow again, with the right shape.
    #[test]
    fn a_ring_made_again_with_another_shape_gives_no_head() {
        let base = std::env::temp_dir().join(format!("wbs-mxl-reshape-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let flow = MxlFlow::new(&base.to_string_lossy(), "dom", "wbs-flow-reshape", "RESHAPE", 48000, 4, 4800, 256, "generator");
        flow.set_clock_locked(false);
        flow.birth();
        write_planar(&flow, &[vec![0.0; 120], vec![0.0; 120], vec![0.0; 120], vec![0.0; 120]]);
        let folder = std::path::PathBuf::from(flow.flow_dir());
        let old = ExtFlow::native("wbs-flow-reshape", "RESHAPE", "dom", folder.clone()).expect("ring.header");
        assert_eq!(old.write_head(), Some(120));
        assert!(old.ring_unchanged());
        // The writer makes the ring again at 88.2 kHz (the header of the same folder).
        let mut header_bytes = [0u8; HEADER_SIZE];
        File::open(folder.join("ring.header")).unwrap().read_exact(&mut header_bytes).unwrap();
        header_bytes[44..48].copy_from_slice(&88200u32.to_le_bytes());
        header_bytes[52..56].copy_from_slice(&8820u32.to_le_bytes());
        fs::write(folder.join("ring.header"), header_bytes).unwrap();
        assert_eq!(old.write_head(), None, "the old shape gives no head");
        assert!(!old.ring_unchanged());
        let new = ExtFlow::native("wbs-flow-reshape", "RESHAPE", "dom", folder).expect("ring.header");
        assert_eq!((new.sample_rate, new.buffer_length), (88200, 8820));
        assert_eq!(new.write_head(), Some(120), "opened again, it reads the head");
        let _ = fs::remove_dir_all(&base);
    }
}
