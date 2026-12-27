// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The decisions of the changeover, with no flow, no thread and no host: the fault conditions of one source, which
//! source is on air, and the gain of each source sample by sample.
//!
//! Why a separate file: the tests drive it with generated signals alone; worker.rs gives it the flows.

use wbs_fault_detectors::{Detector, Hold, Probe, Settings};

/// The number of failure conditions.
pub const CONDITIONS: usize = 10;
/// The first conditions are of the audio; the others are of the pictures (picture.rs).
pub const AUDIO_CONDITIONS: usize = 6;
/// The chunk in which frozen samples and low level are timed, seconds (the same as the shared detectors).
const CHUNK_SECONDS: f64 = 0.01;
/// The ramp of a CUT, seconds. Why: a switch between two samples clicks; 5 milliseconds is heard as a cut and does not.
pub const CUT_SECONDS: f64 = 0.005;
/// The severity of a source with no flow picked: worse than every condition, so it is never taken.
pub const NO_SOURCE: u8 = CONDITIONS as u8 + 1;

/// One failure condition. The order here is the default priority, highest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Condition {
    Lost,
    Silence,
    Frozen,
    LowLevel,
    Clipping,
    Phase,
    VideoLost,
    Black,
    VideoFrozen,
    AncillaryLost,
}

impl Condition {
    pub const ALL: [Condition; CONDITIONS] = [
        Condition::Lost, Condition::Silence, Condition::Frozen, Condition::LowLevel, Condition::Clipping, Condition::Phase,
        Condition::VideoLost, Condition::Black, Condition::VideoFrozen, Condition::AncillaryLost,
    ];

    /// The word of the API (Application Programming Interface) and the tally path.
    pub fn word(self) -> &'static str {
        match self {
            Condition::Lost => "lost",
            Condition::Silence => "silence",
            Condition::Frozen => "frozen",
            Condition::LowLevel => "low_level",
            Condition::Clipping => "clipping",
            Condition::Phase => "phase",
            Condition::VideoLost => "video_lost",
            Condition::Black => "black",
            Condition::VideoFrozen => "video_frozen",
            Condition::AncillaryLost => "ancillary_lost",
        }
    }

    pub fn from_word(word: &str) -> Option<Condition> {
        Condition::ALL.into_iter().find(|condition| condition.word() == word)
    }

    /// The range of the threshold, when the condition has one: (lowest, highest, unit).
    pub fn threshold_range(self) -> Option<(f64, f64, &'static str)> {
        match self {
            Condition::Silence => Some((-90.0, -20.0, "dBFS")),
            Condition::LowLevel => Some((-60.0, -6.0, "dBFS")),
            Condition::Clipping => Some((-12.0, 0.0, "dBTP")),
            Condition::Phase => Some((-1.0, 0.0, "")),
            // mean luma, per cent of the legal range
            Condition::Black => Some((1.0, 20.0, "%")),
            Condition::Lost | Condition::Frozen | Condition::VideoLost | Condition::VideoFrozen | Condition::AncillaryLost => None,
        }
    }
}

/// The setting of one condition.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rule {
    pub on: bool,
    /// the time the fault must last before it counts
    pub hold_seconds: f64,
    /// a level in dBFS (decibels relative to full scale), a true peak or a correlation, by condition
    pub threshold: f64,
}

/// The settings of the detection, one rule for each condition (in the order of `Condition::ALL`).
#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    pub each: [Rule; CONDITIONS],
    /// the conditions, highest priority first
    pub priority: [Condition; CONDITIONS],
    /// the good time after which a condition is no longer true
    pub clear_seconds: f64,
}

impl Default for Rules {
    fn default() -> Rules {
        let rule = |on, hold_seconds, threshold| Rule { on, hold_seconds, threshold };
        Rules {
            // LOW LEVEL is off at the start: a quiet programme is not a fault until the operator says so.
            // ANCILLARY LOST is off at the start: an ancillary data flow may rightly be quiet.
            each: [
                rule(true, 0.5, 0.0), rule(true, 3.0, -60.0), rule(true, 1.0, 0.0), rule(false, 10.0, -40.0), rule(true, 1.0, -1.0), rule(true, 2.0, -0.8),
                rule(true, 0.5, 0.0), rule(true, 2.0, 3.0), rule(true, 5.0, 0.0), rule(false, 2.0, 0.0),
            ],
            priority: Condition::ALL,
            clear_seconds: 1.0,
        }
    }
}

impl Rules {
    pub fn rule(&self, condition: Condition) -> Rule {
        self.each[condition as usize]
    }

