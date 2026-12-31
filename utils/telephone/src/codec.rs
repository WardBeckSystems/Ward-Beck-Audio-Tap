// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The codecs of a call: Opus (fullband, 48 kilohertz), G.722 (wideband, 16 kilohertz) and the two laws of G.711
//! (8 kilohertz, companding.rs).
//!
//! G.722 and G.711 give 160 bytes for a packet of 20 milliseconds and count the RTP (Real-time Transport Protocol) time
//! in steps of 8 kilohertz: RFC 3551 names G.722's clock 8000 though its samples come at 16000. Opus (RFC 7587) has a
//! clock of 48 kilohertz, a payload type that the SDP (Session Description Protocol) names, and packets of any size.

use crate::companding::Law;
use audio_codec::g722::{G722Decoder, G722Encoder};
use audio_codec::{Decoder as _, Encoder as _};
use opus_codec::{Application, Bitrate, Channels, SampleRate};

/// The payload type that our offer gives Opus, one of those free for any use (96 to 127).
pub const OPUS_PAYLOAD_TYPE: u8 = 111;
/// The bit rate of our Opus, in bits each second: one voice.
pub const OPUS_BIT_RATE: i32 = 32_000;
/// The largest Opus frame (RFC 6716), in bytes.
const OPUS_LARGEST_PAYLOAD: usize = 1275;

/// The codec of one call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    /// Opus, with the payload type that the call's description gave it.
    Opus(u8),
    G722,
    G711(Law),
}

/// Every codec, the one wanted most first: the order of an offer.
pub const OFFERED: [Codec; 4] = [Codec::Opus(OPUS_PAYLOAD_TYPE), Codec::G722, Codec::G711(Law::ALaw), Codec::G711(Law::MuLaw)];

impl Codec {
    /// The payload type: the static one of RFC 3551 (9 = G722, 0 = PCMU, 8 = PCMA), or the one agreed for Opus.
    pub fn payload_type(self) -> u8 {
        match self {
            Codec::Opus(payload_type) => payload_type,
            Codec::G722 => 9,
            Codec::G711(law) => law.payload_type(),
        }
    }

    /// The codec of a static payload type, as an SDP (Session Description Protocol) media line lists it.
    pub fn of_payload_type(word: &str) -> Option<Codec> {
        OFFERED.into_iter().filter(|codec| !matches!(codec, Codec::Opus(_))).find(|codec| word == codec.payload_type().to_string())
    }

    /// The encoding name of the SDP line.
    pub fn name(self) -> &'static str {
        match self {
            Codec::Opus(_) => "opus",
            Codec::G722 => "G722",
            Codec::G711(law) => law.name(),
        }
    }

    /// The rate of the audio, in samples each second.
    pub fn sample_rate(self) -> u32 {
        match self {
            Codec::Opus(_) => 48_000,
            Codec::G722 => 16_000,
            Codec::G711(_) => 8_000,
        }
    }

    /// The samples of one packet of 20 milliseconds.
    pub fn frame_samples(self) -> usize {
        self.sample_rate() as usize / 50
    }

    /// The RTP time that one packet of 20 milliseconds covers.
    pub fn time_step(self) -> u32 {
        match self {
            Codec::Opus(_) => 960,
            Codec::G722 | Codec::G711(_) => 160,
        }
    }

    /// The most bytes one received packet may carry.
    pub fn largest_payload(self) -> usize {
        match self {
            Codec::Opus(_) => OPUS_LARGEST_PAYLOAD,
            Codec::G722 | Codec::G711(_) => crate::packet::FRAME_SAMPLES,
        }
    }
}

/// Turns the samples of one call into payloads. G.722 keeps its predictor between packets.
pub enum Encoder {
    Opus(Box<opus_codec::Encoder>),
    G722(Box<G722Encoder>),
    G711(Law),
}

impl Encoder {
    pub fn new(codec: Codec) -> Encoder {
        match codec {
            Codec::Opus(_) => {
                // these fixed values are all in range, so libopus takes them
                let mut encoder = opus_codec::Encoder::new(SampleRate::Hz48000, Channels::Mono, Application::Audio).expect("an Opus encoder at 48 kilohertz mono");
                encoder.set_bitrate(Bitrate::Custom(OPUS_BIT_RATE)).expect("an Opus bit rate");
                encoder.set_inband_fec(true).expect("Opus forward error correction");
                encoder.set_packet_loss_perc(10).expect("an Opus loss estimate");
                Encoder::Opus(Box::new(encoder))
            }
            Codec::G722 => Encoder::G722(Box::new(G722Encoder::new())),
            Codec::G711(law) => Encoder::G711(law),
        }
    }

