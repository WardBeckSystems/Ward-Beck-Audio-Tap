// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A virtual clip against a real export of SPROCKETS (its rust/src/derive.rs, commit b0d5640), byte for byte.
//!
//! `source.raw` is samples 100 to 299 of a take of one track, `export.raw` is what `make: "export"` made of them with
//! a gain of -6 decibels, a fade in of 10 samples and a fade out of 20; both are 24-bit samples with no header.

mod common;
use common::*;
use uuid::Uuid;
use wbs_virtual_clips::{from_24_bits, to_24_bits, write_24_bits, AssetFacts, Clip, Piece, Plan, ReadFailure, Renderer, Samples, Shape, Sources};

const SOURCE: &[u8] = include_bytes!("sprockets-export/source.raw");
const EXPORT: &[u8] = include_bytes!("sprockets-export/export.raw");

struct Take;

impl Samples for Take {
    fn read(&mut self, first_sample: u64, frames: &mut [f64]) -> Result<(), ReadFailure> {
        for (value, bytes) in frames.iter_mut().zip(SOURCE.chunks_exact(3).skip(first_sample as usize)) {
            *value = from_24_bits(i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) >> 8);
        }
        Ok(())
    }
}

impl Sources for Take {
    fn asset(&self, _: Uuid) -> Result<Option<AssetFacts>, String> {
        Ok(Some(AssetFacts { sample_rate: RATE, sample_count: SOURCE.len() as u64 / 3, track_count: 1, audio_sha256: None }))
    }
    fn clip(&self, _: Uuid) -> Result<Option<Clip>, String> { Ok(None) }
    fn open(&self, _: Uuid) -> Result<Box<dyn Samples>, String> { Ok(Box::new(Take)) }
}

#[test]
fn a_simple_clip_is_the_same_as_the_export() {
    let made = clip(9, vec![Piece { tracks: vec![Some(1)], gain_decibels: Some(-6.0), fade_in: fade(10, Shape::Linear), fade_out: fade(20, Shape::Linear), ..piece(1, 0, 199) }]);
    let mut renderer = Renderer::new(Plan::make(&made, &Take).unwrap(), &Take, 64).unwrap();
    let (mut levels, mut bytes) = ([0.0; 200], [0; 600]);
    assert_eq!(renderer.render(&mut levels), Ok(200));
    assert_eq!(write_24_bits(&levels, &mut bytes), 0);
    assert_eq!(bytes, EXPORT);
}

#[test]
fn what_is_too_loud_is_held_and_counted() {
    assert_eq!([1.0, 8_388_607.0 / 8_388_608.0, -1.0, -1.1, f64::INFINITY].map(to_24_bits), [(8_388_607, true), (8_388_607, false), (-8_388_608, false), (-8_388_608, true), (8_388_607, true)]);
    assert_eq!(write_24_bits(&[2.0, 0.0, f64::NAN], &mut [0; 9]), 1);
}
