// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The work of the receiver, with no socket: datagrams and the time go in; decoded audio on the media clock comes out.
//!
//! Order of work: the receive buffer (two paths, repairs) → the monitor and the demultiplexer → for each audio stream
//! a decoder (or the ST 302 unpacker) → a queue on the media clock, written when its time has come.
//!
//! Timing: the first presentation time of the programme is tied to the clock at its arrival; each stream starts at its
//! own first presentation time from there, plus the offset, and runs on sample by sample. So streams that were together
//! in the stream stay together. A break in the presentation times starts the stream's decoder again.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use wbs_transport_stream::{unpack_uncompressed, AccessUnit, AudioCoding, Demultiplexer, Monitor, Receiver};

use crate::cues::CueHistory;
use crate::decode::{format_of, Decoder};
use crate::loudness::Meters;
use crate::settings::Settings;

/// The sample rate of every flow.
pub const RATE: u64 = 48_000;
/// The most streams decoded at once. Why: each coded one is a process.
pub const MOST_STREAMS: usize = 32;
/// A step of the presentation time larger than this is a break, 90 kilohertz ticks (half a second).
const BREAK: u64 = 45_000;
/// The queue is tied to the clock again when it is this far behind or ahead, samples.
const FARTHEST_BEHIND: u64 = RATE;
const FARTHEST_AHEAD: u64 = 10 * RATE;
/// The most pieces of audio (10 milliseconds each) of one stream that wait for their time: 30 seconds.
///
/// Why: audio with no presentation times goes behind the last one, at the speed the sender chooses. It filled the memory.
const MOST_PIECES: usize = 3_000;
/// The shortest time between two starts of the decoder of one stream, in samples: one second.
///
/// Why: a decoder is a program, and it starts again at each break in the times. A stream whose times jump at each unit
/// started one for each of them. The units until the next start give no audio, and the break is counted as a slip.
const BETWEEN_STARTS: u64 = RATE;

/// Where the samples of one stream go.
pub trait Sink {
    /// Writes planar samples of the stream at the media-clock sample `position`.
    fn write(&mut self, packet_identifier: u16, language: Option<&str>, position: u64, planar: &[Vec<f32>]);
    /// The stream is gone.
    fn close(&mut self, packet_identifier: u16);
}

/// One audio stream that is being decoded.
pub struct Stream {
    pub coding: AudioCoding,
    pub language: Option<String>,
    decoder: Option<Decoder>,
    /// the media-clock sample at which the last decoder started
    decoder_started: Option<u64>,
    last_time: Option<u64>,
    /// the media-clock sample of the next queued sample; `None` until the first presentation time
    next_position: Option<u64>,
    queue: VecDeque<(u64, Vec<Vec<f32>>)>,
    pub channels: usize,
    pub meters: Meters,
    pub error: String,
    /// the breaks in the audio of this stream: the slips that count on its flow
    pub slips: u64,
    /// the decoded frames that were lost because they waited too long in a full queue
    pub lost_frames: u64,
}

/// The receiver's work.
pub struct Engine {
    pub settings: Settings,
    pub receiver: Receiver,
    pub demultiplexer: Demultiplexer,
    pub monitor: Monitor,
    pub streams: BTreeMap<u16, Stream>,
    /// the splice cues that came
    pub cues: CueHistory,
    /// (presentation time, media-clock sample) that are the same moment
    anchor: Option<(u64, u64)>,
    /// the times the clock had to be tied again, and the decoders had to start again
    pub slips: u64,
    /// when the last datagram came, seconds
    pub heard: f64,
}

/// The samples from `from` to `time` (90 kilohertz ticks of a 33-bit counter), either way.
fn samples_between(from: u64, time: u64) -> i64 {
    let difference = time.wrapping_sub(from) & 0x1_ffff_ffff;
    let signed = if difference > 0xffff_ffff { difference as i64 - 0x2_0000_0000 } else { difference as i64 };
    signed * 8 / 15
}

/// Splits interleaved samples into one list for each channel.
fn planar(channels: usize, samples: &[f32]) -> Vec<Vec<f32>> {
    (0..channels).map(|channel| samples.iter().skip(channel).step_by(channels).copied().collect()).collect()
}

