// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! `RingMap`: a reader's own map of a Ward-Beck ring that another process writes, read at the live edge.
//!
//! Why a separate file: reading another process's ring through shared memory (maps, the head word, the sweep's lock) is
//! one job, apart from the writer (flow.rs) and the file reads of `ExtFlow` (ext.rs). Users: apps/mxl readout.rs (the
//! levels and the PCM of a flow of another process: the meters, the listen stream, every AES67 transmitter).
//!
//! Why: in a split Tap (WBS_PROCESSES=racks) the engine read such a flow as a copy of the whole ring, kept up to 5 s, so
//! its levels and its transmitted audio could be 5 s old (Ward-Beck-Audio-Tap#82). A map shows each commit of the
//! writer at once, with no copy of the ring.

use super::*;

/// A read-only map of ring.header and ring.data of one Ward-Beck flow, with the shared lock on ring.header while it
/// lives, so that the sweep of idle flows never removes a ring that this reader holds (sweep.rs, Tap #79).
pub struct RingMap {
    header: Mmap,
    data: Mmap,
    /// The ids (device, inode) of ring.header and ring.data when mapped. Why: `current` sees a ring made again.
    ids: (u64, u64),
    pub channel_count: usize,
    pub buffer_length: usize,
    pub sample_rate: u32,
    _lock: File,
}

/// Gives a file's id (device and inode on Unix, the length elsewhere). Why: a ring made again is a new file.
fn file_id(m: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        m.dev().rotate_left(32) ^ m.ino()
    }
    #[cfg(not(unix))]
    {
        m.len()
    }
}

impl RingMap {
    /// Maps the ring in the flow folder `dir` (ring.header + ring.data) and holds it. Gives None when the folder has no
    /// born Ward-Beck ring (no MXL1 header, an empty ring, a data file shorter than the header says) or the sweep
    /// removed it meanwhile.
    ///
    /// Why: see the file comment.
    pub fn open(dir: &Path) -> Option<RingMap> {
        let hp = dir.join("ring.header");
        let dp = dir.join("ring.data");
        let hf = File::open(&hp).ok()?;
        let lock = sweep::hold(File::open(&hp).ok()?, &hp)?;
        if hf.metadata().ok()?.len() < HEADER_SIZE as u64 {
            return None;
        }
        // SAFETY: a read-only shared map of a ring.header. The writer writes it in place and never makes it shorter
        // (flow.rs initialise_files); the sweep removes it only without holders (we hold the lock).
        let header = unsafe { memmap2::MmapOptions::new().len(HEADER_SIZE).map(&hf).ok()? };
        let h = unpack_header(&header);
        let (nch, len) = (h.channel_count as usize, h.buffer_length as usize);
        if h.magic != HEADER_MAGIC || nch == 0 || len == 0 {
            return None;
        }
        let df = File::open(&dp).ok()?;
        let size = nch * len * 4;
        if (df.metadata().ok()?.len() as usize) < size {
            return None;
        }
        // SAFETY: a read-only shared map of ring.data. The writer makes a ring of a new size as a new file renamed
        // over the old one (flow.rs), so this map keeps its own file and never faults.
        let data = unsafe { memmap2::MmapOptions::new().len(size).map(&df).ok()? };
        let ids = (file_id(&hf.metadata().ok()?), file_id(&df.metadata().ok()?));
        Some(RingMap { header, data, ids, channel_count: nch, buffer_length: len, sample_rate: h.sample_rate, _lock: lock })
    }

    /// Gives true while the folder `dir` still has the files that this map holds (not made again, not removed).
    ///
    /// Why: a writer that makes its ring again (a new size, after a sweep) writes new files: the reader maps them again.
    pub fn current(&self, dir: &Path) -> bool {
        let id = |f: &str| fs::metadata(dir.join(f)).ok().map(|m| file_id(&m));
        id("ring.header") == Some(self.ids.0) && id("ring.data") == Some(self.ids.1)
    }

    /// Gives the writer's head now (the ring position of the next frame it writes).
    ///
    /// Why: the reader reads up to it; the writer stores it after the samples of each commit (flow.rs).
    pub fn head(&self) -> usize {
        // SAFETY: the map is HEADER_SIZE bytes and page-aligned, so bytes 8 … 11 are an aligned u32 the writer stores.
        let w = unsafe { &*(self.header.as_ptr().add(8) as *const AtomicU32) }.load(Ordering::Acquire);
        w as usize % self.buffer_length
    }

