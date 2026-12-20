// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The ring of a slot: the audio of each channel, with waveform bins and peak / RMS meters.
//!
//! Why a separate file: the ring is one job (store and meter the audio). It does not know the source.
//! point.rs writes into it; lib.rs and point.rs read the snapshots and the PCM from it.

use crate::RING_PACKETS;
use serde_json::{json, Map, Value};
use wbs_common::PcmChunk;
use wbs_pyshim::socket as py;

/// A planar Float32 ring for each channel, with waveform bins and meters.
///
/// Why: each slot keeps its recent audio for the waveform, the meters and the /pcm route. The ring has a fixed
/// time (the live points: 10 s). When `seconds` is 0, it holds RING_PACKETS x packet_frames frames. Each write
/// updates the min/max bins and the peak/RMS meters. Thus a snapshot of a 480,000-frame x 8-channel ring costs
/// O(bins), not O(frames).
pub struct TapRing {
    pub channels: usize,
    pub packet_frames: usize,
    pub sample_rate: u32,
    pub length: usize,
    pub data: Vec<Vec<f32>>,
    pub head: usize,
    pub frames: u64,
    pub packets: u64,
    pub(crate) nb: usize,
    bmin: Vec<Vec<f32>>,
    bmax: Vec<Vec<f32>>,
    last_bin: i64,
    pub peak: Vec<f64>,
    pub rms: Vec<f64>,
    peak_fall: f64,
    rms_k: f64,
}

impl TapRing {
    /// The number of waveform bins. Why: the XTM waveform has 720 columns at the most.
    pub const NUM_BINS: usize = 720;

    /// Makes an empty ring. `seconds` = 0 gives RING_PACKETS packets. Why: each new source or format needs a ring.
    pub fn new(channels: usize, packet_frames: usize, sample_rate: u32, seconds: f64) -> Self {
        let length = if seconds > 0.0 { (seconds * sample_rate as f64) as usize } else { RING_PACKETS * packet_frames };
        let nb = Self::NUM_BINS.min(length);
        // Ballistics: the peak falls back in approx. 1.5 s. The RMS integrates over approx. 300 ms.
        let pkt_s = packet_frames.max(1) as f64 / sample_rate as f64;
        TapRing {
            channels,
            packet_frames,
            sample_rate,
            length,
            data: vec![vec![0.0; length]; channels],
            head: 0,
            frames: 0,
            packets: 0,
            nb,
            bmin: vec![vec![0.0; nb]; channels],
            bmax: vec![vec![0.0; nb]; channels],
            last_bin: -1,
            peak: vec![0.0; channels],
            rms: vec![0.0; channels],
            peak_fall: 0.92f64.powf(pkt_s / 0.1),
            rms_k: 1.0 - (-pkt_s / 0.3).exp(),
        }
    }

    /// Gives the bin of the ring position `pos`. Why: `write` updates the bins that the write head goes through.
    fn bin_of(&self, pos: usize) -> usize {
        pos * self.nb / self.length
    }

