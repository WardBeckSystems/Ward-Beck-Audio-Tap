// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The AMS-81 fold-down: it folds the channels of a receiver (up to 8, for example a 32ME) to one stereo pair, as
//! the Ward-Beck AMS8-1A monitor does.
//!
//! Why a separate file: the fold-down and its settings file are one job, apart from the receivers. point.rs folds
//! each packet; plugin.rs serves /api/ams81.
//!
//! - INPUTS 1/2 · 3/4 · 5/6 · 7/8 select a pair. Each pair has its own two-channel mix (a level and a pan for
//!   each channel). At the start, each pair is unity, hard L / R.
//! - PRESETS A–D are stored L / R mixes. Each channel is −15 … +15 decibels or off on each side.
//! - Lo/Ro folds L R C LFE (Low-Frequency Effects) Ls Rs to stereo (the AMS8-1A MODE1 downmix).
//!
//! The receiver writes the result as its own ring: the loop out (X67-5 / 6), 5.1 (`loop_out`). It has the mix on
//! L / R, or on Lo/Ro the received 5.1 as it is. A reader that needs stereo folds it at its edge.
//!
//! A selected preset goes into the live mix. The faders, channel ON and the pans change only the live mix (what the user
//! hears). When the user holds the preset key, the live mix goes into that preset.

use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

/// The number of input channels of a fold-down. Why: the AMS8-1A has 8 inputs.
pub const CHANNELS: usize = 8;
/// The number of channels of the loop out (5.1: L R C LFE Ls Rs). Why: the fold ring and flow have this width.
pub const LOOP_CHANNELS: usize = 6;
/// The lowest gain in decibels. Why: the AMS8-1A gain range; the API (Application Programming Interface) clamps to it.
pub const GAIN_MINIMUM: f64 = -15.0;
/// The highest gain in decibels. Why: the AMS8-1A gain range; the API clamps to it.
pub const GAIN_MAXIMUM: f64 = 15.0;
/// The names of the presets. Why: the API and ams81.json use them.
const PRESETS: [&str; 4] = ["A", "B", "C", "D"];
/// The names of the pairs. Why: the API and ams81.json use them.
const PAIRS: [&str; 4] = ["1/2", "3/4", "5/6", "7/8"];
/// −3 decibels as a gain. Why: the Lo/Ro downmix puts C and the surrounds at −3 decibels.
const MINUS_3_DECIBELS: f32 = std::f32::consts::FRAC_1_SQRT_2;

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

/// One mix: for each side, a gain in decibels for each channel (None = off). Why: the presets and the pairs use it.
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
    /// The stream (the receiver's reference) of each preset when it was stored. The face recalls it with the preset.
    pub streams: [Option<String>; 4],
}

impl Default for Ams81 {
    /// Gives pair 1/2 selected. Preset k starts as pair k (as the AMS8-1A simulator does).
    ///
    /// Why: a new receiver, or a receiver with no settings in ams81.json, starts here.
    fn default() -> Self {
        let preset = |pair_index: usize| {
            let mut mix: Mix = [[None; CHANNELS]; 2];
            mix[0][2 * pair_index] = Some(0.0);
            mix[1][2 * pair_index + 1] = Some(0.0);
            mix
        };
        let defaults = [preset(0), preset(1), preset(2), preset(3)];
        Ams81 { select: Select::Pair(0), presets: defaults, pairs: defaults, live: defaults[0], streams: Default::default() }
    }
}

impl Ams81 {
    /// Folds planar channels to [L, R] with the selected mix.
    ///
    /// Why: `loop_out` puts the stereo mix on L / R. A channel that the source does not have is silent.
    pub fn fold(&self, planar: &[Vec<f32>]) -> [Vec<f32>; 2] {
        let frame_count = planar.first().map(|channel| channel.len()).unwrap_or(0);
        let channel = |index: usize| planar.get(index);
        let mut out = [vec![0.0f32; frame_count], vec![0.0f32; frame_count]];
        let mut add = |side: usize, channel_index: usize, gain: f32| {
            if let Some(source) = channel(channel_index) {
                for (sum, sample) in out[side].iter_mut().zip(source) {
                    *sum += gain * sample;
                }
            }
        };
        match &self.select {
            Select::Pair(_) | Select::Preset(_) => {
                let mix = match &self.select {
                    Select::Pair(pair_index) => &self.pairs[*pair_index],
                    Select::Preset(_) => &self.live,
                    Select::LoRo => unreachable!(),
                };
                for (side, gains) in mix.iter().enumerate() {
                    for (channel_index, gain) in gains.iter().enumerate() {
                        if let Some(decibels) = gain {
                            add(side, channel_index, 10f64.powf(decibels / 20.0) as f32);
                        }
                    }
                }
            }
            Select::LoRo => {
                // L R C LFE Ls Rs. Channels 7 / 8 go with the surrounds. The LFE is not in the mix.
                add(0, 0, 1.0);
                add(1, 1, 1.0);
                add(0, 2, MINUS_3_DECIBELS);
                add(1, 2, MINUS_3_DECIBELS);
                add(0, 4, MINUS_3_DECIBELS);
                add(1, 5, MINUS_3_DECIBELS);
                add(0, 6, MINUS_3_DECIBELS);
                add(1, 7, MINUS_3_DECIBELS);
            }
        }
        out
    }

