// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sample rate of the sender of an RTP (Real-time Transport Protocol) stream against the clock of this computer
//! (XTM.WBSps.ca#280).
//!
//! Why a separate file: the flow of a network receiver cannot show it. The receiver drops and repeats samples to
//! stay on the media clock, so the drift of its flow reads near zero (wbs-aoip flow_clock.rs). The RTP time stamp of
//! each packet counts the samples of the sender; against the TAI (International Atomic Time) time of the packet's
//! arrival, its slope is the rate of the sender. A lost packet changes nothing: the time stamp counts on.
//!
//! The rule is the one of flow_clock.rs: the least squares line over 2 to 10 minutes, and no number while the two
//! halves of the window disagree. rtp.rs gives each packet to `take`; point.rs tells `parts_per_million` as
//! `sender_drift_parts_per_million`.

use std::collections::VecDeque;

/// The seconds of samples that are kept: ten minutes, one sample for each second.
const SAMPLES_KEPT: usize = 600;
/// The shortest span of samples that gives a rate.
///
/// Why: a packet comes some hundreds of microseconds late. Over 2 minutes that is a few parts per million.
const SHORTEST_WINDOW_SECONDS: f64 = 120.0;
/// A step of the sender's time against the arrival time that is larger than this starts the measurement again.
///
/// Why: a sender that starts again takes a new time stamp, and a stream that stops for a while is not one stream.
const JUMP_SECONDS: f64 = 0.5;
/// The most that the rate of each half of the window may differ from the rate of the whole window, in parts per
/// million. Why: a step under JUMP_SECONDS (a new network path) fits a line; one half then shows no such slope.
const HALVES_AGREE_PARTS_PER_MILLION: f64 = 5.0;
/// A stream whose last packet is older than this has no rate now.
const STALE_NANOSECONDS: u64 = 10_000_000_000;

/// The rate of one sender, from the RTP time stamps of its packets.
#[derive(Debug, Default)]
pub(crate) struct SenderRate {
    sample_rate: u32,
    /// The last RTP time stamp, and the samples that the sender counted since the first packet.
    last_timestamp: Option<u32>,
    sent_samples: i64,
    first_arrival_nanoseconds: u64,
    last_arrival_nanoseconds: u64,
    /// The whole second of the newest sample, counted from the first packet.
    newest_second: u64,
    /// (arrival in seconds since the first packet, the sender's time less the arrival time in seconds): for each
    /// second the packet that came least late, oldest first.
    offsets: VecDeque<(f64, f64)>,
}

impl SenderRate {
    /// Takes one packet: its RTP time stamp, the TAI time of its arrival, and the sample rate of the stream.
    pub(crate) fn take(&mut self, timestamp: u32, arrival_nanoseconds: u64, sample_rate: u32) {
        if sample_rate == 0 {
            return;
        }
        let Some(last_timestamp) = self.last_timestamp.filter(|_| self.sample_rate == sample_rate && arrival_nanoseconds >= self.first_arrival_nanoseconds) else {
            self.start(timestamp, arrival_nanoseconds, sample_rate);
            return;
        };
        // The time stamp goes round at 2^32: the difference as a signed number is right for a late packet too.
        let sent_samples = self.sent_samples + i64::from(timestamp.wrapping_sub(last_timestamp) as i32);
        let arrival_seconds = (arrival_nanoseconds - self.first_arrival_nanoseconds) as f64 / 1e9;
        let offset_seconds = sent_samples as f64 / f64::from(sample_rate) - arrival_seconds;
        if self.offsets.back().is_some_and(|(_, newest_offset)| (offset_seconds - newest_offset).abs() > JUMP_SECONDS) {
            self.start(timestamp, arrival_nanoseconds, sample_rate);
            return;
        }
        (self.last_timestamp, self.sent_samples, self.last_arrival_nanoseconds) = (Some(timestamp), sent_samples, arrival_nanoseconds);
        let second = arrival_seconds as u64;
        match self.offsets.back_mut().filter(|_| second == self.newest_second) {
            // The network only makes a packet late, so the largest offset of a second holds the least delay.
            Some(newest) if offset_seconds > newest.1 => *newest = (arrival_seconds, offset_seconds),
            Some(_) => {}
            None => {
                self.newest_second = second;
                self.offsets.push_back((arrival_seconds, offset_seconds));
                while self.offsets.len() > SAMPLES_KEPT {
                    self.offsets.pop_front();
                }
            }
        }
    }

    /// Starts the measurement with this packet as the first.
    fn start(&mut self, timestamp: u32, arrival_nanoseconds: u64, sample_rate: u32) {
        *self = SenderRate {
            sample_rate,
            last_timestamp: Some(timestamp),
            first_arrival_nanoseconds: arrival_nanoseconds,
            last_arrival_nanoseconds: arrival_nanoseconds,
            offsets: VecDeque::from([(0.0, 0.0)]),
            ..SenderRate::default()
        };
    }

    /// Gives the seconds that the kept samples span.
    fn window_seconds(&self) -> f64 {
        match (self.offsets.front(), self.offsets.back()) {
            (Some(first), Some(last)) => last.0 - first.0,
            _ => 0.0,
        }
    }

