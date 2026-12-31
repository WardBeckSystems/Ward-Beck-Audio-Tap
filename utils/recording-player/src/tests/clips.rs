// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Virtual clips played from their pointers (WardBeckSystems/WBSps.ca-Site-building-tools#160).

use super::*;
use crate::What;
use wbs_virtual_clips::{Clip, Fade, Piece, Shape, Source, SourceKind};

fn clip(number: u128, pieces: Vec<Piece>) -> Clip {
    Clip { uuid: Uuid::from_u128(number), name: None, sample_rate: 48_000, timecode_origin_samples: Some(4_800), pieces, other: Default::default() }
}

fn piece(kind: SourceKind, identifier: Uuid, first: u64, last: u64) -> Piece {
    Piece::new(Source::new(kind, identifier, 48_000), first, last, vec![Some(1), Some(2)])
}

fn request(clip: Clip, nested: Vec<Clip>) -> Request {
    Request { what: What::Clip { clip: Box::new(clip), nested }, first_sample: None, last_sample: None, tracks: None, check_audio: false }
}

#[test]
fn pieces_gaps_and_nested_clips_are_heard_to_the_sample() {
    let (_, first) = record(2, 50_000);
    let (_, second) = record(2, 50_000);
    let inner = clip(7, vec![piece(SourceKind::Asset, second, 40_000, 44_999)]);
    let outer = clip(8, vec![
        piece(SourceKind::Asset, first, 100, 9_999),
        Piece { gap_before_samples: Some(333), ..piece(SourceKind::Clip, inner.uuid, 1_000, 3_999) },
        piece(SourceKind::Asset, first, 20_000, 20_010),
    ]);
    let expected: Vec<[f64; 2]> = [stereo(100..10_000), vec![[0.0; 2]; 333], stereo(41_000..44_000), stereo(20_000..20_011)].concat();
    let mut rig = Rig::new();
    let all = request(outer, vec![inner]);
    rig.load(1, &all);
    rig.bank.play(&[1]).unwrap();
    rig.run(30_000);
    assert_same(sounding(&rig.take(0)), &expected);
    let player = rig.player(1);
    assert_eq!((player.kind, player.samples_of_day, player.last_sample, player.late_samples), (Some("clip"), Some(4_800), Some(13_243), 0));
    // A part of it, across the gap.
    rig.load(1, &Request { first_sample: Some(9_000), last_sample: Some(11_000), ..all });
    rig.forget();
    rig.bank.play(&[1]).unwrap();
    rig.run(10_000);
    assert_same(sounding(&rig.take(0)), &expected[9_000..=11_000]);
}

#[test]
fn gain_and_fades_are_those_of_the_renderer() {
    let level = 1 << 22;
    let (_, take) = record_audio(2, &bytes_of(std::iter::repeat_n(level, 40_000)));
    let made = clip(9, vec![
        Piece { gain_decibels: Some(-6.0), fade_in: Some(Fade::new(1_000, Shape::Linear)), ..piece(SourceKind::Asset, take, 0, 9_999) },
        Piece { gain_decibels: Some(-6.0), crossfade_before: Some(Fade::new(2_000, Shape::RaisedCosine)), ..piece(SourceKind::Asset, take, 5_000, 14_999) },
    ]);
    let mut rig = Rig::new();
    rig.load(1, &request(made, Vec::new()));
    rig.bank.play(&[1]).unwrap();
    rig.run(30_000);
    let heard = rig.take(0);
    let heard = sounding(&heard);
    let full = 0.5 * 10f64.powf(-6.0 / 20.0);
    // The first sample of a fade in is silent, so it is not in this list.
    assert_eq!(heard.len(), 17_999);
    assert!((heard[499][0] - full / 2.0).abs() < 1e-7);
    assert!(heard[1_000..].iter().all(|frame| (frame[0] - full).abs() < 1e-7), "the crossfade of one sound with itself is flat");
}

#[test]
fn fifty_cues_play_from_one_take_and_add_no_audio() {
    let (path, take) = record(2, 100_000);
    let before = std::fs::metadata(&path).unwrap();
    let mut rig = Rig::new();
    for cue in 0..50u64 {
        let first = cue * 1_900;
        rig.load(1, &request(clip(100 + u128::from(cue), vec![piece(SourceKind::Asset, take, first, first + 999)]), Vec::new()));
        rig.bank.play(&[1]).unwrap();
        rig.run(5_000);
        assert_same(sounding(&rig.take(0)), &stereo(first..first + 1_000));
    }
    // A player has no code that writes a file. The take is as SPROCKETS closed it.
    let after = std::fs::metadata(&path).unwrap();
    assert_eq!((after.len(), after.modified().unwrap()), (before.len(), before.modified().unwrap()));
    rig.load(1, &Request { check_audio: true, ..Request::recording(take) });
}

#[test]
fn a_clip_that_does_not_fit_is_refused_with_the_reason() {
    let (_, take) = record(2, 1_000);
    let rig = Rig::new();
    let refused = |clip: Clip| reason(rig.bank.load(1, &request(clip, Vec::new())));
    assert!(refused(clip(1, vec![piece(SourceKind::Asset, take, 0, 1_000)])).contains("has 1000 samples"));
    assert!(refused(clip(1, vec![piece(SourceKind::Clip, Uuid::from_u128(77), 0, 10)])).contains("is missing"));
    let mut changed = piece(SourceKind::Asset, take, 0, 999);
    changed.source.audio_sha256 = Some("0".repeat(64));
    assert!(refused(clip(1, vec![changed])).contains("another checksum"));
    let mut other_rate = clip(1, vec![piece(SourceKind::Asset, take, 0, 999)]);
    other_rate.sample_rate = 44_100;
    assert!(refused(other_rate).contains("not converted"));
    let good = request(clip(1, vec![piece(SourceKind::Asset, take, 0, 999)]), Vec::new());
    assert!(reason(rig.bank.load(1, &Request { tracks: Some(vec![1]), ..good })).contains("names its tracks itself"));
}
