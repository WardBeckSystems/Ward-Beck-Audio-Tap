// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What a person sets: the streams and their flows, and where the transport stream goes.
//!
//! Why a separate file: reading and checking the settings needs no network. There is no default address and no default
//! flow: the output is off until both are given.

use std::net::{Ipv4Addr, SocketAddrV4};

use serde_json::{json, Map, Value};
use wbs_transport_stream::AudioCoding;

/// The most audio streams in the programme.
pub const MOST_STREAMS: usize = 16;

/// How one stream is coded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coding {
    MpegLayerTwo,
    AdvancedAudio,
    DolbyDigital,
    Uncompressed,
}

impl Coding {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "mp2" => Some(Coding::MpegLayerTwo),
            "aac" => Some(Coding::AdvancedAudio),
            "ac3" => Some(Coding::DolbyDigital),
            "302m" => Some(Coding::Uncompressed),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Coding::MpegLayerTwo => "mp2",
            Coding::AdvancedAudio => "aac",
            Coding::DolbyDigital => "ac3",
            Coding::Uncompressed => "302m",
        }
    }

    pub fn in_stream(self) -> AudioCoding {
        match self {
            Coding::MpegLayerTwo => AudioCoding::Mpeg,
            Coding::AdvancedAudio => AudioCoding::AacAdts,
            Coding::DolbyDigital => AudioCoding::Ac3,
            Coding::Uncompressed => AudioCoding::Pcm302m,
        }
    }

    /// The bit rates that the coder takes, kilobits a second (ST 302 has no coder: its rate follows the channels).
    fn kilobits(self) -> &'static [u32] {
        match self {
            Coding::MpegLayerTwo => &[64, 96, 112, 128, 160, 192, 224, 256, 320, 384],
            Coding::AdvancedAudio => &[64, 96, 128, 160, 192, 256, 320],
            Coding::DolbyDigital => &[96, 128, 160, 192, 224, 256, 320, 384, 448],
            Coding::Uncompressed => &[],
        }
    }
}

/// One audio stream of the programme.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamSettings {
    /// the identifier of the flow that is sent
    pub flow: String,
    /// the first channel of the flow that is taken (from 0)
    pub first_channel: usize,
    pub channels: usize,
    pub coding: Coding,
    pub kilobits: u32,
    /// ISO (International Organization for Standardization) 639: three letters
    pub language: String,
    pub gain_decibels: f64,
}

/// The settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub address: Option<SocketAddrV4>,
    pub interface: Ipv4Addr,
    pub time_to_live: u8,
    pub real_time_protocol: bool,
    pub forward_error_correction: bool,
    pub columns: u8,
    pub rows: u8,
    /// 0: chosen from the streams
    pub bits_per_second: u64,
    /// from the sample in the console to its presentation time
    pub delay_milliseconds: u64,
    pub program_number: u16,
    pub name: String,
    pub streams: Vec<StreamSettings>,
    /// where the outside video encoder sends its transport stream
    pub video_input: Option<SocketAddrV4>,
    /// added to the video times, to set the picture against the sound
    pub video_offset_milliseconds: i64,
    /// the splice cues of the outside encoder are passed on with their picture
    pub pass_cues: bool,
    /// the programme announces splice cues from its start, and takes requests to insert one. It sends none by itself.
    pub insert_cues: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { enabled: false, address: None, interface: Ipv4Addr::UNSPECIFIED, time_to_live: 16, real_time_protocol: true, forward_error_correction: false, columns: 5, rows: 5, bits_per_second: 0, delay_milliseconds: 500, program_number: 1, name: "WBS".into(), streams: Vec::new(), video_input: None, video_offset_milliseconds: 0, pass_cues: true, insert_cues: false }
    }
}

/// Reads "address:port"; an empty text is none.
fn address(value: &Value, what: &str) -> Result<Option<SocketAddrV4>, String> {
    let error = || format!("{what}: \"address:port\"");
    let text = value.as_str().ok_or_else(error)?.trim();
    if text.is_empty() {
        return Ok(None);
    }
    text.parse::<SocketAddrV4>().ok().filter(|address| address.port() > 0).map(Some).ok_or_else(error)
}

