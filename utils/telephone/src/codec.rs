// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The codecs of a call: G.722 (wideband, 16 kilohertz) and the two laws of G.711 (8 kilohertz, companding.rs).
//!
//! Both give 160 bytes for a packet of 20 milliseconds and count the RTP (Real-time Transport Protocol) time in steps
//! of 8 kilohertz: RFC 3551 names G.722's clock 8000 though its samples come at 16000.

use crate::companding::Law;
use audio_codec::g722::{G722Decoder, G722Encoder};
use audio_codec::{Decoder as _, Encoder as _};

/// The codec of one call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    G722,
    G711(Law),
}

/// Every codec, the one wanted most first: the order of an offer.
pub const OFFERED: [Codec; 3] = [Codec::G722, Codec::G711(Law::ALaw), Codec::G711(Law::MuLaw)];

impl Codec {
    /// The static payload type of RFC 3551 (9 = G722, 0 = PCMU, 8 = PCMA).
    pub fn payload_type(self) -> u8 {
        match self {
            Codec::G722 => 9,
            Codec::G711(law) => law.payload_type(),
        }
    }

    /// The codec of a static payload type, as an SDP (Session Description Protocol) media line lists it.
    pub fn of_payload_type(word: &str) -> Option<Codec> {
        OFFERED.into_iter().find(|codec| word == codec.payload_type().to_string())
    }

    /// The encoding name of the SDP line.
    pub fn name(self) -> &'static str {
        match self {
            Codec::G722 => "G722",
            Codec::G711(law) => law.name(),
        }
    }

    /// The rate of the audio, in samples each second.
    pub fn sample_rate(self) -> u32 {
        match self {
            Codec::G722 => 16_000,
            Codec::G711(_) => 8_000,
        }
    }

    /// The samples of one packet of 20 milliseconds.
    pub fn frame_samples(self) -> usize {
        self.sample_rate() as usize / 50
    }
}

/// Turns the samples of one call into payloads. G.722 keeps its predictor between packets.
pub enum Encoder {
    G722(Box<G722Encoder>),
    G711(Law),
}

impl Encoder {
    pub fn new(codec: Codec) -> Encoder {
        match codec {
            Codec::G722 => Encoder::G722(Box::new(G722Encoder::new())),
            Codec::G711(law) => Encoder::G711(law),
        }
    }

    pub fn encode(&mut self, samples: &[i16]) -> Vec<u8> {
        match self {
            Encoder::G722(encoder) => encoder.encode(samples),
            Encoder::G711(law) => samples.iter().map(|sample| law.encode(*sample)).collect(),
        }
    }
}

/// Turns the payloads of one call into samples.
pub enum Decoder {
    G722(Box<G722Decoder>),
    G711(Law),
}

impl Decoder {
    pub fn new(codec: Codec) -> Decoder {
        match codec {
            Codec::G722 => Decoder::G722(Box::new(G722Decoder::new())),
            Codec::G711(law) => Decoder::G711(law),
        }
    }

    pub fn decode(&mut self, payload: &[u8]) -> Vec<i16> {
        match self {
            Decoder::G722(decoder) => decoder.decode(payload),
            Decoder::G711(law) => payload.iter().map(|byte| law.decode(*byte)).collect(),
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
    fn every_codec_keeps_the_level_of_a_tone_in_160_bytes_a_packet() {
        for codec in OFFERED {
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
    fn the_static_payload_types_are_those_of_the_standard() {
        assert_eq!(OFFERED.map(Codec::payload_type), [9, 8, 0]);
        assert_eq!((Codec::of_payload_type("9"), Codec::of_payload_type("101")), (Some(Codec::G722), None));
    }
}