    /// Gives the writer's last commit time (TAI ns, bytes 24 … 31 of the header). Why: a reader sees a stopped writer.
    pub fn tai_ns(&self) -> u64 {
        unpack_header(&self.header).tai_timestamp_ns
    }

    /// Appends `count` frames of channel `ch` from ring position `start` (on past the end of the ring to its start) as
    /// little-endian Float32 bytes. Why: the PCM route sends planar Float32 LE.
    pub fn read_raw(&self, ch: usize, start: usize, count: usize, out: &mut Vec<u8>) {
        let l = self.buffer_length;
        if ch >= self.channel_count {
            out.resize(out.len() + count * 4, 0);
            return;
        }
        let (mut pos, mut left) = (start % l, count);
        while left > 0 {
            let take = left.min(l - pos);
            let at = (ch * l + pos) * 4;
            out.extend_from_slice(&self.data[at..at + take * 4]);
            left -= take;
            pos = 0;
        }
    }

    /// Gives the peak and the RMS (linear, 0 … 1) of each channel over the last `frames` frames before the head.
    ///
    /// Why: the meters of a flow of another process show its level now, as the meter of an engine flow does.
    pub fn levels(&self, frames: usize) -> (Vec<f64>, Vec<f64>) {
        let l = self.buffer_length;
        let n = frames.clamp(1, l);
        let start = (self.head() + l - n) % l;
        let mut raw = Vec::with_capacity(n * 4);
        (0..self.channel_count)
            .map(|ch| {
                raw.clear();
                self.read_raw(ch, start, n, &mut raw);
                let (mut pk, mut sq) = (0.0f64, 0.0f64);
                for c in raw.chunks_exact(4) {
                    let v = f32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f64;
                    pk = pk.max(v.abs());
                    sq += v * v;
                }
                (pk, (sq / n as f64).sqrt())
            })
            .unzip()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(name: &str) -> std::path::PathBuf {
        let b = std::env::temp_dir().join(format!("wbs-mxl-ringmap-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&b);
        b
    }

    /// A writer's commit shows in the map at once: the head, the samples, the levels of the last 100 ms.
    /// Why: Tap #82: a flow of another process must not be read from a copy seconds old.
    #[test]
    fn a_commit_shows_at_once() {
        let b = base("live");
        let f = MxlFlow::new(&b.to_string_lossy(), "dom", "wbs-ringmap", "RING", 48000, 2, 48000, 256, "generator");
        f.set_clock_locked(false);
        f.birth();
        let m = RingMap::open(Path::new(&f.flow_dir())).expect("born ring");
        assert_eq!((m.channel_count, m.buffer_length, m.sample_rate), (2, 48000, 48000));
        write_planar(&f, &[vec![0.1; 4800], vec![-0.2; 4800]]);
        assert_eq!(m.head(), 4800);
        let (pk, rms) = m.levels(4800);
        assert!((pk[0] - 0.1).abs() < 1e-6 && (pk[1] - 0.2).abs() < 1e-6 && (rms[1] - 0.2).abs() < 1e-6, "{pk:?} {rms:?}");
        write_planar(&f, &[vec![0.5; 4800], vec![0.5; 4800]]);
        assert!((m.levels(4800).0[0] - 0.5).abs() < 1e-6, "the next commit, no copy");
        let mut raw = Vec::new();
        m.read_raw(1, 47_990, 20, &mut raw); // across the end of the ring
        assert_eq!(raw.len(), 80);
        assert!(m.current(Path::new(&f.flow_dir())));
        assert!(RingMap::open(&b.join("none")).is_none());
        let _ = fs::remove_dir_all(&b);
    }

    /// A reader's map holds the ring: the sweep keeps an idle flow while the map lives. Why: sweep.rs, Tap #79.
    #[cfg(unix)]
    #[test]
    fn a_map_holds_the_ring() {
        let b = base("held");
        let f = MxlFlow::new(&b.to_string_lossy(), "dom", "wbs-ringmap-held", "RING", 48000, 1, 4800, 256, "generator");
        f.birth();
        let m = RingMap::open(Path::new(&f.flow_dir())).expect("born ring");
        let hp = Path::new(&f.flow_dir()).join("ring.header");
        let probe = File::open(&hp).unwrap();
        assert!(probe.try_lock().is_err(), "the sweep cannot take the exclusive lock while the map lives");
        drop(m);
        drop(f);
        assert!(probe.try_lock().is_ok(), "the lock ends with the map (and the writer)");
        let _ = fs::remove_dir_all(&b);
    }
}
