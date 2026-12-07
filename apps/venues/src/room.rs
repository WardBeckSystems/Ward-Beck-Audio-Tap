// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The STUDIO's room: a small live room's reverb (four damped combs and two all-passes a side, the sides tuned apart
//! so the room is wide), fed by what each position sends for its depth (pan.rs room_send).

/// Comb and all-pass lengths at 48 kHz, left; the right a little longer.
const COMBS: [usize; 4] = [1557, 1617, 1491, 1422];
const ALLPASS: [usize; 2] = [556, 441];
const SPREAD: usize = 23;
/// a small room: short decay, dark walls
const FEEDBACK: f32 = 0.72;
const DAMP: f32 = 0.35;
const GAIN: f32 = 0.06;

struct Comb {
    buf: Vec<f32>,
    i: usize,
    low: f32,
}

impl Comb {
    fn new(n: usize) -> Comb {
        Comb { buf: vec![0.0; n], i: 0, low: 0.0 }
    }
    fn run(&mut self, x: f32) -> f32 {
        let y = self.buf[self.i];
        self.low = y * (1.0 - DAMP) + self.low * DAMP;
        self.buf[self.i] = x + self.low * FEEDBACK;
        self.i = (self.i + 1) % self.buf.len();
        y
    }
}

struct AllPass {
    buf: Vec<f32>,
    i: usize,
}

impl AllPass {
    fn run(&mut self, x: f32) -> f32 {
        let b = self.buf[self.i];
        self.buf[self.i] = x + b * 0.5;
        self.i = (self.i + 1) % self.buf.len();
        b - x
    }
}

struct Side {
    combs: Vec<Comb>,
    aps: Vec<AllPass>,
}

impl Side {
    fn new(extra: usize) -> Side {
        Side {
            combs: COMBS.iter().map(|n| Comb::new(n + extra)).collect(),
            aps: ALLPASS.iter().map(|n| AllPass { buf: vec![0.0; n + extra], i: 0 }).collect(),
        }
    }
    fn run(&mut self, x: f32) -> f32 {
        let mut y = self.combs.iter_mut().map(|c| c.run(x)).sum::<f32>();
        for a in &mut self.aps {
            y = a.run(y);
        }
        y
    }
}

pub struct Room {
    l: Side,
    r: Side,
}

impl Default for Room {
    fn default() -> Self {
        Room { l: Side::new(0), r: Side::new(SPREAD) }
    }
}

impl Room {
    /// The room for one block of send: (left, right).
    pub fn run(&mut self, send: &[f64]) -> (Vec<f64>, Vec<f64>) {
        send.iter().map(|x| {
            let x = *x as f32 * GAIN;
            (self.l.run(x) as f64, self.r.run(x) as f64)
        }).unzip()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_clap_rings_and_dies() {
        let mut r = super::Room::default();
        let mut x = vec![0.0; 48_000 * 3];
        x[0] = 1.0;
        let (l, _) = r.run(&x);
        let e = |s: &[f64]| s.iter().map(|v| v * v).sum::<f64>();
        assert!(e(&l[..24_000]) > 0.0, "it rings");
        assert!(e(&l[120_000..]) < e(&l[..24_000]) * 1e-3, "and dies");
    }
}
