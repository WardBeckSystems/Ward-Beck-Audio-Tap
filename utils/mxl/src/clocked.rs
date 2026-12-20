// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The clocked writer: a running cursor on the TAI (International Atomic Time) media clock, for a writer whose audio comes from a network.
//!
//! Why a separate file: the rule "write at a running cursor, never more than `HOLD_MILLISECONDS` from now" is one
//! job. The AES67 receivers (apps/receivers publish.rs) and the NDI (Network Device Interface) receivers (NDI.WBSps.ca rx.rs) use this one
//! copy of the rule (NDI.WBSps.ca#2).

use crate::{write_planar_at, MxlFlow};

/// A running cursor on the TAI media clock (samples since the epoch at the flow's rate), with a count of slips.
///
/// Why: audio from a network comes in bursts. The cursor keeps the samples one after the other in the ring, without
/// gaps. When the cursor is more than `HOLD_MILLISECONDS` from "now", it goes to "now", and that is one slip.
#[derive(Debug, Default, Clone)]
pub struct ClockedWriter {
    /// The media-clock sample where the next write starts. 0: not anchored yet.
    cursor: u64,
    /// The number of times that the cursor went back to "now" after it was anchored.
    pub slips: u64,
    /// Burst writers: the packets dropped because they came more than `HOLD_MILLISECONDS` ahead of the clock.
    pub drops: u64,
    /// Burst writers: the samples dropped or repeated, one at a time, to keep the cursor near the clock.
    pub slews: u64,
    /// Burst writers: the samples written since the last slew.
    since_slew: u64,
}

/// The most that the cursor may be from "now" before it goes back to "now", in milliseconds. It must stay under the flow's own
/// limit (`CLOCK_SLIP_MAXIMUM_SECONDS`, 50 milliseconds).
///
/// Why: with 100 milliseconds here and 50 milliseconds in `clock_head`, a cursor 50 … 100 milliseconds off was put back on the clock by the flow at
/// each packet, then the next packets went back to the cursor: the head of each receiver flow went back and forth.
/// 11.4 million clock corrections on wbs-network-ams81 in 13 h, and 598 jumps of the intercom in 8 h (Tap #62).
pub const HOLD_MILLISECONDS: u64 = 40;

/// The old name of `HOLD_MILLISECONDS`, kept while the Faders module (another repository) still reads it.
#[doc(hidden)]
pub const HOLD_MS: u64 = HOLD_MILLISECONDS;

/// A burst writer further than this from "now" (in milliseconds) drops or repeats one sample each `SLEW_EVERY_MILLISECONDS`.
///
/// Why: the sender's clock is not this computer's clock; a cursor that follows the sender drifts away from "now"
/// (24 ppm measured on the desk receiver, Tap #62). One sample in 10 milliseconds (0.2 %) cannot be heard, and it keeps the
/// cursor near the clock, so that it never needs a jump.
pub const SLEW_FROM_MILLISECONDS: u64 = 10;

/// The shortest time between two slews of a burst writer, in milliseconds of audio. Why: see `SLEW_FROM_MILLISECONDS`.
pub const SLEW_EVERY_MILLISECONDS: u64 = 10;

/// What a burst writer does with one packet (`ClockedWriter::burst`).
///
/// Why: the receiver writes the packet at `at`, with one sample less (`slew` -1), one more (+1), or not at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Burst {
    /// Write the packet at this media-clock sample, with `slew` samples more (+1) or less (-1) or as it is (0).
    At { at: u64, slew: i8 },
    /// Drop the packet: it is more than `HOLD_MILLISECONDS` ahead of the clock (a backlog after a stall).
    Drop,
}

/// Gives "now" on the TAI media clock at `rate` hertz, in samples since the epoch.
///
/// Why: the cursor and the flow's head use the same clock, so that a reader finds the samples at their time.
pub fn media_now(rate: u32) -> u64 {
    (crate::current_tai_ns() as u128 * rate as u128 / 1_000_000_000) as u64
}

