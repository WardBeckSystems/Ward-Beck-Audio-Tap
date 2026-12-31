// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The bursts of the edge bridge: what the capture gives at once, as one block, held on the media clock.
//!
//! Why a separate file: to put a capture that comes in bursts, from a device with its own clock, on a flow that is
//! locked to TAI (International Atomic Time) is one job, apart from the capture itself (workers.rs). Why at all: Ward-Beck-Audio-Tap#62.

use std::io::Read;
use wbs_mxl::{clock_position, current_tai_nanoseconds, MxlFlow};

/// The most frames that the edge bridge takes at once: 100 milliseconds.
pub(crate) const BURST_MAXIMUM: usize = 4800;

/// The audio of the capture as it comes: each read gives all that is there (a burst of about 40 milliseconds from parec) as one
/// block of six channels.
///
/// Why: a write to a flow says "these frames end now" (wbs_mxl `clock_head`). The bridge wrote each burst in parts of
/// 256 frames, so the first part looked a whole burst late and the last one early: when the capture stood near the
/// limit, the master flow skipped 50 milliseconds ahead and back again, 20 times a minute for hours, and each skip cost the
/// intercom a dropout or two (Ward-Beck-Audio-Tap#62).
pub(crate) struct Burst {
    channel_count: usize,
    raw: Vec<u8>,
    /// The bytes of a part of a frame, kept for the next read.
    have: usize,
    six: Vec<Vec<f64>>,
}

impl Burst {
    /// Makes a burst reader of `channel_count` channels of s16le. Why: the bridge makes one for each capture.
    pub(crate) fn new(channel_count: usize) -> Burst {
        Burst { channel_count, raw: vec![0; BURST_MAXIMUM * 2 * channel_count], have: 0, six: vec![Vec::new(); 6] }
    }

