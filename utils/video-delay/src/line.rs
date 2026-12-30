// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The pictures held back, and which one goes out. No MXL (Media eXchange Layer) here, so it is tested by itself.
//!
//! The rule is the one of the sound (M423 Long Delay): the output of moment `n` shows the picture of moment
//! `n − delay`; a DUMP throws away everything held, and no picture from before it is ever shown again; a picture that is
//! not held is black, as the sound is silent there.

use std::collections::VecDeque;

/// One picture held back: its grain index and its bytes.
struct Held {
    index: u64,
    bytes: Vec<u8>,
}

/// The pictures held back, oldest first.
#[derive(Default)]
pub struct Line {
    held: VecDeque<Held>,
    /// The most pictures held.
    capacity: usize,
    /// No picture with an index below this is shown: the DUMP.
    floor: u64,
    newest: Option<u64>,
}

impl Line {
    /// Holds at most `capacity` pictures (at least 1); the oldest go first.
    pub fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity.max(1);
        while self.held.len() > self.capacity {
            self.held.pop_front();
        }
    }

    /// The number of pictures held now.
    pub fn length(&self) -> usize {
        self.held.len()
    }

    /// Takes in the picture of moment `index`. An index that does not move on (the writer started again) empties the
    /// line first.
    pub fn push(&mut self, index: u64, bytes: &[u8]) {
        if self.newest.is_some_and(|newest| index <= newest) {
            self.held.clear();
            self.floor = 0;
        }
        self.newest = Some(index);
        let mut storage = if self.held.len() >= self.capacity.max(1) { self.held.pop_front().map(|held| held.bytes).unwrap_or_default() } else { Vec::new() };
        storage.clear();
        storage.extend_from_slice(bytes);
        self.held.push_back(Held { index, bytes: storage });
    }

    /// Throws away everything held: what was held back is never shown. `written` is the newest index the source has
    /// written, which may be ahead of the newest one taken in: those are from before the DUMP too.
    pub fn dump(&mut self, written: u64) {
        self.held.clear();
        self.floor = self.newest.map_or(written, |newest| newest.max(written)) + 1;
    }

    /// The picture to show `back` moments before moment `index`, with its own index; None when it is not held. Where the
    /// source left that moment out, the picture before it stands.
    pub fn picture(&self, index: u64, back: u64) -> Option<(u64, &[u8])> {
        let wanted = index.checked_sub(back)?;
        let after = self.held.partition_point(|held| held.index <= wanted);
        let held = self.held.get(after.checked_sub(1)?)?;
        // a picture that stands for a moment left out is at most one moment old
        (held.index >= self.floor && wanted - held.index <= 1).then_some((held.index, held.bytes.as_slice()))
    }
}

/// Gives the delay as whole pictures at a rate of `numerator / denominator` pictures a second, the nearest.
pub fn pictures(seconds: f64, numerator: u64, denominator: u64) -> u64 {
    (seconds.max(0.0) * numerator as f64 / denominator.max(1) as f64).round() as u64
}

/// Gives a black v210 picture of `length` bytes.
pub fn black(length: usize) -> Vec<u8> {
    // one 16 byte group holds six pixels: luma 64, both colour differences 512 (10 bit narrow range)
    let first: u32 = 512 | 64 << 10 | 512 << 20;
    let second: u32 = 64 | 512 << 10 | 64 << 20;
    [first, second, first, second].iter().flat_map(|word| word.to_le_bytes()).cycle().take(length).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(line: &mut Line, from: u64, to: u64) {
        (from..to).for_each(|index| line.push(index, &[index as u8]));
    }
    fn shown(line: &Line, index: u64, back: u64) -> Option<u64> {
        line.picture(index, back).map(|(index, _)| index)
    }

    #[test]
    fn the_delay_grows_and_the_capacity_bounds_it() {
        let mut line = Line::default();
        line.set_capacity(10);
        filled(&mut line, 100, 120);
        assert_eq!((line.length(), shown(&line, 119, 0), shown(&line, 119, 9), shown(&line, 119, 10)), (10, Some(119), Some(110), None));
    }

    #[test]
    fn nothing_from_before_a_dump_is_shown() {
        let mut line = Line::default();
        line.set_capacity(100);
        filled(&mut line, 0, 50);
        line.dump(51);
        assert_eq!(line.length(), 0);
        // 50 and 51 were written before the DUMP and taken in after it
        filled(&mut line, 50, 55);
        assert_eq!((shown(&line, 54, 0), shown(&line, 54, 2), shown(&line, 54, 3), shown(&line, 51, 0)), (Some(54), Some(52), None, None));
    }

    #[test]
    fn a_moment_left_out_shows_the_one_before_and_a_new_writer_starts_again() {
        let mut line = Line::default();
        line.set_capacity(100);
        line.push(10, &[10]);
        line.push(12, &[12]);
        line.push(20, &[20]);
        assert_eq!((shown(&line, 12, 1), shown(&line, 20, 1)), (Some(10), None));
        line.push(3, &[3]);
        assert_eq!((line.length(), shown(&line, 3, 0)), (1, Some(3)));
    }

    #[test]
    fn whole_pictures_and_black() {
        assert_eq!((pictures(2.0, 25, 1), pictures(1.0, 30_000, 1001), pictures(0.019, 25, 1), pictures(0.021, 25, 1)), (50, 30, 0, 1));
        assert_eq!(&black(32)[..8], &[0x00, 0x02, 0x01, 0x20, 0x40, 0x00, 0x08, 0x04]);
    }
}