    /// The settings of the shared silence, clipping and phase detectors (wbs-fault-detectors).
    fn probe_settings(&self) -> Settings {
        let (silence, clipping, phase) = (self.rule(Condition::Silence), self.rule(Condition::Clipping), self.rule(Condition::Phase));
        Settings {
            threshold_decibels: silence.threshold,
            hold_seconds: silence.hold_seconds,
            return_seconds: self.clear_seconds,
            clip_on: clipping.on,
            clip_ceiling_decibels: clipping.threshold,
            clip_hold_seconds: clipping.hold_seconds,
            clip_return_seconds: self.clear_seconds,
            phase_on: phase.on,
            phase_correlation: phase.threshold,
            phase_hold_seconds: phase.hold_seconds,
            phase_return_seconds: self.clear_seconds,
            dead_channel_on: false,
            short_term_on: false,
            integrated_on: false,
            ..Settings::default()
        }
    }

    /// The severity of a source with these true conditions: 0 healthy, more is worse (the highest priority counts).
    pub fn severity(&self, faults: &[bool; CONDITIONS]) -> u8 {
        self.priority.iter().position(|&condition| faults[condition as usize]).map_or(0, |position| (CONDITIONS - position) as u8)
    }
}

/// The detectors of one source. Both sources have one, and both run all the time.
#[derive(Clone, Debug, Default)]
pub struct Monitor {
    probe: Probe,
    low_level: Detector,
    lost: Hold,
    frozen: Hold,
    /// the last sample of each channel, to see a held value
    last: Vec<f32>,
}

impl Monitor {
    /// Takes new planar samples of the source at `rate` hertz.
    pub fn feed(&mut self, rules: &Rules, planar: &[Vec<f32>], rate: f64) {
        let frame_count = planar.iter().map(Vec::len).min().unwrap_or(0);
        if frame_count == 0 {
            return;
        }
        self.probe.feed(&rules.probe_settings(), planar, rate);
        self.lost.step(false, frame_count as f64 / rate, rules.rule(Condition::Lost).hold_seconds, rules.clear_seconds);
        self.last.resize(planar.len(), 0.0);
        let low = rules.rule(Condition::LowLevel);
        let low_settings = Settings { threshold_decibels: low.threshold, hold_seconds: low.hold_seconds, return_seconds: rules.clear_seconds, ..Settings::default() };
        let chunk = ((rate * CHUNK_SECONDS) as usize).max(1);
        for start in (0..frame_count).step_by(chunk) {
            let end = (start + chunk).min(frame_count);
            let seconds = (end - start) as f64 / rate;
            let (mut held, mut sounding, mut peak) = (true, false, 0f32);
            for (samples, last) in planar.iter().zip(&mut self.last) {
                for &sample in &samples[start..end] {
                    held &= sample == *last;
                    sounding |= sample != 0.0;
                    peak = peak.max(sample.abs());
                    *last = sample;
                }
            }
            // All zero is silence, not a frozen stream.
            self.frozen.step(held && sounding, seconds, rules.rule(Condition::Frozen).hold_seconds, rules.clear_seconds);
            self.low_level.step(&low_settings, peak, seconds);
        }
    }

    /// Takes `seconds` with no sample: the stream is lost (no flow, or its writer stopped).
    pub fn idle(&mut self, rules: &Rules, seconds: f64) {
        self.probe.idle(&rules.probe_settings(), seconds);
        self.lost.step(true, seconds, rules.rule(Condition::Lost).hold_seconds, rules.clear_seconds);
        self.frozen.step(false, seconds, rules.rule(Condition::Frozen).hold_seconds, rules.clear_seconds);
        let low = rules.rule(Condition::LowLevel);
        let low_settings = Settings { threshold_decibels: low.threshold, hold_seconds: low.hold_seconds, return_seconds: rules.clear_seconds, ..Settings::default() };
        self.low_level.step(&low_settings, 0.0, seconds);
    }

    /// The conditions that are true now (a condition switched off is never true).
    pub fn faults(&self, rules: &Rules) -> [bool; CONDITIONS] {
        let alarms = self.probe.alarms();
        let raw: [bool; AUDIO_CONDITIONS] = [self.lost.alarm, alarms.dead_air, self.frozen.alarm, self.low_level.alarm, !alarms.clipped_channels.is_empty(), !alarms.inverted_pairs.is_empty()];
        // the picture conditions are never true here: picture.rs judges them
        std::array::from_fn(|index| raw.get(index).copied().unwrap_or(false) && rules.each[index].on)
    }
}

/// The two sources.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Primary,
    Secondary,
}

impl Side {
    pub const BOTH: [Side; 2] = [Side::Primary, Side::Secondary];
    pub fn word(self) -> &'static str {
        match self {
            Side::Primary => "primary",
            Side::Secondary => "secondary",
        }
    }
    pub fn from_word(word: &str) -> Option<Side> {
        Side::BOTH.into_iter().find(|side| side.word() == word)
    }
}