    pub fn encode(&mut self, samples: &[i16]) -> Vec<u8> {
        match self {
            Encoder::Opus(encoder) => {
                let mut payload = vec![0u8; OPUS_LARGEST_PAYLOAD];
                let length = encoder.encode(samples, &mut payload).unwrap_or(0);
                payload.truncate(length);
                payload
            }
            Encoder::G722(encoder) => encoder.encode(samples),
            Encoder::G711(law) => samples.iter().map(|sample| law.encode(*sample)).collect(),
        }
    }
}

/// Turns the payloads of one call into samples.
pub enum Decoder {
    Opus(Box<opus_codec::Decoder>),
    G722(Box<G722Decoder>),
    G711(Law),
}

impl Decoder {
    pub fn new(codec: Codec) -> Decoder {
        match codec {
            Codec::Opus(_) => Decoder::Opus(Box::new(opus_codec::Decoder::new(SampleRate::Hz48000, Channels::Mono).expect("an Opus decoder at 48 kilohertz mono"))),
            Codec::G722 => Decoder::G722(Box::new(G722Decoder::new())),
            Codec::G711(law) => Decoder::G711(law),
        }
    }

    pub fn decode(&mut self, payload: &[u8]) -> Vec<i16> {
        match self {
            Decoder::Opus(decoder) => {
                // room for the longest Opus packet (120 milliseconds), though we ask for 20
                let mut samples = vec![0i16; 5760];
                let count = decoder.decode(payload, &mut samples, false).unwrap_or(0);
                samples.truncate(count);
                samples
            }
            Decoder::G722(decoder) => decoder.decode(payload),
            Decoder::G711(law) => payload.iter().map(|byte| law.decode(*byte)).collect(),
        }
    }

