// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! `RingMap`: a reader's own map of a Ward-Beck ring that another process writes, read at the live edge.
//!
//! Why a separate file: reading another process's ring through shared memory (maps, the head word, the sweep's lock) is
//! one job, apart from the writer (write.rs) and the file reads of `ExtFlow` (external_flow.rs). Users: apps/mxl readout.rs (the
//! levels and the PCM (Pulse-Code Modulation) of a flow of another process: the meters, the listen stream, every AES67 transmitter).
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
pub(crate) fn file_id(metadata: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        metadata.dev().rotate_left(32) ^ metadata.ino()
    }
    #[cfg(not(unix))]
    {
        metadata.len()
    }
}

/// Tells if the file at `path` still has the id `id`. It does not allocate (a ring's path is short).
pub(crate) fn same_file_as(path: &Path, id: u64) -> bool {
    fs::metadata(path).is_ok_and(|metadata| file_id(&metadata) == id)
}

/// The bytes of a ring of `channel_count` channels of `buffer_length` frames of 4 bytes, or None past what a memory
/// map can hold. Why: both numbers come from a header that another process wrote; a product that wraps would pass the
/// test of the file's length (WardBeckSystems/WBSps.ca-Site-building-tools#41).
fn ring_bytes(channel_count: usize, buffer_length: usize) -> Option<usize> {
    channel_count.checked_mul(buffer_length)?.checked_mul(4).filter(|size| *size <= isize::MAX as usize)
}

impl RingMap {
    /// Maps the ring in the flow folder `dir` (ring.header + ring.data) and holds it. Gives None when the folder has no
    /// born Ward-Beck ring (no MXL1 header, an empty ring, a data file shorter than the header says) or the sweep
    /// removed it meanwhile.
    ///
    /// Why: see the file comment.
    pub fn open(folder: &Path) -> Option<RingMap> {
        let header_path = folder.join("ring.header");
        let data_path = folder.join("ring.data");
        let header_file = File::open(&header_path).ok()?;
        let lock = sweep::hold(File::open(&header_path).ok()?, &header_path)?;
        if header_file.metadata().ok()?.len() < HEADER_SIZE as u64 {
            return None;
        }
        // SAFETY: a read-only shared map of a ring.header. The writer writes it in place and never makes it shorter
        // (files.rs `FlowFiles::create`); the sweep removes it only without holders (we hold the lock).
        let header = unsafe { memmap2::MmapOptions::new().len(HEADER_SIZE).map(&header_file).ok()? };
        let ring_header = unpack_header(&header);
        let (channel_count, buffer_length) = (ring_header.channel_count as usize, ring_header.buffer_length as usize);
        if ring_header.magic != HEADER_MAGIC || channel_count == 0 || buffer_length == 0 {
            return None;
        }
        let data_file = File::open(&data_path).ok()?;
        let size = ring_bytes(channel_count, buffer_length)?;
        if (data_file.metadata().ok()?.len() as usize) < size {
            return None;
        }
        // SAFETY: a read-only shared map of ring.data. The writer makes a ring of a new size as a new file renamed
        // over the old one (files.rs), so this map keeps its own file and never faults.
        let data = unsafe { memmap2::MmapOptions::new().len(size).map(&data_file).ok()? };
        let ids = (file_id(&header_file.metadata().ok()?), file_id(&data_file.metadata().ok()?));
        Some(RingMap { header, data, ids, channel_count, buffer_length, sample_rate: ring_header.sample_rate, _lock: lock })
    }

    /// Gives true while the folder `dir` still has the files that this map holds (not made again, not removed).
    ///
    /// Why: a writer that makes its ring again (a new size, after a sweep) writes new files: the reader maps them again.
    pub fn current(&self, folder: &Path) -> bool {
        self.current_at(&folder.join("ring.header"), &folder.join("ring.data"))
    }

    /// `current` with the two paths made already. Why: `HeldRing` asks on the audio thread, where nothing allocates.
    pub(crate) fn current_at(&self, header_path: &Path, data_path: &Path) -> bool {
        same_file_as(header_path, self.ids.0) && same_file_as(data_path, self.ids.1)
    }

    /// The mapped header, for its shape.
    pub(crate) fn header(&self) -> RingHeader {
        unpack_header(&self.header)
    }

    /// Fills `out` with the frames of channel `channel` from ring position `start`, past the end of the ring to its
    /// start. A channel that the ring does not have gives silence. It does not allocate.
    pub(crate) fn read_samples(&self, channel: usize, start: usize, out: &mut [f32]) {
        out.fill(0.0);
        if channel >= self.channel_count {
            return;
        }
        let (mut position, mut done) = (start % self.buffer_length, 0);
        while done < out.len() {
            let take = (out.len() - done).min(self.buffer_length - position);
            let at = (channel * self.buffer_length + position) * 4;
            for (sample, bytes) in out[done..done + take].iter_mut().zip(self.data[at..at + take * 4].chunks_exact(4)) {
                *sample = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            }
            done += take;
            position = 0;
        }
    }

    /// Gives the writer's head now (the ring position of the next frame it writes).
    ///
    /// Why: the reader reads up to it; the writer stores it after the samples of each commit (write.rs).
    pub fn head(&self) -> usize {
        // SAFETY: the map is HEADER_SIZE bytes and page-aligned, so bytes 8 … 11 are an aligned u32 the writer stores.
        let write_head = unsafe { &*(self.header.as_ptr().add(8) as *const AtomicU32) }.load(Ordering::Acquire);
        write_head as usize % self.buffer_length
    }

