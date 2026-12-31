// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The listening proxy: the recording as a small Ogg Opus file, for hearing and not for use in a programme.
//!
//! - Opus by libopus, through the crate opus-codec that WEB RTC (Real-Time Communication) and the M429 CODEC LINK already link. The library has the
//!   BSD-3-Clause licence and the crate MIT or Apache-2.0.
//! - One channel stays one and two stay two. More channels become one: their sum, divided by their number, so that it
//!   cannot clip. Why: the tracks of a multitrack recording say nothing of left and right.
//! - Opus takes 8, 12, 16, 24 and 48 kilohertz. Another rate gets no proxy, and the reason is told.

use crate::pages::{PageWriter, TIME_RATE};
use crate::wave::{sample_value, Format};
use opus_codec::{Application, Bitrate, Channels, Complexity, Encoder, SampleRate};
use std::io::{Error, Write};
use uuid::Uuid;

/// The most bytes of one Opus packet of 20 milliseconds.
const LARGEST_PACKET: usize = 1_275;
/// How hard the encoder works, from 0 to 10. Why 5: the ear hardly hears the difference, and it takes half the time.
const EFFORT: u32 = 5;
/// The bit rates that Opus takes, in bits for each second.
pub const BIT_RATES: std::ops::RangeInclusive<u32> = 6_000..=510_000;

fn opus_rate(sample_rate: u32) -> Option<SampleRate> {
    Some(match sample_rate {
        8_000 => SampleRate::Hz8000,
        12_000 => SampleRate::Hz12000,
        16_000 => SampleRate::Hz16000,
        24_000 => SampleRate::Hz24000,
        48_000 => SampleRate::Hz48000,
        _ => return None,
    })
}

/// Tells why a recording of this format gets no proxy. None: it gets one.
pub fn not_possible(format: &Format) -> Option<String> {
    opus_rate(format.sample_rate).is_none().then(|| format!("the proxy codec does not take {} hertz", format.sample_rate))
}

/// Tells what the proxy of a recording with `channels` channels holds.
pub fn mix_name(channels: usize) -> &'static str {
    match channels {
        1 => "mono",
        2 => "stereo",
        _ => "mono sum of all channels, divided by their number",
    }
}

/// Makes the proxy as the audio comes.
pub struct ListeningMaker<Output: Write> {
    format: Format,
    encoder: Encoder,
    pages: PageWriter<Output>,
    /// Samples that wait for a full packet, the channels in turn.
    waiting: Vec<f32>,
    /// The size of a packet in `waiting`, and its time in samples of TIME_RATE.
    packet_samples: usize,
    packet_time: u64,
    /// The delay of the encoder, which a player leaves out, in samples of TIME_RATE.
    delay: u64,
    encoded: u64,
    frames: u64,
}

/// Turns an error of the encoder into one of a write.
fn failed(error: opus_codec::Error) -> Error {
    Error::other(format!("the Opus encoder: {error}"))
}

/// Gives the packet that says what the stream is.
fn identification(channels: u8, delay: u16, sample_rate: u32) -> Vec<u8> {
    let mut packet = b"OpusHead\x01".to_vec();
    packet.push(channels);
    packet.extend(delay.to_le_bytes());
    packet.extend(sample_rate.to_le_bytes());
    // No gain, and the plain order of one or two channels.
    packet.extend([0, 0, 0]);
    packet
}

/// Gives the packet with the comments: what wrote it, then which recording this is a proxy of.
fn comments(identifier: &Uuid, checksum: &str) -> Vec<u8> {
    let lines = [format!("SOURCE_UUID={identifier}"), format!("SOURCE_AUDIO_SHA256={checksum}")];
    let text = |text: &str| [&(text.len() as u32).to_le_bytes()[..], text.as_bytes()].concat();
    let mut packet = b"OpusTags".to_vec();
    packet.extend(text("Ward-Beck Audio Tap"));
    packet.extend((lines.len() as u32).to_le_bytes());
    lines.iter().for_each(|line| packet.extend(text(line)));
    packet
}

impl<Output: Write> ListeningMaker<Output> {
    /// Starts the proxy of recording `identifier`, whose audio has `checksum`.
    pub fn new(format: Format, bit_rate: u32, identifier: &Uuid, checksum: &str, output: Output) -> std::io::Result<ListeningMaker<Output>> {
        let rate = opus_rate(format.sample_rate).ok_or_else(|| Error::other("a sample rate that Opus does not take"))?;
        let (channels, count) = if format.channels == 2 { (Channels::Stereo, 2) } else { (Channels::Mono, 1) };
        let mut encoder = Encoder::new(rate, channels, Application::Audio).map_err(failed)?;
        encoder.set_bitrate(Bitrate::Custom(bit_rate as i32)).map_err(failed)?;
        if let Some(effort) = Complexity::try_new(EFFORT) {
            encoder.set_complexity(effort).map_err(failed)?;
        }
        let delay = encoder.lookahead().map_err(failed)?.max(0) as u64 * TIME_RATE / u64::from(format.sample_rate);
        let mut pages = PageWriter::new(output, identifier.as_fields().0 ^ identifier.as_u128() as u32);
        pages.packet(&identification(count, delay as u16, format.sample_rate), 0)?;
        pages.packet(&comments(identifier, checksum), 0)?;
        let packet_samples = format.sample_rate as usize / 50 * usize::from(count);
        Ok(ListeningMaker { format, encoder, pages, waiting: Vec::new(), packet_samples, packet_time: TIME_RATE / 50, delay, encoded: 0, frames: 0 })
    }

    /// Adds audio in whole frames.
    pub fn add(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let (sample, channels) = (self.format.sample, self.format.channels);
        let value = |stored: &[u8]| (f64::from(sample_value(sample, stored)) / 2_147_483_648.0) as f32;
        for frame in bytes.chunks_exact(self.format.frame_size()) {
            let samples = frame.chunks_exact(sample.size()).map(value);
            if channels <= 2 {
                self.waiting.extend(samples);
            } else {
                self.waiting.push(samples.sum::<f32>() / channels as f32);
            }
            self.frames += 1;
        }
        let full = self.waiting.len() - self.waiting.len() % self.packet_samples;
        let ready: Vec<f32> = self.waiting.drain(..full).collect();
        ready.chunks_exact(self.packet_samples).try_for_each(|samples| self.encode(samples, None))
    }

    /// Encodes one packet. `end` is the time where the audio ends, when it ends in this packet.
    fn encode(&mut self, samples: &[f32], end: Option<u64>) -> std::io::Result<()> {
        let mut packet = [0u8; LARGEST_PACKET];
        let size = self.encoder.encode_float(samples, &mut packet).map_err(failed)?;
        self.encoded += self.packet_time;
        self.pages.packet(&packet[..size], end.unwrap_or(self.encoded))
    }

    /// Encodes what is left and gives the file back. The time of the last page tells a player where the audio ends.
    pub fn finish(mut self) -> std::io::Result<Output> {
        let end = self.delay + self.frames * TIME_RATE / u64::from(self.format.sample_rate);
        let mut last = std::mem::take(&mut self.waiting);
        while self.encoded < end {
            last.resize(self.packet_samples, 0.0);
            let is_end = self.encoded + self.packet_time >= end;
            self.encode(&last, is_end.then_some(end))?;
            last.clear();
        }
        self.pages.finish()
    }
}