impl ClockedWriter {
    /// Gives the media-clock position for a block of `n` samples that arrives at `now`, and moves the cursor past
    /// the block. A cursor more than `HOLD_MILLISECONDS` from `now − frame_count` goes back to `now − frame_count`.
    ///
    /// Why: a paced writer (`due`) keeps its blocks without gaps, and stays near "now". A burst writer uses `burst`.
    pub fn place(&mut self, now: u64, frame_count: usize, rate: u32) -> u64 {
        let live = now.saturating_sub(frame_count as u64);
        if self.cursor == 0 || self.cursor.abs_diff(live) > hold(rate) {
            if self.cursor != 0 {
                self.slips += 1;
            }
            self.cursor = live;
        }
        let at = self.cursor;
        self.cursor += frame_count as u64;
        at
    }

    /// Gives the most samples that a writer may `place` at `now` without its cursor going more than `HOLD_MILLISECONDS` ahead
    /// of `now` (no limit before the first block). A block of at most this many samples never sets the cursor back,
    /// and the flow never sets the head back either (`HOLD_MILLISECONDS` < `CLOCK_SLIP_MAXIMUM_SECONDS`).
    ///
    /// Why: a mixer mixes the frames that its clock input gives, and an input that came in a burst (a writer that
    /// rests 20 milliseconds on silence) put the head of the faders' auxiliary outputs more than 50 milliseconds ahead: the flow set it back to
    /// the clock, 9 … 20 milliseconds behind where it was, and each intercom reader held (Tap #62). The rest of the burst waits
    /// in the input for the next block.
    pub fn room(&self, now: u64, rate: u32) -> usize {
        if self.cursor == 0 {
            return usize::MAX;
        }
        (now + hold(rate)).saturating_sub(self.cursor) as usize
    }

    /// Gives the number of samples from the cursor to `now`: the samples that a paced writer must write now. A
    /// cursor that is not anchored, or more than `HOLD_MILLISECONDS` from `now`, goes back to `now − 5 ms` (a slip, after the
    /// first time).
    ///
    /// Why: a paced writer writes on the clock, not when the audio arrives. It asks this each tick and writes
    /// exactly that many samples, so that the ring gets `rate` samples each second.
    pub fn due(&mut self, now: u64, rate: u32) -> usize {
        let late = hold(rate);
        if self.cursor == 0 || now.saturating_sub(self.cursor) > late || self.cursor > now + late {
            if self.cursor != 0 {
                self.slips += 1;
            }
            self.cursor = now.saturating_sub(rate as u64 / 200);
        }
        now.saturating_sub(self.cursor) as usize
    }

    /// Writes `chans` into `flow` at the cursor (see `place`), with `now` as the time of the block's end.
    ///
    /// Why: a paced writer reads the clock one time each tick, and gives the same `now` to `due` and here.
    pub fn write_at(&mut self, flow: &MxlFlow, now: u64, channels: &[Vec<f64>]) {
        let frame_count = channels.iter().map(Vec::len).min().unwrap_or(0);
        if frame_count == 0 {
            return;
        }
        let at = self.place(now, frame_count, flow.sample_rate);
        write_planar_at(flow, at, channels);
    }

    /// Gives what to do with a packet of `n` samples that arrives at `now`: the place that follows the last packet,
    /// with one sample less or more when the cursor drifted more than `SLEW_FROM_MILLISECONDS` from `now − frame_count` (at most each
    /// `SLEW_EVERY_MILLISECONDS`). A cursor more than `HOLD_MILLISECONDS` behind goes forward to `now − frame_count` (a slip: the sender stopped);
    /// one more than `HOLD_MILLISECONDS` ahead drops the packet. The cursor never goes back.
    ///
    /// Why: a head that goes back makes each reader jump (Tap #62). Packets that come more than `HOLD_MILLISECONDS` early are a
    /// backlog after a stall of this computer; to drop them loses what is lost already, and keeps the head on the clock.
    pub fn burst(&mut self, now: u64, frame_count: usize, rate: u32) -> Burst {
        let live = now.saturating_sub(frame_count as u64);
        if self.cursor == 0 || self.cursor + hold(rate) < live {
            if self.cursor != 0 {
                self.slips += 1;
            }
            self.cursor = live;
            self.since_slew = 0;
        } else if self.cursor > live + hold(rate) {
            self.drops += 1;
            return Burst::Drop;
        }
        let (from, every) = (rate as u64 * SLEW_FROM_MILLISECONDS / 1000, rate as u64 * SLEW_EVERY_MILLISECONDS / 1000);
        self.since_slew += frame_count as u64;
        let slew = if frame_count > 1 && self.since_slew >= every && self.cursor.abs_diff(live) > from {
            self.since_slew = 0;
            self.slews += 1;
            if self.cursor > live { -1 } else { 1 }
        } else {
            0
        };
        let at = self.cursor;
        self.cursor += (frame_count as i64 + slew as i64) as u64;
        Burst::At { at, slew }
    }

