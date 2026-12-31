// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the API (Application Programming Interface) reads of one flow: its new PCM (Pulse-Code Modulation), its levels and its waveform. It covers engine flows and external
//! flows.
//!
//! Why a separate file: these readouts serve the pages (the meters, the listen stream, the eye). They are a
//! different job from the engine's writers (lib.rs, workers.rs) and the scan (scan.rs). Users: plugin.rs
//! (/api/mxl/levels, /api/mxl/pcm, /api/mxl/waveform) and the services of the engine.

use super::*;

/// The cache entry of an external flow: when it was read, its label, its rate, its channel count and its channels.
///
/// Why: the levels and the PCM of a Test Signals grain read the file one time in 5 seconds, not at each request.
pub(crate) struct ExternalEntry {
    read_at: f64,
    label: Value,
    sample_rate: u64,
    channel_count: usize,
    channels: Arc<Vec<Vec<f32>>>,
    /// The watch of the writer of a libmxl continuous flow. None: there is no writer to watch (a Test Signals grain,
    /// which plays in a loop; a ring of the Tap).
    writer: Option<wbs_mxl::HeadWatch>,
}

impl ExternalEntry {
    /// Tells if the flow's writer stopped: its ring is then old audio, not to be read (Ward-Beck-Audio-Tap#135).
    fn writer_stopped(&mut self) -> bool {
        self.writer.as_mut().is_some_and(|writer| !writer.live(std::time::Instant::now(), wbs_mxl::METER_STALL))
    }
}

