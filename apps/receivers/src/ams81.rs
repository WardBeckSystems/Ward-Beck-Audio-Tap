// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The AMS-81 fold-down: it folds the channels of a receiver (up to 8, for example a 32ME) to one stereo pair, as
//! the Ward-Beck AMS8-1A monitor does.
//!
//! Why a separate file: the fold-down and its settings file are one job, apart from the receivers. point.rs folds
//! each packet; plugin.rs serves /api/ams81.
//!
//! - INPUTS 1/2 · 3/4 · 5/6 · 7/8 select a pair. Each pair has its own two-channel mix (a level and a pan for
//!   each channel). At the start, each pair is unity, hard L / R.
//! - PRESETS A–D are stored L / R mixes. Each channel is −15 … +15 dB or off on each side.
//! - Lo/Ro folds L R C LFE Ls Rs to stereo (the AMS8-1A MODE1 downmix).
//!
//! The receiver writes the result as its own ring: the loop out (MXL67-5 / 6), 5.1 (`loop_out`). It has the mix on
//! L / R, or on Lo/Ro the received 5.1 as it is. A reader that needs stereo folds it at its edge.
//!
//! A selected preset goes into the live mix. The faders, CH ON and the pans change only the live mix (what the user
//! hears). When the user holds the preset key, the live mix goes into that preset.

use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

/// The number of input channels of a fold-down. Why: the AMS8-1A has 8 inputs.
pub const CHANNELS: usize = 8;
/// The number of channels of the loop out (5.1: L R C LFE Ls Rs). Why: the fold ring and flow have this width.
pub const LOOP_CHANNELS: usize = 6;
/// The lowest gain in dB. Why: the AMS8-1A gain range; the API clamps to it.
pub const GAIN_MIN: f64 = -15.0;
/// The highest gain in dB. Why: the AMS8-1A gain range; the API clamps to it.
pub const GAIN_MAX: f64 = 15.0;
/// The names of the presets. Why: the API and ams81.json use them.
const PRESETS: [&str; 4] = ["A", "B", "C", "D"];
/// The names of the pairs. Why: the API and ams81.json use them.
const PAIRS: [&str; 4] = ["1/2", "3/4", "5/6", "7/8"];
/// −3 dB as a gain. Why: the Lo/Ro downmix puts C and the surrounds at −3 dB.
const M3DB: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// What the fold-down plays. Why: the INPUTS, PRESETS and Lo/Ro keys select one of these.
#[derive(Clone, Debug, PartialEq)]
pub enum Select {
    /// 0..3 = channels 1/2 … 7/8.
    Pair(usize),
    /// 0..3 = presets A … D.
    Preset(usize),
    /// The fixed 5.1 to stereo downmix.
    LoRo,
}

/// One mix: for each side, a gain in dB for each channel (None = off). Why: the presets and the pairs use it.
pub type Mix = [[Option<f64>; CHANNELS]; 2];

/// The settings of the fold-down of one receiver.
///
/// Why: each receiver has its own AMS-81. The Tap keeps the settings in ams81.json across restarts.
#[derive(Clone, Debug)]
pub struct Ams81 {
    pub select: Select,
    pub presets: [Mix; 4],
    /// The own mix of each pair. Only its two channels are set.
    pub pairs: [Mix; 4],
    /// The selected preset as it plays. `select` copies it from `presets`; `store` copies it back.
    pub live: Mix,
    /// The stream (the receiver's ref) of each preset when it was stored. The face recalls it with the preset.
    pub streams: [Option<String>; 4],
}

impl Default for Ams81 {
    /// Gives pair 1/2 selected. Preset k starts as pair k (as the AMS8-1A simulator does).
    ///
    /// Why: a new receiver, or a receiver with no settings in ams81.json, starts here.
    fn default() -> Self {
        let preset = |k: usize| {
            let mut m: Mix = [[None; CHANNELS]; 2];
            m[0][2 * k] = Some(0.0);
            m[1][2 * k + 1] = Some(0.0);
            m
        };
        let p = [preset(0), preset(1), preset(2), preset(3)];
        Ams81 { select: Select::Pair(0), presets: p, pairs: p, live: p[0], streams: Default::default() }
    }
}

