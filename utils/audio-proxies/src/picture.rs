// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The waveform picture: a PNG (Portable Network Graphics) file with one lane for each channel, on a clear background.
//!
//! Why written here: one bit for each pixel and two colours need no picture library. The height of the wave is the
//! level as it is: a quiet recording is drawn small.

use crate::peaks::{points, Pair, LEVELS};
use flate2::{write::ZlibEncoder, Compression, Crc};
use std::io::Write;

/// The width of the picture in pixels.
pub const WIDTH: usize = 1_200;
/// The height of all lanes together, when each lane can then have LANE_HEIGHTS.
const HEIGHT: usize = 240;
/// The least and the most height of one lane.
const LANE_HEIGHTS: (usize, usize) = (16, 120);
/// The colour of the wave (red, green, blue): it shows on a light and on a dark page.
const COLOUR: [u8; 3] = [0x2E, 0x86, 0xC8];

/// Gives the height of the lane of one channel.
fn lane_height(channels: usize) -> usize {
    (HEIGHT / channels.max(1)).clamp(LANE_HEIGHTS.0, LANE_HEIGHTS.1)
}

/// Gives a size in bytes that the picture of `channels` channels does not reach: every pixel stored as it is.
pub fn largest_size(channels: usize) -> u64 {
    ((WIDTH / 8 + 2) * lane_height(channels) * channels + 1_024) as u64
}

/// Collects the peaks of the whole recording in the columns of the picture.
pub struct PictureMaker {
    total: u64,
    done: u64,
    /// For each column, a pair for each channel.
    columns: Vec<Vec<Pair>>,
}

impl PictureMaker {
    pub fn new(frames: u64, channels: usize) -> PictureMaker {
        let total = points(frames, LEVELS[0]);
        PictureMaker { total, done: 0, columns: vec![vec![(i16::MAX, i16::MIN); channels]; WIDTH.min(total as usize)] }
    }

    /// Adds the next point of the finest zoom level.
    pub fn add(&mut self, pairs: &[Pair]) {
        let column = (self.done * self.columns.len() as u64 / self.total.max(1)) as usize;
        self.done += 1;
        for (pair, other) in self.columns.get_mut(column).into_iter().flatten().zip(pairs) {
            *pair = (pair.0.min(other.0), pair.1.max(other.1));
        }
    }

    /// Gives the picture as a PNG file. Silence is a line of one pixel.
    pub fn finish(&self) -> Vec<u8> {
        let channels = self.columns.first().map_or(1, Vec::len);
        let lane = lane_height(channels);
        let mut rows = vec![[0u8; WIDTH.div_ceil(8)]; lane * channels];
        for across in 0..WIDTH {
            let Some(column) = self.columns.get(across * self.columns.len() / WIDTH) else { continue };
            for (channel, (lowest, highest)) in column.iter().enumerate() {
                for down in row(*highest, lane)..=row(*lowest, lane) {
                    rows[channel * lane + down][across / 8] |= 0x80 >> (across % 8);
                }
            }
        }
        encode(&rows)
    }
}

/// Gives the row of a lane, from its top, where `value` is.
fn row(value: i16, lane: usize) -> usize {
    let from_top = (f64::from(i16::MAX) - f64::from(value)) / 65_535.0;
    ((from_top * lane as f64) as usize).min(lane - 1)
}

/// Adds one chunk of a PNG file: its length, its name, its content and its check number.
fn add_chunk(file: &mut Vec<u8>, name: &[u8; 4], content: &[u8]) {
    let mut check = Crc::new();
    check.update(name);
    check.update(content);
    file.extend((content.len() as u32).to_be_bytes());
    file.extend(name);
    file.extend(content);
    file.extend(check.sum().to_be_bytes());
}

/// Gives a PNG file of rows with one bit for each pixel: 0 is clear, 1 is the colour of the wave.
fn encode(rows: &[[u8; WIDTH.div_ceil(8)]]) -> Vec<u8> {
    let mut packed = ZlibEncoder::new(Vec::new(), Compression::default());
    for row in rows {
        // The first byte of a row says that it is stored without a filter. To write into memory cannot fail.
        packed.write_all(&[0]).and_then(|()| packed.write_all(row)).expect("a write into memory");
    }
    let mut shape = Vec::new();
    shape.extend((WIDTH as u32).to_be_bytes());
    shape.extend((rows.len() as u32).to_be_bytes());
    // One bit, a palette, and the only compression, filter and order of rows that there are.
    shape.extend([1, 3, 0, 0, 0]);
    let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
    add_chunk(&mut file, b"IHDR", &shape);
    add_chunk(&mut file, b"PLTE", &[&[0, 0, 0], &COLOUR[..]].concat());
    add_chunk(&mut file, b"tRNS", &[0]);
    add_chunk(&mut file, b"IDAT", &packed.finish().expect("a write into memory"));
    add_chunk(&mut file, b"IEND", &[]);
    file
}