    /// Gives the loop out (X67-5 / 6), 5.1.
    ///
    /// Why: the user asked for it (user, 2026-12-04: "6-ch, Lo/Ro passes 5.1"). On Lo/Ro, the received
    /// L R C LFE Ls Rs go through as they are. On a pair or a preset, its stereo mix is on L / R, and C … Rs are
    /// silent.
    pub fn loop_out(&self, planar: &[Vec<f32>]) -> Vec<Vec<f32>> {
        let frame_count = planar.first().map(|channel| channel.len()).unwrap_or(0);
        if self.select == Select::LoRo {
            return (0..LOOP_CHANNELS).map(|channel| planar.get(channel).cloned().unwrap_or_else(|| vec![0.0; frame_count])).collect();
        }
        let [left, right] = self.fold(planar);
        let mut out = vec![left, right];
        out.resize(LOOP_CHANNELS, vec![0.0; frame_count]);
        out
    }

    /// Selects `s`. A preset goes into the live mix (its stored mix replaces the live mix).
    ///
    /// Why: a tap on an INPUTS, PRESETS or Lo/Ro key.
    pub fn select(&mut self, choice: Select) {
        if let Select::Preset(preset_index) = choice {
            self.live = self.presets[preset_index];
        }
        self.select = choice;
    }

    /// Stores what plays now (the live preset or the mix of a pair) into preset `name`, and selects it.
    ///
    /// Why: the user holds a preset key to store. `stream` is the receiver's stream at that time. The preset keeps
    /// it. None keeps the old stream. Lo/Ro is fixed and cannot be stored.
    pub fn store(&mut self, name: &str, stream: Option<String>) -> Result<(), String> {
        let preset_index = PRESETS.iter().position(|preset_name| preset_name.eq_ignore_ascii_case(name)).ok_or("store takes a preset A, B, C or D")?;
        let now = match &self.select {
            Select::Preset(_) => self.live,
            Select::Pair(pair_index) => self.pairs[*pair_index],
            Select::LoRo => return Err("Lo/Ro is a fixed fold: pick a preset or a pair to store".into()),
        };
        self.presets[preset_index] = now;
        if stream.is_some() {
            self.streams[preset_index] = stream;
        }
        self.live = now;
        self.select = Select::Preset(preset_index);
        Ok(())
    }

    /// Gives the name of the selection: "1/2" … "7/8", "A" … "D" or "Lo/Ro". Why: the API and the signal path.
    pub fn select_name(&self) -> String {
        match &self.select {
            Select::Pair(pair_index) => format!("{}/{}", 2 * pair_index + 1, 2 * pair_index + 2),
            Select::Preset(preset_index) => PRESETS[*preset_index].to_string(),
            Select::LoRo => "Lo/Ro".into(),
        }
    }

    /// Reads a selection: "1/2" … "7/8", "A" … "D", "LoRo" (or "Lo/Ro"). Why: POST /api/ams81 and ams81.json.
    pub fn parse_select(text: &str) -> Option<Select> {
        if let Some(preset_index) = PRESETS.iter().position(|preset_name| preset_name.eq_ignore_ascii_case(text)) {
            return Some(Select::Preset(preset_index));
        }
        if text.eq_ignore_ascii_case("loro") || text.eq_ignore_ascii_case("lo/ro") {
            return Some(Select::LoRo);
        }
        let first: usize = text.split('/').next()?.trim().parse().ok()?;
        (first % 2 == 1 && first < CHANNELS).then_some(Select::Pair(first / 2))
    }

