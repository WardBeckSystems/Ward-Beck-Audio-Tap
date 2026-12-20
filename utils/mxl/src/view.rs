// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the API (Application Programming Interface) shows of a flow: the waveform bins, the meters, the ring snapshot and the sample slices.
//!
//! Why a separate file: these views read the ring for the pages. They are a different job from the writers and the
//! files of the flow (flow.rs). Users: apps/mxl (/api/mxl, /api/status, the eye and the meters).

use super::*;

impl MxlFlow {
    /// Gives the 720-bin radial waveform of the 10-second ring, phase-aligned to NTP (Network Time Protocol) and TAI (International Atomic Time).
    ///
    /// Why: the eye (the polar visualizer) draws the ring with it.
    pub fn get_waveform_bins(&self) -> Value {
        let tai_now = current_tai_ns();
        let ntp_sec = util::now_f64();
        let hdr = self.header();
        let b = self.bins.lock().unwrap();
        json!({
            "flow_id": self.flow_id,
            "sample_rate": self.sample_rate,
            "channel_count": self.channel_count,
            "buffer_length": self.buffer_length,
            "duration_sec": f64v(self.buffer_length as f64 / self.sample_rate as f64),
            "write_head": hdr.write_head,
            "write_seq": hdr.write_seq,
            "tai_timestamp_ns": tai_now,
            "ntp_sec": f64v(ntp_sec),
            "second_of_10": f64v(py_round(ntp_sec % 10.0, 4)),
            "head_sec": f64v(py_round(hdr.write_head as f64 / self.sample_rate as f64, 4)),
            "bins": NUM_BINS,
            "ch0_min": f64_list(&b.first_channel_minimum),
            "ch0_max": f64_list(&b.first_channel_maximum),
            "ch1_min": f64_list(&b.second_channel_minimum),
            "ch1_max": f64_list(&b.second_channel_maximum),
        })
    }

    /// Moves the meter's read position to the write head. It reads the ring through the PROT_READ map and
    /// integrates the peak and the RMS (Root Mean Square) of each channel. It reads at most `max_frames`; older frames are skipped.
    ///
    /// Why: the engine meters every flow at each tick, with the same ballistics for all flows.
    pub fn meter_read(&self, max_frames: usize) {
        self.ensure_open();
        let w = self.write_head();
        let buf_len = self.buffer_length;
        let mut m = self.meter.lock().unwrap();
        if !self.is_born() {
            // An unborn flow has no audio to meter. The read position follows the head, so that a birth meters
            // only new audio.
            m.head = w;
            return;
        }
        let mut avail = (w + buf_len - m.head % buf_len) % buf_len;
        if avail == 0 {
            return;
        }
        if avail > max_frames {
            m.head = (w + buf_len - max_frames % buf_len) % buf_len;
            avail = max_frames;
        }
        let start = m.head;
        let maps = self.maps.read().unwrap();
        let mut pair: Vec<Vec<f32>> = Vec::new();
        for ch in 0..self.channel_count {
            let vals = self.read_channel(&maps, ch, start, avail);
            if self.channel_count == 2 {
                pair.push(vals.clone());
            }
            let mut pk = f64::NEG_INFINITY;
            let mut sq = 0.0f64;
            for &v in &vals {
                let v = v as f64;
                pk = py_max(pk, v.abs());
                sq += v * v;
            }
            let rms = (sq / avail as f64).sqrt();
            // Peak: instant attack, approximately 1.5 s fall. RMS: approximately 300 milliseconds ballistics.
            m.peak[ch] = py_max(pk, m.peak[ch] * 0.92);
            m.rms[ch] += (rms - m.rms[ch]) * 0.35;
        }
        if let [l, r] = &pair[..] {
            // The Pearson correlation of L and R over the block: +1 mono, 0 not related, −1 out of phase.
            let (mut lr, mut ll, mut rr) = (0.0f64, 0.0f64, 0.0f64);
            for (&a, &b) in l.iter().zip(r.iter()) {
                let (a, b) = (a as f64, b as f64);
                lr += a * b;
                ll += a * a;
                rr += b * b;
            }
            let c = if ll > 1e-9 && rr > 1e-9 { (lr / (ll * rr).sqrt()).clamp(-1.0, 1.0) } else { 0.0 };
            m.phase += (c - m.phase) * 0.35;
        }
        m.head = (start + avail) % buf_len;
    }

