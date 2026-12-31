// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Sounds of known tempo and key, and sounds that have neither. They are made here: no recording is used.

use std::f64::consts::TAU;
use std::path::{Path, PathBuf};

/// A folder that goes away at the end of its test.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new(name: &str) -> Folder {
        let folder = std::env::temp_dir().join(format!("wbs-music-analysis-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        Folder(folder)
    }

    /// Writes a WAVE file with one channel of 16 bits.
    pub fn wave(&self, name: &str, sample_rate: u32, sound: &[f32]) -> PathBuf {
        let path = self.0.join(name);
        write_wave(&path, sample_rate, sound);
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_wave(path: &Path, sample_rate: u32, sound: &[f32]) {
    let audio: Vec<u8> = sound.iter().flat_map(|sample| ((sample * 32_000.0) as i16).to_le_bytes()).collect();
    let mut bytes = [&b"RIFF"[..], &(36 + audio.len() as u32).to_le_bytes(), b"WAVE", b"fmt ", &16u32.to_le_bytes(), &[1, 0, 1, 0]].concat();
    bytes.extend([sample_rate.to_le_bytes(), (sample_rate * 2).to_le_bytes(), [2, 0, 16, 0], *b"data", (audio.len() as u32).to_le_bytes()].concat());
    bytes.extend(audio);
    std::fs::write(path, bytes).unwrap();
}

/// Random numbers that are the same at each run.
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Random {
        Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    /// Gives a number from 0 to 1.
    pub fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn between(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.next()
    }
}

/// The chords of a bar each: semitones above the first note of the key.
const MAJOR_CHORDS: [[[usize; 3]; 4]; 3] = [[[0, 4, 7], [5, 9, 12], [7, 11, 14], [0, 4, 7]], [[0, 4, 7], [7, 11, 14], [9, 12, 16], [5, 9, 12]], [[2, 5, 9], [7, 11, 14], [0, 4, 7], [0, 4, 7]]];
const MINOR_CHORDS: [[[usize; 3]; 4]; 3] = [[[0, 3, 7], [5, 8, 12], [7, 11, 14], [0, 3, 7]], [[0, 3, 7], [8, 12, 15], [5, 8, 12], [7, 11, 14]], [[0, 3, 7], [5, 8, 12], [0, 3, 7], [7, 10, 14]]];
const MAJOR_STEPS: [usize; 7] = [0, 2, 4, 5, 7, 9, 11];
const MINOR_STEPS: [usize; 7] = [0, 2, 3, 5, 7, 8, 10];

/// A band: chords, a bass, a tune in the scale, a kick on each beat and a high hat between them.
pub struct Song {
    pub beats_per_minute: f64,
    /// 0 is C.
    pub tonic: usize,
    pub is_minor: bool,
    /// Which chords: 0, 1 or 2.
    pub chords: usize,
    /// The A above middle C, in hertz.
    pub tuning: f64,
    pub has_drums: bool,
    pub noise: f64,
    pub seed: u64,
}

impl Default for Song {
    fn default() -> Song {
        Song { beats_per_minute: 120.0, tonic: 0, is_minor: false, chords: 0, tuning: 440.0, has_drums: true, noise: 0.0, seed: 1 }
    }
}

/// One note with its overtones, as a plucked string has them.
fn note(frequency: f64, seconds: f64, fall: f64) -> f64 {
    (1..=5).map(|overtone| (TAU * frequency * f64::from(overtone) * seconds).sin() / f64::from(overtone).powf(1.3)).sum::<f64>() * (-seconds / fall).exp()
}

impl Song {
    pub fn play(&self, sample_rate: u32, seconds: f64) -> Vec<f32> {
        let mut random = Random::new(self.seed);
        let beat = 60.0 / self.beats_per_minute;
        let (chords, scale) = if self.is_minor { (&MINOR_CHORDS[self.chords], &MINOR_STEPS) } else { (&MAJOR_CHORDS[self.chords], &MAJOR_STEPS) };
        let frequency = |semitones: usize| self.tuning * ((semitones as f64 - 9.0) / 12.0).exp2();
        let tune: Vec<usize> = (0..(seconds / beat) as usize * 2 + 2).map(|_| scale[(random.next() * 7.0) as usize]).collect();
        (0..(seconds * f64::from(sample_rate)) as usize)
            .map(|sample| {
                let time = sample as f64 / f64::from(sample_rate);
                let (beats, in_beat) = ((time / beat) as usize, time % beat);
                let chord = chords[beats / 4 % 4];
                let in_half = time % (beat / 2.0);
                let mut sound: f64 = chord.iter().map(|semitones| 0.09 * note(frequency(self.tonic + semitones), in_beat, 0.4)).sum();
                sound += 0.15 * note(frequency(self.tonic + chord[0]) / 4.0, in_beat, 0.3);
                sound += 0.08 * note(frequency(self.tonic + tune[(time / beat * 2.0) as usize]) * 2.0, in_half, 0.2);
                if self.has_drums {
                    sound += 0.5 * (-in_beat / 0.04).exp() * (TAU * 55.0 * in_beat).sin();
                    let after = (time + beat / 2.0) % beat;
                    sound += 0.1 * (-after / 0.01).exp() * random.between(-1.0, 1.0);
                }
                (sound + self.noise * random.between(-1.0, 1.0)) as f32
            })
            .collect()
    }
}

/// White noise.
pub fn noise(seed: u64, sample_rate: u32, seconds: f64) -> Vec<f32> {
    let mut random = Random::new(seed);
    (0..(seconds * f64::from(sample_rate)) as usize).map(|_| random.between(-0.3, 0.3) as f32).collect()
}

/// Syllables of different lengths and pitches with gaps between them, as speech has: no beat and no key.
pub fn speech_like(seed: u64, sample_rate: u32, seconds: f64) -> Vec<f32> {
    let (mut random, mut sound) = (Random::new(seed), Vec::new());
    let count = (seconds * f64::from(sample_rate)) as usize;
    let voice = random.between(90.0, 220.0);
    let mut phase = 0.0;
    while sound.len() < count {
        let (length, gap) = (random.between(0.08, 0.35), if random.next() < 0.2 { random.between(0.2, 0.9) } else { random.between(0.01, 0.12) });
        let (first, last, breath) = (voice * random.between(0.8, 1.3), voice * random.between(0.8, 1.3), random.between(0.0, 0.3));
        let samples = (length * f64::from(sample_rate)) as usize;
        for sample in 0..samples {
            let share = sample as f64 / samples as f64;
            phase += (first + (last - first) * share) / f64::from(sample_rate);
            let voiced: f64 = (1..=12).map(|overtone| (TAU * phase * f64::from(overtone)).sin() / f64::from(overtone)).sum();
            sound.push(((std::f64::consts::PI * share).sin() * (0.2 * voiced + breath * random.between(-1.0, 1.0))) as f32);
        }
        sound.extend(vec![0.0; (gap * f64::from(sample_rate)) as usize]);
    }
    sound.truncate(count);
    sound
}

/// Notes of the twelve-note scale in any order: notes, but no key.
pub fn any_notes(seed: u64, sample_rate: u32, seconds: f64) -> Vec<f32> {
    let mut random = Random::new(seed);
    let mut sound = Vec::new();
    while sound.len() < (seconds * f64::from(sample_rate)) as usize {
        let frequency = 220.0 * ((random.next() * 24.0).floor() / 12.0).exp2();
        sound.extend((0..sample_rate / 4).map(|sample| (0.3 * note(frequency, f64::from(sample) / f64::from(sample_rate), 0.3)) as f32));
    }
    sound
}
