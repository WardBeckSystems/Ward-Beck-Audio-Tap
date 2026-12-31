// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The reading thread of one player: it reads and decodes ahead of the audio thread. Each player has its own, so that a
//! slow disk of one holds up no other.

use crate::library::{Programme, ProgrammeFacts};
use crate::mail::lock;
use crate::stream::{Stream, CHUNK_FRAMES};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How long the thread rests when the memory is full.
const REST: Duration = Duration::from_millis(20);
/// How long it waits before it tries a read again that failed.
const TRY_AGAIN: Duration = Duration::from_millis(250);
/// The time between two looks whether the file is still in its place.
const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// What the thread has to read.
#[derive(Default)]
pub(crate) struct Job {
    /// None: go on with the programme that is there.
    pub programme: Option<Programme>,
    /// None: nothing is to be read.
    pub stream: Option<Arc<Stream>>,
}

/// Where the control puts the next job.
#[derive(Default)]
pub(crate) struct Desk {
    job: Mutex<Option<Job>>,
    changed: Condvar,
    /// The file is not where it was found.
    pub moved: AtomicBool,
}

impl Desk {
    /// Control: gives a new job in place of the one before it.
    pub fn put(&self, mut job: Job) {
        let mut place = lock(&self.job);
        // The thread did not take the programme yet: this job is for that one.
        if job.stream.is_some() && job.programme.is_none() {
            job.programme = place.take().and_then(|before| before.programme);
        }
        *place = Some(job);
        self.changed.notify_one();
    }

    fn wait(&self, time: Duration) {
        let place = lock(&self.job);
        if place.is_none() {
            drop(self.changed.wait_timeout(place, time));
        }
    }
}

/// What one step did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// There is nothing to read now.
    Idle,
    /// One chunk was read.
    Read,
    /// The stream can start now, or it failed: the control looks at it.
    Tell,
    /// A read failed again.
    Failed,
}

pub(crate) struct Reading {
    desk: Arc<Desk>,
    programme: Option<Programme>,
    stream: Option<Arc<Stream>>,
    /// The next chunk that is read.
    chunk: u64,
    /// The chunks that the audio thread went on in the last read. Why: after a late read the next one starts so much
    /// later, or a slow disk would come too late each time.
    passed: u64,
    looked: Instant,
    room: Vec<f64>,
    samples: Vec<f32>,
}

impl Reading {
    pub fn new(desk: Arc<Desk>) -> Reading {
        Reading { desk, programme: None, stream: None, chunk: 0, passed: 0, looked: Instant::now(), room: Vec::new(), samples: Vec::new() }
    }

    fn take_job(&mut self) {
        let Some(job) = lock(&self.desk.job).take() else { return };
        if let Some(programme) = job.programme {
            self.programme = Some(programme);
            self.desk.moved.store(false, Ordering::Release);
        }
        if job.stream.is_none() {
            self.programme = None;
        }
        (self.stream, self.chunk, self.passed) = (job.stream, 0, 0);
    }

    /// Reads at most one chunk.
    pub fn step(&mut self) -> Step {
        self.take_job();
        let (Some(stream), Some(programme)) = (self.stream.clone(), &mut self.programme) else { return Step::Idle };
        if self.looked.elapsed() >= LOOK_AGAIN {
            self.looked = Instant::now();
            self.desk.moved.store(!is_in_place(&programme.facts), Ordering::Release);
        }
        let wanted = stream.first_wanted();
        if self.chunk < wanted {
            self.chunk = wanted + self.passed;
        }
        if stream.is_after_end(self.chunk) || !stream.has_room(self.chunk) {
            return Step::Idle;
        }
        self.samples.clear();
        self.samples.resize(stream.channel_count * CHUNK_FRAMES, 0.0);
        let was_ready = stream.ready.load(Ordering::Acquire);
        let read = read_chunk(programme, &stream, self.chunk, &mut self.room, &mut self.samples);
        self.passed = stream.first_wanted() - wanted;
        let had_failed = stream.failed.swap(!read, Ordering::AcqRel);
        if !read {
            // This chunk is tried again, or the one that is due by then.
            return if had_failed { Step::Failed } else { Step::Tell };
        }
        stream.put(self.chunk, &self.samples);
        self.chunk += 1;
        if was_ready || !stream.ready.load(Ordering::Acquire) { Step::Read } else { Step::Tell }
    }

    /// Reads until `stop` is set. `tell` lets the control look at the stream.
    pub fn run(mut self, stop: &AtomicBool, tell: impl Fn()) {
        while !stop.load(Ordering::Acquire) {
            match self.step() {
                Step::Read => {}
                Step::Tell => tell(),
                Step::Idle => self.desk.wait(REST),
                Step::Failed => self.desk.wait(TRY_AGAIN),
            }
        }
    }
}

fn is_in_place(facts: &ProgrammeFacts) -> bool {
    facts.files.iter().all(|file| file.is_in_place())
}

/// Reads chunk `chunk` of `stream` into `samples`, one channel after the other. After the end of the run there is silence.
fn read_chunk(programme: &mut Programme, stream: &Stream, chunk: u64, room: &mut Vec<f64>, samples: &mut [f32]) -> bool {
    let first = chunk * CHUNK_FRAMES as u64;
    let mut place = 0;
    while place < CHUNK_FRAMES {
        let frame = first + place as u64;
        let run = stream.route.straight(frame).min((CHUNK_FRAMES - place) as u64) as usize;
        if run == 0 {
            break;
        }
        let put = |channel: usize, offset: usize, level: f64| samples[channel * CHUNK_FRAMES + place + offset] = level as f32;
        if programme.render(stream.route.position(frame), run, room, put).is_err() {
            return false;
        }
        place += run;
    }
    true
}
