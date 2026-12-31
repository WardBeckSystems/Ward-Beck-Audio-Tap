// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sound of a clip: edges to the sample, gain, fades, crossfades, gaps, tracks, nested clips and very long clips.

mod common;
use common::*;
use std::sync::atomic::Ordering;
use wbs_virtual_clips::{Clip, Piece, Plan, ReadFailure, ReadProblem, Renderer, Shape};

fn close(first: f64, second: f64) -> bool {
    (first - second).abs() < 1e-12
}

#[test]
fn the_edges_are_right_to_the_sample() {
    let library = Library::with(1000, noise);
    for (first, last) in [(0, 0), (999, 999), (0, 999), (100, 299)] {
        let frames = render(&clip(9, vec![piece(1, first, last)]), &library, 64);
        let expected: Vec<f64> = (first..=last).flat_map(|sample| [noise(sample, 0), noise(sample, 1)]).collect();
        assert_eq!(frames, expected, "{first} … {last}");
    }
}

#[test]
fn pieces_follow_in_their_order_with_exact_gaps() {
    let library = Library::with(1000, noise);
    let gap = |samples| Some(samples);
    let made = clip(9, vec![Piece { gap_before_samples: gap(3), ..piece(1, 500, 501) }, piece(1, 10, 11), Piece { gap_before_samples: gap(2), ..piece(1, 0, 0) }]);
    assert_eq!(made.sample_count().unwrap(), 10);
    let (sample, silence) = (|sample| noise(sample, 0), 0.0);
    assert_eq!(track(&render(&made, &library, 4), 0), [silence, silence, silence, sample(500), sample(501), sample(10), sample(11), silence, silence, sample(0)]);
}

#[test]
fn tracks_are_chosen_swapped_repeated_and_silent() {
    let mut library = Library::with(100, noise);
    library.add(2, 100, 5, noise);
    let made = clip(9, vec![Piece { tracks: vec![Some(5), None, Some(2), Some(2)], ..piece(2, 7, 7) }]);
    assert_eq!(render(&made, &library, 8), [noise(7, 4), 0.0, noise(7, 1), noise(7, 1)]);
    // Nested: the outer clip swaps two tracks of an inner one that has one silent track.
    library.keep(clip(3, vec![Piece { tracks: vec![Some(4), None], ..piece(2, 0, 9) }]));
    let made = clip(9, vec![Piece { tracks: vec![Some(2), Some(1)], ..nested(3, 5, 5) }]);
    assert_eq!(render(&made, &library, 8), [0.0, noise(5, 3)]);
}

#[test]
fn fades_and_gain_have_their_shapes() {
    let library = Library::with(100, full);
    for (shape, middle) in [(Shape::Linear, 0.5), (Shape::EqualPower, 0.5f64.sqrt()), (Shape::RaisedCosine, 0.5)] {
        let made = clip(9, vec![Piece { fade_in: fade(10, shape), fade_out: fade(20, shape), gain_decibels: Some(-20.0), ..piece(1, 0, 99) }]);
        let levels = track(&render(&made, &library, 7), 0);
        assert_eq!((levels[0], levels[99]), (0.0, 0.0), "the silent ends");
        assert!(close(levels[5], middle * 0.1) && close(levels[89], middle * 0.1), "{shape:?}");
        assert!(close(levels[10], 0.1) && close(levels[79], 0.1), "full level beside the fades");
        assert!(levels[..11].is_sorted() && levels[79..].iter().rev().is_sorted());
    }
}

/// The same sound on both sides: the levels must sum to one. Different sounds: the powers must.
#[test]
fn crossfades_sum_correctly() {
    let mut library = Library::with(1000, full);
    let crossed = |second: u128, shape| clip(9, vec![piece(1, 0, 299), Piece { crossfade_before: fade(100, shape), ..piece(second, 0, 299) }]);
    for shape in [Shape::Linear, Shape::RaisedCosine] {
        let levels = track(&render(&crossed(1, shape), &library, 33), 0);
        assert_eq!(levels.len(), 500);
        assert!(levels.iter().all(|level| close(*level, 1.0)), "{shape:?}");
    }
    // One sound on each track, so that both levels can be seen.
    library.add(2, 1000, 2, |_, track| f64::from(track == 0));
    library.add(3, 1000, 2, |_, track| f64::from(track == 1));
    let made = clip(9, vec![piece(2, 0, 299), Piece { crossfade_before: fade(100, Shape::EqualPower), ..piece(3, 0, 299) }]);
    let frames = render(&made, &library, 33);
    assert!(frames.chunks(2).all(|levels| close(levels[0].powi(2) + levels[1].powi(2), 1.0)));
    assert_eq!((&frames[2 * 200..2 * 200 + 2], &frames[2 * 300..2 * 300 + 2]), (&[1.0, 0.0][..], &[0.0, 1.0][..]), "it starts and ends where it should");
}

/// A take that is cut in two and crossfaded with its own continuation must sound as if it was never cut.
#[test]
fn a_crossfade_of_a_take_with_itself_changes_nothing() {
    let library = Library::with(1000, noise);
    let made = clip(9, vec![piece(1, 0, 599), Piece { crossfade_before: fade(200, Shape::Linear), ..piece(1, 400, 999) }]);
    let frames = render(&made, &library, 128);
    assert_eq!(frames.len(), 2000);
    assert!(frames.chunks(2).zip(0..).all(|(frame, sample)| close(frame[0], noise(sample, 0)) && close(frame[1], noise(sample, 1))));
}

