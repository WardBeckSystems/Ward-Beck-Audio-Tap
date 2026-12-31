// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Recordings in memory for the tests. Their samples are calculated, so a recording can have any length.

#![allow(dead_code)] // Each test file uses a part of this.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use uuid::Uuid;
use wbs_virtual_clips::{from_24_bits, AssetFacts, Clip, Fade, Piece, Plan, ReadFailure, Renderer, Samples, Shape, Source, SourceKind, Sources};

pub const RATE: u32 = 48_000;

/// Gives an identifier for a test; `number` is not 0.
pub fn identifier(number: u128) -> Uuid {
    Uuid::from_u128(number)
}

pub type Sound = fn(u64, usize) -> f64;

/// A different 24-bit sample at each position and on each track, which tells an error of one sample.
pub fn noise(sample: u64, track: usize) -> f64 {
    let mixed = (sample ^ ((track as u64 + 1) << 40)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    from_24_bits((mixed >> 40) as i32 - 8_388_608)
}

pub fn full(_: u64, _: usize) -> f64 {
    1.0
}

#[derive(Default)]
pub struct Library {
    pub assets: HashMap<Uuid, (AssetFacts, Sound)>,
    pub clips: HashMap<Uuid, Clip>,
    pub opened: AtomicUsize,
    /// What each read gives, while it is not 0: 1 is "not ready", 2 is "failed".
    pub trouble: Arc<AtomicUsize>,
}

impl Library {
    /// Gives a library with recording 1: `sample_count` samples of `sound` on two tracks.
    pub fn with(sample_count: u64, sound: Sound) -> Library {
        let mut library = Library::default();
        library.add(1, sample_count, 2, sound);
        library
    }

    pub fn add(&mut self, number: u128, sample_count: u64, track_count: u16, sound: Sound) {
        self.assets.insert(identifier(number), (AssetFacts { sample_rate: RATE, sample_count, track_count, audio_sha256: None }, sound));
    }

    pub fn keep(&mut self, clip: Clip) {
        self.clips.insert(clip.uuid, clip);
    }
}

struct Calculated {
    track_count: usize,
    sample_count: u64,
    sound: Sound,
    trouble: Arc<AtomicUsize>,
}

impl Samples for Calculated {
    fn read(&mut self, first_sample: u64, frames: &mut [f64]) -> Result<(), ReadFailure> {
        match self.trouble.load(Ordering::Relaxed) {
            1 => return Err(ReadFailure::NotReady),
            2 => return Err(ReadFailure::Failed),
            _ => {}
        }
        assert_eq!(frames.len() % self.track_count, 0);
        assert!(first_sample + (frames.len() / self.track_count) as u64 <= self.sample_count, "a read after the end");
        for (sample, frame) in (first_sample..).zip(frames.chunks_exact_mut(self.track_count)) {
            for (track, value) in frame.iter_mut().enumerate() {
                *value = (self.sound)(sample, track);
            }
        }
        Ok(())
    }
}

impl Sources for Library {
    fn asset(&self, identifier: Uuid) -> Result<Option<AssetFacts>, String> {
        Ok(self.assets.get(&identifier).map(|(facts, _)| facts.clone()))
    }
    fn clip(&self, identifier: Uuid) -> Result<Option<Clip>, String> {
        Ok(self.clips.get(&identifier).cloned())
    }
    fn open(&self, identifier: Uuid) -> Result<Box<dyn Samples>, String> {
        self.opened.fetch_add(1, Ordering::Relaxed);
        let (facts, sound) = self.assets.get(&identifier).ok_or("gone")?;
        Ok(Box::new(Calculated { track_count: facts.track_count.into(), sample_count: facts.sample_count, sound: *sound, trouble: self.trouble.clone() }))
    }
}

/// A piece of recording `number`, both tracks.
pub fn piece(number: u128, first_sample: u64, last_sample: u64) -> Piece {
    Piece::new(Source::new(SourceKind::Asset, identifier(number), RATE), first_sample, last_sample, vec![Some(1), Some(2)])
}

/// A piece of clip `number`, both tracks.
pub fn nested(number: u128, first_sample: u64, last_sample: u64) -> Piece {
    Piece { source: Source::new(SourceKind::Clip, identifier(number), RATE), ..piece(number, first_sample, last_sample) }
}

pub fn clip(number: u128, pieces: Vec<Piece>) -> Clip {
    Clip { uuid: identifier(number), name: None, sample_rate: RATE, timecode_origin_samples: None, pieces, other: Default::default() }
}

pub fn fade(samples: u64, shape: Shape) -> Option<Fade> {
    Some(Fade::new(samples, shape))
}

/// Renders all of `clip` in blocks of `block_frames`.
pub fn render(clip: &Clip, library: &Library, block_frames: usize) -> Vec<f64> {
    let mut renderer = Renderer::new(Plan::make(clip, library).unwrap(), library, block_frames).unwrap();
    let track_count = clip.track_count();
    let (mut all, mut block) = (Vec::new(), vec![9.0; block_frames * track_count]);
    loop {
        let frame_count = renderer.render(&mut block).unwrap();
        assert!(block[frame_count * track_count..].iter().all(|sample| *sample == 0.0), "silence after the end");
        if frame_count == 0 {
            return all;
        }
        all.extend_from_slice(&block[..frame_count * track_count]);
    }
}

/// Gives track `track` (the first is 0) of a sound with two tracks.
pub fn track(frames: &[f64], track: usize) -> Vec<f64> {
    frames.iter().skip(track).step_by(2).copied().collect()
}