    /// Gives the settings as JSON (JavaScript Object Notation): {select, presets (A–D and the pairs), streams, live}. Why: the API and ams81.json.
    pub fn to_json(&self) -> Value {
        let mix = |gains: &Mix| json!({"L": gains[0].to_vec(), "R": gains[1].to_vec()});
        let presets: Map<String, Value> = PRESETS
            .iter()
            .zip(self.presets.iter())
            .chain(PAIRS.iter().zip(self.pairs.iter()))
            .map(|(name, gains)| (name.to_string(), mix(gains)))
            .collect();
        let streams: Map<String, Value> = PRESETS
            .iter()
            .zip(self.streams.iter())
            .filter_map(|(name, stream)| stream.as_ref().map(|stream_name| (name.to_string(), json!(stream_name))))
            .collect();
        let mut answer = json!({"select": self.select_name(), "presets": presets, "streams": streams});
        if matches!(self.select, Select::Preset(_)) {
            answer["live"] = mix(&self.live);
        }
        answer
    }

    /// Gives only what differs from a new receiver, as `to_json` writes it: the presets and pairs that changed, the
    /// streams, a selection other than 1/2, and the live mix when it differs from its preset. Gives `{}` for a
    /// receiver that is as new.
    ///
    /// Why: ams81.json goes into the whole-console .WBS file (XTM (Ward-Beck XTM console) issue #89). Sixteen receivers with the same eight
    /// default maps repeated them in the file. `from_json` starts from the default, so a missing key reads back the
    /// same.
    fn saved_json(&self) -> Value {
        let defaults = Ams81::default();
        let mut answer = self.to_json();
        let Some(object) = answer.as_object_mut() else { return answer };
        if let Some(presets) = object.get_mut("presets").and_then(Value::as_object_mut) {
            for (index, name) in PRESETS.iter().enumerate() {
                if self.presets[index] == defaults.presets[index] {
                    presets.remove(*name);
                }
            }
            for (index, name) in PAIRS.iter().enumerate() {
                if self.pairs[index] == defaults.pairs[index] {
                    presets.remove(*name);
                }
            }
        }
        for key in ["presets", "streams"] {
            if object.get(key).and_then(Value::as_object).is_some_and(Map::is_empty) {
                object.remove(key);
            }
        }
        if self.select == defaults.select {
            object.remove("select");
        }
        if let Select::Preset(preset_index) = self.select {
            if self.live == self.presets[preset_index] {
                object.remove("live");
            }
        }
        answer
    }

    /// Reads the settings from JSON (as `to_json` writes them). Clamps each gain. Why: `settings` reads ams81.json.
    fn from_json(saved: &Value) -> Ams81 {
        let mut loaded = Ams81::default();
        let select = saved.get("select").and_then(Value::as_str).and_then(Ams81::parse_select);
        for (index, name) in PRESETS.iter().chain(PAIRS.iter()).enumerate() {
            for (side, key) in ["L", "R"].iter().enumerate() {
                // A JSON pointer writes "/" as "~1" ("1/2" → "1~12").
                if let Some(gains) = saved.pointer(&format!("/presets/{}/{key}", name.replace('/', "~1"))).and_then(Value::as_array) {
                    for (channel, gain) in gains.iter().take(CHANNELS).enumerate() {
                        let decibels = gain.as_f64().map(|value| value.clamp(GAIN_MINIMUM, GAIN_MAXIMUM));
                        if index < 4 {
                            loaded.presets[index][side][channel] = decibels;
                        } else if channel / 2 == index - 4 {
                            loaded.pairs[index - 4][side][channel] = decibels; // The mix of a pair holds only its own channels.
                        }
                    }
                }
            }
        }
        for (index, name) in PRESETS.iter().enumerate() {
            loaded.streams[index] = saved.pointer(&format!("/streams/{name}")).and_then(Value::as_str).filter(|text| !text.is_empty()).map(String::from);
        }
        if let Some(choice) = select {
            loaded.select(choice);
        }
        // The live mix as the user left it. Changes that are not stored stay after a restart.
        for (side, key) in ["L", "R"].iter().enumerate() {
            if let Some(gains) = saved.pointer(&format!("/live/{key}")).and_then(Value::as_array) {
                for (channel, gain) in gains.iter().take(CHANNELS).enumerate() {
                    loaded.live[side][channel] = gain.as_f64().map(|value| value.clamp(GAIN_MINIMUM, GAIN_MAXIMUM));
                }
            }
        }
        loaded
    }