impl Engine {
    pub fn new(settings: Settings) -> Self {
        let receiver = Receiver::new(settings.buffer_milliseconds as f64 / 1000.0);
        let mut demultiplexer = Demultiplexer::new();
        demultiplexer.collect_cues();
        Self { settings, receiver, demultiplexer, monitor: Monitor::default(), streams: BTreeMap::new(), cues: CueHistory::default(), anchor: None, slips: 0, heard: f64::MIN }
    }

    /// Is the stream coming in? It is not after half a second of nothing.
    pub fn online(&self, now: f64) -> bool {
        now - self.heard < 0.5
    }

    /// Takes a media datagram of path `path`.
    pub fn media(&mut self, path: usize, datagram: &[u8], now: f64) {
        self.heard = now;
        if self.settings.real_time_protocol {
            self.receiver.media(path, datagram, now);
        } else {
            self.receiver.bare(path, datagram, now);
        }
    }

    /// The packet identifiers that the settings ask for, out of what the tables announce.
    fn wanted(&self) -> BTreeMap<u16, (AudioCoding, Option<String>)> {
        self.demultiplexer
            .programs()
            .into_iter()
            .filter(|program| self.settings.program == 0 || program.number == self.settings.program)
            .flat_map(|program| program.streams)
            .filter(|stream| self.settings.chosen.as_ref().is_none_or(|chosen| chosen.contains(&stream.packet_identifier)))
            .filter_map(|stream| Some((stream.packet_identifier, (stream.audio?, stream.language))))
            .take(MOST_STREAMS)
            .collect()
    }

    /// One step at `now` (seconds, monotonic) and `media_now` (media-clock sample). Gives the datagrams that are now
    /// in order, for the video output.
    pub fn step(&mut self, now: f64, media_now: u64, sink: &mut dyn Sink) -> Vec<Vec<u8>> {
        let datagrams = self.receiver.take(now);
        for datagram in &datagrams {
            let units = self.demultiplexer.push(datagram);
            let programs = self.demultiplexer.programs();
            self.monitor.observe(datagram, &programs, now);
            if !units.is_empty() {
                self.follow_tables(sink);
            }
            for unit in units {
                self.unit(unit, media_now);
            }
            self.take_cues(now);
        }
        let programs = self.demultiplexer.programs();
        self.monitor.check(&programs, now);
        self.write_due(media_now, sink);
        datagrams
    }

    /// Lists the splice cues of the programme that the settings ask for.
    fn take_cues(&mut self, now: f64) {
        for cue in self.demultiplexer.take_cues() {
            if self.settings.program == 0 || cue.programs.contains(&self.settings.program) {
                self.cues.add("received", "", cue, now);
            }
        }
    }

    /// Starts and stops decoders as the tables and the settings say.
    fn follow_tables(&mut self, sink: &mut dyn Sink) {
        let wanted = self.wanted();
        let chosen: BTreeSet<u16> = wanted.keys().copied().collect();
        self.demultiplexer.choose(Some(chosen.clone()).filter(|_| self.settings.program != 0 || self.settings.chosen.is_some()));
        self.streams.retain(|packet_identifier, stream| {
            let keep = wanted.get(packet_identifier).is_some_and(|(coding, _)| *coding == stream.coding);
            if !keep {
                sink.close(*packet_identifier);
            }
            keep
        });
        for (packet_identifier, (coding, language)) in wanted {
            self.streams.entry(packet_identifier).or_insert_with(|| Stream { coding, language, decoder: None, decoder_started: None, last_time: None, next_position: None, queue: VecDeque::new(), channels: 0, meters: Meters::new(0), error: String::new(), slips: 0, lost_frames: 0 });
        }
    }

