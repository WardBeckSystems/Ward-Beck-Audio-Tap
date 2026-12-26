// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! `HeldRing`: one reader's hold on the ring of another writer, for an audio loop: the ring is opened one time, and the
//! head and the samples are then read with no file open and no allocation
//! (WardBeckSystems/WBSps.ca-Site-building-tools#64).
//!
//! Why a separate file: `ExtFlow` (external_flow.rs) is the description of a flow, cached and copied, and reads by
//! path; this is one reader's open state. User: wbs-rackio `Reader`.
//!
//! A Ward-Beck ring (ring.header + ring.data) is mapped (`RingMap`, which also keeps the sweep off it). The CBC
//! (Canadian Broadcasting Corporation) continuous layout (`data` + `channels`) keeps its two files open. A writer
//! that makes its ring again writes new files: a head that stands still is asked at most each `LOOK_AGAIN` whether its
//! files are still the ones at the paths, and they are opened again when not. A ring that cannot be held (unborn,
//! shorter than its header says) is read by path as before, and tried again each `TRY_AGAIN`.

use super::*;
use crate::ringmap::{file_id, same_file_as};
use std::path::PathBuf;
use std::sync::MutexGuard;
use std::time::{Duration, Instant};

/// How often a head that stands still is asked whether its ring was made again.
const LOOK_AGAIN: Duration = Duration::from_millis(20);
/// How often a ring that could not be held is tried again.
const TRY_AGAIN: Duration = Duration::from_millis(100);

/// The open files of one ring.
enum Held {
    Native(RingMap),
    Continuous { data: File, channels: File, ids: (u64, u64) },
}

#[derive(Default)]
struct State {
    held: Option<Held>,
    tried: Option<Instant>,
    looked: Option<Instant>,
    head: Option<usize>,
}

/// A flow of another writer, held open by one reader. It gives the flow's facts as the `ExtFlow` it is made from.
pub struct HeldRing {
    flow: ExtFlow,
    native_paths: (PathBuf, PathBuf),
    continuous_paths: (PathBuf, PathBuf),
    /// The reader's own (no other reader takes it): a lock only because a plan of readers is shared between threads.
    state: Mutex<State>,
}

impl std::ops::Deref for HeldRing {
    type Target = ExtFlow;
    fn deref(&self) -> &ExtFlow {
        &self.flow
    }
}

/// Reads exactly `bytes` at `offset`, without moving a file position where the system can.
pub(crate) fn read_at(file: &File, bytes: &mut [u8], offset: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::read_exact_at(file, bytes, offset)
    }
    #[cfg(not(unix))]
    {
        use std::io::{Seek, SeekFrom};
        let mut file = file;
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(bytes)
    }
}

