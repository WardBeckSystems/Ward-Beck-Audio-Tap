// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Reads one file from its start to its end and makes its profile.

use crate::channel::Channel;
use crate::decibels;
use crate::layout::Layout;
use crate::loudness::{Loudness, GRAINS_PER_SECOND};
use crate::pair::Pair;
use crate::report::{rounded, ChannelProfile, FileFacts, Profile, Reading, Tool};
use crate::silence::Silence;
use crate::target::{judge, Target};
use crate::wave::{Format, WaveReader};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::SystemTime;
use wbs_fault_detectors::Settings;

pub(crate) const NO_AUDIO: &str = "the file has no audio";
const NOT_STEREO: &str = "the file is not declared as stereo";
const NO_LAYOUT: &str = "nobody declared the layout of the channels";
const NO_EXPECTATION: &str = "nobody said how many frames to expect, and samples alone cannot prove that some are missing";
const NO_BLOCK_SIZES: &str = "no block size was given";

/// How to measure. Every default is a setting of the live detectors, or a value of a standard.
#[derive(Clone, Debug)]
pub struct Options {
    /// The layout, when the caller knows it. None: what the file says; mono and stereo by the number of channels.
    pub layout: Option<Layout>,
    /// The delivery target to judge against. None: no judgement.
    pub target: Option<Target>,
    /// A peak under this is silence, decibels under full scale.
    pub silence_threshold_decibels: f64,
    /// The shortest silence in the list, seconds.
    pub shortest_silence_seconds: f64,
    /// This many full-scale samples in a row are clipped.
    pub clip_samples: u64,
    /// The block sizes, in frames, to search for repeats and gaps. Why: only the machine that recorded knows its size.
    pub block_sizes: Vec<usize>,
    /// The number of frames that the recorder expected, when the caller knows it.
    pub expected_frames: Option<u64>,
}

impl Default for Options {
    fn default() -> Options {
        let live = Settings::default();
        Options {
            layout: None,
            target: None,
            silence_threshold_decibels: live.threshold_decibels,
            shortest_silence_seconds: 1.0,
            clip_samples: live.clip_samples as u64,
            block_sizes: vec![256, 480, 512, 960, 1024, 1920],
            expected_frames: None,
        }
    }
}

/// Joins the counts of two channels: their sum, or the larger.
type Join = fn(u64, u64) -> u64;

/// Everything that is measured at once.
struct Meters {
    channels: Vec<Channel>,
    /// The weights of the programme, or why there is no programme.
    weights: Result<Vec<f64>, String>,
    programme: Loudness,
    pair: Option<Pair>,
    silence: Silence,
    threshold: f64,
    frame_count: u64,
}

impl Meters {
    fn new(format: &Format, layout: Option<Layout>, options: &Options) -> Meters {
        let threshold = 10f64.powf(options.silence_threshold_decibels / 20.0);
        let rate = f64::from(format.rate);
        Meters {
            channels: (0..format.channel_count).map(|index| Channel::new(index, format.rate, options)).collect(),
            weights: layout.map_or_else(|| Err(NO_LAYOUT.to_string()), |layout| layout.weights(format.channel_count)),
            programme: Loudness::default(),
            pair: layout.filter(|layout| layout.is_stereo() && format.channel_count == 2).map(|_| Pair::new(threshold)),
            silence: Silence::new((options.shortest_silence_seconds * rate).ceil() as u64),
            threshold,
            frame_count: 0,
        }
    }

    /// Takes the next grain, one list of samples for each channel.
    fn grain(&mut self, samples: &mut [Vec<f64>], frame_count: usize, is_full: bool) {
        let (mut peak, mut mean_square) = (0.0f64, 0.0);
        for (index, (channel, samples)) in self.channels.iter_mut().zip(samples.iter_mut()).enumerate() {
            let grain = channel.grain(samples, self.threshold, is_full);
            peak = peak.max(grain.peak);
            mean_square += self.weights.as_ref().map_or(0.0, |weights| weights[index]) * grain.mean_square;
        }
        if is_full {
            self.programme.grain(mean_square);
        }
        if let (Some(pair), [left, right]) = (&mut self.pair, &*samples) {
            pair.grain(left, right);
        }
        self.silence.grain(frame_count as u64, peak < self.threshold);
        self.frame_count += frame_count as u64;
    }

