// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The levels of the metered flows: the peak and the RMS (Root Mean Square) (dBFS) of each channel over the last tick.
//!
//! Why: the meters of the XTM (Ward-Beck XTM console) read the Tap's MXL (Media eXchange Layer) rings (every metering point is a flow: the router's meter columns,
//! the transmitters, the receivers, the buses). This file reads the same rings, read-only, through `wbs_mxl::engine()`:
//! - a flow of this process: its ring behind the write head;
//! - a flow of another process (a split Tap, or another writer): `ExternalFlow::write_head` + `read_planar`, plain file
//!   reads of the last tick. No ring is mapped or locked, so the sweep of idle flows (Tap #79) still works.
//!
//! It never births, wakes or writes a flow: lighting a meter must not change the audio.
//! A flow whose writer stopped gives no levels after `METER_STALL`: its lamps go dark (Ward-Beck-Audio-Tap#135).

use std::collections::HashMap;
use std::io::Read;
use std::time::Instant;

use wbs_mxl::{unpack_header, ExtFlow, HEADER_SIZE, METER_STALL};

use crate::patch::Meter;

/// The most channels a flow may have to be metered.
const MAXIMUM_CHANNELS: usize = 64;

/// Gives dBFS from a linear level (−120 for silence).
fn decibels(level: f64) -> f64 {
    if level > 1e-6 { 20.0 * level.log10() } else { -120.0 }
}

/// Gives (peak, RMS) in dBFS of each channel of planar samples.
fn of(planar: &[Vec<f32>]) -> Vec<(f64, f64)> {
    planar
        .iter()
        .map(|channel_samples| {
            let (mut peak, mut sum_of_squares) = (0.0f64, 0.0f64);
            for &sample in channel_samples {
                let sample = sample as f64;
                peak = peak.max(sample.abs());
                sum_of_squares += sample * sample;
            }
            (decibels(peak), decibels(if channel_samples.is_empty() { 0.0 } else { (sum_of_squares / channel_samples.len() as f64).sqrt() }))
        })
        .collect()
}

/// Gives a number that changes each time the writer of another process commits: the write sequence of a Ward-Beck ring,
/// the absolute head index of a libmxl flow. None when the flow is gone.
///
/// Why: a reader tells a stopped writer from a live one by it. The ring position cannot: a writer of whole ring lengths
/// leaves it where it was.
fn write_marker(flow: &ExtFlow) -> Option<u64> {
    if !flow.is_native() {
        return flow.write_index();
    }
    let mut header_bytes = [0u8; HEADER_SIZE];
    std::fs::File::open(flow.dir.join("ring.header")).ok()?.read_exact(&mut header_bytes).ok()?;
    Some(unpack_header(&header_bytes).write_seq)
}

/// The reader. Why: it remembers when each flow was last written, and a test or another source can stand in later.
#[derive(Default)]
pub struct Reader {
    /// The last write marker of each flow, and when it last changed (None: not seen to change).
    written: HashMap<String, (u64, Option<Instant>)>,
}

impl Reader {
    /// Tells if the writer of `flow` lives: its marker changed less than `METER_STALL` ago. A flow seen for the first
    /// time does not yet: its ring can hold audio of any age.
    fn live(&mut self, flow: &str, marker: u64, now: Instant) -> bool {
        let entry = self.written.entry(flow.to_string()).or_insert((marker, None));
        if entry.0 != marker {
            *entry = (marker, Some(now));
        }
        entry.1.is_some_and(|changed| now.duration_since(changed) < METER_STALL)
    }

    /// Gives the meters of `ids` (or, when `ids` is empty, of every born audio flow of the home domain, sorted by id):
    /// their names and channel counts. A flow that is not born now (or not audio) is left out.
    ///
    /// Why the folder scan and not `external_flow`: asking for an unborn flow wants its ring (rings on want), and a
    /// lighting desk must not wake 300 flows. The scan only reads flow_def.json of flows that have a ring.
    pub fn meters(&self, ids: &[String]) -> Vec<Meter> {
        let home = wbs_mxl::engine();
        let born = born_audio_flows(std::path::Path::new(&home.shm_base_dir()), &home.domain_id());
        let find = |id: &str| born.iter().find(|meter| meter.flow == id).cloned();
        if ids.is_empty() {
            return born;
        }
        ids.iter().filter_map(|id| find(id)).collect()
    }

