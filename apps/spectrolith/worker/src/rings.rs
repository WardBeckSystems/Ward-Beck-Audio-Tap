// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL (Media eXchange Layer) flow rings, read in place: `<base>/<domain>/<flow>/ring.header` (64 bytes, "MXL1") and `ring.data`
//! (planar f32: channel 0's ring, then channel 1's …), both mapped read only. And the synthetic rings of the
//! measurement (`synthesize`).
//!
//! Why: the worker copies each flow's new samples once, from the ring's own pages straight into the grain's upload
//! (utils/mxl/src/header.rs has the layout; this crate is outside the workspace and keeps its own reader).

use memmap2::{Mmap, MmapMut};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use wbs_gpu::{GrainSink, FRAME, SLOT};

/// "MXL1".
const MAGIC: u32 = 0x4D58_4C31;

/// One flow ring and the reader's place in it.
pub struct Flow {
    pub id: String,
    pub domain: String,
    pub directory: PathBuf,
    pub channels: usize,
    pub rate: u32,
    length: usize,
    header: Mmap,
    data: Mmap,
    position: Option<usize>,
}

/// The ring folders under `base`, sorted: (folder, domain, flow).
pub fn scan(base: &Path) -> Vec<(PathBuf, String, String)> {
    let mut out = Vec::new();
    let Ok(domains) = fs::read_dir(base) else { return out };
    for domain in domains.flatten() {
        let Ok(flows) = fs::read_dir(domain.path()) else { continue };
        for flow in flows.flatten() {
            if flow.path().join("ring.header").is_file() && flow.path().join("ring.data").is_file() {
                out.push((flow.path(), domain.file_name().to_string_lossy().into_owned(), flow.file_name().to_string_lossy().into_owned()));
            }
        }
    }
    out.sort();
    out
}

fn read_unsigned_32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

impl Flow {
    /// Maps one ring. None when it is not an MXL1 ring, or too short to read grains from (4 slots or more).
    pub fn open(directory: &Path, domain: &str, id: &str) -> Option<Flow> {
        let header = unsafe { Mmap::map(&File::open(directory.join("ring.header")).ok()?) }.ok()?;
        if header.len() < 64 || read_unsigned_32(&header, 0) != MAGIC {
            return None;
        }
        let (rate, channels, length) = (read_unsigned_32(&header, 44), read_unsigned_32(&header, 48) as usize, read_unsigned_32(&header, 52) as usize);
        if channels == 0 || length < 4 * SLOT {
            return None;
        }
        let data = unsafe { Mmap::map(&File::open(directory.join("ring.data")).ok()?) }.ok()?;
        if channels.checked_mul(length).and_then(|samples| samples.checked_mul(4)).is_none_or(|needed| data.len() < needed) {
            return None;
        }
        Some(Flow { id: id.into(), domain: domain.into(), directory: directory.into(), channels, rate, length, header, data, position: None })
    }

    /// The writer's head (ring position), read as the writer stores it.
    fn head(&self) -> usize {
        let head_value = unsafe { std::ptr::read_volatile(self.header.as_ptr().add(8) as *const u32) };
        head_value as usize % self.length
    }

    /// Channel `ch`'s ring. Why: the samples go from here into the upload.
    fn channel(&self, channel_index: usize) -> &[f32] {
        unsafe { std::slice::from_raw_parts((self.data.as_ptr() as *const f32).add(channel_index * self.length), self.length) }
    }

    /// Puts this flow's new samples into meter channels `first …` of the grain: from the reader's place to the head,
    /// SLOT at most (the rest waits for the next grain). More than 3 slots behind (after dropped grains, or at the
    /// start): the reader jumps to one slot before the head; gives the samples skipped. Then `n` is the new count.
    ///
    /// Why: each sample goes through the K-weighting once; a reader that fell far behind catches up by skipping, not
    /// by queueing.
    pub fn fill(&mut self, sink: &mut dyn GrainSink, first: usize) -> (usize, usize) {
        let head = self.head();
        let length = self.length;
        let mut skipped = 0;
        let position = match self.position {
            Some(previous) => {
                let available = (head + length - previous) % length;
                if available > 3 * SLOT {
                    skipped = available - SLOT;
                    (head + length - SLOT) % length
                } else {
                    previous
                }
            }
            None => (head + length - SLOT) % length,
        };
        let frames = ((head + length - position) % length).min(SLOT);
        for channel_index in 0..self.channels {
            let samples = self.channel(channel_index);
            sink.set_length(first + channel_index, frames);
            let first_part = (length - position).min(frames);
            sink.meter(first + channel_index, 0, &samples[position..position + first_part]);
            if first_part < frames {
                sink.meter(first + channel_index, first_part, &samples[..frames - first_part]);
            }
        }
        self.position = Some((position + frames) % length);
        (frames, skipped)
    }