impl Ams81 {
    /// Folds planar channels to [L, R] with the selected mix.
    ///
    /// Why: `loop_out` puts the stereo mix on L / R. A channel that the source does not have is silent.
    pub fn fold(&self, planar: &[Vec<f32>]) -> [Vec<f32>; 2] {
        let n = planar.first().map(|c| c.len()).unwrap_or(0);
        let ch = |i: usize| planar.get(i);
        let mut out = [vec![0.0f32; n], vec![0.0f32; n]];
        let mut add = |side: usize, i: usize, g: f32| {
            if let Some(src) = ch(i) {
                for (o, s) in out[side].iter_mut().zip(src) {
                    *o += g * s;
                }
            }
        };
        match &self.select {
            Select::Pair(_) | Select::Preset(_) => {
                let mix = match &self.select {
                    Select::Pair(k) => &self.pairs[*k],
                    Select::Preset(_) => &self.live,
                    Select::LoRo => unreachable!(),
                };
                for (side, gains) in mix.iter().enumerate() {
                    for (i, g) in gains.iter().enumerate() {
                        if let Some(db) = g {
                            add(side, i, 10f64.powf(db / 20.0) as f32);
                        }
                    }
                }
            }
            Select::LoRo => {
                // L R C LFE Ls Rs. Channels 7 / 8 go with the surrounds. The LFE is not in the mix.
                add(0, 0, 1.0);
                add(1, 1, 1.0);
                add(0, 2, M3DB);
                add(1, 2, M3DB);
                add(0, 4, M3DB);
                add(1, 5, M3DB);
                add(0, 6, M3DB);
                add(1, 7, M3DB);
            }
        }
        out
    }

    /// Gives the loop out (MXL67-5 / 6), 5.1.
    ///
    /// Why: the user asked for it (user, 2026-12-04: "6-ch, Lo/Ro passes 5.1"). On Lo/Ro, the received
    /// L R C LFE Ls Rs go through as they are. On a pair or a preset, its stereo mix is on L / R, and C … Rs are
    /// silent.
    pub fn loop_out(&self, planar: &[Vec<f32>]) -> Vec<Vec<f32>> {
        let n = planar.first().map(|c| c.len()).unwrap_or(0);
        if self.select == Select::LoRo {
            return (0..LOOP_CHANNELS).map(|c| planar.get(c).cloned().unwrap_or_else(|| vec![0.0; n])).collect();
        }
        let [l, r] = self.fold(planar);
        let mut out = vec![l, r];
        out.resize(LOOP_CHANNELS, vec![0.0; n]);
        out
    }

    /// Selects `s`. A preset goes into the live mix (its stored mix replaces the live mix).
    ///
    /// Why: a tap on an INPUTS, PRESETS or Lo/Ro key.
    pub fn select(&mut self, s: Select) {
        if let Select::Preset(p) = s {
            self.live = self.presets[p];
        }
        self.select = s;
    }

    /// Stores what plays now (the live preset or the mix of a pair) into preset `name`, and selects it.
    ///
    /// Why: the user holds a preset key to store. `stream` is the receiver's stream at that time. The preset keeps
    /// it. None keeps the old stream. Lo/Ro is fixed and cannot be stored.
    pub fn store(&mut self, name: &str, stream: Option<String>) -> Result<(), String> {
        let p = PRESETS.iter().position(|n| n.eq_ignore_ascii_case(name)).ok_or("store takes a preset A, B, C or D")?;
        let now = match &self.select {
            Select::Preset(_) => self.live,
            Select::Pair(k) => self.pairs[*k],
            Select::LoRo => return Err("Lo/Ro is a fixed fold: pick a preset or a pair to store".into()),
        };
        self.presets[p] = now;
        if stream.is_some() {
            self.streams[p] = stream;
        }
        self.live = now;
        self.select = Select::Preset(p);
        Ok(())
    }

