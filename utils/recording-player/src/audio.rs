// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The audio thread: takes the orders, mixes one block of each player at the same samples of the media clock, and gives
//! the blocks to the output. It opens no file, allocates nothing, frees nothing, and waits for no lock of this crate.

use crate::bank::Shared;
use crate::mail::{Letters, Order};
use crate::stream::{Motion, Stream, CHUNK_FRAMES};
use crate::{BUS_RATE, MOST_BLOCK};
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// The fade of a stop and of a seek, so that they do not click: 5 milliseconds. A start has none: its first sample is exact.
const STOP_FADE: usize = BUS_RATE as usize / 200;
/// The time in which the gain of MATCH moves, and in which the comparison goes from one player to the other: 10 milliseconds.
const MOVE: usize = BUS_RATE as usize / 100;
/// The first block after a start or a stall of this thread.
const FIRST_BLOCK: u64 = BUS_RATE as u64 / 100;

/// Where the blocks go.
pub trait Output {
    /// Takes the block of player `place` whose first frame is sample `at` of the media clock: one list for each channel.
    /// The place after the last player is the comparison.
    fn write(&mut self, place: usize, at: u64, channels: &[Vec<f64>]);
}

/// A level that goes to its goal in a straight line.
#[derive(Clone, Copy, Debug)]
struct Glide {
    goal: f64,
    step: f64,
    left: usize,
}

impl Glide {
    fn at_rest(goal: f64) -> Glide {
        Glide { goal, step: 0.0, left: 0 }
    }

    /// Gives the level `frame` frames from now.
    fn level(&self, frame: usize) -> f64 {
        if frame < self.left { self.goal - self.step * (self.left - frame) as f64 } else { self.goal }
    }

    fn advance(&mut self, frame_count: usize) {
        self.left = self.left.saturating_sub(frame_count);
    }

    fn move_to(&mut self, goal: f64) {
        if goal != self.goal {
            *self = Glide { goal, step: (goal - self.level(0)) / MOVE as f64, left: MOVE };
        }
    }
}

/// What comes after the stream that is heard.
struct Next {
    stream: Arc<Stream>,
    at: u64,
    follows_clock: bool,
}

/// One player on the audio thread.
struct Voice {
    current: Option<Arc<Stream>>,
    next: Option<Next>,
    /// A stream that is done with and still has to go back in the mail.
    spent: Option<Arc<Stream>>,
    gain: Glide,
    /// The frames that are left of the fade of a stop.
    fade: Option<usize>,
    /// The level of this player in the comparison.
    weight: Glide,
    block: Vec<Vec<f64>>,
}

impl Voice {
    fn new(channel_count: usize) -> Voice {
        let block = (0..channel_count).map(|_| Vec::with_capacity(MOST_BLOCK)).collect();
        Voice { current: None, next: None, spent: None, gain: Glide::at_rest(1.0), fade: None, weight: Glide::at_rest(0.0), block }
    }

    /// Gives the stream that rolls.
    fn rolling(&self) -> Option<&Arc<Stream>> {
        self.current.as_ref().filter(|stream| stream.motion() == Motion::Rolling)
    }

    /// Takes the order and gives back what is done with.
    ///
    /// The control empties `returned` when it puts an order in, so there is room for both streams here.
    fn read(&mut self, letters: &mut Letters) {
        let Some(order) = letters.order.take() else {
            if self.spent.is_some() && letters.returned[0].is_none() {
                letters.returned[0] = self.spent.take();
            }
            return;
        };
        letters.returned[0] = self.spent.take();
        letters.returned[1] = self.next.take().map(|next| next.stream);
        match order {
            Order::Start { stream, at, follows_clock } => self.next = Some(Next { stream, at, follows_clock }),
            Order::Stop => self.fade = self.rolling().map(|_| self.fade.unwrap_or(STOP_FADE)),
        }
    }