    /// Puts the newest FRAME samples (up to the reader's place), mixed to mono, into spectrum window `j`.
    pub fn window(&self, sink: &mut dyn GrainSink, spectrum_index: usize, mono: &mut Vec<f32>) {
        let length = self.length;
        let end = self.position.unwrap_or_else(|| self.head());
        let start = (end + length - FRAME) % length;
        mono.clear();
        mono.resize(FRAME, 0.0);
        let scale = 1.0 / self.channels as f32;
        for channel_index in 0..self.channels {
            let samples = self.channel(channel_index);
            for (index, sample) in mono.iter_mut().enumerate() {
                *sample += samples[(start + index) % length] * scale;
            }
        }
        sink.window(spectrum_index, 0, mono);
    }
}

/// The synthetic flows of the measurement: `flows` rings of `channels` channels at 48 kHz, 9600 samples (200 milliseconds)
/// each, in `<dir>/domain-spectrolith-synth/synth-NNNN/`. Each holds a sine (a frequency and a level of its own, the
/// second channel 3 decibels lower), written once; a thread then moves every head on in real time (TAI-locked, as the
/// MXL writers are), so the readers see 48,000 new samples a second on each channel at almost no cost to write.
///
/// Why: the done-when of GPU (Graphics Processing Unit) audit R.1 is 1,000 stereo flows; their samples must be real samples in real rings, but
/// the cost to measure is the reader's, not a generator's.
pub fn synthesize(directory: &Path, flows: usize, channels: usize, seconds: f64) -> std::io::Result<()> {
    const LENGTH: usize = 9600;
    let base = directory.join("domain-spectrolith-synth");
    let mut headers: Vec<MmapMut> = Vec::with_capacity(flows);
    for index in 0..flows {
        let flow_directory = base.join(format!("synth-{index:04}"));
        fs::create_dir_all(&flow_directory)?;
        // a frequency that fits the ring (a multiple of 5 hertz) and a level of −10 … −49 dBFS
        let hertz = 100.0 + 5.0 * ((index * 37) % 1000) as f64;
        let amplitude = 10f64.powf(-(10.0 + (index % 40) as f64) / 20.0);
        let mut data = Vec::with_capacity(channels * LENGTH * 4);
        for channel_index in 0..channels {
            let channel_amplitude = amplitude * 10f64.powf(-3.0 * channel_index as f64 / 20.0);
            for sample_index in 0..LENGTH {
                let value = (channel_amplitude * (2.0 * std::f64::consts::PI * hertz * sample_index as f64 / 48_000.0).sin()) as f32;
                data.extend_from_slice(&value.to_le_bytes());
            }
        }
        fs::write(flow_directory.join("ring.data"), &data)?;
        let mut header = vec![0u8; 64];
        header[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        header[4..8].copy_from_slice(&1u32.to_le_bytes());
        header[40..44].copy_from_slice(&256u32.to_le_bytes());
        header[44..48].copy_from_slice(&48_000u32.to_le_bytes());
        header[48..52].copy_from_slice(&(channels as u32).to_le_bytes());
        header[52..56].copy_from_slice(&(LENGTH as u32).to_le_bytes());
        fs::write(flow_directory.join("ring.header"), &header)?;
        let file = OpenOptions::new().read(true).write(true).open(flow_directory.join("ring.header"))?;
        headers.push(unsafe { MmapMut::map_mut(&file)? });
    }
    eprintln!("synth: {flows} flows × {channels} ch in {}", base.display());
    let started = std::time::Instant::now();
    let mut sequence = 0u64;
    loop {
        let elapsed = started.elapsed();
        if seconds > 0.0 && elapsed.as_secs_f64() > seconds {
            return Ok(());
        }
        let head = ((elapsed.as_nanos() * 48_000 / 1_000_000_000) as usize % LENGTH) as u32;
        sequence += 1;
        for header_map in headers.iter_mut() {
            header_map[8..12].copy_from_slice(&head.to_le_bytes());
            header_map[16..24].copy_from_slice(&sequence.to_le_bytes());
        }
        // a 256-sample quantum: the writers' own step
        std::thread::sleep(std::time::Duration::from_micros(5333));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header whose sizes multiply past the largest number is refused, not read past the end of the data.
    #[test]
    fn a_ring_larger_than_its_data_is_refused() {
        let directory = std::env::temp_dir().join(format!("wbs-spectrolith-size-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let mut header = vec![0u8; 64];
        header[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        header[44..48].copy_from_slice(&48_000u32.to_le_bytes());
        for place in [48, 52] {
            header[place..place + 4].copy_from_slice(&(1u32 << 31).to_le_bytes()); // 2^31 x 2^31 x 4 is 2^64
        }
        std::fs::write(directory.join("ring.header"), header).unwrap();
        std::fs::write(directory.join("ring.data"), [0u8; 64]).unwrap();
        let opened = Flow::open(&directory, "test", "flow").is_some();
        let _ = std::fs::remove_dir_all(&directory);
        assert!(!opened);
    }
}
