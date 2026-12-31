// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One channel: its peaks, clipped runs, DC (direct current) offset, presence and K-weighted level.

use crate::blocks::{keep_first, BlockSearch};
use crate::decibels;
use crate::loudness::Loudness;
use crate::measure::Options;
use crate::report::{ChannelProfile, Event, Reading};
use wbs_fault_detectors::loudness::Weighting;
use wbs_fault_detectors::true_peak::TruePeak;
use wbs_fault_detectors::FULL_SCALE;

/// The measures of one channel.
pub(crate) struct Channel {
    index: usize,
    frame_count: u64,
    weighting: Weighting,
    interpolator: TruePeak,
    alone: Loudness,
    sample_peak: f64,
    true_peak: f32,
    sum: f64,
    clip_samples: u64,
    clipped_run: u64,
    longest_clipped_run: u64,
    clipped_runs: u64,
    present_frames: u64,
    invalid_samples: u64,
    pub clipped: Vec<Event>,
    pub blocks: BlockSearch,
}

/// What the whole file needs from one grain of one channel.
pub(crate) struct Grain {
    pub peak: f64,
    /// The K-weighted mean square.
    pub mean_square: f64,
}

impl Channel {
    pub fn new(index: usize, rate: u32, options: &Options) -> Channel {
        Channel {
            index,
            frame_count: 0,
            weighting: Weighting::new(f64::from(rate)),
            interpolator: TruePeak::default(),
            alone: Loudness::default(),
            sample_peak: 0.0,
            true_peak: 0.0,
            sum: 0.0,
            clip_samples: options.clip_samples.max(1),
            clipped_run: 0,
            longest_clipped_run: 0,
            clipped_runs: 0,
            present_frames: 0,
            invalid_samples: 0,
            clipped: Vec::new(),
            blocks: BlockSearch::new(index, &options.block_sizes, rate),
        }
    }

    /// Takes the next grain. `is_full`: false for the rest at the end of a file, which is in no loudness window.
    /// Samples that are no number become zero.
    pub fn grain(&mut self, samples: &mut [f64], threshold: f64, is_full: bool) -> Grain {
        for sample in samples.iter_mut().filter(|sample| !sample.is_finite()) {
            *sample = 0.0;
            self.invalid_samples += 1;
        }
        let peak = samples.iter().fold(0.0f64, |peak, sample| peak.max(sample.abs()));
        self.sample_peak = self.sample_peak.max(peak);
        self.sum += samples.iter().sum::<f64>();
        self.true_peak = samples.iter().fold(self.true_peak, |largest, sample| largest.max(self.interpolator.step(*sample as f32)));
        if peak >= f64::from(FULL_SCALE) || self.clipped_run > 0 {
            self.clipping(samples);
        }
        if peak >= threshold {
            self.present_frames += samples.len() as u64;
        }
        self.blocks.take(samples);
        self.frame_count += samples.len() as u64;
        let square_sum: f64 = samples.iter().map(|sample| self.weighting.step(*sample)).map(|weighted| weighted * weighted).sum();
        let mean_square = square_sum / samples.len() as f64;
        if is_full {
            self.alone.grain(mean_square);
        }
        Grain { peak, mean_square }
    }

    /// Follows the runs of full-scale samples.
    fn clipping(&mut self, samples: &[f64]) {
        for (sample_index, sample) in samples.iter().enumerate() {
            if sample.abs() >= f64::from(FULL_SCALE) {
                self.clipped_run += 1;
            } else if self.clipped_run > 0 {
                self.end_clipped_run(self.frame_count + sample_index as u64);
            }
        }
    }

    /// Counts the run that ended before frame `end`, if it is long enough.
    fn end_clipped_run(&mut self, end: u64) {
        let run = std::mem::take(&mut self.clipped_run);
        if run >= self.clip_samples {
            self.clipped_runs += 1;
            self.longest_clipped_run = self.longest_clipped_run.max(run);
            keep_first(&mut self.clipped, Event { channel: self.index, start_frame: end - run, frame_count: run });
        }
    }

    /// Gives the result, after the last grain.
    pub fn finish(&mut self) -> ChannelProfile {
        self.end_clipped_run(self.frame_count);
        let frames = self.frame_count as f64;
        let when_there_is_audio = |reading: Reading| if self.frame_count > 0 { reading } else { Reading::not_measured(crate::measure::NO_AUDIO) };
        ChannelProfile {
            channel: self.index,
            sample_peak: when_there_is_audio(Reading::level(decibels(self.sample_peak), "dBFS")),
            true_peak: when_there_is_audio(Reading::level(decibels(f64::from(self.true_peak)), "dBTP")),
            dc_offset: when_there_is_audio(Reading::measured(self.sum / frames, "full scale")),
            presence: when_there_is_audio(Reading::measured(self.present_frames as f64 / frames, "share")),
            integrated_loudness: self.alone.integrated(),
            clipped_runs: self.clipped_runs,
            longest_clipped_run: self.longest_clipped_run,
            invalid_samples: self.invalid_samples,
        }
    }
}
