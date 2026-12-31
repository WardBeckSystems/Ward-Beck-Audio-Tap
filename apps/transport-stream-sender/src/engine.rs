// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The work of the output, with no socket and no flow: samples of each stream go in on the media clock; the
//! multiplexer gets coded units with their presentation times.
//!
//! Timing: sample 0 of every stream is the same moment of the console. A unit that starts at sample n is presented at
//! n samples plus the delay, so the streams stay together (lip-sync) and the stream clock is the console clock. The
//! priming of a coder is taken out of its times.

use wbs_scte35::TIME_MASK;
use wbs_transport_stream::{loudness::Meters, signed_ticks, AccessUnit, Cue, Multiplexer, Program, ProgramSetup, Setup, StreamSetup, UncompressedAudio};

use crate::cues::{CuePass, Timing};
use crate::encode::{frame_samples, priming, Encoder};
use crate::settings::{Coding, Settings};

/// The sample rate of every flow.
pub const RATE: u64 = 48_000;
/// Packet identifiers: the programme map, the clock, the video, and the first audio stream.
pub const MAP_PACKET_IDENTIFIER: u16 = 0x1000;
pub const CLOCK_PACKET_IDENTIFIER: u16 = 0x100;
pub const VIDEO_PACKET_IDENTIFIER: u16 = 0x200;
pub const FIRST_AUDIO_PACKET_IDENTIFIER: u16 = 0x101;

/// 90 kilohertz ticks of a sample count.
pub fn ticks(samples: u64) -> u64 {
    (samples as u128 * 90_000 / RATE as u128) as u64
}

enum Coder {
    Uncompressed(UncompressedAudio, Vec<f32>),
    Child(Encoder),
    /// the coder did not start
    None,
}

/// One stream: its coder, its meters and its place in time.
pub struct Stream {
    pub packet_identifier: u16,
    coder: Coder,
    pub meters: Meters,
    /// samples of each channel taken in
    pub samples: u64,
    /// coded frames pushed
    units: u64,
    gain: f32,
    channels: usize,
    coding: Coding,
    pub error: String,
}

/// The video of the outside encoder: what is added to its times to give the times of this stream. Why 33 bits: the
/// clock of the encoder returns to zero about every 26.5 hours, and the difference then stays the same.
#[derive(Default)]
struct Video {
    shift: Option<u64>,
}

pub struct Engine {
    pub multiplexer: Multiplexer,
    pub streams: Vec<Stream>,
    delay: u64,
    video: Video,
    video_offset: i64,
    /// the splice cues, passed on and inserted
    pub cues: CuePass,
    pass_cues: bool,
    /// units that the multiplexer did not take
    pub refused_units: u64,
}

impl Engine {
    pub fn new(settings: &Settings) -> Result<Self, String> {
        let streams: Vec<StreamSetup> = settings
            .streams
            .iter()
            .enumerate()
            .map(|(number, stream)| StreamSetup { packet_identifier: FIRST_AUDIO_PACKET_IDENTIFIER + number as u16, coding: stream.coding.in_stream(), language: Some(stream.language.clone()) })
            .collect();
        let setup = Setup {
            transport_stream_identifier: 1,
            bits_per_second: settings.rate(),
            programs: vec![ProgramSetup { number: settings.program_number, map_packet_identifier: MAP_PACKET_IDENTIFIER, clock_packet_identifier: CLOCK_PACKET_IDENTIFIER, streams }],
        };
        let mut multiplexer = Multiplexer::new(&setup)?;
        if settings.video_input.is_some() {
            multiplexer.add_video(settings.program_number, VIDEO_PACKET_IDENTIFIER, 0x1b)?;
        }
        let mut cues = CuePass::new(settings.program_number);
        if settings.insert_cues {
            cues.announce(&mut multiplexer)?;
        }
        let streams = settings
            .streams
            .iter()
            .zip(&setup.programs[0].streams)
            .map(|(stream, setup)| {
                let mut error = String::new();
                let coder = match stream.coding {
                    Coding::Uncompressed => UncompressedAudio::new(stream.channels).map_or(Coder::None, |packer| Coder::Uncompressed(packer, Vec::new())),
                    coding => Encoder::start(coding, stream.channels, stream.kilobits).map_or_else(
                        |message| {
                            error = message;
                            Coder::None
                        },
                        Coder::Child,
                    ),
                };
                Stream { packet_identifier: setup.packet_identifier, coder, meters: Meters::new(stream.channels), samples: 0, units: 0, gain: 10f64.powf(stream.gain_decibels / 20.0) as f32, channels: stream.channels, coding: stream.coding, error }
            })
            .collect();
        Ok(Self { multiplexer, streams, delay: settings.delay_milliseconds * 90, video: Video::default(), video_offset: settings.video_offset_milliseconds * 90, cues, pass_cues: settings.pass_cues, refused_units: 0 })
    }