/// Asks the writer of the flow in `folder` for its ring when the folder is a listing of an unborn flow of another
/// process (flow_def.json with `"unborn": true`, no ring.header, no `data`): wbs_mxl `want_remote`, at most one ask
/// each 2 seconds for each flow. Any other folder (a born ring, the CBC (Canadian Broadcasting Corporation) layout, a grain) asks nothing.
///
/// Why: in a split Tap (WBS_PROCESSES=racks, the default on Linux) the engine reads the flows of the other processes
/// here, for the levels, the PCM and every AES67 (Audio Engineering Society standard 67) transmitter; without the want the flow stayed unborn, its
/// transmitter sent nothing and its meters stayed empty (Self-Test stages 2-6, 2026-12-18).
pub(crate) fn want_listed(flow_id: &str, folder: &Path) {
    if folder.join("ring.header").exists() || folder.join("data").exists() {
        return;
    }
    let unborn = fs::read(folder.join("flow_def.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|definition| definition.get("unborn") == Some(&Value::Bool(true)));
    if unborn {
        wbs_mxl::want_remote(flow_id);
    }
}

/// Tells if the flow in `folder` says that it plays in a loop (`"wbs_looped": true` in its flow_def.json, the Test
/// Signals): a fixed grain that no writer commits to.
fn plays_in_a_loop(folder: &Path) -> bool {
    fs::read(folder.join("flow_def.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|definition| definition.get("wbs_looped") == Some(&Value::Bool(true)))
}

/// A map of the ring of another process's flow (wbs_mxl `RingMap`), with its folder and the times it was last checked
/// and last read.
///
/// Why: Tap #82: the levels and the PCM of such a flow come from its ring at the live edge, not from a copy.
pub(crate) struct RingEntry {
    map: Arc<wbs_mxl::RingMap>,
    folder: std::path::PathBuf,
    checked: f64,
    used: f64,
}

/// The time after which a map is checked against its folder again (a ring made again, a ring removed).
/// Why: a status read of two files each 1 second, not at each read (an AES67 transmitter reads each 1 millisecond).
const RING_CHECK_SECONDS: f64 = 1.0;
/// The time after which a map that nobody read is let go (its lock too). Why: a page that left must not hold the ring
/// from the sweep (sweep.rs).
const RING_IDLE_SECONDS: f64 = 10.0;

impl MxlEngine {
    /// Gives the map of the ring of `flow_id` when another process of this Tap writes it and it is born (a Ward-Beck
    /// ring: ring.header + ring.data); None for an engine flow, an unborn listing, the CBC layout, a grain.
    ///
    /// Why: Tap #82: the readouts of such a flow read its writer's commits at once. A map is kept while it is read
    /// (RING_IDLE_SECONDS), checked against its folder each RING_CHECK_SECONDS.
    pub(crate) fn external_ring(&self, flow_id: &str) -> Option<Arc<wbs_mxl::RingMap>> {
        let now = util::now_seconds();
        {
            let mut rings = self.inner.external_rings.lock().unwrap();
            if let Some(entry) = rings.get_mut(flow_id) {
                if now - entry.checked < RING_CHECK_SECONDS || entry.map.current(&entry.folder) {
                    if now - entry.checked >= RING_CHECK_SECONDS {
                        entry.checked = now;
                    }
                    entry.used = now;
                    return Some(entry.map.clone());
                }
                rings.remove(flow_id);
            }
        }
        let flow = self.external_flow(flow_id)?;
        if !flow.is_native() {
            return None;
        }
        let map = Arc::new(wbs_mxl::RingMap::open(&flow.folder)?);
        let mut rings = self.inner.external_rings.lock().unwrap();
        rings.retain(|_, entry| now - entry.used < RING_IDLE_SECONDS);
        rings.insert(flow_id.to_string(), RingEntry { map: map.clone(), folder: flow.folder, checked: now, used: now });
        Some(map)
    }

    /// Gives the new audio of one flow since the caller's cursor, as planar little-endian Float32.
    /// - Engine flows: the ring behind the write head.
    /// - Flows of another process of this Tap (a split Tap): their ring behind its head, mapped (`external_ring`).
    /// - Test Signals grains: they play on a wall clock (the cursor is an absolute frame count).
    /// - libmxl continuous flows: the same, while their writer commits. A writer that stopped gives no frames.
    ///
    /// When `since` is below 0, it starts at "now" with no frames. It gives 256 … 48000 frames at most.
    ///
    /// Why: the listen stream and the browser meters get the audio of any flow with one cursor.
    pub fn get_flow_pcm(&self, flow_id: &str, since: i64, maximum_frames: usize) -> Option<PcmChunk> {
        let maximum_frames = maximum_frames.clamp(256, 48000);
        if let Some(flow) = self.flow(flow_id) {
            // A read of the audio is a want: the flow gets its ring now (rings on want, XTM.WBSps.ca#62).
            flow.birth();
            let ring_length = flow.buffer_length as i64;
            let head = flow.write_head() as i64;
            let channel_count = flow.channel_count;
            if since < 0 {
                return Some(PcmChunk { payload: Vec::new(), cursor: head, channels: channel_count, sample_rate: flow.sample_rate, frames: 0 });
            }
            let mut since = since.rem_euclid(ring_length);
            let mut available = (head - since).rem_euclid(ring_length);
            if available > maximum_frames as i64 {
                since = (head - maximum_frames as i64).rem_euclid(ring_length);
                available = maximum_frames as i64;
            }
            let mut output = Vec::with_capacity(channel_count * available as usize * 4);
            {
                let maps = flow.maps.read().unwrap();
                for channel_index in 0..channel_count {
                    flow.read_raw(&maps, channel_index, since as usize, available as usize, &mut output);
                }
            }
            return Some(PcmChunk { payload: output, cursor: head, channels: channel_count, sample_rate: flow.sample_rate, frames: available as usize });
        }

        // A flow of another process: its ring at the live edge, with the ring position as the cursor (as above).
        if let Some(ring_map) = self.external_ring(flow_id) {
            let ring_length = ring_map.buffer_length as i64;
            let head = ring_map.head() as i64;
            let channel_count = ring_map.channel_count;
            if since < 0 {
                return Some(PcmChunk { payload: Vec::new(), cursor: head, channels: channel_count, sample_rate: ring_map.sample_rate, frames: 0 });
            }
            let mut since = since.rem_euclid(ring_length);
            let mut available = (head - since).rem_euclid(ring_length);
            if available > maximum_frames as i64 {
                since = (head - maximum_frames as i64).rem_euclid(ring_length);
                available = maximum_frames as i64;
            }
            let mut output = Vec::with_capacity(channel_count * available as usize * 4);
            for channel_index in 0..channel_count {
                ring_map.read_raw(channel_index, since as usize, available as usize, &mut output);
            }
            return Some(PcmChunk { payload: output, cursor: head, channels: channel_count, sample_rate: ring_map.sample_rate, frames: available as usize });
        }

        self.get_flow_levels(flow_id); // This fills or refreshes the grain cache.
        let (sample_rate, channels, stopped) = {
            let mut cache = self.inner.external_cache.lock().unwrap();
            let entry = cache.get_mut(flow_id)?;
            (entry.sample_rate, entry.channels.clone(), entry.writer_stopped())
        };
        if channels.is_empty() || channels.iter().any(|channel_index| channel_index.is_empty()) {
            return None;
        }
        let now = (util::now_seconds() * sample_rate as f64) as i64;
        let empty = PcmChunk { payload: Vec::new(), cursor: now, channels: channels.len(), sample_rate: sample_rate as u32, frames: 0 };
        // A stopped writer: no frames, and the cursor stays at "now", so that none of the old ring comes later.
        if since < 0 || stopped {
            return Some(empty);
        }
        let mut since = since;
        let mut available = now - since;
        if available <= 0 {
            return Some(empty);
        }
        if available > maximum_frames as i64 {
            since = now - maximum_frames as i64;
            available = maximum_frames as i64;
        }
        let available = available as usize;
        let mut output = Vec::with_capacity(channels.len() * available * 4);
        for channel in channels.iter() {
            let channel_length = channel.len();
            let mut start = since.rem_euclid(channel_length as i64) as usize;
            let mut got = 0;
            while got < available {
                let take = (available - got).min(channel_length - start);
                for sample in &channel[start..start + take] {
                    output.extend_from_slice(&sample.to_le_bytes());
                }
                got += take;
                start = 0;
            }
        }
        Some(PcmChunk { payload: output, cursor: now, channels: channels.len(), sample_rate: sample_rate as u32, frames: available })
    }

    /// Gives the peak and the RMS (root mean square), in dBFS, of each channel of one MXL (Media eXchange Layer) flow.
    /// - Engine flows: the values of their meter.
    /// - Flows of another process of this Tap: the last 100 milliseconds before the head of their ring, read now (`external_ring`).
    /// - External flows (Test Signals grains): a 100-millisecond window that moves through the flow's channels in real time.
    ///   A libmxl flow whose writer stopped reads -120 (it takes two looks to see a writer).
    ///
    /// Why: the meters show the level of every flow, from all writers.
    pub fn get_flow_levels(&self, flow_id: &str) -> Value {
        if let Some(flow) = self.flow(flow_id) {
            // A page that asks for the levels wants the flow: it gets its ring now, the levels come with the next audio.
            flow.birth();
            let (peak, rms) = flow.meter_levels();
            return json!({
                "flow_id": flow_id,
                "label": flow.label,
                "channel_count": flow.channel_count,
                "peak_db": peak.iter().map(|&value| json_number(to_decibels(value))).collect::<Vec<_>>(),
                "rms_db": rms.iter().map(|&value| json_number(to_decibels(value))).collect::<Vec<_>>(),
            });
        }

        // A flow of another process: the last 100 milliseconds before its head, read now (Tap #82).
        if let Some(ring_map) = self.external_ring(flow_id) {
            // A writer that stopped (no commit for METER_STALL) is silent, not its last 100 milliseconds for ever.
            let (peak, rms) = if current_tai_nanoseconds().saturating_sub(ring_map.tai_nanoseconds()) > wbs_mxl::METER_STALL.as_nanos() as u64 {
                // Asking for the head marks the read, so a meter alone starts a stopped place again (Tap #38).
                let _ = ring_map.head();
                (vec![0.0; ring_map.channel_count], vec![0.0; ring_map.channel_count])
            } else {
                ring_map.levels((ring_map.sample_rate / 10).max(1) as usize)
            };
            let label = self.external_flow(flow_id).map(|flow| flow.label).unwrap_or_else(|| flow_id.to_string());
            return json!({
                "flow_id": flow_id,
                "label": label,
                "channel_count": ring_map.channel_count,
                "peak_db": peak.iter().map(|&value| json_number(to_decibels(value))).collect::<Vec<_>>(),
                "rms_db": rms.iter().map(|&value| json_number(to_decibels(value))).collect::<Vec<_>>(),
            });
        }

        let fresh = {
            let cache = self.inner.external_cache.lock().unwrap();
            cache.get(flow_id).map(|entry| util::now_seconds() - entry.read_at <= 5.0).unwrap_or(false)
        };
        if !fresh {
            let target = match self.find_external(flow_id) {
                Some(target_found) => target_found,
                None => {
                    return json!({"flow_id": flow_id, "error": "flow not found", "channel_count": 0, "peak_db": [], "rms_db": []})
                }
            };
            let whole_number_of = |value: &Value| value.as_u64().or_else(|| value.as_f64().map(|float| float as u64));
            let sample_rate = match target.get("sample_rate") {
                Some(Value::Object(object)) => object.get("numerator").and_then(whole_number_of).unwrap_or(48000),
                Some(value) if wbs_values::is_switched_on(value) => whole_number_of(value).unwrap_or(48000),
                _ => 48000,
            };
            let channel_count = target
                .get("channel_count")
                .filter(|value| wbs_values::is_switched_on(value))
                .and_then(whole_number_of)
                .unwrap_or(2)
                .max(1) as usize;
            let mut channels: Vec<Vec<f32>> = Vec::new();
            let mut watched_folder = None;
            if let Some(path_text) = target.get("path").and_then(|value| value.as_str()) {
                // A read of the levels (and of the PCM, below) is a want: a listed, unborn flow of another process
                // gets its ring now, and the levels come with its next audio.
                want_listed(flow_id, Path::new(path_text));
                if is_file(&Path::new(path_text).join("data")) && !plays_in_a_loop(Path::new(path_text)) {
                    watched_folder = Some(Path::new(path_text));
                }
                // The CBC continuous layout keeps the samples in `channels`; a Ward-Beck ring of another rack (one
                // process per rack, docs/PROCESSES.md) in ring.data. Both are planar.
                let path = [Path::new(path_text).join("channels"), Path::new(path_text).join("ring.data")].into_iter().find(|candidate| is_file(candidate)).unwrap_or_default();
                if is_file(&path) {
                    if let Ok(raw) = fs::read(&path) {
                        if raw.len() % 4 == 0 {
                            let floats = bytes_to_samples(&raw);
                            let frames_per_channel = floats.len() / channel_count;
                            channels = (0..channel_count).map(|channel_index| floats[channel_index * frames_per_channel..(channel_index + 1) * frames_per_channel].to_vec()).collect();
                        }
                    }
                }
            }
            let mut cache = self.inner.external_cache.lock().unwrap();
            // The watch outlives the 5-second copy of the samples: it knows when the head last moved.
            let writer = watched_folder.map(|folder| {
                cache.remove(flow_id).and_then(|entry| entry.writer).filter(|writer| writer.watches(folder)).unwrap_or_else(|| wbs_mxl::HeadWatch::new(folder))
            });
            let entry = ExternalEntry {
                writer,
                // No samples yet (an unborn flow, a ring not readable): kept 1 second, not 5, so the next look soon reads
                // the ring that the want above makes.
                read_at: util::now_seconds() - if channels.iter().any(|channel_index| !channel_index.is_empty()) { 0.0 } else { 4.0 },
                label: target.get("label").cloned().unwrap_or_else(|| json!(flow_id)),
                sample_rate,
                channel_count,
                channels: Arc::new(channels),
            };
            cache.insert(flow_id.to_string(), entry);
        }

        let mut cache = self.inner.external_cache.lock().unwrap();
        let entry = match cache.get_mut(flow_id) {
            Some(entry) => entry,
            None => return json!({"flow_id": flow_id, "error": "flow not found", "channel_count": 0, "peak_db": [], "rms_db": []}),
        };
        let mut peaks = Vec::new();
        let mut rms_values = Vec::new();
        let stopped = entry.writer_stopped();
        for channel in entry.channels.iter() {
            let frames_per_channel = channel.len();
            let window = frames_per_channel.min((entry.sample_rate / 10) as usize);
            if stopped || frames_per_channel == 0 || window == 0 {
                peaks.push(json_number(-120.0));
                rms_values.push(json_number(-120.0));
                continue;
            }
            // The MXL media time is TAI (International Atomic Time) (index = TAI × rate, as clock_position and libmxl
            // writers keep it), not UTC (Coordinated Universal Time).
            let start = ((current_tai_nanoseconds() as u128 * entry.sample_rate as u128 / 1_000_000_000u128) % frames_per_channel as u128) as usize;
            let mut peak = f64::NEG_INFINITY;
            let mut sum_of_squares = 0.0f64;
            for offset in 0..window {
                let value = channel[(start + offset) % frames_per_channel] as f64;
                peak = f64::max(peak, value.abs());
                sum_of_squares += value * value;
            }
            peaks.push(json_number(to_decibels(peak)));
            rms_values.push(json_number(to_decibels((sum_of_squares / window as f64).sqrt())));
        }
        json!({
            "flow_id": flow_id,
            "label": entry.label,
            "channel_count": entry.channel_count,
            "peak_db": peaks,
            "rms_db": rms_values,
        })
    }

    /// Reads the ring of an external MXL flow (for example CBC Test-Audio-1) and gives its 720-bin waveform.
    ///
    /// Why: the eye draws external flows like engine flows.
    pub fn get_external_flow_waveform(&self, flow_id: &str) -> Value {
        let tai_now = current_tai_nanoseconds();
        let wall_seconds = util::now_seconds();
        let bins = BIN_COUNT;
        let mut first_channel_minimum = vec![0.0f64; bins];
        let mut first_channel_maximum = vec![0.0f64; bins];
        let mut second_channel_minimum = vec![0.0f64; bins];
        let mut second_channel_maximum = vec![0.0f64; bins];
        let mut buffer_length = TEST_SIGNAL_FRAMES;
        let mut sample_rate_value: u64 = 48000;
        if let Some(target) = self.find_external(flow_id) {
            if let Some(Value::Object(object)) = target.get("sample_rate") {
                sample_rate_value = object.get("numerator").and_then(|value| value.as_u64().or_else(|| value.as_f64().map(|float| float as u64))).unwrap_or(48000);
            }
            if let Some(path_text) = target.get("path").and_then(|value| value.as_str()) {
                let channels_file = Path::new(path_text).join("channels");
                if is_file(&channels_file) {
                    if let Ok(raw) = fs::read(&channels_file) {
                        if raw.len() % 4 == 0 {
                            let floats: Vec<f64> = bytes_to_samples(&raw).into_iter().map(|value| value as f64).collect();
                            let frames_per_channel = floats.len() / 2;
                            buffer_length = if frames_per_channel > 0 { frames_per_channel } else { TEST_SIGNAL_FRAMES };
                            let first_channel = &floats[..frames_per_channel];
                            let second_channel = &floats[frames_per_channel..];
                            let chunk = (frames_per_channel / bins).max(1);
                            let bin_bounds = |value: &[f64], bin: usize| -> (usize, usize) {
                                let bin_start = (bin * chunk).min(value.len());
                                (bin_start, ((bin + 1) * chunk).min(value.len()))
                            };
                            for bin in 0..bins {
                                let (start, end) = bin_bounds(first_channel, bin);
                                if end > start {
                                    first_channel_minimum[bin] = wbs_values::round_to_places(sequence_minimum(&first_channel[start..end]), 4);
                                    first_channel_maximum[bin] = wbs_values::round_to_places(sequence_maximum(&first_channel[start..end]), 4);
                                }
                                let (start, end) = bin_bounds(second_channel, bin);
                                if end > start {
                                    second_channel_minimum[bin] = wbs_values::round_to_places(sequence_minimum(&second_channel[start..end]), 4);
                                    second_channel_maximum[bin] = wbs_values::round_to_places(sequence_maximum(&second_channel[start..end]), 4);
                                }
                            }
                        }
                    }
                }
            }
        }
        let sample_rate_divisor = if sample_rate_value == 0 { 1.0 } else { sample_rate_value as f64 };
        json!({
            "flow_id": flow_id,
            "sample_rate": sample_rate_value,
            "channel_count": 2,
            "buffer_length": buffer_length,
            "duration_sec": json_number(wbs_values::round_to_places(buffer_length as f64 / sample_rate_divisor, 3)),
            "write_head": buffer_length,
            "write_seq": 1,
            "tai_timestamp_ns": tai_now,
            "ntp_sec": json_number(wall_seconds),
            "second_of_10": json_number(wbs_values::round_to_places(wall_seconds % 10.0, 4)),
            "head_sec": json_number(wbs_values::round_to_places(buffer_length as f64 / sample_rate_divisor, 4)),
            "bins": bins,
            "ch0_min": json_number_list(&first_channel_minimum),
            "ch0_max": json_number_list(&first_channel_maximum),
            "ch1_min": json_number_list(&second_channel_minimum),
            "ch1_max": json_number_list(&second_channel_maximum),
        })
    }
}