fn one_stream(value: &Value) -> Result<StreamSettings, String> {
    let flow = value["flow"].as_str().filter(|flow| !flow.is_empty()).ok_or("streams: each one needs a \"flow\"")?.to_string();
    let coding = Coding::from_name(value["coding"].as_str().unwrap_or("mp2")).ok_or("coding: mp2, aac, ac3 or 302m")?;
    let channels = value["channels"].as_u64().unwrap_or(2) as usize;
    let allowed: &[usize] = match coding {
        Coding::Uncompressed => &[2, 4, 6, 8],
        Coding::MpegLayerTwo => &[1, 2],
        _ => &[1, 2, 6],
    };
    if !allowed.contains(&channels) {
        return Err(format!("{}: channels {allowed:?}", coding.name()));
    }
    let kilobits = value["kilobits"].as_u64().unwrap_or(if coding == Coding::Uncompressed { 0 } else { 192 }) as u32;
    if coding != Coding::Uncompressed && !coding.kilobits().contains(&kilobits) {
        return Err(format!("{}: kilobits {:?}", coding.name(), coding.kilobits()));
    }
    let language = value["language"].as_str().unwrap_or("und").to_ascii_lowercase();
    if language.len() != 3 || !language.bytes().all(|letter| letter.is_ascii_lowercase()) {
        return Err("language: three letters (ISO 639)".into());
    }
    let first_channel = value["first_channel"].as_u64().unwrap_or(0).min(1023) as usize;
    let gain_decibels = value["gain_decibels"].as_f64().unwrap_or(0.0).clamp(-60.0, 20.0);
    Ok(StreamSettings { flow, first_channel, channels, coding, kilobits, language, gain_decibels })
}

impl Settings {
    /// Applies the keys of one POST; an error changes nothing.
    pub fn apply(&mut self, body: &Map<String, Value>) -> Result<(), String> {
        let mut next = self.clone();
        let get = |name: &str| body.get(name).filter(|value| !value.is_null());
        let flag = |value: &Value, what: &str| value.as_bool().or_else(|| value.as_f64().map(|number| number != 0.0)).ok_or_else(|| format!("{what}: true or false"));
        let whole = |value: &Value, what: &str, lowest: i64, highest: i64| value.as_f64().map(|number| (number as i64).clamp(lowest, highest)).ok_or_else(|| format!("{what}: {lowest} … {highest}"));
        if let Some(value) = get("address") {
            next.address = address(value, "address")?;
        }
        if let Some(value) = get("video_input") {
            next.video_input = address(value, "video_input")?;
        }
        if let Some(value) = get("interface") {
            let text = value.as_str().ok_or("interface: an address")?.trim();
            next.interface = if text.is_empty() { Ipv4Addr::UNSPECIFIED } else { text.parse().map_err(|_| "interface: an address")? };
        }
        if let Some(value) = get("time_to_live") {
            next.time_to_live = whole(value, "time_to_live", 1, 255)? as u8;
        }
        if let Some(value) = get("real_time_protocol") {
            next.real_time_protocol = flag(value, "real_time_protocol")?;
        }
        if let Some(value) = get("forward_error_correction") {
            next.forward_error_correction = flag(value, "forward_error_correction")?;
        }
        if let Some(value) = get("pass_cues") {
            next.pass_cues = flag(value, "pass_cues")?;
        }
        if let Some(value) = get("insert_cues") {
            next.insert_cues = flag(value, "insert_cues")?;
        }
        if let Some(value) = get("columns") {
            next.columns = whole(value, "columns", 1, 20)? as u8;
        }
        if let Some(value) = get("rows") {
            next.rows = whole(value, "rows", 4, 20)? as u8;
        }
        if let Some(value) = get("bits_per_second") {
            next.bits_per_second = whole(value, "bits_per_second", 0, 200_000_000)? as u64;
        }
        if let Some(value) = get("delay_milliseconds") {
            next.delay_milliseconds = whole(value, "delay_milliseconds", 200, 5000)? as u64;
        }
        if let Some(value) = get("program_number") {
            next.program_number = whole(value, "program_number", 1, 65535)? as u16;
        }
        if let Some(value) = get("video_offset_milliseconds") {
            next.video_offset_milliseconds = whole(value, "video_offset_milliseconds", -2000, 2000)?;
        }
        if let Some(value) = get("name") {
            next.name = value.as_str().ok_or("name: text")?.chars().filter(|letter| !letter.is_control()).take(64).collect();
        }
        if let Some(value) = get("streams") {
            let list = value.as_array().ok_or("streams: a list")?;
            if list.len() > MOST_STREAMS {
                return Err(format!("streams: {MOST_STREAMS} at most"));
            }
            next.streams = list.iter().map(one_stream).collect::<Result<_, _>>()?;
        }
        if let Some(value) = get("enabled") {
            next.enabled = flag(value, "enabled")?;
        }
        if next.enabled && (next.address.is_none() || next.streams.is_empty()) {
            return Err("give \"address\" and \"streams\" first".into());
        }
        if next.forward_error_correction && !next.real_time_protocol {
            return Err("forward_error_correction needs real_time_protocol".into());
        }
        if next.forward_error_correction && u16::from(next.columns) * u16::from(next.rows) > 100 {
            return Err("forward_error_correction: columns × rows is 100 at most".into());
        }
        *self = next;
        Ok(())
    }

