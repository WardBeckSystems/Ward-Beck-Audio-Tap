// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Runs the detector over a file: mono Float32 at 48 kHz on stdin. It prints one reading each second, as the Tap
//! keeps them.
//!
//! Why: a test by hand of the detector with a real song, with no Tap.
//!
//! ```text
//! ffmpeg -i song.mp3 -ac 1 -ar 48000 -f f32le - | cargo run -p wbs-bpm --example bpm_file
//! ```

use std::io::Read;

/// Reads stdin and prints a reading for each second. Why: the entry of the example.
fn main() {
    let mut raw = Vec::new();
    std::io::stdin().read_to_end(&mut raw).expect("stdin");
    let pcm: Vec<f32> = raw.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    let mut d = wbs_bpm::Detector::new(48000);
    for (s, sec) in pcm.chunks(48000).enumerate() {
        d.push(sec);
        match d.reading() {
            Some(r) => println!("{s:4} s  {:6.1} BPM  {:3.0} %", r.bpm, r.confidence * 100.0),
            None => println!("{s:4} s     —"),
        }
    }
}