    /// Sets one gain: preset A–D or pair 1/2 … 7/8 (its own two channels only), side L / R, channel 0..7,
    /// decibels (None = off).
    ///
    /// Why: a fader or channel ON key of the AMS-81 face. The selected preset changes only in its live mix.
    pub fn set_gain(&mut self, preset: &str, side: &str, channel: usize, decibels: Option<f64>) -> Result<(), String> {
        let pair = PAIRS.iter().position(|name| *name == preset);
        let preset_index = match pair {
            Some(pair_index) => pair_index,
            None => PRESETS.iter().position(|name| name.eq_ignore_ascii_case(preset)).ok_or("preset must be A, B, C, D or a pair 1/2 … 7/8")?,
        };
        let side_index = match side {
            "L" | "l" => 0,
            "R" | "r" => 1,
            _ => return Err("side must be L or R".into()),
        };
        if channel >= CHANNELS {
            return Err("channel must be 1 to 8".into());
        }
        let clamped = decibels.map(|value| value.clamp(GAIN_MINIMUM, GAIN_MAXIMUM));
        match pair {
            Some(pair_index) if channel / 2 != pair_index => return Err(format!("pair {} mixes channels {} and {} only", PAIRS[pair_index], 2 * pair_index + 1, 2 * pair_index + 2)),
            Some(pair_index) => self.pairs[pair_index][side_index][channel] = clamped,
            // The selected preset plays live. Its stored mix changes only when the user holds the key.
            None if self.select == Select::Preset(preset_index) => self.live[side_index][channel] = clamped,
            None => self.presets[preset_index][side_index][channel] = clamped,
        }
        Ok(())
    }
}

/// Gives the fold-down of each slot. Reads ams81.json at the first call.
///
/// Why: each receiver has one fold-down, and the settings stay across restarts.
pub fn settings() -> MutexGuard<'static, Vec<Ams81>> {
    static SETTINGS: Mutex<Vec<Ams81>> = Mutex::new(Vec::new());
    let mut settings = SETTINGS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if settings.is_empty() {
        let saved: Option<Value> = std::fs::read_to_string(file()).ok().and_then(|text| serde_json::from_str(&text).ok());
        *settings = (0..crate::SLOTS.len())
            .map(|index| saved.as_ref().and_then(|saved| saved.get(crate::SLOTS[index].name)).map(Ams81::from_json).unwrap_or_default())
            .collect();
    }
    settings
}