    /// The constant rate that is used: the one given, or one with room for the streams, the packet headers, the
    /// tables and (with video input) a picture of 8 megabits a second.
    pub fn rate(&self) -> u64 {
        if self.bits_per_second > 0 {
            return self.bits_per_second;
        }
        let audio: u64 = self
            .streams
            .iter()
            .map(|stream| match stream.coding {
                // 24 bits and 4 flag bits for each sample
                Coding::Uncompressed => stream.channels as u64 * 48_000 * 28,
                _ => u64::from(stream.kilobits) * 1000,
            })
            .sum();
        let video = if self.video_input.is_some() { 10_000_000 } else { 0 };
        audio * 3 / 2 + video + 500_000
    }

    /// The settings as GET gives them and the settings file keeps them.
    pub fn json(&self) -> Value {
        let text = |address: Option<SocketAddrV4>| address.map(|address| address.to_string()).unwrap_or_default();
        json!({
            "enabled": self.enabled, "address": text(self.address),
            "interface": if self.interface.is_unspecified() { String::new() } else { self.interface.to_string() },
            "time_to_live": self.time_to_live, "real_time_protocol": self.real_time_protocol,
            "forward_error_correction": self.forward_error_correction, "columns": self.columns, "rows": self.rows,
            "bits_per_second": self.bits_per_second, "delay_milliseconds": self.delay_milliseconds,
            "program_number": self.program_number, "name": self.name,
            "video_input": text(self.video_input), "video_offset_milliseconds": self.video_offset_milliseconds,
            "pass_cues": self.pass_cues, "insert_cues": self.insert_cues,
            "streams": self.streams.iter().map(|stream| json!({
                "flow": stream.flow, "first_channel": stream.first_channel, "channels": stream.channels,
                "coding": stream.coding.name(), "kilobits": stream.kilobits, "language": stream.language,
                "gain_decibels": stream.gain_decibels,
            })).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn there_is_no_default_and_a_wrong_value_changes_nothing() {
        let mut settings = Settings::default();
        assert!(settings.apply(&body(json!({"enabled": true}))).is_err());
        assert!(settings.apply(&body(json!({"address": "239.1.1.1:5000", "streams": [{"flow": "a", "coding": "aac", "kilobits": 7}]}))).is_err());
        assert_eq!(settings, Settings::default());
        assert!(!settings.insert_cues, "a cue of our own needs a person to turn this on");
        settings.apply(&body(json!({"address": "239.1.1.1:5000", "enabled": true, "pass_cues": false, "insert_cues": true, "streams": [{"flow": "a", "coding": "302m", "channels": 4, "language": "FRA"}]}))).unwrap();
        assert_eq!((settings.streams[0].language.as_str(), settings.rate()), ("fra", 4 * 48_000 * 28 * 3 / 2 + 500_000));
        let mut kept = Settings::default();
        kept.apply(&body(settings.json())).unwrap();
        assert_eq!(kept, settings);
    }
}