/// A clip with everything in it, for the tests that compare two ways to make the same sound.
fn rich(library: &mut Library) -> Clip {
    library.add(2, 5000, 2, noise);
    let inner = clip(20, vec![
        Piece { gap_before_samples: Some(40), fade_in: fade(100, Shape::RaisedCosine), gain_decibels: Some(3.5), ..piece(1, 5, 700) },
        Piece { crossfade_before: fade(150, Shape::EqualPower), ..piece(2, 1000, 1500) },
        Piece { crossfade_before: fade(90, Shape::Linear), fade_out: fade(200, Shape::Linear), ..piece(1, 300, 900) },
    ]);
    let middle = clip(21, vec![piece(2, 0, 99), Piece { gain_decibels: Some(-7.0), fade_in: fade(500, Shape::Linear), ..nested(20, 20, 1500) }]);
    library.keep(inner);
    library.keep(middle);
    clip(22, vec![Piece { fade_out: fade(333, Shape::EqualPower), ..nested(21, 50, 1400) }, Piece { gap_before_samples: Some(10), ..nested(20, 600, 1200) }])
}

#[test]
fn the_sound_does_not_depend_on_the_blocks_or_the_start() {
    let mut library = Library::with(1000, noise);
    let made = rich(&mut library);
    let whole = render(&made, &library, 100_000);
    for block_frames in [1, 7, 64, 480, 1024] {
        assert!(render(&made, &library, block_frames) == whole, "{block_frames}");
    }
    let mut renderer = Renderer::new(Plan::make(&made, &library).unwrap(), &library, 16).unwrap();
    let mut block = [0.0; 2 * 50]; // Larger than the size it was told: it is made in steps.
    for start in (0..whole.len() / 2 - 50).step_by(37).rev() {
        renderer.seek(start as u64);
        assert_eq!(renderer.render(&mut block), Ok(50));
        assert!(block == whole[start * 2..(start + 50) * 2], "from {start}");
    }
    renderer.seek(u64::MAX);
    assert_eq!(renderer.render(&mut block), Ok(0));
}

/// A nested clip must sound as its own rendering, cut and changed like a recording.
#[test]
fn a_nested_clip_sounds_like_its_own_rendering() {
    let mut library = Library::with(1000, noise);
    rich(&mut library);
    let inner = render(&library.clips[&identifier(20)].clone(), &library, 512);
    for (first, last) in [(0, 1557), (39, 41), (586, 586), (640, 800), (735, 1088), (1557, 1557)] {
        let frames = render(&clip(9, vec![Piece { gain_decibels: Some(-6.0), ..nested(20, first, last) }]), &library, 64);
        let gain = 10f64.powf(-6.0 / 20.0);
        let expected = &inner[first as usize * 2..=last as usize * 2 + 1];
        assert_eq!(frames.len(), expected.len());
        assert!(frames.iter().zip(expected).all(|(made, wanted)| close(*made, wanted * gain)), "{first} … {last}");
    }
}

#[test]
fn a_very_long_clip_is_exact_far_from_its_start() {
    // 2^50 samples are 743 years at 48 kHz.
    let long = 1u64 << 50;
    let library = Library::with(long, noise);
    let made = clip(9, vec![piece(1, 0, long - 1), Piece { crossfade_before: fade(4, Shape::Linear), ..piece(1, 100, long - 1) }]);
    let plan = Plan::make(&made, &library).unwrap();
    assert_eq!(plan.sample_count(), 2 * long - 104);
    let mut renderer = Renderer::new(plan, &library, 480).unwrap();
    let mut block = [0.0; 4];
    renderer.seek(long - 6);
    renderer.render(&mut block).unwrap();
    assert_eq!(block, [noise(long - 6, 0), noise(long - 6, 1), noise(long - 5, 0), noise(long - 5, 1)]);
    renderer.seek(long);
    renderer.render(&mut block).unwrap();
    assert_eq!(block[0], noise(104, 0));
    renderer.seek(2 * long - 105);
    assert_eq!(renderer.render(&mut block), Ok(1));
    assert_eq!(block, [noise(long - 1, 0), noise(long - 1, 1), 0.0, 0.0]);
}

/// The "done when" of the issue.
#[test]
fn fifty_cues_from_one_take_add_no_audio() {
    // One hour, of which each cue uses one minute.
    let library = Library::with(3600 * 48_000, noise);
    let cues: Vec<Clip> = (0..50).map(|number| clip(100 + number, vec![piece(1, number as u64 * 48_000, (number as u64 + 60) * 48_000 - 1)])).collect();
    let written: usize = cues.iter().map(|cue| cue.write().unwrap().len()).sum();
    assert!(written < 50 * 1000, "{written} bytes for fifty minutes of cues");
    // All of them in one clip: the take is opened once.
    let reel = clip(9, cues.iter().map(|cue| cue.pieces[0].clone()).collect());
    let plan = Plan::make(&reel, &library).unwrap();
    assert_eq!(plan.assets().len(), 1);
    Renderer::new(plan, &library, 480).unwrap();
    assert_eq!(library.opened.load(Ordering::Relaxed), 1);
}

#[test]
fn a_recording_that_cannot_be_read_gives_silence_and_the_reason() {
    let library = Library::with(1000, full);
    let made = clip(9, vec![piece(1, 0, 999)]);
    let mut renderer = Renderer::new(Plan::make(&made, &library).unwrap(), &library, 100).unwrap();
    let mut block = [9.0; 200];
    for (trouble, failure) in [(1, ReadFailure::NotReady), (2, ReadFailure::Failed)] {
        library.trouble.store(trouble, Ordering::Relaxed);
        assert_eq!(renderer.render(&mut block), Err(ReadProblem { asset: identifier(1), failure }));
        assert_eq!((block, renderer.position()), ([0.0; 200], 0));
    }
    library.trouble.store(0, Ordering::Relaxed);
    assert_eq!(renderer.render(&mut block), Ok(100));
    assert_eq!((block, renderer.position()), ([1.0; 200], 100));
}