/// What happens after a changeover to SECONDARY, once PRIMARY is good again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReturnMode {
    /// back to PRIMARY by itself after it was healthy for the return hold
    Automatic,
    /// stay until the operator takes PRIMARY; a failure of SECONDARY still takes the better PRIMARY
    #[default]
    Manual,
    /// one way: after the changeover nothing is taken by itself
    None,
}

impl ReturnMode {
    pub const WORDS: [&'static str; 3] = ["automatic", "manual", "none"];
    pub fn word(self) -> &'static str {
        Self::WORDS[self as usize]
    }
    pub fn from_word(word: &str) -> Option<ReturnMode> {
        [ReturnMode::Automatic, ReturnMode::Manual, ReturnMode::None].into_iter().find(|mode| mode.word() == word)
    }
}

/// Which source is on air.
#[derive(Clone, Debug, Default)]
pub struct Selector {
    pub active: Side,
    /// true: the failure conditions take sources; false: only the operator does
    pub automatic: bool,
    /// the time PRIMARY has been healthy without a break
    primary_healthy_seconds: f64,
    /// true while on SECONDARY with PRIMARY healthy for the return hold
    pub return_ready: bool,
}

impl Selector {
    /// Takes the severity of both sources after `seconds`. Gives the source to take, when there is one.
    pub fn step(&mut self, severity: [u8; 2], seconds: f64, return_mode: ReturnMode, return_hold_seconds: f64) -> Option<Side> {
        let [primary, secondary] = severity;
        self.primary_healthy_seconds = if primary == 0 { self.primary_healthy_seconds + seconds } else { 0.0 };
        self.return_ready = self.active == Side::Secondary && primary == 0 && self.primary_healthy_seconds >= return_hold_seconds - 1e-9;
        if !self.automatic {
            return None;
        }
        let take = match self.active {
            Side::Primary => (primary > secondary).then_some(Side::Secondary),
            Side::Secondary if return_mode == ReturnMode::None => None,
            Side::Secondary => (secondary > primary || (return_mode == ReturnMode::Automatic && self.return_ready)).then_some(Side::Primary),
        };
        if let Some(side) = take {
            self.active = side;
            self.return_ready = false;
        }
        take
    }
}

/// How the audio goes from one source to the other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Transition {
    Cut,
    /// the old source out, then the new source in
    Fade,
    #[default]
    CrossFade,
}

impl Transition {
    pub const WORDS: [&'static str; 3] = ["cut", "fade", "crossfade"];
    pub fn word(self) -> &'static str {
        Self::WORDS[self as usize]
    }
    pub fn from_word(word: &str) -> Option<Transition> {
        [Transition::Cut, Transition::Fade, Transition::CrossFade].into_iter().find(|transition| transition.word() == word)
    }
}

/// The gain of each source, moved sample by sample, so no change clicks (a change in the middle of a fade too).
#[derive(Clone, Copy, Debug)]
pub struct Gains {
    level: [f32; 2],
}

impl Gains {
    /// `side` on air at full gain.
    pub fn new(side: Side) -> Gains {
        let mut level = [0.0; 2];
        level[side as usize] = 1.0;
        Gains { level }
    }

    /// Gives [PRIMARY gain, SECONDARY gain] of the next sample, on the way to `side`. `ramp_samples` is the length of
    /// the whole transition. The two are linear: the sources are most often the same programme.
    pub fn next(&mut self, side: Side, transition: Transition, ramp_samples: f32) -> [f32; 2] {
        let (incoming, outgoing) = (side as usize, 1 - side as usize);
        let step = 1.0 / ramp_samples.max(1.0);
        match transition {
            Transition::Cut | Transition::CrossFade => {
                self.level[incoming] = (self.level[incoming] + step).min(1.0);
                self.level[outgoing] = (self.level[outgoing] - step).max(0.0);
            }
            Transition::Fade if self.level[outgoing] > 0.0 => self.level[outgoing] = (self.level[outgoing] - 2.0 * step).max(0.0),
            Transition::Fade => self.level[incoming] = (self.level[incoming] + 2.0 * step).min(1.0),
        }
        self.level
    }

    /// Mixes `frame_count` frames of the two sources into `width` channels. A mono source feeds every channel.
    pub fn mix(&mut self, sources: &[Vec<Vec<f64>>; 2], width: usize, frame_count: usize, side: Side, transition: Transition, ramp_samples: f32) -> Vec<Vec<f64>> {
        let mut out = vec![vec![0.0; frame_count]; width];
        for frame in 0..frame_count {
            let gains = self.next(side, transition, ramp_samples);
            for (source, gain) in sources.iter().zip(gains) {
                if gain == 0.0 || source.is_empty() {
                    continue;
                }
                for (channel, output) in out.iter_mut().enumerate() {
                    let from = if source.len() == 1 { Some(&source[0]) } else { source.get(channel) };
                    output[frame] += f64::from(gain) * from.and_then(|samples| samples.get(frame)).copied().unwrap_or(0.0);
                }
            }
        }
        out
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
