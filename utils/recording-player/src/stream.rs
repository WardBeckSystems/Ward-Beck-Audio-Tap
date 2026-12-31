// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The audio of one run of a player, between its reading thread and the audio thread.
//!
//! A run is a [`Route`]: from one sample on, to the end or round a loop. Its frames are counted from 0 in the order they
//! are heard. The memory is a ring of chunks, and each chunk carries its number. The audio thread takes a chunk only when
//! it has the number that is due. The reading thread writes over a chunk only when the audio thread is past it
//! (`consumed`). So neither waits, and old audio cannot be heard. A seek makes a new stream: nothing of the old one is
//! left in it.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

/// The frames of one chunk.
pub(crate) const CHUNK_FRAMES: usize = 1024;
/// The chunks that are read ahead: four seconds.
const CHUNKS: usize = (crate::BUS_RATE as usize * 4).div_ceil(CHUNK_FRAMES);
/// The chunks that are read before a start: a quarter of a second.
const CHUNKS_BEFORE_START: u64 = (crate::BUS_RATE as u64 / 4).div_ceil(CHUNK_FRAMES as u64);

/// The part of a programme that is played again and again; positions from its first sample, `end` is not in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Turn {
    pub start: u64,
    pub end: u64,
}

/// Which sample of the programme is heard at each frame of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Route {
    /// The first position that is heard.
    pub start: u64,
    /// The length of the programme.
    pub sample_count: u64,
    /// `start` is before its end.
    pub turn: Option<Turn>,
}

impl Route {
    /// Gives the number of frames of the run. None: it does not end.
    pub fn length(&self) -> Option<u64> {
        if self.turn.is_some() { None } else { Some(self.sample_count - self.start) }
    }

    /// Gives the position that is heard at `frame`. At and after the end it is the length of the programme.
    pub fn position(&self, frame: u64) -> u64 {
        match self.turn {
            None => (self.start + frame).min(self.sample_count),
            Some(turn) if self.start + frame < turn.end => self.start + frame,
            Some(turn) => turn.start + (self.start + frame - turn.end) % (turn.end - turn.start),
        }
    }

    /// Gives how many frames from `frame` on are beside each other in the programme.
    pub fn straight(&self, frame: u64) -> u64 {
        self.turn.map_or(self.sample_count, |turn| turn.end) - self.position(frame)
    }
}

/// What the audio thread does with a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Motion {
    Held = 0,
    Rolling = 1,
    Ended = 2,
}

struct Slot {
    /// The number of the chunk, plus one. 0: nothing that can be used.
    number: AtomicU64,
    /// One channel after the other, each `CHUNK_FRAMES` long. The bits of a 32-bit float, in which 24-bit audio is exact.
    samples: Box<[AtomicU32]>,
}

pub(crate) struct Stream {
    pub route: Route,
    pub channel_count: usize,
    slots: Vec<Slot>,
    /// The first frame that the audio thread can still ask for.
    pub consumed: AtomicU64,
    /// The media clock sample of frame 0, while it rolls.
    pub anchor: AtomicU64,
    motion: AtomicU8,
    /// The frame after the last one that was read.
    pub read_to: AtomicU64,
    /// Enough was read for a start.
    pub ready: AtomicBool,
    /// The last read failed.
    pub failed: AtomicBool,
    /// The bits of the factor of MATCH, a 64-bit float.
    gain: AtomicU64,
}

impl Stream {
    pub fn new(route: Route, channel_count: usize, gain: f64) -> Stream {
        let slot = || Slot { number: AtomicU64::new(0), samples: (0..channel_count * CHUNK_FRAMES).map(|_| AtomicU32::new(0)).collect() };
        // A short run needs no more room than its length.
        let needed = route.length().map_or(CHUNKS, |length| length.div_ceil(CHUNK_FRAMES as u64).min(CHUNKS as u64) as usize);
        Stream {
            route,
            channel_count,
            slots: (0..needed.max(1)).map(|_| slot()).collect(),
            consumed: AtomicU64::new(0),
            anchor: AtomicU64::new(0),
            motion: AtomicU8::new(Motion::Held as u8),
            read_to: AtomicU64::new(0),
            ready: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            gain: AtomicU64::new(gain.to_bits()),
        }
    }

    pub fn gain(&self) -> f64 { f64::from_bits(self.gain.load(Ordering::Relaxed)) }
    pub fn set_gain(&self, gain: f64) { self.gain.store(gain.to_bits(), Ordering::Relaxed); }
    pub fn set_motion(&self, motion: Motion) { self.motion.store(motion as u8, Ordering::Release); }

    pub fn motion(&self) -> Motion {
        match self.motion.load(Ordering::Acquire) {
            1 => Motion::Rolling,
            2 => Motion::Ended,
            _ => Motion::Held,
        }
    }

    /// Gives the position in the programme of the next sample that is heard.
    pub fn position(&self) -> u64 {
        self.route.position(self.consumed.load(Ordering::Acquire))
    }

    fn slot(&self, chunk: u64) -> &Slot {
        &self.slots[(chunk % self.slots.len() as u64) as usize]
    }

    /// Reading thread: tells whether chunk `chunk` has a place: the audio thread is past the one that stands there.
    pub fn has_room(&self, chunk: u64) -> bool {
        chunk < self.first_wanted() + self.slots.len() as u64
    }

    /// Gives the first chunk that the audio thread can still ask for.
    pub fn first_wanted(&self) -> u64 {
        self.consumed.load(Ordering::Acquire) / CHUNK_FRAMES as u64
    }

    /// Tells whether `chunk` is after the end of the run.
    pub fn is_after_end(&self, chunk: u64) -> bool {
        self.route.length().is_some_and(|length| chunk * CHUNK_FRAMES as u64 >= length)
    }

    /// Reading thread: puts `samples` in the place of chunk `chunk`, which has room.
    pub fn put(&self, chunk: u64, samples: &[f32]) {
        let slot = self.slot(chunk);
        slot.number.store(0, Ordering::Release);
        for (place, sample) in slot.samples.iter().zip(samples) {
            place.store(sample.to_bits(), Ordering::Relaxed);
        }
        slot.number.store(chunk + 1, Ordering::Release);
        self.read_to.store((chunk + 1) * CHUNK_FRAMES as u64, Ordering::Release);
        if chunk + 1 >= self.first_wanted() + CHUNKS_BEFORE_START || self.is_after_end(chunk + 1) {
            self.ready.store(true, Ordering::Release);
        }
    }

    /// Audio thread: gives the samples of `channel` from `frame` to the end of its chunk. None: they were not read in time.
    pub fn take(&self, channel: usize, frame: u64) -> Option<impl Iterator<Item = f64> + '_> {
        let (chunk, place) = (frame / CHUNK_FRAMES as u64, (frame % CHUNK_FRAMES as u64) as usize);
        let slot = self.slot(chunk);
        let samples = &slot.samples[channel * CHUNK_FRAMES + place..(channel + 1) * CHUNK_FRAMES];
        (slot.number.load(Ordering::Acquire) == chunk + 1).then(|| samples.iter().map(|sample| f64::from(f32::from_bits(sample.load(Ordering::Relaxed)))))
    }
}