    /// Gives the name of the selection: "1/2" … "7/8", "A" … "D" or "Lo/Ro". Why: the API and the signal path.
    pub fn select_name(&self) -> String {
        match &self.select {
            Select::Pair(k) => format!("{}/{}", 2 * k + 1, 2 * k + 2),
            Select::Preset(p) => PRESETS[*p].to_string(),
            Select::LoRo => "Lo/Ro".into(),
        }
    }

    /// Reads a selection: "1/2" … "7/8", "A" … "D", "LoRo" (or "Lo/Ro"). Why: POST /api/ams81 and ams81.json.
    pub fn parse_select(s: &str) -> Option<Select> {
        if let Some(p) = PRESETS.iter().position(|n| n.eq_ignore_ascii_case(s)) {
            return Some(Select::Preset(p));
        }
        if s.eq_ignore_ascii_case("loro") || s.eq_ignore_ascii_case("lo/ro") {
            return Some(Select::LoRo);
        }
        let first: usize = s.split('/').next()?.trim().parse().ok()?;
        (first % 2 == 1 && first < CHANNELS).then_some(Select::Pair(first / 2))
    }

    /// Gives the settings as JSON: {select, presets (A–D and the pairs), streams, live}. Why: the API and ams81.json.
    pub fn to_json(&self) -> Value {
        let mix = |m: &Mix| json!({"L": m[0].to_vec(), "R": m[1].to_vec()});
        let presets: Map<String, Value> = PRESETS
            .iter()
            .zip(self.presets.iter())
            .chain(PAIRS.iter().zip(self.pairs.iter()))
            .map(|(n, m)| (n.to_string(), mix(m)))
            .collect();
        let streams: Map<String, Value> = PRESETS
            .iter()
            .zip(self.streams.iter())
            .filter_map(|(n, st)| st.as_ref().map(|st| (n.to_string(), json!(st))))
            .collect();
        let mut v = json!({"select": self.select_name(), "presets": presets, "streams": streams});
        if matches!(self.select, Select::Preset(_)) {
            v["live"] = mix(&self.live);
        }
        v
    }

    /// Reads the settings from JSON (as `to_json` writes them). Clamps each gain. Why: `settings` reads ams81.json.
    fn from_json(v: &Value) -> Ams81 {
        let mut a = Ams81::default();
        let select = v.get("select").and_then(Value::as_str).and_then(Ams81::parse_select);
        for (i, n) in PRESETS.iter().chain(PAIRS.iter()).enumerate() {
            for (side, key) in ["L", "R"].iter().enumerate() {
                // A JSON pointer writes "/" as "~1" ("1/2" → "1~12").
                if let Some(arr) = v.pointer(&format!("/presets/{}/{key}", n.replace('/', "~1"))).and_then(Value::as_array) {
                    for (c, g) in arr.iter().take(CHANNELS).enumerate() {
                        let db = g.as_f64().map(|d| d.clamp(GAIN_MIN, GAIN_MAX));
                        if i < 4 {
                            a.presets[i][side][c] = db;
                        } else if c / 2 == i - 4 {
                            a.pairs[i - 4][side][c] = db; // The mix of a pair holds only its own channels.
                        }
                    }
                }
            }
        }
        for (i, n) in PRESETS.iter().enumerate() {
            a.streams[i] = v.pointer(&format!("/streams/{n}")).and_then(Value::as_str).filter(|s| !s.is_empty()).map(String::from);
        }
        if let Some(s) = select {
            a.select(s);
        }
        // The live mix as the user left it. Changes that are not stored stay after a restart.
        for (side, key) in ["L", "R"].iter().enumerate() {
            if let Some(arr) = v.pointer(&format!("/live/{key}")).and_then(Value::as_array) {
                for (c, g) in arr.iter().take(CHANNELS).enumerate() {
                    a.live[side][c] = g.as_f64().map(|d| d.clamp(GAIN_MIN, GAIN_MAX));
                }
            }
        }
        a
    }