    /// Gives the loudness readings, or why there is no programme.
    fn loudness_readings(&self) -> [(&'static str, Reading); 4] {
        let reading = |measured: Reading| match &self.weights {
            Ok(_) => measured,
            Err(reason) => Reading::not_measured(reason),
        };
        [
            ("integrated_loudness", reading(self.programme.integrated())),
            ("loudness_range", reading(self.programme.range())),
            ("maximum_momentary", reading(self.programme.maximum_momentary())),
            ("maximum_short_term", reading(self.programme.maximum_short_term())),
        ]
    }

    fn silence_readings(&self, rate: u32) -> [(&'static str, Reading); 4] {
        let seconds = |frame_count: u64| if self.frame_count > 0 { Reading::measured(frame_count as f64 / f64::from(rate), "seconds") } else { Reading::not_measured(NO_AUDIO) };
        let silence = &self.silence;
        [("leading_silence", seconds(silence.leading)), ("trailing_silence", seconds(silence.trailing)), ("longest_silence", seconds(silence.longest)), ("total_silence", seconds(silence.total))]
    }

    fn block_readings(&self, options: &Options) -> [(&'static str, Reading); 3] {
        let count = |of: fn(&Channel) -> u64| match (self.frame_count, options.block_sizes.is_empty()) {
            (0, _) => Reading::not_measured(NO_AUDIO),
            (_, true) => Reading::not_measured(NO_BLOCK_SIZES),
            _ => Reading::measured(self.channels.iter().map(of).sum::<u64>() as f64, "count"),
        };
        let missing = options.expected_frames.map_or_else(|| Reading::not_measured(NO_EXPECTATION), |expected| Reading::measured(expected.saturating_sub(self.frame_count) as f64, "frames"));
        [("repeated_blocks", count(|channel| channel.blocks.repeated_count)), ("zero_gaps", count(|channel| channel.blocks.zero_gap_count)), ("missing_frames", missing)]
    }

    fn phase_readings(&self) -> [(&'static str, Reading); 3] {
        let [whole, lowest, share] = self.pair.as_ref().map_or_else(|| [(); 3].map(|()| Reading::not_measured(NOT_STEREO)), Pair::readings);
        [("phase_correlation", whole), ("lowest_phase_correlation", lowest), ("share_out_of_phase", share)]
    }

    /// Gives all the readings of the whole file, by name.
    fn readings(&self, channels: &[ChannelProfile], rate: u32, options: &Options) -> BTreeMap<String, Reading> {
        let largest = |of: fn(&ChannelProfile) -> &Reading, unit| largest_level(channels.iter().map(of), unit);
        let count = |of: fn(&ChannelProfile) -> u64, total: Join| {
            if self.frame_count > 0 { Reading::measured(channels.iter().map(of).fold(0, total) as f64, "count") } else { Reading::not_measured(NO_AUDIO) }
        };
        let offset = channels.iter().filter_map(|channel| channel.dc_offset.value()).map(f64::abs).reduce(f64::max);
        let presence = channels.iter().filter_map(|channel| channel.presence.value()).reduce(f64::min);
        let or_no_audio = |value: Option<f64>, unit| value.map_or_else(|| Reading::not_measured(NO_AUDIO), |value| Reading::measured(value, unit));
        let peaks = [
            ("sample_peak", largest(|channel| &channel.sample_peak, "dBFS")),
            ("true_peak", largest(|channel| &channel.true_peak, "dBTP")),
            ("clipped_runs", count(|channel| channel.clipped_runs, |sum, runs| sum + runs)),
            ("longest_clipped_run", count(|channel| channel.longest_clipped_run, u64::max)),
            ("invalid_samples", count(|channel| channel.invalid_samples, |sum, samples| sum + samples)),
            ("dc_offset", or_no_audio(offset, "full scale")),
            ("lowest_presence", or_no_audio(presence, "share")),
        ];
        let others = self.loudness_readings().into_iter().chain(self.silence_readings(rate)).chain(self.block_readings(options)).chain(self.phase_readings());
        peaks.into_iter().chain(others).map(|(name, reading)| (name.to_string(), reading)).collect()
    }
}

/// Gives the largest of some levels.
fn largest_level<'reading>(readings: impl Iterator<Item = &'reading Reading>, unit: &str) -> Reading {
    readings.filter_map(Reading::value).reduce(f64::max).map_or_else(|| Reading::not_measured(NO_AUDIO), |value| Reading::level(value, unit))
}

/// Gives the size and the time of the last change of a file. Why: a file that changes while it is read is not finished.
fn stamp(path: &Path) -> Result<(u64, Option<SystemTime>), String> {
    let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?;
    if metadata.is_file() { Ok((metadata.len(), metadata.modified().ok())) } else { Err("not a file".into()) }
}

/// Reads all the audio in grains of 10 milliseconds, and tells the meters. It asks `may_go_on` after each second of audio.
/// Gives false when that said no.
fn run(wave: &mut WaveReader, meters: &mut Meters, may_go_on: &mut dyn FnMut() -> bool) -> Result<bool, String> {
    let mut samples = vec![Vec::new(); wave.format.channel_count];
    let (rate, mut grain_index) = (u64::from(wave.format.rate), 0u64);
    // A grain ends at the nearest frame, so that a rate that 100 does not divide keeps the time.
    let frame_at = |grain_index: u64| (grain_index * rate + GRAINS_PER_SECOND as u64 / 2) / GRAINS_PER_SECOND as u64;
    loop {
        let wanted = (frame_at(grain_index + 1) - frame_at(grain_index)) as usize;
        let frame_count = wave.read(wanted, &mut samples)?;
        if frame_count > 0 {
            meters.grain(&mut samples, frame_count, frame_count == wanted);
        }
        if frame_count < wanted {
            return Ok(true);
        }
        grain_index += 1;
        if grain_index % GRAINS_PER_SECOND as u64 == 0 && !may_go_on() {
            return Ok(false);
        }
    }
}

/// Measures the finished recording at `path`. It opens the file for reading only.
///
/// Do not call it on an audio thread or on a thread that answers requests: a file of one hour takes many seconds.
/// `ProfileQueue` has a thread for it. An error: there is no profile, because the file is no WAVE file that this can
/// read, or it changed while it was read. A damaged file that can be read gives a profile that says so.
pub fn profile_file(path: &Path, options: &Options) -> Result<Profile, String> {
    profile_file_unless_stopped(path, options, &mut || true)?.ok_or_else(|| "stopped".into())
}

/// Measures as `profile_file` does. After each second of audio it asks `may_go_on`, which can also wait. None: that said no.
pub fn profile_file_unless_stopped(path: &Path, options: &Options, may_go_on: &mut dyn FnMut() -> bool) -> Result<Option<Profile>, String> {
    let fail = |error: String| format!("{}: {error}", path.display());
    if options.block_sizes.contains(&0) {
        return Err("a block size of 0".into());
    }
    let before = stamp(path).map_err(fail)?;
    let mut wave = WaveReader::open(path).map_err(fail)?;
    let format = wave.format;
    let (layout, layout_from) = Layout::of(options.layout, format.speaker_mask, format.channel_count);
    let mut meters = Meters::new(&format, layout, options);
    if !run(&mut wave, &mut meters, may_go_on).map_err(fail)? {
        return Ok(None);
    }
    if stamp(path).map_err(fail)? != before {
        return Err(fail("the file changed while it was read: it is not finished".into()));
    }
    meters.silence.finish();
    let channels: Vec<ChannelProfile> = meters.channels.iter_mut().map(Channel::finish).collect();
    let measures = meters.readings(&channels, format.rate, options);
    let mut damage = std::mem::take(&mut wave.damage);
    let invalid: u64 = channels.iter().map(|channel| channel.invalid_samples).sum();
    if invalid > 0 {
        damage.push(format!("{invalid} samples are no number or infinite"));
    }
    let judgement = options.target.as_ref().map(|target| judge(target, &measures, &damage));
    Ok(Some(Profile {
        tool: Tool { name: crate::TOOL_NAME.into(), version: crate::TOOL_VERSION.into(), engine: crate::ENGINE_VERSION },
        standards: crate::STANDARDS.map(String::from).to_vec(),
        file: FileFacts {
            container: wave.container.clone(),
            sample_format: format.sample_format.name().into(),
            sample_rate: format.rate,
            channel_count: format.channel_count,
            frame_count: meters.frame_count,
            seconds: rounded(meters.frame_count as f64 / f64::from(format.rate)),
            layout,
            layout_from: layout_from.into(),
        },
        audio_sha256: wave.checksum(),
        settings: serde_json::json!({
            "silence_threshold_dbfs": options.silence_threshold_decibels,
            "shortest_silence_seconds": options.shortest_silence_seconds,
            "clip_level_dbfs": rounded(decibels(f64::from(wbs_fault_detectors::FULL_SCALE))),
            "clip_samples": options.clip_samples,
            "block_sizes": options.block_sizes,
            "expected_frames": options.expected_frames,
        }),
        damage,
        measures,
        silences: std::mem::take(&mut meters.silence.stretches),
        clipped: meters.channels.iter_mut().flat_map(|channel| std::mem::take(&mut channel.clipped)).collect(),
        repeated_blocks: meters.channels.iter_mut().flat_map(|channel| std::mem::take(&mut channel.blocks.repeated)).collect(),
        zero_gaps: meters.channels.iter_mut().flat_map(|channel| std::mem::take(&mut channel.blocks.zero_gaps)).collect(),
        channels,
        judgement,
    }))
}