    /// Gives the meter values (peak, RMS) of each channel, linear. Why: the API and the meters show them.
    pub fn meter_levels(&self) -> (Vec<f64>, Vec<f64>) {
        let m = self.meter.lock().unwrap();
        (m.peak.clone(), m.rms.clone())
    }

    /// Gives the real ring state for the radial view: the heads, the meters and the min/max bins of each channel,
    /// with `bins` bins for each channel.
    ///
    /// Why: the radial view of a flow draws what is in the ring, not a model of it.
    pub fn ring_snapshot(&self, bins: usize) -> Value {
        let step = (NUM_BINS / bins.max(1)).max(1);
        let down = |mins: &[f64], maxs: &[f64]| {
            let mut lo = Vec::new();
            let mut hi = Vec::new();
            let mut i = 0;
            while i < NUM_BINS {
                let e = (i + step).min(NUM_BINS);
                lo.push(seq_min(&mins[i..e]));
                hi.push(seq_max(&maxs[i..e]));
                i += step;
            }
            (lo, hi)
        };
        let b = self.bins.lock().unwrap();
        let (peak, rms, meter_head, phase) = {
            let m = self.meter.lock().unwrap();
            (m.peak.clone(), m.rms.clone(), m.head, m.phase)
        };
        let pairs = [(&b.first_channel_minimum, &b.first_channel_maximum), (&b.second_channel_minimum, &b.second_channel_maximum)];
        let mut ch = Vec::new();
        for (c, (mins, maxs)) in pairs.iter().enumerate().take(self.channel_count) {
            let (lo, hi) = down(mins, maxs);
            ch.push(json!({
                "min": f64_list(&lo),
                "max": f64_list(&hi),
                "peak_db": f64v(to_db(peak[c])),
                "rms_db": f64v(to_db(rms[c])),
            }));
        }
        ch.extend(self.extra_channel_snapshots(step, &peak, &rms));
        json!({
            "flow_id": self.flow_id,
            "label": self.label,
            "kind": self.kind,
            "sample_rate": self.sample_rate,
            "channel_count": self.channel_count,
            "buffer_length": self.buffer_length,
            "write_head": self.write_head(),
            "meter_head": meter_head,
            "phase": if self.channel_count == 2 { f64v(py_round(phase, 3)) } else { Value::Null },
            "write_seq": self.write_seq(),
            "born": self.is_born(),
            "channels": ch,
        })
    }

    /// Gives samples like mxlFlowReaderGetSamples(): an mxlWrappedMultiBufferSlice, split in two at the ring end.
    ///
    /// Why: the API shows how an MXL (Media eXchange Layer) reader sees the ring (the lead and the two slices).
    pub fn get_samples(&self, tail_index: i64, count: usize) -> Value {
        let hdr = self.header();
        let w_head = hdr.write_head as usize;
        let buf_len = self.buffer_length;
        let tail = tail_index.rem_euclid(buf_len as i64) as usize;
        let count = count.min(buf_len);
        let lead_frames = (w_head + buf_len - tail) % buf_len;
        let is_wrapped = tail + count > buf_len;
        let (s1_len, s2_len) = if is_wrapped { (buf_len - tail, count - (buf_len - tail)) } else { (count, 0) };
        let (ch0, ch1) = {
            let maps = self.maps.read().unwrap();
            (self.read_channel(&maps, 0, tail, count), self.read_channel(&maps, 1, tail, count))
        };
        let to_list = |v: &[f32]| Value::Array(v.iter().map(|&x| f64v(x as f64)).collect());
        json!({
            "flow_id": self.flow_id,
            "sample_rate": self.sample_rate,
            "channel_count": self.channel_count,
            "buffer_length": self.buffer_length,
            "quantum": self.quantum,
            "write_head": w_head,
            "tail_index": tail,
            "requested_count": count,
            "lead_frames": lead_frames,
            "lead_ms": f64v(py_round((lead_frames as f64 / self.sample_rate as f64) * 1000.0, 2)),
            "is_wrapped": is_wrapped,
            "slice1": {"start": tail, "length": s1_len},
            "slice2": if is_wrapped { json!({"start": 0, "length": s2_len}) } else { Value::Null },
            "samples_ch0": to_list(&ch0),
            "samples_ch1": to_list(&ch1),
            "tai_timestamp_ns": hdr.tai_timestamp_ns,
        })
    }
}