    /// Sets one gain: preset A–D or pair 1/2 … 7/8 (its own two channels only), side L / R, channel 0..7,
    /// dB (None = off).
    ///
    /// Why: a fader or CH ON key of the AMS-81 face. The selected preset changes only in its live mix.
    pub fn set_gain(&mut self, preset: &str, side: &str, ch: usize, db: Option<f64>) -> Result<(), String> {
        let pair = PAIRS.iter().position(|n| *n == preset);
        let p = match pair {
            Some(k) => k,
            None => PRESETS.iter().position(|n| n.eq_ignore_ascii_case(preset)).ok_or("preset must be A, B, C, D or a pair 1/2 … 7/8")?,
        };
        let s = match side {
            "L" | "l" => 0,
            "R" | "r" => 1,
            _ => return Err("side must be L or R".into()),
        };
        if ch >= CHANNELS {
            return Err("channel must be 1 to 8".into());
        }
        let db = db.map(|d| d.clamp(GAIN_MIN, GAIN_MAX));
        match pair {
            Some(k) if ch / 2 != k => return Err(format!("pair {} mixes channels {} and {} only", PAIRS[k], 2 * k + 1, 2 * k + 2)),
            Some(k) => self.pairs[k][s][ch] = db,
            // The selected preset plays live. Its stored mix changes only when the user holds the key.
            None if self.select == Select::Preset(p) => self.live[s][ch] = db,
            None => self.presets[p][s][ch] = db,
        }
        Ok(())
    }
}

/// Gives the fold-down of each slot. Reads ams81.json at the first call.
///
/// Why: each receiver has one fold-down, and the settings stay across restarts.
pub fn settings() -> MutexGuard<'static, Vec<Ams81>> {
    static S: Mutex<Vec<Ams81>> = Mutex::new(Vec::new());
    let mut g = S.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_empty() {
        let saved: Option<Value> = std::fs::read_to_string(file()).ok().and_then(|t| serde_json::from_str(&t).ok());
        *g = (0..crate::SLOTS.len())
            .map(|i| saved.as_ref().and_then(|v| v.get(crate::SLOTS[i].name)).map(Ams81::from_json).unwrap_or_default())
            .collect();
    }
    g
}

/// Writes the fold-down of each slot to ams81.json. Why: POST /api/ams81 saves after each change.
pub fn save(all: &[Ams81]) {
    let m: Map<String, Value> = all.iter().enumerate().map(|(i, a)| (crate::SLOTS[i].name.to_string(), a.to_json())).collect();
    let f = file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(f, serde_json::to_string_pretty(&Value::Object(m)).unwrap_or_default());
}

