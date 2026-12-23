// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The levels of the metered flows: the peak and the RMS (dBFS) of each channel over the last tick.
//!
//! Why: the meters of the XTM read the Tap's MXL rings (every metering point is a flow: the router's meter columns,
//! the transmitters, the receivers, the buses). This file reads the same rings, read-only, through `wbs_mxl::engine()`:
//! - a flow of this process: its ring behind the write head;
//! - a flow of another process (a split Tap, or another writer): `ExtFlow::write_head` + `read_planar`, plain file
//!   reads of the last tick. No ring is mapped or locked, so the sweep of idle flows (Tap #79) still works.
//!
//! It never births, wakes or writes a flow: lighting a meter must not change the audio.

use crate::patch::Meter;

/// The most channels a flow may have to be metered.
const MAX_CH: usize = 64;

/// Gives dBFS from a linear level (−120 for silence).
fn db(v: f64) -> f64 {
    if v > 1e-6 { 20.0 * v.log10() } else { -120.0 }
}

/// Gives (peak, RMS) in dBFS of each channel of planar samples.
fn of(planar: &[Vec<f32>]) -> Vec<(f64, f64)> {
    planar
        .iter()
        .map(|c| {
            let (mut pk, mut sq) = (0.0f64, 0.0f64);
            for &v in c {
                let v = v as f64;
                pk = pk.max(v.abs());
                sq += v * v;
            }
            (db(pk), db(if c.is_empty() { 0.0 } else { (sq / c.len() as f64).sqrt() }))
        })
        .collect()
}

/// The reader. Why: a type, so that a test or another source can stand in later.
#[derive(Default)]
pub struct Reader;

impl Reader {
    /// Gives the meters of `ids` (or, when `ids` is empty, of every born audio flow of the home domain, sorted by id):
    /// their names and channel counts. A flow that is not born now (or not audio) is left out.
    ///
    /// Why the folder scan and not `external_flow`: asking for an unborn flow wants its ring (rings on want), and a
    /// lighting desk must not wake 300 flows. The scan only reads flow_def.json of flows that have a ring.
    pub fn meters(&self, ids: &[String]) -> Vec<Meter> {
        let home = wbs_mxl::engine();
        let born = born_audio_flows(std::path::Path::new(&home.shm_base_dir()), &home.domain_id());
        let find = |id: &str| born.iter().find(|m| m.flow == id).cloned();
        if ids.is_empty() {
            return born;
        }
        ids.iter().filter_map(|id| find(id)).collect()
    }

    /// Gives every born audio flow of the home domain, sorted by id. Why: the face picks the metered list from it.
    pub fn flows(&self) -> Vec<Meter> {
        self.meters(&[])
    }

    /// Gives (peak, RMS) in dBFS of each channel of `flow` over the last `secs` seconds. Empty: no audio now.
    pub fn levels(&self, flow: &str, secs: f64) -> Vec<(f64, f64)> {
        let home = wbs_mxl::engine();
        if let Some(f) = home.flow(flow) {
            if !f.is_born() || f.buffer_length == 0 {
                return Vec::new();
            }
            let n = ((f.sample_rate as f64 * secs) as usize).clamp(64, f.buffer_length);
            let start = (f.write_head() + f.buffer_length - n) % f.buffer_length;
            return of(&f.read_planar(start, n));
        }
        let Some(e) = home.external_flow(flow) else { return Vec::new() };
        if e.buffer_length == 0 {
            return Vec::new();
        }
        let Some(w) = e.write_head() else { return Vec::new() };
        let n = ((e.sample_rate as f64 * secs) as usize).clamp(64, e.buffer_length);
        of(&e.read_planar((w + e.buffer_length - n) % e.buffer_length, n))
    }
}