impl HeldRing {
    pub fn new(flow: ExtFlow) -> HeldRing {
        let pair = |first: &str, second: &str| (flow.dir.join(first), flow.dir.join(second));
        let (native_paths, continuous_paths) = (pair("ring.header", "ring.data"), pair("data", "channels"));
        let held_ring = HeldRing { flow, native_paths, continuous_paths, state: Mutex::default() };
        held_ring.hold(&mut held_ring.state());
        held_ring
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Opens the ring's files, unless they are open or were tried a moment ago.
    fn hold(&self, state: &mut State) {
        if state.held.is_some() || state.tried.is_some_and(|tried| tried.elapsed() < TRY_AGAIN) {
            return;
        }
        state.tried = Some(Instant::now());
        state.held = if self.flow.is_native() {
            RingMap::open(&self.flow.dir).map(Held::Native)
        } else {
            let open = |path: &PathBuf| {
                let file = File::open(path).ok()?;
                let id = file_id(&file.metadata().ok()?);
                Some((file, id))
            };
            open(&self.continuous_paths.0).zip(open(&self.continuous_paths.1))
                .map(|((data, data_id), (channels, channels_id))| Held::Continuous { data, channels, ids: (data_id, channels_id) })
        };
    }

    fn current(&self, held: &Held) -> bool {
        match held {
            Held::Native(map) => map.current_at(&self.native_paths.0, &self.native_paths.1),
            Held::Continuous { ids, .. } => same_file_as(&self.continuous_paths.0, ids.0) && same_file_as(&self.continuous_paths.1, ids.1),
        }
    }

    /// The head of the held files: None when the ring's shape is no longer this flow's, or the head cannot be read.
    fn held_head(&self, held: &Held) -> Option<usize> {
        match held {
            Held::Native(map) => self.flow.same_shape(&map.header()).then(|| map.head()),
            Held::Continuous { data, .. } => {
                let mut bytes = [0u8; 8];
                read_at(data, &mut bytes, 0xC8).ok()?;
                Some((u64::from_le_bytes(bytes) % self.flow.buffer_length.max(1) as u64) as usize)
            }
        }
    }

    /// `ExtFlow::write_head`, from the held files.
    pub fn write_head(&self) -> Option<usize> {
        let state = &mut *self.state();
        self.hold(state);
        let Some(held) = &state.held else { return self.flow.write_head() };
        let mut head = self.held_head(held);
        if (head.is_none() || head == state.head) && state.looked.is_none_or(|looked| looked.elapsed() >= LOOK_AGAIN) {
            state.looked = Some(Instant::now());
            if !self.current(held) {
                // made again, or removed: open what is at the paths now
                state.held = None;
                state.tried = None;
                self.hold(state);
                head = match &state.held {
                    Some(held) => self.held_head(held),
                    None => self.flow.write_head(),
                };
            }
        }
        state.head = head;
        head
    }

    /// `ExtFlow::read_planar`, into `out` (one buffer for each channel, kept by the caller). It does not allocate
    /// once the buffers have the capacity.
    pub fn read_planar_into(&self, start: usize, count: usize, out: &mut Vec<Vec<f32>>) {
        let state = &mut *self.state();
        self.hold(state);
        let count = count.min(self.flow.buffer_length);
        let Some(held) = &state.held else {
            let planar = self.flow.read_planar(start, count);
            out.resize_with(planar.len(), Vec::new);
            for (output_channel, channel) in out.iter_mut().zip(planar) {
                output_channel.clear();
                output_channel.extend_from_slice(&channel);
            }
            return;
        };
        out.resize_with(self.flow.channel_count, Vec::new);
        for (channel, buffer) in out.iter_mut().enumerate() {
            buffer.clear();
            buffer.resize(count, 0.0);
            match held {
                Held::Native(map) => map.read_samples(channel, start, buffer),
                Held::Continuous { channels, .. } => {
                    let buffer_length = self.flow.buffer_length;
                    let (mut position, mut done) = (start % buffer_length, 0);
                    let mut raw = [0u8; 4096];
                    while done < count {
                        let take = (count - done).min(buffer_length - position).min(raw.len() / 4);
                        let bytes = &mut raw[..take * 4];
                        // a frame that cannot be read is silence
                        if read_at(channels, bytes, ((channel * buffer_length + position) * 4) as u64).is_err() {
                            bytes.fill(0);
                        }
                        for (sample, four) in buffer[done..done + take].iter_mut().zip(bytes.chunks_exact(4)) {
                            *sample = f32::from_le_bytes([four[0], four[1], four[2], four[3]]);
                        }
                        done += take;
                        position = (position + take) % buffer_length;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("wbs-mxl-held-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        base
    }

    fn writer(base: &std::path::Path, channels: usize) -> Arc<MxlFlow> {
        let flow = Arc::new(MxlFlow::new(&base.to_string_lossy(), "dom", "wbs-held", "HELD", 48000, channels, 4800, 256, "generator"));
        flow.set_clock_locked(false);
        flow.birth();
        flow
    }

    /// The held ring gives what the path reader gives: the head, the samples across the end of the ring, and None
    /// once the writer made the ring again with another shape.
    #[test]
    fn a_native_ring_held_reads_as_by_path() {
        let base = base("native");
        let flow = writer(&base, 2);
        let external = ExtFlow::native("wbs-held", "HELD", "dom", PathBuf::from(flow.flow_dir())).expect("ring.header");
        let held = HeldRing::new(external.clone());
        for level in [0.25, 0.5] {
            write_planar(&flow, &[vec![level; 3000], vec![-level; 3000]]);
            assert_eq!(held.write_head(), external.write_head());
            let mut out = Vec::new();
            held.read_planar_into(4700, 400, &mut out);
            assert_eq!(out, external.read_planar(4700, 400));
        }
        drop(flow);
        let again = writer(&base, 3);
        std::thread::sleep(LOOK_AGAIN * 2);
        held.write_head();
        std::thread::sleep(LOOK_AGAIN * 2);
        assert_eq!(held.write_head(), None, "another shape: the reader opens the flow again");
        drop(again);
        let _ = fs::remove_dir_all(&base);
    }

    /// The CBC layout: the head at 0xC8 of `data`, the planar samples in `channels`, and new files are taken up.
    #[test]
    fn a_continuous_ring_held_follows_new_files() {
        let folder = base("continuous");
        fs::create_dir_all(&folder).unwrap();
        let make = |head: u64, level: f32| {
            let mut data = vec![0u8; 0xC8];
            data.extend_from_slice(&head.to_le_bytes());
            let samples: Vec<u8> = std::iter::repeat_n(level.to_le_bytes(), 2 * 4800).flatten().collect();
            for (name, bytes) in [("data", data), ("channels", samples)] {
                fs::write(folder.join("next"), bytes).unwrap();
                fs::rename(folder.join("next"), folder.join(name)).unwrap();
            }
        };
        make(4800 + 7, 0.5);
        let flow = ExtFlow { flow_id: "cbc".into(), label: "CBC".into(), domain_id: "dom".into(), channel_count: 2, sample_rate: 48000, quantum: 256, buffer_length: 4800, dir: folder.clone() };
        let held = HeldRing::new(flow.clone());
        assert_eq!((held.write_head(), flow.write_head()), (Some(7), Some(7)));
        let mut out = Vec::new();
        held.read_planar_into(4000, 2000, &mut out);
        assert_eq!(out, flow.read_planar(4000, 2000));
        make(100, 0.125);
        std::thread::sleep(LOOK_AGAIN * 2);
        held.write_head(); // the old head stands still: the files are looked at
        std::thread::sleep(LOOK_AGAIN * 2);
        assert_eq!(held.write_head(), Some(100));
        held.read_planar_into(0, 4, &mut out);
        assert_eq!(out, vec![vec![0.125; 4]; 2]);
        let _ = fs::remove_dir_all(&folder);
    }
}
