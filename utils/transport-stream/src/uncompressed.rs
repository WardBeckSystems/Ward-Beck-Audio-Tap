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