/// Gives the path of ams81.json, beside the log. Why: `settings` and `save`.
fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("ams81.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives 8 channels, each at a level of 0.1 x its number. Why: a fold shows which channel it took.
    fn eight() -> Vec<Vec<f32>> {
        (0..8).map(|c| vec![(c + 1) as f32 / 10.0; 4]).collect()
    }

    #[test]
    fn hold_stores_the_live_mix() {
        let mut a = Ams81::default();
        a.select(Select::Preset(1));
        a.set_gain("B", "L", 0, Some(-6.0)).unwrap();
        assert_eq!(a.presets[1][0][0], None, "a fader moves the live mix only");
        assert_eq!(a.live[0][0], Some(-6.0));
        a.select(Select::Preset(1));
        assert_eq!(a.live[0][0], None, "a tap recalls what was stored");
        a.set_gain("B", "L", 0, Some(-6.0)).unwrap();
        a.store("B", Some("mxl:x".into())).unwrap();
        assert_eq!(a.presets[1][0][0], Some(-6.0), "holding stores it");
        a.select(Select::Pair(2));
        a.store("D", None).unwrap();
        assert_eq!((a.presets[3][0][4], a.presets[3][1][5], a.select.clone()), (Some(0.0), Some(0.0), Select::Preset(3)), "a pair stored into D");
        a.select(Select::LoRo);
        assert!(a.store("A", None).is_err());
        let b = Ams81::from_json(&a.to_json());
        assert_eq!(b.presets, a.presets);
        assert_eq!((b.streams[1].as_deref(), b.streams[3].as_deref()), (Some("mxl:x"), None), "the stream is kept with the preset");
    }

    #[test]
    fn pairs_presets_loro() {
        let mut a = Ams81 { select: Select::Pair(2), ..Default::default() };
        let [l, r] = a.fold(&eight());
        assert_eq!((l[0], r[0]), (0.5, 0.6));
        a.select(Select::Preset(0));
        a.set_gain("A", "L", 7, Some(-6.0)).unwrap();
        let [l, _] = a.fold(&eight());
        assert!((l[0] - (0.1 + 0.8 * 10f32.powf(-6.0 / 20.0))).abs() < 1e-6);
        a.select = Select::LoRo;
        let [l, _] = a.fold(&eight());
        assert!((l[0] - (0.1 + M3DB * (0.3 + 0.5 + 0.7))).abs() < 1e-6, "LFE out");
        // A stereo source folds to itself on 1/2 and to silence on 3/4.
        let two = vec![vec![0.2f32; 3], vec![0.4f32; 3]];
        a.select = Select::Pair(0);
        assert_eq!(a.fold(&two)[1][0], 0.4);
        a.select = Select::Pair(1);
        assert_eq!(a.fold(&two)[0][0], 0.0);
    }

    #[test]
    fn parse_and_json() {
        assert_eq!(Ams81::parse_select("5/6"), Some(Select::Pair(2)));
        assert_eq!(Ams81::parse_select("c"), Some(Select::Preset(2)));
        assert_eq!(Ams81::parse_select("LoRo"), Some(Select::LoRo));
        assert_eq!(Ams81::parse_select("2/3"), None);
        let mut a = Ams81::default();
        a.set_gain("B", "R", 0, Some(40.0)).unwrap();
        let b = Ams81::from_json(&a.to_json());
        assert_eq!(b.presets[1][1][0], Some(15.0));
        assert_eq!(b.presets[1][1][3], Some(0.0));
    }

    #[test]
    fn pair_mixes() {
        let mut a = Ams81 { select: Select::Pair(1), ..Default::default() };
        // Channel 3 in the centre at -3 dB on both sides. Channel 4 is off.
        a.set_gain("3/4", "R", 2, Some(-3.0)).unwrap();
        a.set_gain("3/4", "R", 3, None).unwrap();
        let [l, r] = a.fold(&eight());
        assert!((l[0] - 0.3).abs() < 1e-6);
        assert!((r[0] - 0.3 * 10f32.powf(-3.0 / 20.0)).abs() < 1e-6);
        assert!(a.set_gain("3/4", "L", 0, Some(0.0)).is_err(), "a pair mixes its own channels only");
        let b = Ams81::from_json(&a.to_json());
        assert_eq!(b.pairs[1][1][2], Some(-3.0));
        assert_eq!(b.pairs[1][1][3], None);
        assert_eq!(b.pairs[0], Ams81::default().pairs[0]);
    }

    #[test]
    fn loop_out_is_51() {
        let eight: Vec<Vec<f32>> = (0..8).map(|c| vec![0.1 * (c + 1) as f32; 4]).collect();
        let mut a = Ams81::default();
        let o = a.loop_out(&eight);
        assert_eq!(o.len(), 6);
        assert_eq!((o[0][0], o[1][0], o[2][0]), (0.1, 0.2, 0.0), "pair 1/2 on L / R, C … Rs silent");
        a.select(Select::LoRo);
        let o = a.loop_out(&eight);
        assert_eq!(o.iter().map(|c| c[0]).collect::<Vec<_>>(), [0.1, 0.2, 0.3, 0.4, 0.5, 0.6], "Lo/Ro: the 5.1 as received");
        assert_eq!(a.loop_out(&eight[..2])[5], vec![0.0; 4], "a stereo stream: the rest silent");
    }
}