    /// Gives every born audio flow of the home domain, sorted by id. Why: the face picks the metered list from it.
    pub fn flows(&self) -> Vec<Meter> {
        self.meters(&[])
    }

    /// Gives (peak, RMS) in dBFS of each channel of `flow` over the last `seconds` seconds. Empty: no audio now.
    pub fn levels(&mut self, flow: &str, seconds: f64) -> Vec<(f64, f64)> {
        let home = wbs_mxl::engine();
        if let Some(local_flow) = home.flow(flow) {
            if !local_flow.is_born() || local_flow.buffer_length == 0 || !self.live(flow, local_flow.write_seq(), Instant::now()) {
                return Vec::new();
            }
            let sample_count = ((local_flow.sample_rate as f64 * seconds) as usize).clamp(64, local_flow.buffer_length);
            let start = (local_flow.write_head() + local_flow.buffer_length - sample_count) % local_flow.buffer_length;
            return of(&local_flow.read_planar(start, sample_count));
        }
        let Some(external) = home.external_flow(flow) else { return Vec::new() };
        if external.buffer_length == 0 || !write_marker(&external).is_some_and(|marker| self.live(flow, marker, Instant::now())) {
            return Vec::new();
        }
        let Some(write_head) = external.write_head() else { return Vec::new() };
        let sample_count = ((external.sample_rate as f64 * seconds) as usize).clamp(64, external.buffer_length);
        of(&external.read_planar((write_head + external.buffer_length - sample_count) % external.buffer_length, sample_count))
    }
}

