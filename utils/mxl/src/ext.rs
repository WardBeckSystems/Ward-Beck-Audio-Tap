// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! `ExtFlow`: a flow that another writer owns, and its reader.
//!
//! Why a separate file: an external flow has a different layout (the CBC MXL continuous layout) from the flows that
//! this Tap writes (flow.rs). A Ward-Beck ring (ring.header + ring.data) that another process of the Tap writes (one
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
    pub fn native(flow_id: &str, label: &str, domain_id: &str, dir: std::path::PathBuf) -> Option<ExtFlow> {
        let mut h = [0u8; HEADER_SIZE];
        File::open(dir.join("ring.header")).ok()?.read_exact(&mut h).ok()?;
        let r = unpack_header(&h);
        if r.magic != HEADER_MAGIC || r.buffer_length == 0 {
            return None;
        }
        Some(ExtFlow {
            flow_id: flow_id.to_string(),
            label: label.to_string(),
            domain_id: domain_id.to_string(),
            channel_count: (r.channel_count as usize).max(1),
            sample_rate: r.sample_rate,
            quantum: (r.quantum as usize).clamp(1, 48000),
            buffer_length: r.buffer_length as usize,
            dir,
        })
    }

    /// Gives the facts of a listed, unborn flow of another process (its flow_def.json with `"unborn": true`, no ring
    /// yet; WBS_RINGS_LISTED). None when `def` is not such a listing. Its reads give nothing until the flow is born.
    ///
    /// Why: in a split Tap a flow of another process is listed (its channels, rate, label) before its first want, as
    /// the engine lists its own unborn flows; the finder that gives it also asks its writer for the ring
    /// (`want_remote`), and the next look reads the ring.
    pub fn unborn(flow_id: &str, def: &Value, domain_id: &str, dir: std::path::PathBuf) -> Option<ExtFlow> {
        if def.get("unborn") != Some(&Value::Bool(true)) {
            return None;
        }
        let n = |k: &str| def.get(k).and_then(Value::as_u64);
        Some(ExtFlow {
            flow_id: flow_id.to_string(),
            label: def.get("label").and_then(Value::as_str).unwrap_or(flow_id).to_string(),
            domain_id: domain_id.to_string(),
            channel_count: n("channel_count").unwrap_or(1).max(1) as usize,
            sample_rate: n("sample_rate").unwrap_or(48000) as u32,
            quantum: n("quantum").unwrap_or(256).clamp(1, 48000) as usize,
            buffer_length: n("buffer_length").unwrap_or(0) as usize,
            dir,
        })
        .filter(|f| f.buffer_length > 0)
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
        if self.is_native() {
            let mut h = [0u8; HEADER_SIZE];
            File::open(self.dir.join("ring.header")).ok()?.read_exact(&mut h).ok()?;
            return Some(unpack_header(&h).write_head as usize % self.buffer_length.max(1));
        }
        Some((self.write_index()? % self.buffer_length as u64) as usize)
    }

    /// Reads `count` frames of each channel from ring position `start`, past the end of the ring to its start.
    /// A frame that cannot be read is 0.0. Gives no channels when the `channels` (or ring.data) file cannot be
    /// opened. Both layouts are planar: channel 0's ring, then channel 1's …
    ///
    /// Why: a module reads an external flow with the same planar form as an engine flow.
    pub fn read_planar(&self, start: usize, count: usize) -> Vec<Vec<f32>> {
        use std::io::{Seek, SeekFrom};
        let l = self.buffer_length;
        let file = if self.is_native() { "ring.data" } else { "channels" };
        let Ok(mut f) = File::open(self.dir.join(file)) else { return Vec::new() };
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A Ward-Beck ring that one process writes is read by another as an ExtFlow: format, head and samples.
    /// Why: one process per rack reads the flows of the other racks this way (docs/PROCESSES.md §3).
    #[test]
    fn a_native_ring_reads_as_an_external_flow() {
        let b = std::env::temp_dir().join(format!("wbs-mxl-native-{}", std::process::id()));
        let _ = fs::remove_dir_all(&b);
        let f = MxlFlow::new(&b.to_string_lossy(), "dom", "wbs-flow-rack", "RACK", 48000, 2, 4800, 256, "generator");
        f.set_clock_locked(false);
        f.birth();
        write_planar(&f, &[vec![0.25; 120], vec![-0.5; 120]]);
        let e = ExtFlow::native("wbs-flow-rack", "RACK", "dom", std::path::PathBuf::from(f.flow_dir())).expect("ring.header");
        assert!(e.is_native() && e.exists());
        assert_eq!((e.channel_count, e.sample_rate, e.buffer_length), (2, 48000, 4800));
        assert_eq!(e.write_head(), Some(120));
        assert_eq!(e.write_index(), None);
        let p = e.read_planar(0, 120);
        assert!(p[0].iter().all(|&v| v == 0.25) && p[1].iter().all(|&v| v == -0.5));
        assert!(ExtFlow::native("x", "x", "dom", b.join("none")).is_none());
        let _ = fs::remove_dir_all(&b);
    }
}
