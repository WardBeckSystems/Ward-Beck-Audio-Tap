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

    /// Gives "good", "bad" or "ugly". Why: the API (Application Programming Interface) and the SDP (Session Description Protocol) information.
    pub fn name(self) -> &'static str {
        match self {
            Quality::Good => "good",
            Quality::Bad => "bad",
            Quality::Ugly => "ugly",
        }
    }

    /// Reads "good", "bad" or "ugly" (any case). Why: POST /api/aes67 and /api/batch.
    pub fn parse(text: &str) -> Option<Quality> {
        Quality::ALL.into_iter().find(|quality| quality.name().eq_ignore_ascii_case(text.trim()))
    }

    /// Gives the quality of a u8 (values above 2 give Ugly). Why: the atomic of each transmitter holds a u8.
    pub(crate) fn from_number(number: u8) -> Quality {
        Quality::ALL[(number as usize).min(2)]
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
pub struct ImpairmentCounts {
    pub lost: AtomicU64,
    pub late: AtomicU64,
    pub reordered: AtomicU64,
    pub doubled: AtomicU64,
    pub bad_timestamp: AtomicU64,
    pub damaged: AtomicU64,
}

impl ImpairmentCounts {
    /// Gives the counts as JSON (JavaScript Object Notation). Why: the status of the transmitter.
    pub(crate) fn json(&self) -> Value {
        let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        json!({
            "lost": load(&self.lost), "late": load(&self.late), "reordered": load(&self.reordered),
            "doubled": load(&self.doubled), "bad_timestamp": load(&self.bad_timestamp), "damaged": load(&self.damaged),
        })
    }

    /// Sets each count to 0. Why: a start of the transmitter.
    pub(crate) fn reset(&self) {
        for counter in [&self.lost, &self.late, &self.reordered, &self.doubled, &self.bad_timestamp, &self.damaged] {
            counter.store(0, Ordering::Relaxed);
        }
    }
}

/// The network between a transmitter and its receivers.
///
/// Why: it takes each packet as made and gives what goes on the wire in this packet time: none, the packet, the
/// packet two times, or packets that it held before. It holds a late packet 3-40 milliseconds, past the link offset of a
/// receiver.
pub struct Impairment {
    /// The frames in each packet. A wrong timestamp is wrong by whole packets.
    frames: usize,
    seed: u64,
    packet_number: u64,
    burst: u32,
    /// (send at packet n, packet).
    held: Vec<(u64, Vec<u8>)>,
}

impl Impairment {
    /// Makes the network with a random seed, at 48 frames a packet. Why: each sender has its own random sequence.
    pub fn new(seed: u64) -> Self {
        Impairment { frames: PTIME_FRAMES, seed: seed | 1, packet_number: 0, burst: 0, held: Vec::new() }
    }

    /// Sets the frames in each packet. Why: the wrong timestamps must be wrong by whole packets of this stream.
    pub fn with_frames(mut self, frames: usize) -> Self {
        self.frames = frames.max(1);
        self
    }

    /// Gives a random number in [0, 1) (xorshift). Why: the odds of each packet; no random crate is needed.
    fn random_fraction(&mut self) -> f64 {
        let mut state = self.seed;
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        self.seed = state;
        (state >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Gives a random integer in [low, high]. Why: the burst lengths, holds and offsets.
    fn range(&mut self, lowest: u64, highest: u64) -> u64 {
        lowest + (self.random_fraction() * (highest - lowest + 1) as f64) as u64 % (highest - lowest + 1)
    }

    /// Takes one packet and gives what to send now. `Good` sends the packet as it is (and sends each packet that is
    /// still held).
    ///
    /// Why: the sender calls it for each packet, then sends each packet that it gives.
    pub fn step(&mut self, quality: Quality, mut packet: Vec<u8>, stats: &ImpairmentCounts) -> Vec<Vec<u8>> {
        self.packet_number += 1;
        let packet_number = self.packet_number;
        let mut out = Vec::new();
        // Held packets whose time has come go first (they are older).
        let mut held_index = 0;
        while held_index < self.held.len() {
            if self.held[held_index].0 <= packet_number {
                out.push(self.held.remove(held_index).1);
            } else {
                held_index += 1;
            }
        }
        if quality == Quality::Good {
            out.push(packet);
            return out;
        }
        let [loss, burst, late, reorder, double, bad_timestamp, damaged] = quality.odds();
        if self.burst > 0 {
            self.burst -= 1;
            stats.lost.fetch_add(1, Ordering::Relaxed);
            return out;
        }
        if self.random_fraction() < burst {
            self.burst = self.range(5, 50) as u32 - 1;
            stats.lost.fetch_add(1, Ordering::Relaxed);
            return out;
        }
        if self.random_fraction() < loss {
            stats.lost.fetch_add(1, Ordering::Relaxed);
            return out;
        }
        if packet.len() >= 12 && self.random_fraction() < bad_timestamp {
            // The RTP (Real-time Transport Protocol) timestamp is 1-10 milliseconds wrong, in either direction.
            let timestamp = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
            let offset = (self.range(1, 10) * self.frames as u64) as u32;
            let timestamp = if self.random_fraction() < 0.5 { timestamp.wrapping_add(offset) } else { timestamp.wrapping_sub(offset) };
            packet[4..8].copy_from_slice(&timestamp.to_be_bytes());
            stats.bad_timestamp.fetch_add(1, Ordering::Relaxed);
        }
        if packet.len() > 12 && self.random_fraction() < damaged {
            // A run of payload bytes is scrambled (full-scale clicks in the audio).
            let payload_length = packet.len() - 12;
            let start = 12 + self.range(0, payload_length as u64 - 1) as usize;
            let run = self.range(3, 24).min((packet.len() - start) as u64) as usize;
            for byte_index in 0..run {
                packet[start + byte_index] = (self.random_fraction() * 256.0) as u8;
            }
            stats.damaged.fetch_add(1, Ordering::Relaxed);
        }
        if self.random_fraction() < late {
            let hold = if quality == Quality::Ugly { self.range(5, 40) } else { self.range(3, 5) };
            self.held.push((packet_number + hold, packet));
            stats.late.fetch_add(1, Ordering::Relaxed);
            return out;
        }
        if self.random_fraction() < reorder {
            self.held.push((packet_number + 1, packet)); // It goes out after the next packet.
            stats.reordered.fetch_add(1, Ordering::Relaxed);
            return out;
        }
        if self.random_fraction() < double {
            out.push(packet.clone());
            stats.doubled.fetch_add(1, Ordering::Relaxed);
        }
        out.push(packet);
        out
    }
}
