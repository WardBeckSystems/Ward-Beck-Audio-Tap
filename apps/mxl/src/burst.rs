// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The bursts of the edge bridge: what the capture gives at once, as one block, held on the media clock.
//!
//! Why a separate file: to put a capture that comes in bursts, from a device with its own clock, on a flow that is
//! locked to TAI is one job, apart from the capture itself (workers.rs). Why at all: Ward-Beck-Audio-Tap#62.

use std::io::Read;
use wbs_mxl::{clock_position, current_tai_ns, MxlFlow};

/// The most frames that the edge bridge takes at once: 100 ms.
pub(crate) const BURST_MAX: usize = 4800;

/// The audio of the capture as it comes: each read gives all that is there (a burst of approx. 40 ms from parec) as one
/// block of six channels.
///
/// Why: a write to a flow says "these frames end now" (wbs_mxl `clock_head`). The bridge wrote each burst in parts of
/// 256 frames, so the first part looked a whole burst late and the last one early: when the capture stood near the
/// limit, the master flow skipped 50 ms ahead and back again, 20 times a minute for hours, and each skip cost the
/// intercom a dropout or two (Ward-Beck-Audio-Tap#62).
pub(crate) struct Burst {
    ch: usize,
    raw: Vec<u8>,
    /// The bytes of a part of a frame, kept for the next read.
    have: usize,
    six: Vec<Vec<f64>>,
}

impl Burst {
    /// Makes a burst reader of `ch` channels of s16le. Why: the bridge makes one for each capture.
    pub(crate) fn new(ch: usize) -> Burst {
        Burst { ch, raw: vec![0; BURST_MAX * 2 * ch], have: 0, six: vec![Vec::new(); 6] }
    }

