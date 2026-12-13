// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The network quality of a transmitter: GOOD, BAD or UGLY, and the impairments that make BAD and UGLY.
//!
//! Why a separate file: to impair the packets is one job, apart from the sender. sender.rs gives each packet to
//! `Impairment::step`; control.rs sets the quality; the tests check the odds.

use crate::PTIME_FRAMES;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};

/// How clean the packets of a transmitter are.
///
/// Why: the user tests how a receiver handles a bad network. POST /api/aes67 {"quality"} sets it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Quality {
    /// Each packet on time, as made.
    Good,
    /// A busy network: some packets lost, late, re-ordered or doubled.
    Bad,
    /// A broken network: loss bursts, late and re-ordered packets, doubles, wrong timestamps and damaged payloads.
    Ugly,
}

impl Quality {
    /// Each quality, in the order of its u8 value. Why: the sender reads the quality as a u8.
    pub const ALL: [Quality; 3] = [Quality::Good, Quality::Bad, Quality::Ugly];

    /// Gives "good", "bad" or "ugly". Why: the API and the SDP info.
    pub fn name(self) -> &'static str {
        match self {
            Quality::Good => "good",
            Quality::Bad => "bad",
            Quality::Ugly => "ugly",
        }
    }

    /// Reads "good", "bad" or "ugly" (any case). Why: POST /api/aes67 and /api/batch.
    pub fn parse(s: &str) -> Option<Quality> {
        Quality::ALL.into_iter().find(|q| q.name().eq_ignore_ascii_case(s.trim()))
    }

    /// Gives the quality of a u8 (values above 2 give Ugly). Why: the atomic of each transmitter holds a u8.
    pub(crate) fn from_u8(v: u8) -> Quality {
        Quality::ALL[(v as usize).min(2)]
    }

    /// Gives the odds for each packet: (loss, burst start, late, re-order, double, bad timestamp, damaged).
    /// Why: `Impairment::step` draws against them.
    fn odds(self) -> [f64; 7] {
        match self {
            Quality::Good => [0.0; 7],
            Quality::Bad => [0.005, 0.0, 0.003, 0.002, 0.001, 0.0, 0.0],
            Quality::Ugly => [0.03, 0.003, 0.02, 0.02, 0.01, 0.005, 0.005],
        }
    }
}

/// The counts of what the impairments did, packet by packet.
///
/// Why: the status of each transmitter shows them ("impairments"). The sender thread writes them without a lock.
#[derive(Default)]
pub struct ImpairStats {
    pub lost: AtomicU64,
    pub late: AtomicU64,
    pub reordered: AtomicU64,
    pub doubled: AtomicU64,
    pub bad_timestamp: AtomicU64,
    pub damaged: AtomicU64,
}

impl ImpairStats {
    /// Gives the counts as JSON. Why: the status of the transmitter.
    pub(crate) fn json(&self) -> Value {
        let g = |a: &AtomicU64| a.load(Ordering::Relaxed);
        json!({
            "lost": g(&self.lost), "late": g(&self.late), "reordered": g(&self.reordered),
            "doubled": g(&self.doubled), "bad_timestamp": g(&self.bad_timestamp), "damaged": g(&self.damaged),
        })
    }

    /// Sets each count to 0. Why: a start of the transmitter.
    pub(crate) fn reset(&self) {
        for a in [&self.lost, &self.late, &self.reordered, &self.doubled, &self.bad_timestamp, &self.damaged] {
            a.store(0, Ordering::Relaxed);
        }
    }
}

/// The network between a transmitter and its receivers.
///
/// Why: it takes each packet as made and gives what goes on the wire in this packet time: none, the packet, the
/// packet two times, or packets that it held before. It holds a late packet 3-40 ms, past the link offset of a
/// receiver.
pub struct Impairment {
    /// The frames in each packet. A wrong timestamp is wrong by whole packets.
    frames: usize,
    seed: u64,
    n: u64,
    burst: u32,
    /// (send at packet n, packet).
    held: Vec<(u64, Vec<u8>)>,
}

