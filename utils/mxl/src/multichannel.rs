// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Rings of any channel count: the planar writer and the ring snapshot for channels 3 and up.

use super::*;

/// Frames a ring snapshot reads per bin for channels 3-8 (one 300 Hz period).
pub const SNAPSHOT_WINDOW: usize = 160;

impl MxlFlow {
    /// `write_frames` for any channel count: writes one planar block (one slice per ring
    /// channel, all the same length) into the ring, keeps the ch1/ch2 waveform bins,
    /// advances the write head and stamps the header.
    pub fn write_planar(&self, chans: &[Vec<f64>]) {
        if !self.may_write() {
            return;
        }
        self.ensure_open();
        let n = chans.iter().take(self.channel_count).map(|c| c.len()).min().unwrap_or(0);
        if n == 0 {
            return;
        }
        let _w = self.write_lock.lock().unwrap();
        let maps = self.maps.read().unwrap();
        let mut head = self.write_head.load(Ordering::Acquire);
        let buf_len = self.buffer_length;
        if self.clock_locked.load(Ordering::Relaxed) {
            let now = clock_position(current_tai_ns(), self.sample_rate, buf_len);
            let want = (now + buf_len - n % buf_len) % buf_len;
            let slip = (head as i64 - want as i64).rem_euclid(buf_len as i64);
            let slip = slip.min(buf_len as i64 - slip) as f64 / self.sample_rate as f64;
            if slip > CLOCK_SLIP_MAX_S {
                head = want;
            }
        }
        for (c, data) in chans.iter().enumerate().take(self.channel_count) {
            let data = &data[..n];
            if head + n <= buf_len {
                self.write_seg(&maps, c, head, data);
            } else {
                let l1 = buf_len - head;
                self.write_seg(&maps, c, head, &data[..l1]);
                self.write_seg(&maps, c, 0, &data[l1..]);
            }
        }

        {
            let ch0 = &chans[0][..n];
            let ch1 = &chans.get(1).unwrap_or(&chans[0])[..n];
            let mut b = self.bins.lock().unwrap();
            let fpb = buf_len as f64 / NUM_BINS as f64;
            let mut i = 0usize;
            while i < n {
                let pos = (head + i) % buf_len;
                let bi = ((pos as f64 / fpb) as usize) % NUM_BINS;
                let bin_end = buf_len.min(((bi + 1) as f64 * fpb) as usize);
                let run = (n - i).min((bin_end as i64 - pos as i64).max(1) as usize);
                let (s0, s1) = (&ch0[i..i + run], &ch1[i..i + run]);
                if bi as i64 != b.last_bin {
                    b.ch0_min[bi] = 0.0;
                    b.ch0_max[bi] = 0.0;
                    b.ch1_min[bi] = 0.0;
                    b.ch1_max[bi] = 0.0;
                    b.last_bin = bi as i64;
                }
                b.ch0_min[bi] = py_round(py_min(b.ch0_min[bi], seq_min(s0)), 5);
                b.ch0_max[bi] = py_round(py_max(b.ch0_max[bi], seq_max(s0)), 5);
                b.ch1_min[bi] = py_round(py_min(b.ch1_min[bi], seq_min(s1)), 5);
                b.ch1_max[bi] = py_round(py_max(b.ch1_max[bi], seq_max(s1)), 5);
                i += run;
            }
        }

        let new_head = (head + n) % buf_len;
        self.write_head.store(new_head, Ordering::Release);
        let seq = self.write_seq.fetch_add(1, Ordering::AcqRel) + 1;
        let tai = current_tai_ns();
        unsafe {
            std::ptr::copy_nonoverlapping((new_head as u32).to_le_bytes().as_ptr(), maps.hdr_w.add(8), 4);
            std::ptr::copy_nonoverlapping(seq.to_le_bytes().as_ptr(), maps.hdr_w.add(16), 8);
            std::ptr::copy_nonoverlapping(tai.to_le_bytes().as_ptr(), maps.hdr_w.add(24), 8);
        }
    }

    /// Ring snapshot entries for channels 3 and up (the 720 bins only cover ch1/ch2):
    /// each of the `step`-wide bins is the min/max of a short window read at its ring
    /// position, with the channel's meter.
    pub fn extra_channel_snapshots(&self, step: usize, peak: &[f64], rms: &[f64]) -> Vec<Value> {
        if self.channel_count <= 2 {
            return Vec::new();
        }
        let fpb = self.buffer_length as f64 / NUM_BINS as f64;
        let starts: Vec<usize> = (0..NUM_BINS).step_by(step.max(1)).map(|b| (b as f64 * fpb) as usize).collect();
        let window = SNAPSHOT_WINDOW.min(self.buffer_length);
        let maps = self.maps.read().unwrap();
        (2..self.channel_count)
            .map(|c| {
                let (mut lo, mut hi) = (Vec::with_capacity(starts.len()), Vec::with_capacity(starts.len()));
                for &s in &starts {
                    let v: Vec<f64> = self.read_channel(&maps, c, s, window).into_iter().map(f64::from).collect();
                    lo.push(py_round(py_min(0.0, seq_min(&v)), 5));
                    hi.push(py_round(py_max(0.0, seq_max(&v)), 5));
                }
                json!({
                    "min": f64_list(&lo),
                    "max": f64_list(&hi),
                    "peak_db": f64v(to_db(peak.get(c).copied().unwrap_or(0.0))),
                    "rms_db": f64v(to_db(rms.get(c).copied().unwrap_or(0.0))),
                })
            })
            .collect()
    }
}