/// Writes the fold-down of each slot to ams81.json: only the slots and the values that differ from a new receiver.
///
/// Why: POST /api/ams81 saves after each change. A slot that is not in the file reads back as new (`settings`).
pub fn save(all: &[Ams81]) {
    let map: Map<String, Value> = all
        .iter()
        .enumerate()
        .map(|(index, setting)| (crate::SLOTS[index].name.to_string(), setting.saved_json()))
        .filter(|(_, value)| value.as_object().is_none_or(|object| !object.is_empty()))
        .collect();
    let path = file();
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let _ = std::fs::write(path, serde_json::to_string_pretty(&Value::Object(map)).unwrap_or_default());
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
        (0..8).map(|channel| vec![(channel + 1) as f32 / 10.0; 4]).collect()
    }

    #[test]
    fn hold_stores_the_live_mix() {
        let mut ams = Ams81::default();
        ams.select(Select::Preset(1));
        ams.set_gain("B", "L", 0, Some(-6.0)).unwrap();
        assert_eq!(ams.presets[1][0][0], None, "a fader moves the live mix only");
        assert_eq!(ams.live[0][0], Some(-6.0));
        ams.select(Select::Preset(1));
        assert_eq!(ams.live[0][0], None, "a tap recalls what was stored");
        ams.set_gain("B", "L", 0, Some(-6.0)).unwrap();
        ams.store("B", Some("mxl:x".into())).unwrap();
        assert_eq!(ams.presets[1][0][0], Some(-6.0), "holding stores it");
        ams.select(Select::Pair(2));
        ams.store("D", None).unwrap();
        assert_eq!((ams.presets[3][0][4], ams.presets[3][1][5], ams.select.clone()), (Some(0.0), Some(0.0), Select::Preset(3)), "a pair stored into D");
        ams.select(Select::LoRo);
        assert!(ams.store("A", None).is_err());
        let restored = Ams81::from_json(&ams.to_json());
        assert_eq!(restored.presets, ams.presets);
        assert_eq!((restored.streams[1].as_deref(), restored.streams[3].as_deref()), (Some("mxl:x"), None), "the stream is kept with the preset");
    }

    /// Checks that ams81.json keeps only what differs from a new receiver, and that it reads back the same.
    #[test]
    fn saved_json_keeps_only_changes() {
        assert_eq!(Ams81::default().saved_json(), json!({}), "a new receiver saves nothing");
        let mut ams = Ams81::default();
        ams.set_gain("C", "L", 0, Some(-3.0)).unwrap();
        ams.select(Select::Preset(1));
        ams.set_gain("B", "R", 7, Some(2.0)).unwrap();
        let saved = ams.saved_json();
        let presets = saved["presets"].as_object().unwrap();
        assert_eq!(presets.keys().collect::<Vec<_>>(), vec!["C"], "only the changed preset: {saved}");
        assert_eq!(saved["select"], "B");
        assert!(saved.get("live").is_some() && saved.get("streams").is_none());
        let restored = Ams81::from_json(&saved);
        assert_eq!((restored.presets, restored.pairs, restored.live, restored.select.clone()), (ams.presets, ams.pairs, ams.live, ams.select.clone()));
        ams.select(Select::Preset(1));
        assert!(ams.saved_json().get("live").is_none(), "the live mix as stored is not saved twice");
    }

    #[test]
    fn pairs_presets_loro() {
        let mut ams = Ams81 { select: Select::Pair(2), ..Default::default() };
        let [left, right] = ams.fold(&eight());
        assert_eq!((left[0], right[0]), (0.5, 0.6));
        ams.select(Select::Preset(0));
        ams.set_gain("A", "L", 7, Some(-6.0)).unwrap();
        let [left, _] = ams.fold(&eight());
        assert!((left[0] - (0.1 + 0.8 * 10f32.powf(-6.0 / 20.0))).abs() < 1e-6);
        ams.select = Select::LoRo;
        let [left, _] = ams.fold(&eight());
        assert!((left[0] - (0.1 + MINUS_3_DECIBELS * (0.3 + 0.5 + 0.7))).abs() < 1e-6, "LFE out");
        // A stereo source folds to itself on 1/2 and to silence on 3/4.
        let two = vec![vec![0.2f32; 3], vec![0.4f32; 3]];
        ams.select = Select::Pair(0);
        assert_eq!(ams.fold(&two)[1][0], 0.4);
        ams.select = Select::Pair(1);
        assert_eq!(ams.fold(&two)[0][0], 0.0);
    }

    #[test]
    fn parse_and_json() {
        assert_eq!(Ams81::parse_select("5/6"), Some(Select::Pair(2)));
        assert_eq!(Ams81::parse_select("c"), Some(Select::Preset(2)));
        assert_eq!(Ams81::parse_select("LoRo"), Some(Select::LoRo));
        assert_eq!(Ams81::parse_select("2/3"), None);
        let mut ams = Ams81::default();
        ams.set_gain("B", "R", 0, Some(40.0)).unwrap();
        let restored = Ams81::from_json(&ams.to_json());
        assert_eq!(restored.presets[1][1][0], Some(15.0));
        assert_eq!(restored.presets[1][1][3], Some(0.0));
    }

    #[test]
    fn pair_mixes() {
        let mut ams = Ams81 { select: Select::Pair(1), ..Default::default() };
        // Channel 3 in the centre at -3 decibels on both sides. Channel 4 is off.
        ams.set_gain("3/4", "R", 2, Some(-3.0)).unwrap();
        ams.set_gain("3/4", "R", 3, None).unwrap();
        let [left, right] = ams.fold(&eight());
        assert!((left[0] - 0.3).abs() < 1e-6);
        assert!((right[0] - 0.3 * 10f32.powf(-3.0 / 20.0)).abs() < 1e-6);
        assert!(ams.set_gain("3/4", "L", 0, Some(0.0)).is_err(), "a pair mixes its own channels only");
        let restored = Ams81::from_json(&ams.to_json());
        assert_eq!(restored.pairs[1][1][2], Some(-3.0));
        assert_eq!(restored.pairs[1][1][3], None);
        assert_eq!(restored.pairs[0], Ams81::default().pairs[0]);
    }

    #[test]
    fn loop_out_is_51() {
        let eight: Vec<Vec<f32>> = (0..8).map(|channel| vec![0.1 * (channel + 1) as f32; 4]).collect();
        let mut ams = Ams81::default();
        let looped = ams.loop_out(&eight);
        assert_eq!(looped.len(), 6);
        assert_eq!((looped[0][0], looped[1][0], looped[2][0]), (0.1, 0.2, 0.0), "pair 1/2 on L / R, C … Rs silent");
        ams.select(Select::LoRo);
        let looped = ams.loop_out(&eight);
        assert_eq!(looped.iter().map(|channel| channel[0]).collect::<Vec<_>>(), [0.1, 0.2, 0.3, 0.4, 0.5, 0.6], "Lo/Ro: the 5.1 as received");
        assert_eq!(ams.loop_out(&eight[..2])[5], vec![0.0; 4], "a stereo stream: the rest silent");
    }
}