    /// Writes one packet (planar) at the write head and updates the meters and the bins.
    ///
    /// Why: each source thread writes each packet through this function. A packet longer than the ring keeps
    /// only its newest frames.
    pub fn write(&mut self, planar: &[Vec<f32>]) {
        let mut n = planar.first().map(|p| p.len()).unwrap_or(0);
        if n == 0 || self.length == 0 {
            return;
        }
        let mut off = 0;
        if n > self.length {
            off = n - self.length;
            n = self.length;
        }
        let (h, l) = (self.head, self.length);
        let first = n.min(l - h);
        for c in 0..self.channels {
            let src = &planar[c][off..off + n];
            self.data[c][h..h + first].copy_from_slice(&src[..first]);
            if first < n {
                self.data[c][..n - first].copy_from_slice(&src[first..n]);
            }
            // The meters of this packet.
            let pk = py::maximum_of_two(py::maximum_of(src), -py::minimum_of(src));
            let ms = py::fsum_neumaier(src.iter().map(|&v| (v as f64) * (v as f64))) / n as f64;
            self.peak[c] = py::maximum_of_two(pk, self.peak[c] * self.peak_fall);
            self.rms[c] += (ms.sqrt() - self.rms[c]) * self.rms_k;
        }
        // Bins: the write head resets a bin when it first goes into it.
        let mut i = 0;
        while i < n {
            let pos = (h + i) % l;
            let b = self.bin_of(pos);
            let bin_end = l.min(((b + 1) * l).div_ceil(self.nb));
            let run = (n - i).min(bin_end.saturating_sub(pos).max(1));
            let fresh = b as i64 != self.last_bin;
            self.last_bin = b as i64;
            for c in 0..self.channels {
                let seg = &planar[c][off + i..off + i + run];
                let (lo, hi) = (py::minimum_of(seg) as f32, py::maximum_of(seg) as f32);
                if fresh {
                    self.bmin[c][b] = lo;
                    self.bmax[c][b] = hi;
                } else {
                    if lo < self.bmin[c][b] {
                        self.bmin[c][b] = lo;
                    }
                    if hi > self.bmax[c][b] {
                        self.bmax[c][b] = hi;
                    }
                }
            }
            i += run;
        }
        self.head = (h + n) % l;
        self.frames += n as u64;
        self.packets += 1;
    }

    /// Gives each channel's waveform ({min, max}, `bins` columns) and meters ({peak_db, rms_db}).
    ///
    /// Why: the XTM draws the waveform and the meters of a slot from this snapshot. The key order is a contract.
    pub fn snapshot(&self, bins: usize) -> Vec<Value> {
        let step = (self.nb / bins.max(1)).max(1);
        let db = |v: f64| if v > 1e-6 { py::round(20.0 * v.log10(), 2) } else { -120.0 };
        (0..self.channels)
            .map(|c| {
                let (mins, maxs) = (&self.bmin[c], &self.bmax[c]);
                let lo: Vec<f64> = (0..self.nb).step_by(step).map(|i| py::round(py::minimum_of(&mins[i..(i + step).min(self.nb)]), 5)).collect();
                let hi: Vec<f64> = (0..self.nb).step_by(step).map(|i| py::round(py::maximum_of(&maxs[i..(i + step).min(self.nb)]), 5)).collect();
                let mut m = Map::new();
                m.insert("min".into(), json!(lo));
                m.insert("max".into(), json!(hi));
                m.insert("peak_db".into(), json!(db(self.peak[c])));
                m.insert("rms_db".into(), json!(db(self.rms[c])));
                Value::Object(m)
            })
            .collect()
    }

    /// Gives the new ring audio since `since` (planar f32 LE). At most the newest `max_frames` frames.
    ///
    /// Why: the /pcm route plays a slot. A cursor below 0 starts now and gives no frames.
    pub fn pcm_since(&self, since: i64, max_frames: usize) -> Option<PcmChunk> {
        let l = self.length as i64;
        if l == 0 {
            return None;
        }
        let w = self.head as i64;
        if since < 0 {
            return Some(PcmChunk { payload: vec![], cursor: w, channels: self.channels, sample_rate: self.sample_rate, frames: 0 });
        }
        let mut since = since;
        let mut avail = (w - since).rem_euclid(l);
        if avail > max_frames as i64 {
            since = (w - max_frames as i64).rem_euclid(l);
            avail = max_frames as i64;
        }
        // This is the Python list slice (clamped) of the ring of each channel.
        let sl = |d: &[f32], a: i64, b: i64| -> Vec<f32> {
            let a = a.clamp(0, l) as usize;
            let b = b.clamp(0, l) as usize;
            if a < b { d[a..b].to_vec() } else { vec![] }
        };
        let mut out = Vec::new();
        for d in &self.data {
            let seg = if since + avail <= l {
                sl(d, since, since + avail)
            } else {
                let mut s = sl(d, since, l);
                s.extend(sl(d, 0, avail - (l - since)));
                s
            };
            for v in seg {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        Some(PcmChunk { payload: out, cursor: w, channels: self.channels, sample_rate: self.sample_rate, frames: avail as usize })
    }
}
