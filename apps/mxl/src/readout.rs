// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the API reads of one flow: its new PCM, its levels and its waveform. It covers engine flows and external
//! flows.
//!
//! Why a separate file: these readouts serve the pages (the meters, the listen stream, the eye). They are a
//! different job from the engine's writers (lib.rs, workers.rs) and the scan (scan.rs). Users: plugin.rs
//! (/api/mxl/levels, /api/mxl/pcm, /api/mxl/waveform) and the services of the engine.

use super::*;

/// The cache entry of an external flow: when it was read, its label, its rate, its channel count and its channels.
///
/// Why: the levels and the PCM of a Test Signals grain read the file one time in 5 s, not at each request.
pub(crate) struct ExtEntry {
    at: f64,
    label: Value,
    sr: u64,
    nch: usize,
    chans: Arc<Vec<Vec<f32>>>,
}

/// Asks the writer of the flow in `dir` for its ring when the folder is a listing of an unborn flow of another
/// process (flow_def.json with `"unborn": true`, no ring.header, no `data`): wbs_mxl `want_remote`, at most one ask
/// each 2 s for each flow. Any other folder (a born ring, the CBC layout, a grain) asks nothing.
///
/// Why: in a split Tap (WBS_PROCESSES=racks, the default on Linux) the engine reads the flows of the other processes
/// here, for the levels, the PCM and every AES67 transmitter; without the want the flow stayed unborn, its
/// transmitter sent nothing and its meters stayed empty (Self-Test stages 2-6, 2026-12-18).
pub(crate) fn want_listed(flow_id: &str, dir: &Path) {
    if dir.join("ring.header").exists() || dir.join("data").exists() {
        return;
    }
    let unborn = fs::read(dir.join("flow_def.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .is_some_and(|d| d.get("unborn") == Some(&Value::Bool(true)));
    if unborn {
        wbs_mxl::want_remote(flow_id);
    }
}

/// A map of the ring of another process's flow (wbs_mxl `RingMap`), with its folder and the times it was last checked
/// and last read.
///
/// Why: Tap #82: the levels and the PCM of such a flow come from its ring at the live edge, not from a copy.
pub(crate) struct RingEntry {
    map: Arc<wbs_mxl::RingMap>,
    dir: std::path::PathBuf,
    checked: f64,
    used: f64,
}

/// The time after which a map is checked against its folder again (a ring made again, a ring removed).
/// Why: a stat of two files each 1 s, not at each read (an AES67 transmitter reads each 1 ms).
const RING_CHECK_S: f64 = 1.0;
/// The time after which a map that nobody read is let go (its lock too). Why: a page that left must not hold the ring
/// from the sweep (sweep.rs).
const RING_IDLE_S: f64 = 10.0;

impl MxlEngine {
    /// Gives the map of the ring of `flow_id` when another process of this Tap writes it and it is born (a Ward-Beck
    /// ring: ring.header + ring.data); None for an engine flow, an unborn listing, the CBC layout, a grain.
    ///
    /// Why: Tap #82: the readouts of such a flow read its writer's commits at once. A map is kept while it is read
    /// (RING_IDLE_S), checked against its folder each RING_CHECK_S.
    pub(crate) fn ext_ring(&self, flow_id: &str) -> Option<Arc<wbs_mxl::RingMap>> {
        let now = util::now_f64();
        {
            let mut rings = self.inner.external_rings.lock().unwrap();
            if let Some(e) = rings.get_mut(flow_id) {
                if now - e.checked < RING_CHECK_S || e.map.current(&e.dir) {
                    if now - e.checked >= RING_CHECK_S {
                        e.checked = now;
                    }
                    e.used = now;
                    return Some(e.map.clone());
                }
                rings.remove(flow_id);
            }
        }
        let f = self.external_flow(flow_id)?;
        if !f.is_native() {
            return None;
        }
        let map = Arc::new(wbs_mxl::RingMap::open(&f.dir)?);
        let mut rings = self.inner.external_rings.lock().unwrap();
        rings.retain(|_, e| now - e.used < RING_IDLE_S);
        rings.insert(flow_id.to_string(), RingEntry { map: map.clone(), dir: f.dir, checked: now, used: now });
        Some(map)
    }

    /// Gives the new audio of one flow since the caller's cursor, as planar little-endian Float32.
    /// - Engine flows: the ring behind the write head.
    /// - Flows of another process of this Tap (a split Tap): their ring behind its head, mapped (`ext_ring`).
    /// - Test Signals grains: they play on a wall clock (the cursor is an absolute frame count).
    ///
    /// When `since` is below 0, it starts at "now" with no frames. It gives 256 … 48000 frames at most.
    ///
    /// Why: the listen stream and the browser meters get the audio of any flow with one cursor.
    pub fn get_flow_pcm(&self, flow_id: &str, since: i64, max_frames: usize) -> Option<PcmChunk> {
        let max_frames = max_frames.clamp(256, 48000);
        if let Some(f) = self.flow(flow_id) {
            // A read of the audio is a want: the flow gets its ring now (rings on want, XTM.WBSps.ca#62).
            f.birth();
            let l = f.buffer_length as i64;
            let w = f.write_head() as i64;
            let nch = f.channel_count;
            if since < 0 {
                return Some(PcmChunk { payload: Vec::new(), cursor: w, channels: nch, sample_rate: f.sample_rate, frames: 0 });
            }
            let mut since = since.rem_euclid(l);
            let mut avail = (w - since).rem_euclid(l);
            if avail > max_frames as i64 {
                since = (w - max_frames as i64).rem_euclid(l);
                avail = max_frames as i64;
            }
            let mut out = Vec::with_capacity(nch * avail as usize * 4);
            {
                let maps = f.maps.read().unwrap();
                for c in 0..nch {
                    f.read_raw(&maps, c, since as usize, avail as usize, &mut out);
                }
            }
            return Some(PcmChunk { payload: out, cursor: w, channels: nch, sample_rate: f.sample_rate, frames: avail as usize });
        }

        // A flow of another process: its ring at the live edge, with the ring position as the cursor (as above).
        if let Some(m) = self.ext_ring(flow_id) {
            let l = m.buffer_length as i64;
            let w = m.head() as i64;
            let nch = m.channel_count;
            if since < 0 {
                return Some(PcmChunk { payload: Vec::new(), cursor: w, channels: nch, sample_rate: m.sample_rate, frames: 0 });
            }
            let mut since = since.rem_euclid(l);
            let mut avail = (w - since).rem_euclid(l);
            if avail > max_frames as i64 {
                since = (w - max_frames as i64).rem_euclid(l);
                avail = max_frames as i64;
            }
            let mut out = Vec::with_capacity(nch * avail as usize * 4);
            for c in 0..nch {
                m.read_raw(c, since as usize, avail as usize, &mut out);
            }
            return Some(PcmChunk { payload: out, cursor: w, channels: nch, sample_rate: m.sample_rate, frames: avail as usize });
        }

        self.get_flow_levels(flow_id); // This fills or refreshes the grain cache.
        let (sr, chans) = {
            let cache = self.inner.external_cache.lock().unwrap();
            let e = cache.get(flow_id)?;
            (e.sr, e.chans.clone())
        };
        if chans.is_empty() || chans.iter().any(|c| c.is_empty()) {
            return None;
        }
        let now = (util::now_f64() * sr as f64) as i64;
        let empty = PcmChunk { payload: Vec::new(), cursor: now, channels: chans.len(), sample_rate: sr as u32, frames: 0 };
        if since < 0 {
            return Some(empty);
        }
        let mut since = since;
        let mut avail = now - since;
        if avail <= 0 {
            return Some(empty);
        }
        if avail > max_frames as i64 {
            since = now - max_frames as i64;
            avail = max_frames as i64;
        }
        let avail = avail as usize;
        let mut out = Vec::with_capacity(chans.len() * avail * 4);
        for ch in chans.iter() {
            let n = ch.len();
            let mut start = since.rem_euclid(n as i64) as usize;
            let mut got = 0;
            while got < avail {
                let take = (avail - got).min(n - start);
                for v in &ch[start..start + take] {
                    out.extend_from_slice(&v.to_le_bytes());
                }
                got += take;
                start = 0;
            }
        }
        Some(PcmChunk { payload: out, cursor: now, channels: chans.len(), sample_rate: sr as u32, frames: avail })
    }

    /// Gives the peak and the RMS (dBFS) of each channel of one MXL flow.
    /// - Engine flows: the values of their meter.
    /// - Flows of another process of this Tap: the last 100 ms before the head of their ring, read now (`ext_ring`).
    /// - External flows (Test Signals grains): a 100 ms window that moves through the flow's channels in real time.
    ///
    /// Why: the meters show the level of every flow, from all writers.
    pub fn get_flow_levels(&self, flow_id: &str) -> Value {
        if let Some(f) = self.flow(flow_id) {
            // A page that asks for the levels wants the flow: it gets its ring now, the levels come with the next audio.
            f.birth();
            let (peak, rms) = f.meter_levels();
            return json!({
                "flow_id": flow_id,
                "label": f.label,
                "channel_count": f.channel_count,
                "peak_db": peak.iter().map(|&v| f64v(to_db(v))).collect::<Vec<_>>(),
                "rms_db": rms.iter().map(|&v| f64v(to_db(v))).collect::<Vec<_>>(),
            });
        }

        // A flow of another process: the last 100 ms before its head, read now (Tap #82).
        if let Some(m) = self.ext_ring(flow_id) {
            // A writer that stopped (no commit for 1 s) is silent, not its last 100 ms for ever.
            let (peak, rms) = if current_tai_ns().saturating_sub(m.tai_ns()) > 1_000_000_000 {
                (vec![0.0; m.channel_count], vec![0.0; m.channel_count])
            } else {
                m.levels((m.sample_rate / 10).max(1) as usize)
            };
            let label = self.external_flow(flow_id).map(|f| f.label).unwrap_or_else(|| flow_id.to_string());
            return json!({
                "flow_id": flow_id,
                "label": label,
                "channel_count": m.channel_count,
                "peak_db": peak.iter().map(|&v| f64v(to_db(v))).collect::<Vec<_>>(),
                "rms_db": rms.iter().map(|&v| f64v(to_db(v))).collect::<Vec<_>>(),
            });
        }

        let fresh = {
            let cache = self.inner.external_cache.lock().unwrap();
            cache.get(flow_id).map(|e| util::now_f64() - e.at <= 5.0).unwrap_or(false)
        };
        if !fresh {
            let target = match self.find_external(flow_id) {
                Some(t) => t,
                None => {
                    return json!({"flow_id": flow_id, "error": "flow not found", "channel_count": 0, "peak_db": [], "rms_db": []})
                }
            };
            let num_u64 = |v: &Value| v.as_u64().or_else(|| v.as_f64().map(|x| x as u64));
            let sr = match target.get("sample_rate") {
                Some(Value::Object(o)) => o.get("numerator").and_then(num_u64).unwrap_or(48000),
                Some(v) if truthy(v) => num_u64(v).unwrap_or(48000),
                _ => 48000,
            };
            let nch = target
                .get("channel_count")
                .filter(|v| truthy(v))
                .and_then(num_u64)
                .unwrap_or(2)
                .max(1) as usize;
            let mut chans: Vec<Vec<f32>> = Vec::new();
            if let Some(p) = target.get("path").and_then(|v| v.as_str()) {
                // A read of the levels (and of the PCM, below) is a want: a listed, unborn flow of another process
                // gets its ring now, and the levels come with its next audio.
                want_listed(flow_id, Path::new(p));
                // The CBC continuous layout keeps the samples in `channels`; a Ward-Beck ring of another rack (one
                // process per rack, docs/PROCESSES.md) in ring.data. Both are planar.
                let path = [Path::new(p).join("channels"), Path::new(p).join("ring.data")].into_iter().find(|f| is_file(f)).unwrap_or_default();
                if is_file(&path) {
                    if let Ok(raw) = fs::read(&path) {
                        if raw.len() % 4 == 0 {
                            let floats = bytes_to_f32(&raw);
                            let n = floats.len() / nch;
                            chans = (0..nch).map(|c| floats[c * n..(c + 1) * n].to_vec()).collect();
                        }
                    }
                }
            }
            let entry = ExtEntry {
                // No samples yet (an unborn flow, a ring not readable): kept 1 s, not 5, so the next look soon reads
                // the ring that the want above makes.
                at: util::now_f64() - if chans.iter().any(|c| !c.is_empty()) { 0.0 } else { 4.0 },
                label: target.get("label").cloned().unwrap_or_else(|| json!(flow_id)),
                sr,
                nch,
                chans: Arc::new(chans),
            };
            self.inner.external_cache.lock().unwrap().insert(flow_id.to_string(), entry);
        }

        let cache = self.inner.external_cache.lock().unwrap();
        let e = match cache.get(flow_id) {
            Some(e) => e,
            None => return json!({"flow_id": flow_id, "error": "flow not found", "channel_count": 0, "peak_db": [], "rms_db": []}),
        };
        let mut peaks = Vec::new();
        let mut rmss = Vec::new();
        for ch in e.chans.iter() {
            let n = ch.len();
            let win = n.min((e.sr / 10) as usize);
            if n == 0 || win == 0 {
                peaks.push(f64v(-120.0));
                rmss.push(f64v(-120.0));
                continue;
            }
            // The MXL media time is TAI (index = TAI × rate, as clock_position and libmxl writers keep it), not UTC.
            let start = ((current_tai_ns() as u128 * e.sr as u128 / 1_000_000_000u128) % n as u128) as usize;
            let mut pk = f64::NEG_INFINITY;
            let mut sq = 0.0f64;
            for k in 0..win {
                let v = ch[(start + k) % n] as f64;
                pk = py_max(pk, v.abs());
                sq += v * v;
            }
            peaks.push(f64v(to_db(pk)));
            rmss.push(f64v(to_db((sq / win as f64).sqrt())));
        }
        json!({
            "flow_id": flow_id,
            "label": e.label,
            "channel_count": e.nch,
            "peak_db": peaks,
            "rms_db": rmss,
        })
    }

    /// Reads the ring of an external MXL flow (for example CBC Test-Audio-1) and gives its 720-bin waveform.
    ///
    /// Why: the eye draws external flows like engine flows.
    pub fn get_external_flow_waveform(&self, flow_id: &str) -> Value {
        let tai_now = current_tai_ns();
        let ntp_sec = util::now_f64();
        let bins = NUM_BINS;
        let mut ch0_min = vec![0.0f64; bins];
        let mut ch0_max = vec![0.0f64; bins];
        let mut ch1_min = vec![0.0f64; bins];
        let mut ch1_max = vec![0.0f64; bins];
        let mut buf_len = TEST_SIGNAL_FRAMES;
        let mut srate: u64 = 48000;
        if let Some(t) = self.find_external(flow_id) {
            if let Some(Value::Object(o)) = t.get("sample_rate") {
                srate = o.get("numerator").and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|x| x as u64))).unwrap_or(48000);
            }
            if let Some(p) = t.get("path").and_then(|v| v.as_str()) {
                let cf = Path::new(p).join("channels");
                if is_file(&cf) {
                    if let Ok(raw) = fs::read(&cf) {
                        if raw.len() % 4 == 0 {
                            let floats: Vec<f64> = bytes_to_f32(&raw).into_iter().map(|v| v as f64).collect();
                            let n = floats.len() / 2;
                            buf_len = if n > 0 { n } else { TEST_SIGNAL_FRAMES };
                            let ch0 = &floats[..n];
                            let ch1 = &floats[n..];
                            let chunk = (n / bins).max(1);
                            let sl = |v: &[f64], b: usize| -> (usize, usize) {
                                let s = (b * chunk).min(v.len());
                                (s, ((b + 1) * chunk).min(v.len()))
                            };
                            for b in 0..bins {
                                let (a, z) = sl(ch0, b);
                                if z > a {
                                    ch0_min[b] = py_round(seq_min(&ch0[a..z]), 4);
                                    ch0_max[b] = py_round(seq_max(&ch0[a..z]), 4);
                                }
                                let (a, z) = sl(ch1, b);
                                if z > a {
                                    ch1_min[b] = py_round(seq_min(&ch1[a..z]), 4);
                                    ch1_max[b] = py_round(seq_max(&ch1[a..z]), 4);
                                }
                            }
                        }
                    }
                }
            }
        }
        let sr = if srate == 0 { 1.0 } else { srate as f64 };
        json!({
            "flow_id": flow_id,
            "sample_rate": srate,
            "channel_count": 2,
            "buffer_length": buf_len,
            "duration_sec": f64v(py_round(buf_len as f64 / sr, 3)),
            "write_head": buf_len,
            "write_seq": 1,
            "tai_timestamp_ns": tai_now,
            "ntp_sec": f64v(ntp_sec),
            "second_of_10": f64v(py_round(ntp_sec % 10.0, 4)),
            "head_sec": f64v(py_round(buf_len as f64 / sr, 4)),
            "bins": bins,
            "ch0_min": f64_list(&ch0_min),
            "ch0_max": f64_list(&ch0_max),
            "ch1_min": f64_list(&ch1_min),
            "ch1_max": f64_list(&ch1_max),
        })
    }
}
