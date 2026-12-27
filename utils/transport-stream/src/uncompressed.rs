// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! SMPTE (Society of Motion Picture and Television Engineers) ST 302: uncompressed PCM (Pulse Code Modulation)
//! audio in a transport stream, here at 24 bits. It needs no outside encoder. The sample rate is always 48 kilohertz.

/// The sample frames of one block of channel status: the first frame of each block is marked.
const BLOCK_FRAMES: u16 = 192;

/// Packs samples into ST 302 access units. One packer for each stream, because it keeps its place in the block.
pub struct UncompressedAudio {
    channels: usize,
    frame_in_block: u16,
}

impl UncompressedAudio {
    /// The channels must be 2, 4, 6 or 8.
    pub fn new(channels: usize) -> Option<Self> {
        matches!(channels, 2 | 4 | 6 | 8).then_some(Self { channels, frame_in_block: 0 })
    }

    /// Packs interleaved samples from -1.0 to 1.0 into one access unit. Gives `None` when the samples are not whole
    /// sample frames, or too many for one unit (1024 frames of 8 channels always fit).
    pub fn pack(&mut self, samples: &[f32]) -> Option<Vec<u8>> {
        if samples.is_empty() || !samples.len().is_multiple_of(self.channels) {
            return None;
        }
        // Two 24-bit samples with their 4 flag bits each make 7 bytes.
        let size = u16::try_from(samples.len() / 2 * 7).ok().filter(|size| *size <= u16::MAX - 16)?;
        let [high, low] = size.to_be_bytes();
        // The header: the size, the channel count (2 bits), channel identification 0 (8 bits), 24 bits (2 bits).
        let mut unit = vec![high, low, (((self.channels - 2) / 2) << 6) as u8, 0x20];
        for frame in samples.chunks_exact(self.channels) {
            let block_start = if self.frame_in_block == 0 { 0x10 } else { 0 };
            for pair in frame.chunks_exact(2) {
                let first = twenty_four_bits(pair[0]);
                let second = twenty_four_bits(pair[1]);
                // Each byte goes with its least significant bit first.
                unit.extend([
                    (first as u8).reverse_bits(),
                    ((first >> 8) as u8).reverse_bits(),
                    ((first >> 16) as u8).reverse_bits(),
                    ((second << 4) as u8).reverse_bits() | block_start,
                    ((second >> 4) as u8).reverse_bits(),
                    ((second >> 12) as u8).reverse_bits(),
                    ((second >> 20) as u8 & 0x0f).reverse_bits(),
                ]);
            }
            self.frame_in_block = (self.frame_in_block + 1) % BLOCK_FRAMES;
        }
        Some(unit)
    }
}

/// A sample as a 24-bit two's complement number in the low bits.
fn twenty_four_bits(sample: f32) -> u32 {
    ((sample * 8_388_608.0).round().clamp(-8_388_608.0, 8_388_607.0) as i32 as u32) & 0x00ff_ffff
}

/// The samples of one ST 302 access unit.
#[derive(Clone, Debug, PartialEq)]
pub struct UncompressedSamples {
    pub channels: usize,
    /// interleaved, -1.0 to 1.0
    pub samples: Vec<f32>,
}

/// Reads one ST 302 access unit of 16, 20 or 24 bits. `None` for a unit that is not one.
pub fn unpack_uncompressed(unit: &[u8]) -> Option<UncompressedSamples> {
    let header = unit.get(..4)?;
    let size = u16::from_be_bytes([header[0], header[1]]) as usize;
    let channels = 2 + 2 * (header[2] >> 6) as usize;
    let bits = (header[3] >> 4) & 0x03;
    // the bytes of one pair of samples
    let pair_bytes = match bits {
        0 => 5,
        1 => 6,
        2 => 7,
        _ => return None,
    };
    let body = unit.get(4..4 + size)?;
    let mut samples = Vec::with_capacity(body.len() / pair_bytes * 2);
    for pair in body.chunks_exact(pair_bytes) {
        // each byte comes with its least significant bit first
        let byte = |position: usize| u32::from(pair[position].reverse_bits());
        let (first, second) = match bits {
            0 => ((byte(0) | byte(1) << 8) << 8, ((byte(2) >> 4) | byte(3) << 4 | (byte(4) & 0x0f) << 12) << 8),
            1 => ((byte(0) | byte(1) << 8 | (byte(2) & 0x0f) << 16) << 4, (byte(3) | byte(4) << 8 | (byte(5) & 0x0f) << 16) << 4),
            _ => (byte(0) | byte(1) << 8 | byte(2) << 16, (byte(3) >> 4) | byte(4) << 4 | byte(5) << 12 | (byte(6) & 0x0f) << 20),
        };
        for value in [first, second] {
            // the 24-bit two's complement number at the top of 32 bits
            samples.push(((value << 8) as i32) as f32 / 2_147_483_648.0);
        }
    }
    samples.truncate(samples.len() - samples.len() % channels);
    Some(UncompressedSamples { channels, samples })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_packed_comes_back() {
        let samples = [0.5f32, -0.5, 0.25, -1.0, 0.0, 0.999];
        let unit = UncompressedAudio::new(2).unwrap().pack(&samples).unwrap();
        let back = unpack_uncompressed(&unit).unwrap();
        assert_eq!(back.channels, 2);
        for (sent, got) in samples.iter().zip(&back.samples) {
            assert!((sent - got).abs() < 2.0 / 8_388_608.0, "{sent} {got}");
        }
        assert!(unpack_uncompressed(&unit[..10]).is_none());
    }
}