    /// What to play for 20 milliseconds whose packet did not come: Opus makes it from what it heard before; the
    /// others give nothing (silence).
    pub fn conceal(&mut self) -> Vec<i16> {
        match self {
            Decoder::Opus(decoder) => {
                let mut samples = vec![0i16; 960];
                let count = decoder.decode(&[], &mut samples, false).unwrap_or(0);
                samples.truncate(count);
                samples
            }
            Decoder::G722(_) | Decoder::G711(_) => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AMPLITUDE: f64 = 8000.0;

    /// Sends one second of a tone through a codec, packet by packet, and gives the level of that tone in the second
    /// half of what comes back, and the number of payload bytes.
    fn through(codec: Codec, hertz: f64) -> (f64, usize) {
        let rate = f64::from(codec.sample_rate());
        let (mut encoder, mut decoder) = (Encoder::new(codec), Decoder::new(codec));
        let tone: Vec<i16> = (0..codec.sample_rate()).map(|position| (AMPLITUDE * (std::f64::consts::TAU * hertz * f64::from(position) / rate).sin()) as i16).collect();
        let (mut heard, mut bytes) = (Vec::new(), 0);
        for frame in tone.chunks(codec.frame_samples()) {
            let payload = encoder.encode(frame);
            bytes += payload.len();
            heard.extend(decoder.decode(&payload));
        }
        assert_eq!(heard.len(), tone.len(), "{codec:?}");
        let tail = &heard[heard.len() / 2..];
        let (mut cosine, mut sine) = (0.0, 0.0);
        for (position, sample) in tail.iter().enumerate() {
            let angle = std::f64::consts::TAU * hertz * position as f64 / rate;
            cosine += f64::from(*sample) * angle.cos();
            sine += f64::from(*sample) * angle.sin();
        }
        ((cosine * cosine + sine * sine).sqrt() * 2.0 / tail.len() as f64, bytes)
    }

    #[test]
    fn every_fixed_rate_codec_keeps_the_level_of_a_tone_in_160_bytes_a_packet() {
        for codec in [Codec::G722, Codec::G711(Law::ALaw), Codec::G711(Law::MuLaw)] {
            for hertz in [300.0, 1000.0, 3000.0] {
                let (level, bytes) = through(codec, hertz);
                assert!((0.9..1.1).contains(&(level / AMPLITUDE)), "{codec:?} {hertz}: {level}");
                assert_eq!(bytes, 50 * 160, "{codec:?}");
            }
        }
    }

    /// Why: the wideband is what G.722 is for. A telephone band codec has nothing above 4 kilohertz.
    #[test]
    fn the_wideband_codec_carries_what_is_above_the_telephone_band() {
        for hertz in [5000.0, 6000.0] {
            let (level, _) = through(Codec::G722, hertz);
            assert!((0.8..1.2).contains(&(level / AMPLITUDE)), "{hertz}: {level}");
        }
    }

    #[test]
    fn opus_carries_a_tone_above_the_wideband_and_fills_a_lost_packet() {
        for hertz in [1000.0, 6000.0] {
            let (level, bytes) = through(Codec::Opus(OPUS_PAYLOAD_TYPE), hertz);
            assert!((0.7..1.3).contains(&(level / AMPLITUDE)), "{hertz}: {level}");
            assert!(bytes < 50 * 200, "{bytes} bytes a second");
        }
        // above what the wideband codec reaches, Opus keeps the energy of a sound, not each tone exactly
        let (mut encoder, mut decoder) = (Encoder::new(Codec::Opus(OPUS_PAYLOAD_TYPE)), Decoder::new(Codec::Opus(OPUS_PAYLOAD_TYPE)));
        let tone: Vec<i16> = (0..48_000).map(|position| (AMPLITUDE * (std::f64::consts::TAU * 12_000.0 * f64::from(position) / 48_000.0 + 0.3).sin()) as i16).collect();
        let heard: Vec<i16> = tone.chunks(960).flat_map(|frame| decoder.decode(&encoder.encode(frame))).collect();
        let energy = |samples: &[i16]| (samples.iter().map(|&sample| f64::from(sample).powi(2)).sum::<f64>() / samples.len() as f64).sqrt();
        let kept = energy(&heard[24_000..]) / energy(&tone[24_000..]);
        assert!((0.5..1.5).contains(&kept), "{kept}");
        assert_eq!(Decoder::new(Codec::Opus(OPUS_PAYLOAD_TYPE)).conceal().len(), 960);
    }

    /// Bytes with no pattern, the same at each run.
    fn noise(count: usize, state: &mut u32) -> Vec<u8> {
        (0..count)
            .map(|_| {
                *state ^= *state << 13;
                *state ^= *state >> 17;
                *state ^= *state << 5;
                *state as u8
            })
            .collect()
    }

    /// Why: the payload comes from the network. Any length and any bytes give samples, or none, and no stop.
    #[test]
    fn a_payload_of_noise_or_of_any_length_stops_no_decoder() {
        let mut state = 0x1234_5678;
        for codec in OFFERED {
            let mut decoder = Decoder::new(codec);
            for round in 0..3000usize {
                let payload = noise(round % (codec.largest_payload() + 1), &mut state);
                let count = decoder.decode(&payload).len();
                match codec {
                    Codec::Opus(_) => assert!(count <= 5760),
                    Codec::G722 => assert_eq!(count, 2 * payload.len()),
                    Codec::G711(_) => assert_eq!(count, payload.len()),
                }
            }
            for extreme in [0x00, 0xFF, 0x7F, 0x80] {
                decoder.decode(&vec![extreme; codec.largest_payload()]);
            }
        }
    }

    /// Why: G.722 predicts each sample from those before it, so a lost packet and noise leave it with a wrong state.
    #[test]
    fn the_wideband_decoder_finds_the_tone_again_after_lost_and_wrong_packets() {
        let (mut encoder, mut decoder) = (Encoder::new(Codec::G722), Decoder::new(Codec::G722));
        let tone: Vec<i16> = (0..64_000).map(|position| (AMPLITUDE * (std::f64::consts::TAU * 1000.0 * f64::from(position) / 16_000.0).sin()) as i16).collect();
        let mut state = 7;
        let mut last = Vec::new();
        for (number, frame) in tone.chunks(320).enumerate() {
            let payload = encoder.encode(frame);
            match number {
                0..=99 if number % 5 == 0 => continue, // lost
                0..=99 if number % 7 == 0 => drop(decoder.decode(&noise(160, &mut state))),
                _ => last = decoder.decode(&payload),
            }
        }
        let level = (last.iter().map(|&sample| f64::from(sample).powi(2)).sum::<f64>() / last.len() as f64 * 2.0).sqrt();
        assert!((0.9..1.1).contains(&(level / AMPLITUDE)), "{level}");
    }

    #[test]
    fn the_payload_types_are_those_of_the_standard() {
        assert_eq!(OFFERED.map(Codec::payload_type), [111, 9, 8, 0]);
        assert_eq!((Codec::of_payload_type("9"), Codec::of_payload_type("101")), (Some(Codec::G722), None));
    }
}
