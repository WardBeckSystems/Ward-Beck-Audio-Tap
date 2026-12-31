// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Files made by formula, for the tests.
#![allow(dead_code)] // each test file uses a part of it

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use wbs_audio_profile::{profile_file, Options, Profile, Reading};

pub const TURN: f64 = std::f64::consts::TAU;

/// A folder that goes away with the test.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Folder {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!("wbs-audio-profile-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How the test files write their samples.
#[derive(Clone, Copy, PartialEq)]
pub enum Written {
    Integer16,
    Integer24,
    Float32,
}

fn chunk(name: &[u8; 4], content: &[u8]) -> Vec<u8> {
    let mut bytes = name.to_vec();
    bytes.extend((content.len() as u32).to_le_bytes());
    bytes.extend(content);
    bytes.resize(bytes.len() + content.len() % 2, 0);
    bytes
}

/// The audio of `channels` as bytes.
pub fn audio_bytes(channels: &[Vec<f64>], written: Written) -> Vec<u8> {
    let mut bytes = Vec::new();
    for frame in 0..channels[0].len() {
        for channel in channels {
            let sample = channel[frame];
            match written {
                Written::Integer16 => bytes.extend(((sample * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16).to_le_bytes()),
                Written::Integer24 => bytes.extend(&((sample * 8_388_608.0).round().clamp(-8_388_608.0, 8_388_607.0) as i32).to_le_bytes()[..3]),
                Written::Float32 => bytes.extend((sample as f32).to_le_bytes()),
            }
        }
    }
    bytes
}

/// The bytes of a WAVE file. With `speaker_mask` it has the extensible format chunk.
pub fn wave_bytes(channels: &[Vec<f64>], rate: u32, written: Written, speaker_mask: Option<u32>) -> Vec<u8> {
    let (code, bits) = match written {
        Written::Integer16 => (1u16, 16u16),
        Written::Integer24 => (1, 24),
        Written::Float32 => (3, 32),
    };
    let frame_size = channels.len() as u16 * bits / 8;
    let mut format = Vec::new();
    format.extend(if speaker_mask.is_some() { 0xFFFEu16 } else { code }.to_le_bytes());
    format.extend((channels.len() as u16).to_le_bytes());
    format.extend(rate.to_le_bytes());
    format.extend((rate * u32::from(frame_size)).to_le_bytes());
    format.extend(frame_size.to_le_bytes());
    format.extend(bits.to_le_bytes());
    if let Some(mask) = speaker_mask {
        format.extend(22u16.to_le_bytes());
        format.extend(bits.to_le_bytes());
        format.extend(mask.to_le_bytes());
        format.extend(code.to_le_bytes());
        format.extend(b"\x00\x00\x00\x00\x10\x00\x80\x00\x00\xAA\x00\x38\x9B\x71");
    }
    let mut content = b"WAVE".to_vec();
    // A chunk of an odd length that the reader must step over.
    content.extend(chunk(b"iXML", b"<BWFXML/>"));
    content.extend(chunk(b"fmt ", &format));
    content.extend(chunk(b"data", &audio_bytes(channels, written)));
    chunk(b"RIFF", &content)
}

/// Measures `channels`, written as float samples in a file.
pub fn profile_of(channels: &[Vec<f64>], rate: u32, speaker_mask: Option<u32>, options: &Options) -> Profile {
    profile_of_bytes(&wave_bytes(channels, rate, Written::Float32, speaker_mask), options).unwrap()
}

pub fn profile_of_bytes(bytes: &[u8], options: &Options) -> Result<Profile, String> {
    let folder = Folder::new();
    let path = folder.0.join("take.wav");
    std::fs::write(&path, bytes).unwrap();
    profile_file(&path, options)
}

pub fn write(folder: &Folder, name: &str, bytes: &[u8]) -> PathBuf {
    let path = folder.0.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

pub fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

/// The value of measure `name`. It must have been measured.
pub fn value(profile: &Profile, name: &str) -> f64 {
    let reading = profile.measure(name).unwrap_or_else(|| panic!("{name}"));
    reading.value().unwrap_or_else(|| panic!("{name}: {reading:?}"))
}

pub fn not_measured(profile: &Profile, name: &str) -> bool {
    matches!(profile.measure(name), Some(Reading::NotMeasured { reason }) if !reason.is_empty())
}

/// A 1 kilohertz sine in parts of (seconds, level in decibels under full scale); minus infinity: silence.
pub fn tones(rate: u32, parts: &[(f64, f64)]) -> Vec<f64> {
    let mut samples = Vec::new();
    let mut end = 0.0;
    for (seconds, level) in parts {
        end += seconds;
        let amplitude = 10f64.powf(level / 20.0);
        while (samples.len() as f64) < (end * f64::from(rate)).round() {
            samples.push(amplitude * (TURN * 1_000.0 * samples.len() as f64 / f64::from(rate)).sin());
        }
    }
    samples
}

/// Noise from -1 to 1 that is the same in each run.
pub fn noise(sample_count: usize, seed: u64) -> impl Iterator<Item = f64> {
    let mut state = seed | 1;
    (0..sample_count).map(move |_| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    })
}

/// Something like a programme: noise with a dull spectrum, whose level moves, with a hard peak now and then.
pub fn programme(rate: u32, seconds: usize, seed: u64) -> Vec<f64> {
    let mut low = 0.0;
    noise(rate as usize * seconds, seed)
        .enumerate()
        .map(|(index, sample)| {
            let time = index as f64 / f64::from(rate);
            low += 0.2 * (sample - low);
            let level = 10f64.powf((-26.0 + 12.0 * (TURN * time / 17.0).sin() + 5.0 * (TURN * time / 2.3).sin()) / 20.0);
            (low * level * 2.0 + if index % 70_001 == 0 { 0.4 } else { 0.0 }).clamp(-1.0, 1.0)
        })
        .collect()
}
