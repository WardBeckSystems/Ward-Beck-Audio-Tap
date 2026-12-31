// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The silent parts of a file: every channel under the threshold.

use crate::blocks::keep_first;
use crate::report::Stretch;

#[derive(Default)]
pub(crate) struct Silence {
    /// The shortest silence that goes in the list, in frames.
    shortest: u64,
    frame_count: u64,
    /// The first frame of the silence that goes on now.
    since: Option<u64>,
    pub leading: u64,
    pub trailing: u64,
    pub longest: u64,
    pub total: u64,
    pub stretches: Vec<Stretch>,
}

impl Silence {
    pub fn new(shortest: u64) -> Silence {
        Silence { shortest, ..Silence::default() }
    }

    /// Takes the next grain.
    pub fn grain(&mut self, frame_count: u64, is_silent: bool) {
        if is_silent {
            self.since.get_or_insert(self.frame_count);
            self.total += frame_count;
        } else {
            self.end();
        }
        self.frame_count += frame_count;
    }

    /// Ends the silence that goes on now, and gives its length.
    fn end(&mut self) -> u64 {
        let Some(start_frame) = self.since.take() else { return 0 };
        let frame_count = self.frame_count - start_frame;
        if start_frame == 0 {
            self.leading = frame_count;
        }
        self.longest = self.longest.max(frame_count);
        if frame_count >= self.shortest {
            keep_first(&mut self.stretches, Stretch { start_frame, frame_count });
        }
        frame_count
    }

    /// Closes the measurement, after the last grain.
    pub fn finish(&mut self) {
        self.trailing = self.end();
    }
}