/// Gives the born audio flows (a ring.header or a data file beside flow_def.json, media type audio, 1 … 64 channels)
/// under `base`: the home domain `domain` only, sorted by id. Why: `Reader::meters`.
pub fn born_audio_flows(base: &std::path::Path, domain: &str) -> Vec<Meter> {
    let Ok(rd) = std::fs::read_dir(base.join(domain)) else { return Vec::new() };
    let mut out: Vec<Meter> = rd
        .flatten()
        .filter_map(|entry| {
            let directory = entry.path();
            if !(directory.join("ring.header").is_file() || directory.join("data").is_file()) {
                return None;
            }
            let definition: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(directory.join("flow_def.json")).ok()?).ok()?;
            if definition["unborn"] == true || !definition["media_type"].as_str().unwrap_or("audio").contains("audio") {
                return None;
            }
            let folder = directory.file_name()?.to_str()?.trim_end_matches(".mxl-flow").to_string();
            let id = definition["flow_id"].as_str().or(definition["id"].as_str()).map(String::from).unwrap_or(folder);
            let number = |value: &serde_json::Value| value.as_u64().or_else(|| value["numerator"].as_u64());
            let channel = number(&definition["channel_count"]).unwrap_or(0) as usize;
            let sample_rate = number(&definition["sample_rate"]).unwrap_or(0);
            (sample_rate > 0 && (1..=MAXIMUM_CHANNELS).contains(&channel)).then(|| Meter { label: definition["label"].as_str().unwrap_or(&id).to_string(), flow: id, channels: channel })
        })
        .collect();
    out.sort_by(|left, right| left.flow.cmp(&right.flow));
    out.dedup_by(|left, right| left.flow == right.flow);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Full scale is 0 dBFS; a sine at 0.5 peaks at −6 and has an RMS of −9; silence is −120.
    #[test]
    fn levels_of_samples() {
        let sine: Vec<f32> = (0..4800).map(|index| 0.5 * (index as f32 * 2.0 * std::f32::consts::PI * 1000.0 / 48000.0).sin()).collect();
        let levels = of(&[vec![1.0, -1.0], sine, vec![0.0; 10]]);
        assert!(levels[0].0.abs() < 1e-9 && levels[0].1.abs() < 1e-9);
        assert!((levels[1].0 + 6.02).abs() < 0.05 && (levels[1].1 + 9.03).abs() < 0.05, "{:?}", levels[1]);
        assert_eq!(levels[2], (-120.0, -120.0));
    }

    /// A flow that is not there gives no levels and no meter.
    #[test]
    fn missing_flow() {
        let mut reader = Reader::default();
        assert!(reader.levels("wbs-no-such-flow", 0.02).is_empty());
        assert!(reader.meters(&["wbs-no-such-flow".into()]).is_empty());
    }

    /// A flow is live only while its marker changes: not at first sight, and not `METER_STALL` after the last change.
    #[test]
    fn a_stopped_writer_is_not_live() {
        let mut reader = Reader::default();
        let start = Instant::now();
        assert!(!reader.live("flow", 7, start), "first sight");
        assert!(reader.live("flow", 8, start + METER_STALL), "it wrote");
        assert!(reader.live("flow", 8, start + METER_STALL * 3 / 2), "a short pause");
        assert!(!reader.live("flow", 8, start + METER_STALL * 2), "stopped");
        assert!(reader.live("flow", 9, start + METER_STALL * 3), "it writes again");
    }

    /// The marker of a Ward-Beck ring of another process moves with each write, also one of a whole ring length.
    #[test]
    fn a_write_moves_the_marker() {
        let base = std::env::temp_dir().join(format!("wbs-meter-sacn-marker-{}", std::process::id()));
        let flow = wbs_mxl::MxlFlow::new(&base.to_string_lossy(), "dom", "wbs-flow-marker", "MARKER", 48000, 1, 4800, 256, "generator");
        flow.set_clock_locked(false);
        flow.birth();
        let external = ExtFlow::native("wbs-flow-marker", "MARKER", "dom", std::path::PathBuf::from(flow.flow_dir())).expect("ring.header");
        let before = write_marker(&external).expect("write sequence");
        assert_eq!(write_marker(&external), Some(before), "no write: it stands still");
        wbs_mxl::write_planar(&flow, &[vec![0.25; 4800]]);
        assert_eq!(external.write_head(), Some(0), "a whole ring length: the same position");
        assert_ne!(write_marker(&external), Some(before));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The scan finds a born audio flow, and leaves out an unborn one, a data flow and a stray folder.
    #[test]
    fn scan_of_born_flows() {
        let base = std::env::temp_dir().join(format!("wbs-meter-sacn-scan-{}", std::process::id()));
        let domain_folder = base.join("dom");
        let make_flow = |id: &str, definition: &str, ring: bool| {
            std::fs::create_dir_all(domain_folder.join(id)).unwrap();
            std::fs::write(domain_folder.join(id).join("flow_def.json"), definition).unwrap();
            if ring {
                std::fs::write(domain_folder.join(id).join("ring.header"), b"x").unwrap();
            }
        };
        make_flow("b", r#"{"flow_id":"b","label":"B","media_type":"audio/float32","sample_rate":48000,"channel_count":6}"#, true);
        make_flow("a", r#"{"flow_id":"a","label":"A","media_type":"audio/float32","sample_rate":48000,"channel_count":2}"#, true);
        make_flow("u", r#"{"flow_id":"u","media_type":"audio/float32","sample_rate":48000,"channel_count":2,"unborn":true}"#, false);
        make_flow("anc", r#"{"flow_id":"anc","media_type":"video/smpte291","sample_rate":48000,"channel_count":1}"#, true);
        std::fs::create_dir_all(domain_folder.join("stray")).unwrap();
        let meter = born_audio_flows(&base, "dom");
        assert_eq!(meter.iter().map(|meter| (meter.flow.as_str(), meter.channels)).collect::<Vec<_>>(), [("a", 2), ("b", 6)]);
        let _ = std::fs::remove_dir_all(&base);
    }
}
