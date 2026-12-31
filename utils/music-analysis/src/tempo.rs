// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tempo of a whole recording: the detector of the live tempo listens to it, and its readings vote.
//!
//! One reading is about the last 5 seconds and can be wrong. A recording with a tempo has the same one again and again;
//! one without gives another number each time, or none.

use crate::detector::{Detector, Reading};

/// Two readings within this share of each other are the same tempo.
const SAME: f64 = 0.03;
/// The fewest readings, one each second.
const FEWEST_READINGS: usize = 5;
/// How clearly the sound repeats when there is no doubt (`Reading::confidence`).
const CLEAR: f64 = 0.45;
/// Below this confidence the tempo is unknown.
const LEAST_CONFIDENCE: f64 = 0.5;

/// A tempo that was heard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tempo {
    pub beats_per_minute: f64,
    /// From 0 to 1: the share of the readings that agree, less when the beat is not clear.
    pub confidence: f64,
}

/// Listens to a sound and finds its tempo.
pub struct TempoListener {
    detector: Detector,
    samples_in_second: usize,
    readings: Vec<Reading>,
}

impl TempoListener {
    pub fn new(sample_rate: u32) -> TempoListener {
        TempoListener { detector: Detector::new(sample_rate), samples_in_second: 0, readings: Vec::new() }
    }

    /// Adds samples of one channel.
    pub fn push(&mut self, mut mono: &[f32]) {
        let second = self.detector.sample_rate() as usize;
        while !mono.is_empty() {
            let (now, later) = mono.split_at(mono.len().min(second - self.samples_in_second));
            self.detector.push(now);
            self.samples_in_second += now.len();
            if self.samples_in_second == second {
                self.samples_in_second = 0;
                self.readings.extend(self.detector.reading());
            }
            mono = later;
        }
    }

    /// Gives the tempo, or the reason why it is not known.
    pub fn finish(self) -> Result<Tempo, String> {
        let readings = &self.readings;
        if readings.len() < FEWEST_READINGS {
            return Err("too short or too quiet to hear a tempo".into());
        }
        let near = |tempo: f64| readings.iter().filter(move |reading| (reading.bpm / tempo - 1.0).abs() < SAME);
        let weight = |tempo: f64| near(tempo).map(|reading| reading.confidence).sum::<f64>();
        let most_common = readings.iter().map(|reading| reading.bpm).max_by(|one, other| weight(*one).total_cmp(&weight(*other))).unwrap_or_default();
        let (sum, count) = (weight(most_common), near(most_common).count());
        if sum <= 0.0 {
            return Err("nothing repeats".into());
        }
        let beats_per_minute = near(most_common).map(|reading| reading.bpm * reading.confidence).sum::<f64>() / sum;
        let agreement = count as f64 / readings.len() as f64;
        let confidence = agreement * (sum / count as f64 / CLEAR).min(1.0);
        if confidence < LEAST_CONFIDENCE {
            return Err(format!("no steady beat: {beats_per_minute:.0} beats per minute has a confidence of {confidence:.2}"));
        }
        Ok(Tempo { beats_per_minute, confidence })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_sounds::{noise, speech_like, Song};

    fn tempo_of(sample_rate: u32, sound: &[f32]) -> Result<Tempo, String> {
        let mut listener = TempoListener::new(sample_rate);
        sound.chunks(1_000).for_each(|block| listener.push(block));
        listener.finish()
    }

    /// Checks known tempos, at two sample rates, with and without noise. Half or double the tempo counts as right: the sound
    /// alone does not say which one is meant.
    #[test]
    fn known_tempos_are_found() {
        for (number, beats_per_minute) in [72.0, 84.0, 90.0, 101.5, 110.0, 120.0, 128.0, 133.3, 140.0, 160.0, 174.0].into_iter().enumerate() {
            let song = Song { beats_per_minute, tonic: number % 12, noise: if number % 2 == 0 { 0.0 } else { 0.05 }, ..Song::default() };
            let sample_rate = if number % 3 == 0 { 44_100 } else { 48_000 };
            let tempo = tempo_of(sample_rate, &song.play(sample_rate, 20.0)).unwrap_or_else(|reason| panic!("{beats_per_minute}: {reason}"));
            let ratio = tempo.beats_per_minute / beats_per_minute;
            assert!([0.5, 1.0, 2.0].iter().any(|octave| (ratio / octave - 1.0).abs() < 0.01), "{beats_per_minute} read as {tempo:?}");
        }
    }

    #[test]
    fn what_has_no_beat_has_no_tempo() {
        for seed in 1..=8 {
            for seconds in [9.0, 15.0, 40.0] {
                assert!(tempo_of(48_000, &noise(seed, 48_000, seconds)).is_err(), "noise {seed}, {seconds} s");
                assert!(tempo_of(48_000, &speech_like(seed, 48_000, seconds)).is_err(), "speech {seed}, {seconds} s");
            }
        }
        assert!(tempo_of(48_000, &vec![0.0; 480_000]).is_err());
        assert!(tempo_of(48_000, &Song::default().play(48_000, 5.0)).is_err(), "5 seconds are too few");
        assert!(tempo_of(48_000, &[]).is_err());
    }
}