    /// Moves the clock of this player by `samples`. Why: after a stall of the thread each player goes on where it was.
    fn shift(&mut self, samples: i64) {
        if let Some(stream) = self.rolling() {
            stream.anchor.store(stream.anchor.load(Ordering::Relaxed).wrapping_add_signed(samples), Ordering::Release);
        }
        if let Some(next) = &mut self.next {
            next.at = next.at.wrapping_add_signed(samples);
        }
    }

    /// Fills the block with the samples `from … from + frame_count - 1` of the media clock. Gives the number that came late.
    fn render(&mut self, from: u64, frame_count: usize) -> u64 {
        for channel in &mut self.block {
            channel.clear();
            channel.resize(frame_count, 0.0);
        }
        let switch = self.next.as_ref().map(|next| next.at.saturating_sub(from) as usize).filter(|place| *place < frame_count);
        let Some(switch) = switch else { return self.play(from, 0, frame_count) };
        let late = self.play(from, 0, switch);
        self.begin_next(from + switch as u64);
        late + self.play(from, switch, frame_count)
    }

    /// Goes on with the next stream at sample `at` of the media clock.
    fn begin_next(&mut self, at: u64) {
        let Some(next) = self.next.take() else { return };
        let first = next.stream.consumed.load(Ordering::Relaxed);
        next.stream.anchor.store(if next.follows_clock { next.at } else { at } - first, Ordering::Release);
        if next.follows_clock {
            self.gain.move_to(next.stream.gain());
        } else {
            self.gain = Glide::at_rest(next.stream.gain());
        }
        self.fade = None;
        next.stream.set_motion(Motion::Rolling);
        self.spent = self.current.replace(next.stream);
    }

    /// Adds the stream that rolls to the frames `place … end - 1` of the block, whose first frame is sample `from`.
    fn play(&mut self, from: u64, mut place: usize, end: usize) -> u64 {
        let Voice { current: Some(stream), gain, fade, block, .. } = self else { return 0 };
        let mut late = 0;
        if fade.is_none() {
            gain.move_to(stream.gain());
        }
        while place < end && stream.motion() == Motion::Rolling {
            let frame = from + place as u64 - stream.anchor.load(Ordering::Relaxed);
            let left = stream.route.length().map_or(u64::MAX, |length| length.saturating_sub(frame));
            let run = (end - place).min(CHUNK_FRAMES - (frame % CHUNK_FRAMES as u64) as usize).min(usize::try_from(left).unwrap_or(usize::MAX)).min(fade.unwrap_or(usize::MAX));
            if run > 0 {
                let level = |offset: usize| gain.level(offset) * fade.map_or(1.0, |left| (left - offset) as f64 / STOP_FADE as f64);
                let in_time = add(stream, frame, &mut block[..], place, run, level);
                // The silence of a fade is no loss: nobody asked for that sound any more.
                late += if in_time || fade.is_some() { 0 } else { run as u64 };
            }
            gain.advance(run);
            place += run;
            if let Some(left) = fade {
                // The place stays where the stop came, so that a play goes on from there.
                *left -= run;
                if *left == 0 || run == 0 {
                    stream.set_motion(Motion::Held);
                    *fade = None;
                }
                continue;
            }
            stream.consumed.store(frame + run as u64, Ordering::Release);
            if run as u64 == left {
                stream.set_motion(Motion::Ended);
            }
        }
        late
    }
}

/// Adds `run` frames of `stream` from `frame` on to `block` from `place` on. False: they were not read in time.
fn add(stream: &Stream, frame: u64, block: &mut [Vec<f64>], place: usize, run: usize, level: impl Fn(usize) -> f64) -> bool {
    for (channel, output) in block.iter_mut().enumerate().take(stream.channel_count) {
        let Some(samples) = stream.take(channel, frame) else { return false };
        for (offset, (output, sample)) in output[place..place + run].iter_mut().zip(samples).enumerate() {
            *output += sample * level(offset);
        }
    }
    true
}