/// Gives the born audio flows (a ring.header or a data file beside flow_def.json, media type audio, 1 … 64 channels)
/// under `base`: the home domain `domain` only, sorted by id. Why: `Reader::meters`.
pub fn born_audio_flows(base: &std::path::Path, domain: &str) -> Vec<Meter> {
    let Ok(rd) = std::fs::read_dir(base.join(domain)) else { return Vec::new() };
    let mut out: Vec<Meter> = rd
        .flatten()
        .filter_map(|e| {
            let dir = e.path();
            if !(dir.join("ring.header").is_file() || dir.join("data").is_file()) {
                return None;
            }
            let def: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("flow_def.json")).ok()?).ok()?;
            if def["unborn"] == true || !def["media_type"].as_str().unwrap_or("audio").contains("audio") {
                return None;
            }
            let folder = dir.file_name()?.to_str()?.trim_end_matches(".mxl-flow").to_string();
            let id = def["flow_id"].as_str().or(def["id"].as_str()).map(String::from).unwrap_or(folder);
            let num = |v: &serde_json::Value| v.as_u64().or_else(|| v["numerator"].as_u64());
            let ch = num(&def["channel_count"]).unwrap_or(0) as usize;
            let sr = num(&def["sample_rate"]).unwrap_or(0);
            (sr > 0 && (1..=MAX_CH).contains(&ch)).then(|| Meter { label: def["label"].as_str().unwrap_or(&id).to_string(), flow: id, channels: ch })
        })
        .collect();
    out.sort_by(|a, b| a.flow.cmp(&b.flow));
    out.dedup_by(|a, b| a.flow == b.flow);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Full scale is 0 dBFS; a sine at 0.5 peaks at −6 and has an RMS of −9; silence is −120.
    #[test]
    fn levels_of_samples() {
        let sine: Vec<f32> = (0..4800).map(|i| 0.5 * (i as f32 * 2.0 * std::f32::consts::PI * 1000.0 / 48000.0).sin()).collect();
        let l = of(&[vec![1.0, -1.0], sine, vec![0.0; 10]]);
        assert!(l[0].0.abs() < 1e-9 && l[0].1.abs() < 1e-9);
        assert!((l[1].0 + 6.02).abs() < 0.05 && (l[1].1 + 9.03).abs() < 0.05, "{:?}", l[1]);
        assert_eq!(l[2], (-120.0, -120.0));
    }

    /// A flow that is not there gives no levels and no meter.
    #[test]
    fn missing_flow() {
        let r = Reader;
        assert!(r.levels("wbs-no-such-flow", 0.02).is_empty());
        assert!(r.meters(&["wbs-no-such-flow".into()]).is_empty());
    }

    /// The scan finds a born audio flow, and leaves out an unborn one, a data flow and a stray folder.
    #[test]
    fn scan_of_born_flows() {
        let base = std::env::temp_dir().join(format!("wbs-meter-sacn-scan-{}", std::process::id()));
        let d = base.join("dom");
        let mk = |id: &str, def: &str, ring: bool| {
            std::fs::create_dir_all(d.join(id)).unwrap();
            std::fs::write(d.join(id).join("flow_def.json"), def).unwrap();
            if ring {
                std::fs::write(d.join(id).join("ring.header"), b"x").unwrap();
            }
        };
        mk("b", r#"{"flow_id":"b","label":"B","media_type":"audio/float32","sample_rate":48000,"channel_count":6}"#, true);
        mk("a", r#"{"flow_id":"a","label":"A","media_type":"audio/float32","sample_rate":48000,"channel_count":2}"#, true);
        mk("u", r#"{"flow_id":"u","media_type":"audio/float32","sample_rate":48000,"channel_count":2,"unborn":true}"#, false);
        mk("anc", r#"{"flow_id":"anc","media_type":"video/smpte291","sample_rate":48000,"channel_count":1}"#, true);
        std::fs::create_dir_all(d.join("stray")).unwrap();
        let m = born_audio_flows(&base, "dom");
        assert_eq!(m.iter().map(|m| (m.flow.as_str(), m.channels)).collect::<Vec<_>>(), [("a", 2), ("b", 6)]);
        let _ = std::fs::remove_dir_all(&base);
    }
}