    /// Writes `chans` (one packet) into `flow` after the last packet, on the clock's "now" (see `burst`).
    ///
    /// Why: a burst writer writes each packet when it arrives.
    pub fn write(&mut self, flow: &MxlFlow, channels: &[Vec<f64>]) {
        let frame_count = channels.iter().map(Vec::len).min().unwrap_or(0);
        if frame_count == 0 {
            return;
        }
        match self.burst(media_now(flow.sample_rate), frame_count, flow.sample_rate) {
            Burst::Drop => {}
            Burst::At { at, slew: 0 } => write_planar_at(flow, at, channels),
            Burst::At { at, slew } => {
                // One sample less (the last) or one more (the last again): no gap and no stale sample in the ring.
                let slewed_count = (frame_count as i64 + slew as i64) as usize;
                let slewed: Vec<Vec<f64>> = channels.iter().map(|channel| (0..slewed_count).map(|index| channel[index.min(frame_count - 1)]).collect()).collect();
                write_planar_at(flow, at, &slewed);
            }
        }
    }
}

/// Gives `HOLD_MILLISECONDS` in samples at `rate`.
fn hold(rate: u32) -> u64 {
    rate as u64 * HOLD_MILLISECONDS / 1000
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Why: packets that come in bursts (3 at once, then a wait) must go into the ring one after the other.
    #[test]
    fn bursts_are_contiguous() {
        let rate = 48000;
        let mut writer = ClockedWriter::default();
        let mut now = 1_000_000_000u64;
        let mut next = None;
        for burst in 0..50 {
            for _ in 0..3 {
                let at = writer.place(now + burst % 3 * 48, 48, rate);
                if let Some(expected) = next {
                    assert_eq!(at, expected);
                }
                next = Some(at + 48);
            }
            now += 144;
        }
        assert_eq!(writer.slips, 0);
    }

    /// Why: after a 200 milliseconds gap the cursor is 200 milliseconds in the past; it goes back to "now" one time.
    #[test]
    fn gap_reanchors_once() {
        let rate = 48000;
        let mut writer = ClockedWriter::default();
        let first_at = writer.place(1_000_000, 480, rate);
        assert_eq!(first_at, 1_000_000 - 480);
        let second_at = writer.place(1_000_000 + 480 + 9600, 480, rate);
        assert_eq!(second_at, 1_000_000 + 9600);
        assert_eq!(writer.slips, 1);
    }

    /// Why: a paced writer that asks each 5 milliseconds writes exactly the samples of 5 milliseconds, and a stall of 200 milliseconds is one slip.
    #[test]
    fn due_paces_and_slips() {
        let rate = 48000;
        let mut writer = ClockedWriter::default();
        let mut now = 5_000_000u64;
        assert_eq!(writer.due(now, rate), 240);
        assert_eq!(writer.place(now, 240, rate), now - 240);
        for _ in 0..10 {
            now += 240;
            let frame_count = writer.due(now, rate);
            assert_eq!(frame_count, 240);
            assert_eq!(writer.place(now, frame_count, rate), now - 240);
        }
        assert_eq!(writer.slips, 0);
        now += 9600;
        assert_eq!(writer.due(now, rate), 240);
        assert_eq!(writer.slips, 1);
    }

    /// Gives the end of the packet that `b` places (n samples), or None for a drop.
    fn end(burst: Burst, frame_count: usize) -> Option<u64> {
        match burst {
            Burst::At { at, slew } => Some(at + (frame_count as i64 + slew as i64) as u64),
            Burst::Drop => None,
        }
    }

    /// Why: the receivers' flows must never go back (Tap #62). A sender whose clock is 0.1 % fast stays within
    /// `SLEW_FROM_MILLISECONDS` + a little of "now" by slews alone: no slip, no drop, and the cursor only goes forward.
    #[test]
    fn a_fast_sender_is_slewed_not_set_back() {
        let rate = 48_000;
        let mut writer = ClockedWriter::default();
        let now = 10_000_000_000u64;
        let mut last = 0;
        // 10 minutes of 1 milliseconds packets, each 48.048 samples of the sender come in 48 of ours.
        let mut sender_time = 0.0f64;
        for _ in 0..600_000 {
            sender_time += 48.0 / 1.001;
            let sender_now = now + sender_time as u64;
            let Burst::At { at, slew } = writer.burst(sender_now, 48, rate) else { panic!("no drop") };
            assert!(at >= last, "the cursor never goes back");
            last = at + (48 + slew as i64) as u64;
            let off = last as i64 - sender_now as i64;
            assert!(off.unsigned_abs() <= hold(rate), "{off} samples from now");
        }
        assert_eq!((writer.slips, writer.drops), (0, 0));
        assert!(writer.slews > 0);
    }

    /// Why: after a stall of this computer, the backlog of packets comes at once. The first one late goes to "now";
    /// the rest, more than `HOLD_MILLISECONDS` ahead, are dropped: the head never goes back (Tap #62, before: it went back to the
    /// clock at each packet 50 … 100 milliseconds ahead).
    #[test]
    fn a_backlog_after_a_stall_is_dropped_not_set_back() {
        let rate = 48_000;
        let mut writer = ClockedWriter::default();
        let mut now = 10_000_000_000u64;
        let mut ends = Vec::new();
        for _ in 0..100 {
            now += 48;
            ends.extend(end(writer.burst(now, 48, rate), 48));
        }
        // 150 milliseconds stall: 150 packets wait in the socket, then all come in the same milliseconds.
        now += 150 * 48;
        for _ in 0..150 {
            ends.extend(end(writer.burst(now, 48, rate), 48));
        }
        assert_eq!(writer.slips, 1, "one jump forward to now");
        assert!(writer.drops > 100, "the backlog beyond HOLD_MILLISECONDS is dropped: {}", writer.drops);
        for _ in 0..1000 {
            now += 48;
            ends.extend(end(writer.burst(now, 48, rate), 48));
        }
        assert!(ends.windows(2).all(|pair| pair[1] > pair[0]), "the head only goes forward");
        assert!(ends.last().unwrap().abs_diff(now) <= hold(rate));
    }

    /// Why: a mixer that writes no more than `room` never puts its cursor back, whatever bursts its input gives
    /// (Tap #62: the faders' auxiliary outputs went back 9 … 20 milliseconds each time a burst put them more than 50 milliseconds ahead).
    #[test]
    fn room_keeps_a_bursty_mixer_from_going_back() {
        let rate = 48_000;
        let mut writer = ClockedWriter::default();
        assert_eq!(writer.room(1_000_000, rate), usize::MAX, "no limit before the first block");
        let mut now = 10_000_000_000u64;
        let (mut have, mut given, mut taken, mut end) = (0usize, 0usize, 0usize, None::<u64>);
        // Each 20 milliseconds a block. First the input gives 960 frames each time; then it gives the frames of 100 milliseconds at once,
        // at the start of the 100 milliseconds (an input that rests on silence and runs ahead of the clock).
        for block in 0..5000u64 {
            now += 960;
            let got = if block < 100 { 960 } else if block % 5 == 0 { 4800 } else { 0 };
            (have, given) = (have + got, given + got);
            let frame_count = have.min(4800).min(writer.room(now, rate));
            if frame_count == 0 {
                continue;
            }
            let at = writer.place(now, frame_count, rate);
            if let Some(previous_end) = end {
                assert!(at >= previous_end, "the cursor went back {} samples", previous_end - at);
            }
            assert!(at + frame_count as u64 <= now + hold(rate), "never more than HOLD_MILLISECONDS ahead");
            end = Some(at + frame_count as u64);
            (have, taken) = (have - frame_count, taken + frame_count);
        }
        assert_eq!(writer.slips, 0);
        assert!(given - taken <= 4800, "nothing lost: the rest waits in the input ({} frames)", given - taken);
    }

    /// Why: a writer that stays under `HOLD_MILLISECONDS` from the clock is never put back by the flow (`CLOCK_SLIP_MAXIMUM_SECONDS`).
    #[test]
    fn hold_is_inside_the_flow_limit() {
        assert!((HOLD_MILLISECONDS as f64) / 1000.0 < crate::CLOCK_SLIP_MAXIMUM_SECONDS);
    }
}
