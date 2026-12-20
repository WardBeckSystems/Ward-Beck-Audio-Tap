// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Runs the detector over a file: mono Float32 at 48 kilohertz on the standard input. It prints one reading each second, as the Tap
//! keeps them.
//!
//! Why: a test by hand of the detector with a real song, with no Tap.
//!
//! ```text
//! ffmpeg -i song.mp3 -ac 1 -ar 48000 -f f32le - | cargo run -p wbs-bpm --example bpm_file
//! ```

use std::io::Read;

/// Reads the standard input and prints a reading for each second. Why: the entry of the example.
fn main() {
    let mut raw = Vec::new();
    std::io::stdin().read_to_end(&mut raw).expect("stdin");
    let pcm: Vec<f32> = raw.chunks_exact(4).map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])).collect();
    let mut detector = wbs_bpm::Detector::new(48000);
    for (second, second_of_audio) in pcm.chunks(48000).enumerate() {
        detector.push(second_of_audio);
        match detector.reading() {
            Some(reading) => println!("{second:4} s  {:6.1} BPM  {:3.0} %", reading.bpm, reading.confidence * 100.0),
            None => println!("{second:4} s     —"),
        }
    }
}
