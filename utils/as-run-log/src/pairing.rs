// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Which airing belongs to which planned line, for one item: the order stays, as many lines as possible get an airing, and
//! then the sum of the distances is the least.
//!
//! Why not the nearest first: an item that is planned each half hour and runs 28 minutes late all day would get the
//! airing of the line before it, and the first and the last would stay alone.

/// The most cells of the table, in bytes of memory.
const MOST_CELLS: usize = 100_000_000;
/// More than all distances together, so that one more pair is always better.
const PAIR: i64 = 1 << 42;

/// Gives the pairs of a place in `planned` and a place in `aired`. Both are times in milliseconds, in order. None as a planned
/// time: any time will do. Two times farther apart than `tolerance` are never a pair. None as the answer: there are too many.
pub(crate) fn pairs(planned: &[Option<i64>], aired: &[i64], tolerance: i64) -> Option<Vec<(usize, usize)>> {
    let width = aired.len() + 1;
    let cells = planned.len().checked_mul(width).filter(|cells| *cells <= MOST_CELLS)?;
    // For each cell: the step that is the best from there on to the ends. 0: leave the line, 1: leave the airing, 2: a pair.
    let mut steps = vec![0u8; cells];
    let mut below = vec![0i64; width];
    for (line, time) in planned.iter().enumerate().rev() {
        let mut current = vec![0i64; width];
        for airing in (0..aired.len()).rev() {
            let distance = time.map_or(0, |time| (aired[airing] - time).abs());
            let pair = if distance <= tolerance { PAIR - distance + below[airing + 1] } else { i64::MIN };
            let (step, value) = [(2, pair), (1, current[airing + 1]), (0, below[airing])].into_iter().fold((2, i64::MIN), |best, next| if next.1 > best.1 { next } else { best });
            steps[line * width + airing] = step;
            current[airing] = value;
        }
        below = current;
    }
    let (mut line, mut airing, mut found) = (0, 0, Vec::new());
    while line < planned.len() && airing < aired.len() {
        match steps[line * width + airing] {
            2 => {
                found.push((line, airing));
                (line, airing) = (line + 1, airing + 1);
            }
            1 => airing += 1,
            _ => line += 1,
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::pairs;

    #[test]
    fn a_late_day_keeps_its_order() {
        let half_hours: Vec<Option<i64>> = (0..5).map(|place| Some(place * 1800)).collect();
        let late: Vec<i64> = (0..5).map(|place| place * 1800 + 1700).collect();
        assert_eq!(pairs(&half_hours, &late, 1800).unwrap(), [(0, 0), (1, 1), (2, 2), (3, 3), (4, 4)]);
    }

    #[test]
    fn the_nearest_is_taken_when_there_are_more() {
        assert_eq!(pairs(&[Some(100)], &[0, 90, 130], 1000).unwrap(), [(0, 1)]);
        assert_eq!(pairs(&[Some(0), Some(100)], &[95], 1000).unwrap(), [(1, 0)]);
        assert_eq!(pairs(&[Some(0), Some(5000)], &[1001, 5001], 1000).unwrap(), [(1, 1)]);
        assert_eq!(pairs(&[None, Some(50)], &[7, 50], 10).unwrap(), [(0, 0), (1, 1)]);
        assert_eq!(pairs(&[], &[1], 10).unwrap(), []);
        assert!(pairs(&vec![None; 20_000], &vec![0; 20_000], 10).is_none());
    }
}