impl Impairment {
    /// Makes the network with a random seed, at 48 frames a packet. Why: each sender has its own random sequence.
    pub fn new(seed: u64) -> Self {
        Impairment { frames: PTIME_FRAMES, seed: seed | 1, n: 0, burst: 0, held: Vec::new() }
    }

    /// Sets the frames in each packet. Why: the wrong timestamps must be wrong by whole packets of this stream.
    pub fn with_frames(mut self, frames: usize) -> Self {
        self.frames = frames.max(1);
        self
    }

    /// Gives a random number in [0, 1) (xorshift). Why: the odds of each packet; no random crate is needed.
    fn rnd(&mut self) -> f64 {
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.seed = x;
        (x >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Gives a random integer in [lo, hi]. Why: the burst lengths, holds and offsets.
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + (self.rnd() * (hi - lo + 1) as f64) as u64 % (hi - lo + 1)
    }

    /// Takes one packet and gives what to send now. `Good` sends the packet as it is (and sends each packet that is
    /// still held).
    ///
    /// Why: the sender calls it for each packet, then sends each packet that it gives.
    pub fn step(&mut self, q: Quality, mut pkt: Vec<u8>, stats: &ImpairStats) -> Vec<Vec<u8>> {
        self.n += 1;
        let n = self.n;
        let mut out = Vec::new();
        // Held packets whose time has come go first (they are older).
        let mut k = 0;
        while k < self.held.len() {
            if self.held[k].0 <= n {
                out.push(self.held.remove(k).1);
            } else {
                k += 1;
            }
        }
        if q == Quality::Good {
            out.push(pkt);
            return out;
        }
        let [loss, burst, late, reorder, double, bad_ts, damaged] = q.odds();
        if self.burst > 0 {
            self.burst -= 1;
            stats.lost.fetch_add(1, Ordering::Relaxed);
            return out;
        }
        if self.rnd() < burst {
            self.burst = self.range(5, 50) as u32 - 1;
            stats.lost.fetch_add(1, Ordering::Relaxed);
            return out;
        }
        if self.rnd() < loss {
            stats.lost.fetch_add(1, Ordering::Relaxed);
            return out;
        }
        if pkt.len() >= 12 && self.rnd() < bad_ts {
            // The RTP timestamp is 1-10 ms wrong, in either direction.
            let ts = u32::from_be_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
            let off = (self.range(1, 10) * self.frames as u64) as u32;
            let ts = if self.rnd() < 0.5 { ts.wrapping_add(off) } else { ts.wrapping_sub(off) };
            pkt[4..8].copy_from_slice(&ts.to_be_bytes());
            stats.bad_timestamp.fetch_add(1, Ordering::Relaxed);
        }
        if pkt.len() > 12 && self.rnd() < damaged {
            // A run of payload bytes is scrambled (full-scale clicks in the audio).
            let len = pkt.len() - 12;
            let start = 12 + self.range(0, len as u64 - 1) as usize;
            let run = self.range(3, 24).min((pkt.len() - start) as u64) as usize;
            for i in 0..run {
                pkt[start + i] = (self.rnd() * 256.0) as u8;
            }
            stats.damaged.fetch_add(1, Ordering::Relaxed);
        }
        if self.rnd() < late {
            let hold = if q == Quality::Ugly { self.range(5, 40) } else { self.range(3, 5) };
            self.held.push((n + hold, pkt));
            stats.late.fetch_add(1, Ordering::Relaxed);
            return out;
        }
        if self.rnd() < reorder {
            self.held.push((n + 1, pkt)); // It goes out after the next packet.
            stats.reordered.fetch_add(1, Ordering::Relaxed);
            return out;
        }
        if self.rnd() < double {
            out.push(pkt.clone());
            stats.doubled.fetch_add(1, Ordering::Relaxed);
        }
        out.push(pkt);
        out
    }
}