    /// Takes the next samples of one stream, one vector for each of its channels, all of one length.
    pub fn feed(&mut self, number: usize, planar: &[Vec<f32>]) {
        let Some(stream) = self.streams.get_mut(number) else { return };
        let length = planar.first().map_or(0, Vec::len);
        if length == 0 {
            return;
        }
        let planar: Vec<Vec<f32>> = (0..stream.channels).map(|channel| (0..length).map(|frame| planar.get(channel).and_then(|samples| samples.get(frame)).copied().unwrap_or(0.0) * stream.gain).collect()).collect();
        stream.meters.push(&planar);
        stream.samples += length as u64;
        let interleaved: Vec<f32> = (0..length).flat_map(|frame| planar.iter().map(move |channel| channel[frame])).collect();
        match &mut stream.coder {
            Coder::Child(encoder) => {
                if !encoder.push(&interleaved) {
                    stream.error = "the coder does not keep up".into();
                }
            }
            Coder::Uncompressed(packer, held) => {
                held.extend(interleaved);
                let size = frame_samples(Coding::Uncompressed) as usize * stream.channels;
                while held.len() >= size {
                    let rest = held.split_off(size);
                    let time = ticks(stream.units * frame_samples(Coding::Uncompressed)) + self.delay;
                    let unit = packer.pack(held);
                    if unit.is_none_or(|unit| self.multiplexer.push(stream.packet_identifier, time, &unit).is_err()) {
                        self.refused_units += 1;
                    }
                    *held = rest;
                    stream.units += 1;
                }
            }
            Coder::None => {}
        }
    }

    /// Takes the frames that the coders have ready.
    pub fn collect(&mut self) {
        for stream in &mut self.streams {
            let Coder::Child(encoder) = &stream.coder else { continue };
            while let Ok(frame) = encoder.output.try_recv() {
                let start = stream.units * frame_samples(stream.coding);
                stream.units += 1;
                // the first frames can start before time 0: they are priming only
                let time = (ticks(start) + self.delay).saturating_sub(ticks(priming(stream.coding)));
                if self.multiplexer.push(stream.packet_identifier, time, &frame).is_err() {
                    self.refused_units += 1;
                }
            }
        }
    }

    /// Takes one picture of the outside encoder. Its own times are moved onto the stream clock: the first one is
    /// presented after the delay, and a jump of more than 2 seconds ties it again.
    pub fn video(&mut self, unit: &AccessUnit) {
        let Some(presentation) = unit.presentation_timestamp else { return };
        let decoding = unit.decoding_timestamp.unwrap_or(presentation);
        let wanted = self.multiplexer.clock() + self.delay;
        let early = |own: u64, shift: u64| signed_ticks(wanted, own.wrapping_add(shift));
        let shift = self.video.shift.filter(|shift| early(decoding, *shift).abs() <= 180_000).unwrap_or(wanted.wrapping_sub(decoding) & TIME_MASK);
        self.video.shift = Some(shift);
        let time = |own: u64| (wanted as i64 + early(own, shift) + self.video_offset).max(0) as u64;
        if self.multiplexer.push_video(VIDEO_PACKET_IDENTIFIER, time(presentation), time(decoding), &unit.data).is_err() {
            self.refused_units += 1;
        }
        self.cues.release(self.timing(), true, &mut self.multiplexer);
    }

    /// What a picture of the outside encoder gets at this moment, the offset too.
    fn timing(&self) -> Timing {
        Timing {
            shift: self.video.shift.map(|shift| shift.wrapping_add_signed(self.video_offset) & TIME_MASK),
            wanted: (self.multiplexer.clock() + self.delay).saturating_add_signed(self.video_offset),
        }
    }

    /// Takes the splice cues that came from the outside encoder since the last call. `programs`: what its tables announce.
    pub fn pass_cues(&mut self, cues: Vec<Cue>, programs: &[Program]) {
        if !self.pass_cues {
            return;
        }
        self.cues.follow(programs, &mut self.multiplexer);
        for cue in cues {
            self.cues.take(cue, programs, self.timing(), &mut self.multiplexer);
        }
        self.cues.release(self.timing(), false, &mut self.multiplexer);
    }