    /// Waits for audio and gives all that came, up to `BURST_MAX` frames, at least one. Channels past `channel_count` are silent.
    /// Why: see `Burst`.
    pub(crate) fn read(&mut self, reader: &mut dyn Read) -> std::io::Result<&[Vec<f64>]> {
        let size = self.channel_count * 2;
        while self.have < size {
            match reader.read(&mut self.raw[self.have..]) {
                Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                Ok(bytes_read) => self.have += bytes_read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        let frame_count = self.have / size;
        for (channel_index, channel) in self.six.iter_mut().enumerate() {
            channel.clear();
            if channel_index < self.channel_count {
                channel.extend(self.raw[..frame_count * size].chunks_exact(size).map(|frame| i16::from_le_bytes([frame[channel_index * 2], frame[channel_index * 2 + 1]]) as f64 / 32768.0));
            } else {
                channel.resize(frame_count, 0.0);
            }
        }
        self.raw.copy_within(frame_count * size..self.have, 0);
        self.have -= frame_count * size;
        Ok(&self.six)
    }
}

/// The smallest block that `Hold` changes. Why: one frame in a short block is a step in pitch.
const FIT_MINIMUM: usize = 256;
/// How far the mean place of the writer may be from the clock, in frames: 2 milliseconds.
const FIT_ROOM: f64 = 96.0;
/// The weight of one block in the mean place. Why: a block of the capture ends up to 16 milliseconds from the last one's place.
const FIT_MEAN: f64 = 1.0 / 64.0;

/// Keeps the capture on the media clock: while the mean place of the writer is more than 2 milliseconds off, each block is made one
/// frame longer or shorter (a cubic curve through the samples). A block that needs nothing is not changed.
///
/// Why: the capture runs on the clock of the sound device. On the live Tap it was 72 parts per million slow: the flow fell 50 milliseconds behind
/// every 12 minutes, then skipped, which is a hole in the programme (Ward-Beck-Audio-Tap#62). One frame in a block is
/// enough for 480 parts per million.
#[derive(Default)]
pub(crate) struct Hold {
    /// The mean of the writer's place against the clock, in frames: less than 0 is behind.
    mean: f64,
    /// The last two samples of each channel. Why: the curve goes on from block to block.
    tail: Vec<[f64; 2]>,
    out: Vec<Vec<f64>>,
}

impl Hold {
    /// Gives the block to write for `block`. Why: see `Hold`.
    pub(crate) fn fit<'a>(&'a mut self, block: &'a [Vec<f64>]) -> &'a [Vec<f64>] {
        let frame_count = block.first().map_or(0, Vec::len);
        self.tail.resize(block.len(), [0.0; 2]);
        let fitted_count = match self.mean {
            _ if frame_count < FIT_MINIMUM => frame_count,
            mean if mean < -FIT_ROOM => frame_count + 1,
            mean if mean > FIT_ROOM => frame_count - 1,
            _ => frame_count,
        };
        if fitted_count != frame_count {
            self.out.resize_with(block.len(), Vec::new);
            for ((fitted, channel), tail) in self.out.iter_mut().zip(block).zip(&self.tail) {
                stretch(channel, *tail, fitted_count, fitted);
            }
        }
        for (tail, channel) in self.tail.iter_mut().zip(block) {
            for sample in &channel[frame_count.saturating_sub(2)..] {
                *tail = [tail[1], *sample];
            }
        }
        if fitted_count != frame_count { &self.out } else { block }
    }

    /// Takes the writer's place after a write (`off_clock`). Why: the next blocks are fitted to the mean of these.
    pub(crate) fn wrote(&mut self, offset: f64) {
        self.mean += (offset - self.mean) * FIT_MEAN;
    }
}

/// Gives the place of the writer's head against the clock, in frames: less than 0 is behind. Why: `Hold::wrote`.
pub(crate) fn off_clock(flow: &MxlFlow) -> f64 {
    let length = flow.buffer_length as i64;
    let distance = (flow.write_head() as i64 - clock_position(current_tai_nanoseconds(), flow.sample_rate, flow.buffer_length) as i64).rem_euclid(length);
    (if distance > length / 2 { distance - length } else { distance }) as f64
}

/// Makes `fitted_count` samples of the time of `channel` into `output`, on a cubic curve (Catmull-Rom). `before`: the
/// two samples before `channel`. The
/// last sample stays the last one, so that the next block goes on from it. Why: one block of `Hold::fit`.
fn stretch(channel: &[f64], before: [f64; 2], fitted_count: usize, output: &mut Vec<f64>) {
    let sample_count = channel.len() as i64;
    let sample_at = |position: i64| if position < 0 { before[(position + 2).clamp(0, 1) as usize] } else { channel[position.min(sample_count - 1) as usize] };
    output.clear();
    output.extend((1..=fitted_count).map(|output_index| {
        let place = output_index as f64 * sample_count as f64 / fitted_count as f64 - 1.0;
        let (position, fraction) = (place.floor() as i64, place - place.floor());
        let (previous, current, next, after_next) = (sample_at(position - 1), sample_at(position), sample_at(position + 1), sample_at(position + 2));
        current + 0.5 * fraction * (next - previous + fraction * (2.0 * previous - 5.0 * current + 4.0 * next - after_next + fraction * (3.0 * (current - next) + after_next - previous)))
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering::Release;
    use wbs_mxl::write_planar;

    /// Gives its bytes in the parts that a pipe gives. Why: a burst, and a frame cut in two.
    struct Pipe(Vec<Vec<u8>>);
    impl Read for Pipe {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            if self.0.is_empty() {
                return Ok(0);
            }
            let part = self.0.remove(0);
            out[..part.len()].copy_from_slice(&part);
            Ok(part.len())
        }
    }

    #[test]
    fn a_burst_is_one_block_and_a_cut_frame_is_kept() {
        let bytes: Vec<u8> = (0..2048i16 * 2).flat_map(|sample| sample.to_le_bytes()).collect();
        let mut pipe = Pipe(vec![bytes[..2048 * 4 - 6].to_vec(), bytes[2048 * 4 - 6..].to_vec()]);
        let mut burst = Burst::new(2);
        let one = burst.read(&mut pipe).unwrap().to_vec();
        assert_eq!((one.len(), one[0].len()), (6, 2046), "all that came, in whole frames");
        assert_eq!((one[0][3], one[1][3], one[2][3]), (6.0 / 32768.0, 7.0 / 32768.0, 0.0));
        let two = burst.read(&mut pipe).unwrap();
        assert_eq!((two[0].len(), two[0][0], two[1][1]), (2, 4092.0 / 32768.0, 4095.0 / 32768.0));
        assert!(burst.read(&mut pipe).is_err(), "the capture ended");
    }

    /// The capture as it was on the live Tap on 2026-12-17: the head 59 milliseconds behind the clock when a burst of 42.7
    /// milliseconds
    /// comes. The flow must not skip. Why: Ward-Beck-Audio-Tap#62.
    #[test]
    fn a_burst_near_the_limit_does_not_skip() {
        let folder = std::env::temp_dir().join(format!("wbs-mxl-burst-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let slips = |blocks: &mut dyn FnMut(&MxlFlow)| {
            let flow = MxlFlow::new(&folder.to_string_lossy(), "dom", "wbs-flow-burst", "BURST", 48000, 6, 480_000, 256, "generator");
            flow.set_clock_locked(true);
            flow.birth();
            write_planar(&flow, &vec![vec![0.0; 48]; 6]);
            let now = wbs_mxl::clock_position(wbs_mxl::current_tai_nanoseconds(), 48000, 480_000);
            flow.write_head.store((now + 480_000 - 2832) % 480_000, Release);
            blocks(&flow);
            let header = flow.header();
            header.underrun_count + header.overrun_count
        };
        let pcm = vec![0u8; 2048 * 12];
        // The old way, in parts of 256 frames: one skip ahead (the next burst then skips back).
        assert_eq!(slips(&mut |flow| (0..8).for_each(|_| write_planar(flow, &vec![vec![0.0; 256]; 6]))), 1);
        assert_eq!(slips(&mut |flow| write_planar(flow, Burst::new(6).read(&mut Pipe(vec![pcm.clone()])).unwrap())), 0);
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// A capture 72 parts per million slow, in the bursts of the live Tap, for two hours: the writer stays within 25
    /// milliseconds of the clock (the limit is 50 milliseconds). Why: without `Hold` it skips every 12 minutes.
    #[test]
    fn a_slow_capture_stays_on_the_clock() {
        let run = |held: bool| {
            let (mut hold, mut head, mut came, mut worst) = (Hold::default(), 0.0f64, 0.0f64, 0.0f64);
            for burst_index in 1..(7200.0 / 0.0427) as usize {
                // The time of this burst, up to 16 milliseconds late, and the frames that the slow device made till then.
                let now = burst_index as f64 * 0.0427 * 48000.0 + (burst_index % 4) as f64 * 256.0;
                let frames_made = (now * (1.0 - 72e-6)) - came;
                let block = [vec![0.0; frames_made as usize]];
                came += block[0].len() as f64;
                head += if held { hold.fit(&block)[0].len() } else { block[0].len() } as f64;
                hold.wrote(head - now);
                worst = worst.max((head - now).abs());
            }
            worst / 48.0
        };
        assert!(run(false) > 50.0, "{}", run(false));
        assert!(run(true) < 25.0, "{}", run(true));
    }

    /// A 1 kilohertz tone through blocks made longer and shorter stays a clean tone, also where the blocks meet; a block that
    /// needs nothing is the same block.
    #[test]
    fn the_fit_is_clean() {
        for (mean, expected_length) in [(-500.0, 2049), (500.0, 2047), (0.0, 2048)] {
            let mut hold = Hold::default();
            let mut got = Vec::new();
            for block_index in 0..4 {
                hold.mean = mean;
                let block = [(0..2048).map(|sample_index| (std::f64::consts::TAU * (block_index * 2048 + sample_index + 1) as f64 / 48.0).sin()).collect::<Vec<f64>>()];
                let fitted = hold.fit(&block);
                assert_eq!(fitted[0].len(), expected_length);
                if mean == 0.0 {
                    assert_eq!(fitted[0], block[0]);
                }
                got.extend_from_slice(&fitted[0]);
            }
            for (sample_index, sample) in got.iter().enumerate().skip(4) {
                let want = (std::f64::consts::TAU * (sample_index + 1) as f64 * 2048.0 / expected_length as f64 / 48.0).sin();
                assert!((sample - want).abs() < 1e-3, "{expected_length}: sample {sample_index}: {sample} for {want}");
            }
        }
    }
}
