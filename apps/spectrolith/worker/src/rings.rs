// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL flow rings, read in place: `<base>/<domain>/<flow>/ring.header` (64 bytes, "MXL1") and `ring.data`
//! (planar f32: channel 0's ring, then channel 1's …), both mapped read only. And the synthetic rings of the
//! measurement (`synth`).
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
    pub dir: PathBuf,
    pub channels: usize,
    pub rate: u32,
    len: usize,
    hdr: Mmap,
    data: Mmap,
    pos: Option<usize>,
}

/// The ring folders under `base`, sorted: (folder, domain, flow).
pub fn scan(base: &Path) -> Vec<(PathBuf, String, String)> {
    let mut out = Vec::new();
    let Ok(domains) = fs::read_dir(base) else { return out };
    for d in domains.flatten() {
        let Ok(flows) = fs::read_dir(d.path()) else { continue };
        for f in flows.flatten() {
            if f.path().join("ring.header").is_file() && f.path().join("ring.data").is_file() {
                out.push((f.path(), d.file_name().to_string_lossy().into_owned(), f.file_name().to_string_lossy().into_owned()));
            }
        }
    }
    out.sort();
    out
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

impl Flow {
    /// Maps one ring. None when it is not an MXL1 ring, or too short to read grains from (4 slots or more).
    pub fn open(dir: &Path, domain: &str, id: &str) -> Option<Flow> {
        let hdr = unsafe { Mmap::map(&File::open(dir.join("ring.header")).ok()?) }.ok()?;
        if hdr.len() < 64 || u32_at(&hdr, 0) != MAGIC {
            return None;
        }
        let (rate, channels, len) = (u32_at(&hdr, 44), u32_at(&hdr, 48) as usize, u32_at(&hdr, 52) as usize);
        if channels == 0 || len < 4 * SLOT {
            return None;
        }
        let data = unsafe { Mmap::map(&File::open(dir.join("ring.data")).ok()?) }.ok()?;
        if data.len() < channels * len * 4 {
            return None;
        }
        Some(Flow { id: id.into(), domain: domain.into(), dir: dir.into(), channels, rate, len, hdr, data, pos: None })
    }

    /// The writer's head (ring position), read as the writer stores it.
    fn head(&self) -> usize {
        let v = unsafe { std::ptr::read_volatile(self.hdr.as_ptr().add(8) as *const u32) };
        v as usize % self.len
    }

    /// Channel `ch`'s ring. Why: the samples go from here into the upload.
    fn chan(&self, ch: usize) -> &[f32] {
        unsafe { std::slice::from_raw_parts((self.data.as_ptr() as *const f32).add(ch * self.len), self.len) }
    }

    /// Puts this flow's new samples into meter channels `first …` of the grain: from the reader's place to the head,
    /// SLOT at most (the rest waits for the next grain). More than 3 slots behind (after dropped grains, or at the
    /// start): the reader jumps to one slot before the head; gives the samples skipped. Then `n` is the new count.
    ///
    /// Why: each sample goes through the K-weighting once; a reader that fell far behind catches up by skipping, not
    /// by queueing.
    pub fn fill(&mut self, s: &mut dyn GrainSink, first: usize) -> (usize, usize) {
        let head = self.head();
        let len = self.len;
        let mut skipped = 0;
        let pos = match self.pos {
            Some(p) => {
                let avail = (head + len - p) % len;
                if avail > 3 * SLOT {
                    skipped = avail - SLOT;
                    (head + len - SLOT) % len
                } else {
                    p
                }
            }
            None => (head + len - SLOT) % len,
        };
        let n = ((head + len - pos) % len).min(SLOT);
        for ch in 0..self.channels {
            let r = self.chan(ch);
            s.set_length(first + ch, n);
            let a = (len - pos).min(n);
            s.meter(first + ch, 0, &r[pos..pos + a]);
            if a < n {
                s.meter(first + ch, a, &r[..n - a]);
            }
        }
        self.pos = Some((pos + n) % len);
        (n, skipped)
    }

    /// Puts the newest FRAME samples (up to the reader's place), mixed to mono, into spectrum window `j`.
    pub fn window(&self, s: &mut dyn GrainSink, j: usize, mono: &mut Vec<f32>) {
        let len = self.len;
        let end = self.pos.unwrap_or_else(|| self.head());
        let start = (end + len - FRAME) % len;
        mono.clear();
        mono.resize(FRAME, 0.0);
        let k = 1.0 / self.channels as f32;
        for ch in 0..self.channels {
            let r = self.chan(ch);
            for (i, m) in mono.iter_mut().enumerate() {
                *m += r[(start + i) % len] * k;
            }
        }
        s.window(j, 0, mono);
    }
}

/// The synthetic flows of the measurement: `flows` rings of `channels` channels at 48 kHz, 9600 samples (200 ms)
/// each, in `<dir>/domain-spectrolith-synth/synth-NNNN/`. Each holds a sine (a frequency and a level of its own, the
/// second channel 3 dB lower), written once; a thread then moves every head on in real time (TAI-locked, as the
/// MXL writers are), so the readers see 48,000 new samples a second on each channel at almost no cost to write.
///
/// Why: the done-when of GPU audit R.1 is 1,000 stereo flows; their samples must be real samples in real rings, but
/// the cost to measure is the reader's, not a generator's.
pub fn synth(dir: &Path, flows: usize, channels: usize, secs: f64) -> std::io::Result<()> {
    const LEN: usize = 9600;
    let base = dir.join("domain-spectrolith-synth");
    let mut headers: Vec<MmapMut> = Vec::with_capacity(flows);
    for i in 0..flows {
        let d = base.join(format!("synth-{i:04}"));
        fs::create_dir_all(&d)?;
        // a frequency that fits the ring (a multiple of 5 Hz) and a level of −10 … −49 dBFS
        let hz = 100.0 + 5.0 * ((i * 37) % 1000) as f64;
        let amp = 10f64.powf(-(10.0 + (i % 40) as f64) / 20.0);
        let mut data = Vec::with_capacity(channels * LEN * 4);
        for ch in 0..channels {
            let a = amp * 10f64.powf(-3.0 * ch as f64 / 20.0);
            for n in 0..LEN {
                let v = (a * (2.0 * std::f64::consts::PI * hz * n as f64 / 48_000.0).sin()) as f32;
                data.extend_from_slice(&v.to_le_bytes());
            }
        }
        fs::write(d.join("ring.data"), &data)?;
        let mut h = vec![0u8; 64];
        h[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        h[4..8].copy_from_slice(&1u32.to_le_bytes());
        h[40..44].copy_from_slice(&256u32.to_le_bytes());
        h[44..48].copy_from_slice(&48_000u32.to_le_bytes());
        h[48..52].copy_from_slice(&(channels as u32).to_le_bytes());
        h[52..56].copy_from_slice(&(LEN as u32).to_le_bytes());
        fs::write(d.join("ring.header"), &h)?;
        let f = OpenOptions::new().read(true).write(true).open(d.join("ring.header"))?;
        headers.push(unsafe { MmapMut::map_mut(&f)? });
    }
    eprintln!("synth: {flows} flows × {channels} ch in {}", base.display());
    let t0 = std::time::Instant::now();
    let mut seq = 0u64;
    loop {
        let el = t0.elapsed();
        if secs > 0.0 && el.as_secs_f64() > secs {
            return Ok(());
        }
        let head = ((el.as_nanos() * 48_000 / 1_000_000_000) as usize % LEN) as u32;
        seq += 1;
        for h in headers.iter_mut() {
            h[8..12].copy_from_slice(&head.to_le_bytes());
            h[16..24].copy_from_slice(&seq.to_le_bytes());
        }
        // a 256-sample quantum: the writers' own step
        std::thread::sleep(std::time::Duration::from_micros(5333));
    }
}