    /// Sends one splice cue that somebody asked for.
    pub fn insert_cue(&mut self, request: &crate::insertion::Insertion) -> Result<serde_json::Value, String> {
        self.cues.insert(request, self.delay, &mut self.multiplexer)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wbs_transport_stream::{Demultiplexer, Monitor};

    use super::*;

    #[test]
    fn uncompressed_streams_come_back_with_the_delay_and_pass_the_monitor() {
        let mut settings = Settings::default();
        let body = json!({"address": "127.0.0.1:5000", "enabled": true, "delay_milliseconds": 400,
            "streams": [{"flow": "a", "coding": "302m", "language": "eng"}, {"flow": "b", "coding": "302m", "language": "fra"}]});
        settings.apply(body.as_object().unwrap()).unwrap();
        let mut engine = Engine::new(&settings).unwrap();
        let mut demultiplexer = Demultiplexer::new();
        let mut monitor = Monitor::default();
        let mut units = Vec::new();
        let mut fed = 0u64;
        for step in 0..200u64 {
            // 10 milliseconds of samples, then the packets of that time
            for number in 0..2 {
                engine.feed(number, &[vec![0.25; 480], vec![-0.25; 480]]);
            }
            fed += 480;
            while engine.multiplexer.clock() < ticks(fed) {
                let packet = engine.multiplexer.packet();
                units.extend(demultiplexer.push(&packet));
                monitor.observe(&packet, &demultiplexer.programs(), step as f64 * 0.01);
            }
            monitor.check(&demultiplexer.programs(), step as f64 * 0.01);
        }
        assert_eq!(engine.refused_units, 0);
        assert_eq!((engine.multiplexer.counters().late_units, engine.multiplexer.counters().dropped_units), (0, 0));
        let counters = monitor.counters();
        assert_eq!((counters.program_association_errors, counters.program_map_errors, counters.packet_identifier_errors, counters.clock_errors, counters.presentation_time_errors), (0, 0, 0, 0, 0), "{counters:?}");
        assert_eq!(demultiplexer.counters().continuity_errors, 0);
        for identifier in [FIRST_AUDIO_PACKET_IDENTIFIER, FIRST_AUDIO_PACKET_IDENTIFIER + 1] {
            let first = units.iter().find(|unit| unit.packet_identifier == identifier).unwrap();
            assert_eq!(first.presentation_timestamp, Some(400 * 90));
        }
        let languages: Vec<_> = demultiplexer.programs()[0].streams.iter().filter_map(|stream| stream.language.clone()).collect();
        assert_eq!(languages, ["eng", "fra"]);
    }

    /// Lip-sync: a burst that starts at one sample in every stream comes out of each decoder at the same presentation
    /// time, whatever the coder.
    #[test]
    #[ignore = "needs FFmpeg"]
    fn every_coder_presents_the_same_moment_together() {
        let mut settings = Settings::default();
        let body = json!({"address": "127.0.0.1:5000", "enabled": true, "delay_milliseconds": 500, "streams": [
            {"flow": "a", "coding": "mp2"}, {"flow": "a", "coding": "aac"}, {"flow": "a", "coding": "ac3"}, {"flow": "a", "coding": "302m"}]});
        settings.apply(body.as_object().unwrap()).unwrap();
        let mut engine = Engine::new(&settings).unwrap();
        let mut demultiplexer = Demultiplexer::new();
        let mut units = Vec::new();
        const BURST: u64 = 48_000;
        for step in 0..300u64 {
            let samples: Vec<f32> = (step * 480..step * 480 + 480).map(|number| if (BURST..BURST + 24_000).contains(&number) { 0.5 * (number as f32 * 0.13).sin() } else { 0.0 }).collect();
            for number in 0..4 {
                engine.feed(number, &[samples.clone(), samples.clone()]);
            }
            std::thread::sleep(std::time::Duration::from_millis(3));
            engine.collect();
            while engine.multiplexer.clock() < ticks((step + 1) * 480) {
                units.extend(demultiplexer.push(&engine.multiplexer.packet()));
            }
        }
        assert_eq!(engine.refused_units, 0);
        let wanted = ticks(BURST) + 500 * 90;
        for (number, format) in [(0u16, "mp3"), (1, "aac"), (2, "ac3")] {
            let own: Vec<&AccessUnit> = units.iter().filter(|unit| unit.packet_identifier == FIRST_AUDIO_PACKET_IDENTIFIER + number).collect();
            let file = std::env::temp_dir().join(format!("wbs-lip-sync-{}-{number}", std::process::id()));
            std::fs::write(&file, own.iter().flat_map(|unit| unit.data.clone()).collect::<Vec<u8>>()).unwrap();
            let decoded = std::process::Command::new("ffmpeg").args(["-hide_banner", "-loglevel", "error", "-f", format, "-i"]).arg(&file).args(["-ac", "1", "-f", "f32le", "-"]).output().unwrap().stdout;
            let _ = std::fs::remove_file(&file);
            let onset = decoded.chunks_exact(4).position(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]).abs() > 0.1).unwrap() as u64;
            let presented = own[0].presentation_timestamp.unwrap() + ticks(onset);
            // 2 milliseconds
            assert!(presented.abs_diff(wanted) < 180, "{format}: {presented} for {wanted}, first unit {:?}, onset {onset}", own[0].presentation_timestamp);
        }
    }
}