    /// Takes one access unit.
    fn unit(&mut self, unit: AccessUnit, media_now: u64) {
        let offset = self.settings.offset_milliseconds * RATE / 1000;
        let Some(stream) = self.streams.get_mut(&unit.packet_identifier) else { return };
        if let Some(time) = unit.presentation_timestamp {
            self.monitor.presentation(unit.packet_identifier, time);
            let broken = stream.last_time.is_some_and(|last| samples_between(last, time).unsigned_abs() > BREAK * 8 / 15);
            stream.last_time = Some(time);
            if broken {
                self.slips += 1;
                stream.slips += 1;
                stream.decoder = None;
                stream.next_position = None;
            }
            let (anchor_time, anchor_position) = *self.anchor.get_or_insert((time, media_now));
            let mut position = anchor_position as i64 + samples_between(anchor_time, time) + offset as i64;
            // a new time base, or a clock that ran away: tie them again
            if position + (FARTHEST_BEHIND as i64) < media_now as i64 || position > (media_now + FARTHEST_AHEAD) as i64 {
                self.slips += 1;
                stream.slips += 1;
                self.anchor = Some((time, media_now));
                position = (media_now + offset) as i64;
                stream.next_position = None;
            }
            // ST 302 carries each sample's time; a decoded stream starts at its first one and runs on
            // ST 302 also jumps when another stream tied the clock again
            if stream.coding == AudioCoding::Pcm302m && stream.next_position.is_some_and(|next| next.abs_diff(position.max(0) as u64) > BREAK * 8 / 15) {
                stream.slips += 1;
            }
            if stream.next_position.is_none() || stream.coding == AudioCoding::Pcm302m {
                stream.next_position = Some(position.max(0) as u64);
            }
        }
        if stream.next_position.is_none() {
            return;
        }
        match format_of(stream.coding) {
            None => {
                if let Some(audio) = unpack_uncompressed(&unit.data) {
                    queue(stream, audio.channels, &audio.samples);
                }
            }
            Some(format) => {
                if stream.decoder.is_none() && stream.decoder_started.is_none_or(|started| media_now.abs_diff(started) >= BETWEEN_STARTS) {
                    stream.decoder_started = Some(media_now);
                    match Decoder::start(format) {
                        Ok(decoder) => stream.decoder = Some(decoder),
                        Err(error) => stream.error = error,
                    }
                }
                if stream.decoder.as_ref().is_some_and(|decoder| !decoder.push(unit.data)) {
                    stream.error = "the decoder is behind".into();
                }
            }
        }
    }

    /// Takes what the decoders made, and writes what is due.
    fn write_due(&mut self, media_now: u64, sink: &mut dyn Sink) {
        for (packet_identifier, stream) in &mut self.streams {
            let decoded = stream.decoder.as_ref().map(Decoder::take).unwrap_or_default();
            skip_lost(stream, decoded.lost_frames);
            for block in decoded.blocks {
                queue(stream, block.channels, &block.samples);
            }
            while stream.queue.front().is_some_and(|(position, _)| *position <= media_now) {
                let Some((position, audio)) = stream.queue.pop_front() else { break };
                stream.meters.push(&audio);
                sink.write(*packet_identifier, stream.language.as_deref(), position, &audio);
            }
        }
    }

    /// Ends every stream. Why: the flows go when the receiver stops.
    pub fn close(&mut self, sink: &mut dyn Sink) {
        for packet_identifier in std::mem::take(&mut self.streams).into_keys() {
            sink.close(packet_identifier);
        }
    }
}

/// Counts decoded frames that were lost, and leaves their time empty, so that the sound after them comes at its own time.
fn skip_lost(stream: &mut Stream, lost_frames: u64) {
    if lost_frames == 0 {
        return;
    }
    stream.slips += 1;
    stream.lost_frames += lost_frames;
    stream.error = format!("{} samples lost: the sound comes faster than it plays", stream.lost_frames);
    stream.next_position = stream.next_position.map(|position| position + lost_frames);
}

/// Puts decoded samples behind the last ones, in pieces of at most 10 milliseconds, so that they are written on time.
fn queue(stream: &mut Stream, channels: usize, samples: &[f32]) {
    if channels == 0 || channels > 16 {
        return;
    }
    if stream.channels != channels {
        stream.channels = channels;
        stream.meters = Meters::new(channels);
        stream.queue.clear();
    }
    let Some(mut position) = stream.next_position else { return };
    for piece in samples.chunks(480 * channels) {
        if stream.queue.len() >= MOST_PIECES {
            stream.slips += 1;
            stream.queue.clear();
            stream.next_position = None; // the next presentation time ties it to the clock again
            return;
        }
        let audio = planar(channels, piece);
        let frames = audio[0].len() as u64;
        stream.queue.push_back((position, audio));
        position += frames;
    }
    stream.next_position = Some(position);
}

#[cfg(test)]
#[path = "engine_tests.rs"]
pub(crate) mod tests;