    /// Gives the writer's last commit time (TAI (International Atomic Time) nanoseconds, bytes 24 … 31 of the header). Why: a reader sees a stopped writer.
    pub fn tai_nanoseconds(&self) -> u64 {
        unpack_header(&self.header).tai_timestamp_ns
    }

    /// Appends `count` frames of channel `ch` from ring position `start` (on past the end of the ring to its start) as
    /// little-endian Float32 bytes. Why: the PCM route sends planar Float32 LE.
    pub fn read_raw(&self, channel: usize, start: usize, count: usize, out: &mut Vec<u8>) {
        let buffer_length = self.buffer_length;
        if channel >= self.channel_count {
            out.resize(out.len() + count * 4, 0);
            return;
        }
        let (mut position, mut left) = (start % buffer_length, count);
        while left > 0 {
            let take = left.min(buffer_length - position);
            let at = (channel * buffer_length + position) * 4;
            out.extend_from_slice(&self.data[at..at + take * 4]);
            left -= take;
            position = 0;
        }
    }

    /// Gives the peak and the RMS (Root Mean Square) (linear, 0 … 1) of each channel over the last `frames` frames before the head.
    ///
    /// Why: the meters of a flow of another process show its level now, as the meter of an engine flow does.
    pub fn levels(&self, frames: usize) -> (Vec<f64>, Vec<f64>) {
        let buffer_length = self.buffer_length;
        let frame_count = frames.clamp(1, buffer_length);
        let start = (self.head() + buffer_length - frame_count) % buffer_length;
        let mut raw = Vec::with_capacity(frame_count * 4);
        (0..self.channel_count)
            .map(|channel| {
                raw.clear();
                self.read_raw(channel, start, frame_count, &mut raw);
                let (mut peak, mut square_sum) = (0.0f64, 0.0f64);
                for sample_bytes in raw.chunks_exact(4) {
                    let sample = f32::from_le_bytes([sample_bytes[0], sample_bytes[1], sample_bytes[2], sample_bytes[3]]) as f64;
                    peak = peak.max(sample.abs());
                    square_sum += sample * sample;
                }
                (peak, (square_sum / frame_count as f64).sqrt())
            })
            .unzip()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_size_that_would_wrap_is_refused() {
        assert_eq!(ring_bytes(2, 48000), Some(384_000));
        assert_eq!(ring_bytes(1 << (usize::BITS - 4), 4), None);
    }

    fn base(name: &str) -> std::path::PathBuf {
        let base = std::env::temp_dir().join(format!("wbs-mxl-ringmap-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        base
    }

    /// A writer's commit shows in the map at once: the head, the samples, the levels of the last 100 milliseconds.
    /// Why: Tap #82: a flow of another process must not be read from a copy seconds old.
    #[test]
    fn a_commit_shows_at_once() {
        let base = base("live");
        let flow = MxlFlow::new(&base.to_string_lossy(), "dom", "wbs-ringmap", "RING", 48000, 2, 48000, 256, "generator");
        flow.set_clock_locked(false);
        flow.birth();
        let map = RingMap::open(Path::new(&flow.flow_dir())).expect("born ring");
        assert_eq!((map.channel_count, map.buffer_length, map.sample_rate), (2, 48000, 48000));
        write_planar(&flow, &[vec![0.1; 4800], vec![-0.2; 4800]]);
        assert_eq!(map.head(), 4800);
        let (peak, rms) = map.levels(4800);
        assert!((peak[0] - 0.1).abs() < 1e-6 && (peak[1] - 0.2).abs() < 1e-6 && (rms[1] - 0.2).abs() < 1e-6, "{peak:?} {rms:?}");
        write_planar(&flow, &[vec![0.5; 4800], vec![0.5; 4800]]);
        assert!((map.levels(4800).0[0] - 0.5).abs() < 1e-6, "the next commit, no copy");
        let mut raw = Vec::new();
        map.read_raw(1, 47_990, 20, &mut raw); // across the end of the ring
        assert_eq!(raw.len(), 80);
        assert!(map.current(Path::new(&flow.flow_dir())));
        assert!(RingMap::open(&base.join("none")).is_none());
        let _ = fs::remove_dir_all(&base);
    }

    /// A reader's map holds the ring: the sweep keeps an idle flow while the map lives. Why: sweep.rs, Tap #79.
    #[cfg(unix)]
    #[test]
    fn a_map_holds_the_ring() {
        let base_folder = base("held");
        let flow = MxlFlow::new(&base_folder.to_string_lossy(), "dom", "wbs-ringmap-held", "RING", 48000, 1, 4800, 256, "generator");
        flow.birth();
        let map = RingMap::open(Path::new(&flow.flow_dir())).expect("born ring");
        let header_path = Path::new(&flow.flow_dir()).join("ring.header");
        let probe = File::open(&header_path).unwrap();
        assert!(probe.try_lock().is_err(), "the sweep cannot take the exclusive lock while the map lives");
        drop(map);
        drop(flow);
        assert!(probe.try_lock().is_ok(), "the lock ends with the map (and the writer)");
        let _ = fs::remove_dir_all(&base_folder);
    }
}