    /// Waits for audio and gives all that came, up to `BURST_MAX` frames, at least one. Channels past `ch` are silent.
    /// Why: see `Burst`.
    pub(crate) fn read(&mut self, r: &mut dyn Read) -> std::io::Result<&[Vec<f64>]> {
        let size = self.ch * 2;
        while self.have < size {
            match r.read(&mut self.raw[self.have..]) {
                Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                Ok(k) => self.have += k,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        let n = self.have / size;
        for (c, v) in self.six.iter_mut().enumerate() {
            v.clear();
            if c < self.ch {
                v.extend(self.raw[..n * size].chunks_exact(size).map(|f| i16::from_le_bytes([f[c * 2], f[c * 2 + 1]]) as f64 / 32768.0));
            } else {
                v.resize(n, 0.0);
            }
        }
        self.raw.copy_within(n * size..self.have, 0);
        self.have -= n * size;
        Ok(&self.six)
    }
}

/// The smallest block that `Hold` changes. Why: one frame in a short block is a step in pitch.
const FIT_MIN: usize = 256;
/// How far the mean place of the writer may be from the clock, in frames: 2 ms.
const FIT_ROOM: f64 = 96.0;
/// The weight of one block in the mean place. Why: a block of the capture ends up to 16 ms from the last one's place.
const FIT_MEAN: f64 = 1.0 / 64.0;

/// Keeps the capture on the media clock: while the mean place of the writer is more than 2 ms off, each block is made one
/// frame longer or shorter (a cubic curve through the samples). A block that needs nothing is not changed.
///
/// Why: the capture runs on the clock of the sound device. On the live Tap it was 72 ppm slow: the flow fell 50 ms behind
/// every 12 minutes, then skipped, which is a hole in the programme (Ward-Beck-Audio-Tap#62). One frame in a block is
/// enough for 480 ppm.
#[derive(Default)]
pub(crate) struct Hold {
    /// The mean of the writer's place against the clock, in frames: less than 0 is behind.
    mean: f64,
    /// The last two samples of each channel. Why: the curve goes on from block to block.
    tail: Vec<[f64; 2]>,
    out: Vec<Vec<f64>>,
}

impl Hold {
    /// Gives the block to write for `b`. Why: see `Hold`.
    pub(crate) fn fit<'a>(&'a mut self, b: &'a [Vec<f64>]) -> &'a [Vec<f64>] {
        let n = b.first().map_or(0, Vec::len);
        self.tail.resize(b.len(), [0.0; 2]);
        let m = match self.mean {
            _ if n < FIT_MIN => n,
            x if x < -FIT_ROOM => n + 1,
            x if x > FIT_ROOM => n - 1,
            _ => n,
        };
        if m != n {
            self.out.resize_with(b.len(), Vec::new);
            for ((o, c), t) in self.out.iter_mut().zip(b).zip(&self.tail) {
                stretch(c, *t, m, o);
            }
        }
        for (t, c) in self.tail.iter_mut().zip(b) {
            for v in &c[n.saturating_sub(2)..] {
                *t = [t[1], *v];
            }
        }
        if m != n { &self.out } else { b }
    }

    /// Takes the writer's place after a write (`off_clock`). Why: the next blocks are fitted to the mean of these.
    pub(crate) fn wrote(&mut self, off: f64) {
        self.mean += (off - self.mean) * FIT_MEAN;
    }
}

/// Gives the place of the writer's head against the clock, in frames: less than 0 is behind. Why: `Hold::wrote`.
pub(crate) fn off_clock(f: &MxlFlow) -> f64 {
    let len = f.buffer_length as i64;
    let d = (f.write_head() as i64 - clock_position(current_tai_ns(), f.sample_rate, f.buffer_length) as i64).rem_euclid(len);
    (if d > len / 2 { d - len } else { d }) as f64
}

/// Makes `m` samples of the time of `c` into `out`, on a cubic curve (Catmull-Rom). `t`: the two samples before `c`. The
/// last sample stays the last one, so that the next block goes on from it. Why: one block of `Hold::fit`.
fn stretch(c: &[f64], t: [f64; 2], m: usize, out: &mut Vec<f64>) {
    let n = c.len() as i64;
    let at = |i: i64| if i < 0 { t[(i + 2).clamp(0, 1) as usize] } else { c[i.min(n - 1) as usize] };
    out.clear();
    out.extend((1..=m).map(|j| {
        let x = j as f64 * n as f64 / m as f64 - 1.0;
        let (i, f) = (x.floor() as i64, x - x.floor());
        let (a, b, d, e) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        b + 0.5 * f * (d - a + f * (2.0 * a - 5.0 * b + 4.0 * d - e + f * (3.0 * (b - d) + e - a)))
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
            let p = self.0.remove(0);
            out[..p.len()].copy_from_slice(&p);
            Ok(p.len())
        }
    }

    #[test]
    fn a_burst_is_one_block_and_a_cut_frame_is_kept() {
        let bytes: Vec<u8> = (0..2048i16 * 2).flat_map(|i| i.to_le_bytes()).collect();
        let mut p = Pipe(vec![bytes[..2048 * 4 - 6].to_vec(), bytes[2048 * 4 - 6..].to_vec()]);
        let mut b = Burst::new(2);
        let one = b.read(&mut p).unwrap().to_vec();
        assert_eq!((one.len(), one[0].len()), (6, 2046), "all that came, in whole frames");
        assert_eq!((one[0][3], one[1][3], one[2][3]), (6.0 / 32768.0, 7.0 / 32768.0, 0.0));
        let two = b.read(&mut p).unwrap();
        assert_eq!((two[0].len(), two[0][0], two[1][1]), (2, 4092.0 / 32768.0, 4095.0 / 32768.0));
        assert!(b.read(&mut p).is_err(), "the capture ended");
    }

    /// The capture as it was on the live Tap on 2026-12-17: the head 59 ms behind the clock when a burst of 42.7 ms
    /// comes. The flow must not skip. Why: Ward-Beck-Audio-Tap#62.
    #[test]
    fn a_burst_near_the_limit_does_not_skip() {
        let dir = std::env::temp_dir().join(format!("wbs-mxl-burst-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let slips = |blocks: &mut dyn FnMut(&MxlFlow)| {
            let f = MxlFlow::new(&dir.to_string_lossy(), "dom", "wbs-flow-burst", "BURST", 48000, 6, 480_000, 256, "generator");
            f.set_clock_locked(true);
            f.birth();
            write_planar(&f, &vec![vec![0.0; 48]; 6]);
            let now = wbs_mxl::clock_position(wbs_mxl::current_tai_ns(), 48000, 480_000);
            f.write_head.store((now + 480_000 - 2832) % 480_000, Release);
            blocks(&f);
            let h = f.header();
            h.underrun_count + h.overrun_count
        };
        let pcm = vec![0u8; 2048 * 12];
        // The old way, in parts of 256 frames: one skip ahead (the next burst then skips back).
        assert_eq!(slips(&mut |f| (0..8).for_each(|_| write_planar(f, &vec![vec![0.0; 256]; 6]))), 1);
        assert_eq!(slips(&mut |f| write_planar(f, Burst::new(6).read(&mut Pipe(vec![pcm.clone()])).unwrap())), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A capture 72 ppm slow, in the bursts of the live Tap, for two hours: the writer stays within 25 ms of the clock
    /// (the limit is 50 ms). Why: without `Hold` it skips every 12 minutes.
    #[test]
    fn a_slow_capture_stays_on_the_clock() {
        let run = |held: bool| {
            let (mut h, mut head, mut came, mut worst) = (Hold::default(), 0.0f64, 0.0f64, 0.0f64);
            for k in 1..(7200.0 / 0.0427) as usize {
                // The time of this burst, up to 16 ms late, and the frames that the slow device made till then.
                let now = k as f64 * 0.0427 * 48000.0 + (k % 4) as f64 * 256.0;
                let n = (now * (1.0 - 72e-6)) - came;
                let block = [vec![0.0; n as usize]];
                came += block[0].len() as f64;
                head += if held { h.fit(&block)[0].len() } else { block[0].len() } as f64;
                h.wrote(head - now);
                worst = worst.max((head - now).abs());
            }
            worst / 48.0
        };
        assert!(run(false) > 50.0, "{}", run(false));
        assert!(run(true) < 25.0, "{}", run(true));
    }

    /// A 1 kHz tone through blocks made longer and shorter stays a clean tone, also where the blocks meet; a block that
    /// needs nothing is the same block.
    #[test]
    fn the_fit_is_clean() {
        for (mean, m) in [(-500.0, 2049), (500.0, 2047), (0.0, 2048)] {
            let mut h = Hold::default();
            let mut got = Vec::new();
            for k in 0..4 {
                h.mean = mean;
                let b = [(0..2048).map(|i| (std::f64::consts::TAU * (k * 2048 + i + 1) as f64 / 48.0).sin()).collect::<Vec<f64>>()];
                let o = h.fit(&b);
                assert_eq!(o[0].len(), m);
                if mean == 0.0 {
                    assert_eq!(o[0], b[0]);
                }
                got.extend_from_slice(&o[0]);
            }
            for (j, v) in got.iter().enumerate().skip(4) {
                let want = (std::f64::consts::TAU * (j + 1) as f64 * 2048.0 / m as f64 / 48.0).sin();
                assert!((v - want).abs() < 1e-3, "{m}: sample {j}: {v} for {want}");
            }
        }
    }
}
