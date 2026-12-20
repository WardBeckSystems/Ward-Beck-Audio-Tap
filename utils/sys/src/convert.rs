// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The conversion of captured device frames to the byte stream of `parec`: interleaved s16le at 48 kHz.
//!
//! Why: the Windows loopback (loopback.rs) and the macOS process tap (process_tap.rs) get f32 frames at the rate of
//! the device, and the MXL (Media eXchange Layer) edge bridge reads one format on each OS. Why a separate file: both captures use it, and
//! one file does one job. lib.rs declares it for Windows and macOS only.

/// The output sample rate, in hertz. Why: the edge bridge reads 48 kHz, as from parec.
pub const RATE: u32 = 48_000;

/// Converts the frames of the device to s16le at 48 kHz, `want` channels wide. It takes the first `want` channels
/// (missing ones are silent), and resamples linearly when the device rate is not 48 kHz.
pub(crate) struct Convert {
    want: usize,
    have: usize,
    step: f64,
    phase: f64,
    last: Vec<f32>,
}

impl Convert {
    /// Makes a converter from `have` channels at `rate` hertz to `want` channels at [`RATE`].
    /// Why: each capture makes one when it opens the device.
    pub(crate) fn new(want: usize, have: usize, rate: f64) -> Self {
        Convert { want, have, step: rate / RATE as f64, phase: 0.0, last: vec![0.0; have] }
    }

    /// Converts `data` (interleaved, `have` channels) and adds the bytes to `out`. Why: the capture callback calls it.
    pub(crate) fn push(&mut self, data: &[f32], out: &mut Vec<u8>) {
        let have = self.have.max(1);
        for frame in data.chunks_exact(have) {
            // Linear interpolation between the last frame and this frame, for each 48 kHz frame between them.
            while self.phase < 1.0 {
                for channel in 0..self.want {
                    let before = self.last.get(channel).copied().unwrap_or(0.0);
                    let after = frame.get(channel).copied().unwrap_or(0.0);
                    let sample = before + (after - before) * self.phase as f32;
                    out.extend_from_slice(&((sample.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
                }
                self.phase += self.step;
            }
            self.phase -= 1.0;
            self.last.clear();
            self.last.extend_from_slice(frame);
        }
    }
}

/// The unit test of the conversion.
#[cfg(test)]
mod tests {
    use super::*;
    /// Checks that 48 kHz stereo passes 1:1 and that 44.1 kHz gives about 48/44.1 as many frames.
    /// Why: a wrong step makes the meters run fast or slow.
    #[test]
    fn rates() {
        let mut out = Vec::new();
        Convert::new(2, 2, 48_000.0).push(&[0.5; 2 * 480], &mut out);
        assert_eq!(out.len(), 480 * 2 * 2);
        let mut out = Vec::new();
        Convert::new(2, 2, 44_100.0).push(&[0.5; 2 * 441], &mut out);
        assert!((out.len() / 4).abs_diff(480) <= 1, "{}", out.len() / 4);
    }
}