    /// Gives how fast the sender's sample clock runs against the clock of this computer at `now_nanoseconds` (TAI),
    /// in parts per million (positive: the sender is fast). None until the samples span SHORTEST_WINDOW_SECONDS,
    /// while the two halves of them disagree, and when the stream stopped.
    pub(crate) fn parts_per_million(&self, now_nanoseconds: u64) -> Option<f64> {
        if now_nanoseconds.saturating_sub(self.last_arrival_nanoseconds) > STALE_NANOSECONDS || self.window_seconds() < SHORTEST_WINDOW_SECONDS {
            return None;
        }
        let middle = self.offsets.len() / 2;
        let whole = slope_parts_per_million(self.offsets.iter())?;
        let agrees = |half: Option<f64>| half.is_some_and(|half| (half - whole).abs() <= HALVES_AGREE_PARTS_PER_MILLION);
        (agrees(slope_parts_per_million(self.offsets.iter().take(middle))) && agrees(slope_parts_per_million(self.offsets.iter().skip(middle)))).then(|| (whole * 10.0).round() / 10.0)
    }
}

/// Gives the slope of the least squares line through (time, offset) samples, in parts per million. None for fewer
/// than two times.
fn slope_parts_per_million<'a>(samples: impl Iterator<Item = &'a (f64, f64)> + Clone) -> Option<f64> {
    let count = samples.clone().count() as f64;
    let mean_time = samples.clone().map(|(time, _)| time).sum::<f64>() / count;
    let mean_offset = samples.clone().map(|(_, offset)| offset).sum::<f64>() / count;
    let (above, below) = samples.fold((0.0, 0.0), |(above, below), (time, offset)| {
        let from_mean = time - mean_time;
        (above + from_mean * (offset - mean_offset), below + from_mean * from_mean)
    });
    (below > 0.0).then(|| above / below * 1e6)
}

/// The unit tests of the sender's rate.
#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    /// The samples of one packet: 1 millisecond.
    const PACKET: u64 = 48;
    const START_NANOSECONDS: u64 = 1_000_000_000_000_000_000;

    /// Gives the TAI time at which packet `number` of a sender that runs `parts_per_million` fast comes, `late`
    /// nanoseconds after it left.
    fn arrival(number: u64, parts_per_million: f64, late: u64) -> u64 {
        let sender_seconds = (number * PACKET) as f64 / f64::from(RATE);
        START_NANOSECONDS + (sender_seconds / (1.0 + parts_per_million / 1e6) * 1e9) as u64 + late
    }

    /// Feeds the packets `from..to` of a sender whose first time stamp is `first_timestamp`. Each third packet is 300
    /// microseconds late, and `lost` tells the packets that never come.
    fn feed(rate: &mut SenderRate, packets: std::ops::Range<u64>, first_timestamp: u32, parts_per_million: f64, lost: impl Fn(u64) -> bool) {
        for number in packets.filter(|number| !lost(*number)) {
            let late = if number % 3 == 0 { 300_000 } else { 20_000 };
            rate.take(first_timestamp.wrapping_add((number * PACKET) as u32), arrival(number, parts_per_million, late), RATE);
        }
    }

    #[test]
    fn a_fast_sender_shows_its_rate_after_the_window() {
        let mut rate = SenderRate::default();
        feed(&mut rate, 0..100_000, 7, 100.0, |_| false);
        assert_eq!(rate.parts_per_million(arrival(100_000, 100.0, 0)), None, "100 seconds: the window is too short");
        feed(&mut rate, 100_000..300_000, 7, 100.0, |_| false);
        let measured = rate.parts_per_million(arrival(300_000, 100.0, 0)).unwrap();
        assert!((measured - 100.0).abs() <= 0.5, "{measured}");
    }

    #[test]
    fn a_slow_sender_reads_negative_and_lost_packets_change_nothing() {
        let mut rate = SenderRate::default();
        // one packet in 50 is lost, and once 200 packets after each other
        feed(&mut rate, 0..200_000, 7, -24.0, |number| number % 50 == 49 || (90_000..90_200).contains(&number));
        let measured = rate.parts_per_million(arrival(200_000, -24.0, 0)).unwrap();
        assert!((measured + 24.0).abs() <= 0.5, "{measured}");
    }

    #[test]
    fn the_time_stamp_goes_round_with_no_step() {
        let mut rate = SenderRate::default();
        // the time stamp passes 2^32 after 10 seconds
        feed(&mut rate, 0..200_000, u32::MAX - 480_000, 0.0, |_| false);
        let measured = rate.parts_per_million(arrival(200_000, 0.0, 0)).unwrap();
        assert!(measured.abs() <= 0.5, "{measured}");
    }

    #[test]
    fn a_sender_that_starts_again_and_a_stopped_stream_give_no_rate() {
        let mut rate = SenderRate::default();
        feed(&mut rate, 0..200_000, 7, 0.0, |_| false);
        assert!(rate.parts_per_million(arrival(200_000, 0.0, 0)).is_some());
        assert_eq!(rate.parts_per_million(arrival(200_000, 0.0, 0) + STALE_NANOSECONDS + 1_000_000_000), None, "the stream stopped");
        // a new time stamp base: the sender started again
        feed(&mut rate, 200_000..200_010, 1_000_000_000, 0.0, |_| false);
        assert_eq!(rate.parts_per_million(arrival(200_010, 0.0, 0)), None);
        assert!(rate.window_seconds() < 1.0);
        rate.take(5, START_NANOSECONDS, 0);
        rate.take(5, START_NANOSECONDS, 44_100);
        assert_eq!((rate.sample_rate, rate.offsets.len()), (44_100, 1), "a new rate starts again");
    }

    #[test]
    fn a_step_of_the_path_is_not_read_as_a_rate() {
        let mut rate = SenderRate::default();
        // after 75 seconds each packet comes 15 milliseconds later: a new path, not a slow sender
        for number in 0..150_000u64 {
            let late = if number < 75_000 { 20_000 } else { 15_020_000 };
            rate.take((number * PACKET) as u32, arrival(number, 0.0, late), RATE);
        }
        assert_eq!(rate.parts_per_million(arrival(150_000, 0.0, 0)), None);
    }
}