/// The side of a bank that runs on the audio thread. There is one for each bank.
pub struct AudioSide {
    shared: Arc<Shared>,
    voices: Vec<Voice>,
    compared: Vec<Vec<f64>>,
    /// The next sample of the media clock that is written. None: before the first pass.
    cursor: Option<u64>,
}

impl AudioSide {
    pub(crate) fn new(shared: Arc<Shared>, player_count: usize, channel_count: usize) -> AudioSide {
        let voices: Vec<Voice> = (0..player_count).map(|_| Voice::new(channel_count)).collect();
        let compared = (0..channel_count).map(|_| Vec::with_capacity(MOST_BLOCK)).collect();
        AudioSide { shared, voices, compared, cursor: None }
    }

    /// Writes what is due until sample `now` of the media clock, at most [`MOST_BLOCK`] frames. Gives the number of frames.
    pub fn pass(&mut self, now: u64, output: &mut impl Output) -> usize {
        let from = self.follow_clock(now);
        let frame_count = now.saturating_sub(from).min(MOST_BLOCK as u64) as usize;
        if frame_count == 0 {
            return 0;
        }
        if let Some(mut letters) = self.shared.mail.try_open() {
            self.voices.iter_mut().zip(letters.iter_mut()).for_each(|(voice, letters)| voice.read(letters));
        }
        for (voice, late) in self.voices.iter_mut().zip(&self.shared.late) {
            let new = voice.render(from, frame_count);
            if new > 0 {
                late.fetch_add(new, Ordering::Relaxed);
            }
        }
        self.compare(frame_count);
        for (place, voice) in self.voices.iter().enumerate() {
            output.write(place, from, &voice.block);
        }
        output.write(self.voices.len(), from, &self.compared);
        self.cursor = Some(from + frame_count as u64);
        frame_count
    }

    /// Tells whether a player rolls or is about to. Why: a loop with nothing to play can rest longer.
    pub fn is_busy(&self) -> bool {
        self.voices.iter().any(|voice| voice.next.is_some() || voice.rolling().is_some())
    }

    /// Gives the sample at which the next block starts. When this thread was held up, or the clock was set, it is near
    /// `now`, and all players move by the same number.
    ///
    /// Why one block is the limit: each pass then ends at `now`. A ring of the Tap puts a block that ends more than 50
    /// milliseconds behind the clock at another place, so to catch up in more than one block would lose audio unseen.
    fn follow_clock(&mut self, now: u64) -> u64 {
        let near = now.saturating_sub(FIRST_BLOCK);
        let Some(cursor) = self.cursor else {
            self.cursor = Some(near);
            return near;
        };
        if now.abs_diff(cursor) <= MOST_BLOCK as u64 {
            return cursor;
        }
        let samples = near.wrapping_sub(cursor) as i64;
        self.voices.iter_mut().for_each(|voice| voice.shift(samples));
        self.shared.stalls.fetch_add(1, Ordering::Relaxed);
        self.cursor = Some(near);
        near
    }

    /// Mixes the comparison: the player that was chosen, and for a moment the one before it.
    fn compare(&mut self, frame_count: usize) {
        for channel in &mut self.compared {
            channel.clear();
            channel.resize(frame_count, 0.0);
        }
        let chosen = self.shared.chosen.load(Ordering::Acquire);
        for (player, voice) in self.voices.iter_mut().enumerate() {
            voice.weight.move_to(if player == chosen { 1.0 } else { 0.0 });
            if voice.weight.goal != 0.0 || voice.weight.left > 0 {
                for (output, input) in self.compared.iter_mut().zip(&voice.block) {
                    for (frame, (output, input)) in output.iter_mut().zip(input).enumerate() {
                        *output += input * voice.weight.level(frame);
                    }
                }
            }
            voice.weight.advance(frame_count);
        }
    }
}
