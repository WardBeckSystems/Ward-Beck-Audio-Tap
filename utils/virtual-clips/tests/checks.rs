// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A clip against its real sources: missing, changed, too short, another rate, loops, and clips that grow too large.

mod common;
use common::*;
use wbs_virtual_clips::{AssetFacts, Clip, Piece, Plan, Reason, Refusal, Samples, Sources, MOST_LEVELS};
use uuid::Uuid;

fn refusal(clip: &Clip, sources: &dyn Sources) -> Refusal {
    Plan::make(clip, sources).unwrap_err()
}

#[test]
fn a_missing_source_is_named_with_its_place() {
    let library = Library::with(100, noise);
    let refused = refusal(&clip(9, vec![piece(1, 0, 9), piece(5, 0, 9)]), &library);
    assert_eq!((refused.clip, refused.piece, &refused.reason), (Some(identifier(9)), Some(1), &Reason::Missing(identifier(5))));
    assert_eq!(refused.to_string(), "clip 00000000-0000-0000-0000-000000000009, piece 2: source 00000000-0000-0000-0000-000000000005 is missing");
    assert_eq!(refusal(&clip(9, vec![nested(6, 0, 9)]), &library).reason, Reason::Missing(identifier(6)));
}

#[test]
fn a_changed_source_is_refused_and_an_unproven_one_is_told() {
    let mut library = Library::with(100, noise);
    let checksums = ["a".repeat(64), "b".repeat(64)];
    let mut made = clip(9, vec![piece(1, 0, 99)]);
    let proven = |made: &Clip, library: &Library| Plan::make(made, library).unwrap().assets()[0].proven_unchanged;
    assert!(!proven(&made, &library), "no checksum at all");
    made.pieces[0].source.audio_sha256 = Some(checksums[0].to_uppercase());
    assert!(!proven(&made, &library), "the recording has none");
    library.assets.get_mut(&identifier(1)).unwrap().0.audio_sha256 = Some(checksums[0].clone());
    assert!(proven(&made, &library));
    made.pieces.push(piece(1, 0, 9));
    assert!(!proven(&made, &library), "one piece has none");
    made.pieces.pop();
    library.assets.get_mut(&identifier(1)).unwrap().0.audio_sha256 = Some(checksums[1].clone());
    assert!(matches!(refusal(&made, &library).reason, Reason::Changed(source, _) if source == identifier(1)));
}

#[test]
fn a_source_that_is_too_short_is_refused_from_the_first_sample_on() {
    let mut library = Library::with(100, noise);
    assert!(Plan::make(&clip(9, vec![piece(1, 0, 99)]), &library).is_ok());
    let reason = |source| Reason::AfterTheEnd { source: identifier(source), last_sample: 100, sample_count: 100 };
    assert_eq!(refusal(&clip(9, vec![piece(1, 0, 100)]), &library).reason, reason(1));
    library.keep(clip(2, vec![piece(1, 0, 99)]));
    assert!(Plan::make(&clip(9, vec![nested(2, 0, 99)]), &library).is_ok());
    assert_eq!(refusal(&clip(9, vec![nested(2, 0, 100)]), &library).reason, reason(2));
}

#[test]
fn another_sample_rate_is_refused_and_not_converted() {
    let mut library = Library::with(100, noise);
    library.assets.get_mut(&identifier(1)).unwrap().0.sample_rate = 44_100;
    let mut made = clip(9, vec![piece(1, 0, 9)]);
    assert!(matches!(refusal(&made, &library).reason, Reason::Changed(..)), "the piece counts at 48000");
    made.pieces[0].source.sample_rate = 44_100;
    let refused = refusal(&made, &library);
    assert_eq!(refused.reason, Reason::OtherRate { source: identifier(1), source_rate: 44_100, clip_rate: 48_000 });
    assert!(refused.to_string().contains("not converted"));
    // The same inside a nested clip, whose own rate fits its source.
    let inner = Clip { uuid: identifier(2), sample_rate: 44_100, ..made.clone() };
    library.keep(inner);
    let mut outer = clip(8, vec![nested(2, 0, 9)]);
    outer.pieces[0].source.sample_rate = 44_100;
    assert!(matches!(refusal(&outer, &library).reason, Reason::OtherRate { .. }));
    outer.sample_rate = 44_100;
    assert_eq!(Plan::make(&outer, &library).unwrap().sample_rate(), 44_100);
}

#[test]
fn a_track_that_is_not_there_is_refused() {
    let library = Library::with(100, noise);
    let made = clip(9, vec![Piece { tracks: vec![None, Some(3)], ..piece(1, 0, 9) }]);
    assert_eq!(refusal(&made, &library).reason, Reason::NoSuchTrack { source: identifier(1), track: 3, track_count: 2 });
}

#[test]
fn a_loop_is_refused_with_the_way_through_it() {
    let mut library = Library::with(100, noise);
    let itself = clip(9, vec![nested(9, 0, 0)]);
    assert_eq!(refusal(&itself, &library).reason, Reason::Loop(vec![identifier(9), identifier(9)]));
    library.keep(clip(2, vec![piece(1, 0, 9), nested(3, 0, 0)]));
    library.keep(clip(3, vec![nested(2, 0, 0)]));
    let refused = refusal(&clip(9, vec![nested(2, 0, 0)]), &library);
    assert_eq!((refused.clip, refused.piece), (Some(identifier(3)), Some(0)));
    assert_eq!(refused.reason, Reason::Loop(vec![identifier(2), identifier(3), identifier(2)]));
    // The same clip twice is no loop.
    library.keep(clip(4, vec![piece(1, 0, 9)]));
    assert_eq!(Plan::make(&clip(9, vec![nested(4, 0, 9), nested(4, 0, 9)]), &library).unwrap().sample_count(), 20);
}

/// Clips `10 …`, each with the next one in it `copies` times; the last one has a piece of recording 1.
fn tower(library: &mut Library, levels: usize, copies: usize) -> Clip {
    let mut length = 1;
    for level in (0..levels).rev() {
        let number = 10 + level as u128;
        let inner = if level + 1 == levels { piece(1, 0, 0) } else { nested(number + 1, 0, length - 1) };
        length *= copies as u64;
        library.keep(clip(number, vec![inner; copies]));
    }
    library.clips[&identifier(10)].clone()
}

#[test]
fn the_number_of_levels_is_limited_on_each_way() {
    let mut library = Library::with(100, noise);
    let made = tower(&mut library, MOST_LEVELS, 1);
    assert!(Plan::make(&made, &library).is_ok());
    let too_deep = clip(9, vec![nested(10, 0, 0)]);
    assert!(matches!(refusal(&too_deep, &library).reason, Reason::TooMany(_)));
    // Clip 11 is known when the longer way comes to it.
    library.keep(clip(8, vec![nested(11, 0, 0)]));
    let made = clip(9, vec![nested(11, 0, 0), nested(8, 0, 0)]);
    assert!(matches!(refusal(&made, &library).reason, Reason::TooMany(_)));
    let endless = tower(&mut library, 5000, 1);
    assert!(matches!(refusal(&endless, &library).reason, Reason::TooMany(_)));
}

/// 90 to the power of 8 pieces from eight small records.
#[test]
fn a_few_records_cannot_fill_the_memory() {
    let mut library = Library::with(100, noise);
    let made = tower(&mut library, MOST_LEVELS, 90);
    assert!(matches!(refusal(&made, &library).reason, Reason::TooMany(_)));
    // One sample from the far end of the same tower is a small plan.
    let last = made.sample_count().unwrap() - 1;
    assert!(Plan::make(&clip(9, vec![nested(11, last / 90, last / 90)]), &library).is_ok());
}

/// A program that gives another clip, no answer, or a recording with no tracks.
#[test]
fn a_program_that_answers_wrongly_is_refused() {
    struct Wrong(u16);
    impl Sources for Wrong {
        fn asset(&self, _: Uuid) -> Result<Option<AssetFacts>, String> {
            Ok(Some(AssetFacts { sample_rate: RATE, sample_count: 10, track_count: self.0, audio_sha256: None }))
        }
        fn clip(&self, asked: Uuid) -> Result<Option<Clip>, String> {
            if asked == identifier(3) { Err("the disk is away".into()) } else { Ok(Some(clip(77, vec![piece(1, 0, 9)]))) }
        }
        fn open(&self, _: Uuid) -> Result<Box<dyn Samples>, String> { Err("it is locked".into()) }
    }
    assert!(refusal(&clip(9, vec![nested(2, 0, 9)]), &Wrong(2)).to_string().contains("in its place"));
    assert!(refusal(&clip(9, vec![nested(3, 0, 9)]), &Wrong(2)).to_string().contains("the disk is away"));
    for track_count in [0, u16::MAX] {
        assert!(matches!(refusal(&clip(9, vec![piece(1, 0, 9)]), &Wrong(track_count)).reason, Reason::TooMany(_)));
    }
    let plan = Plan::make(&clip(9, vec![piece(1, 0, 9)]), &Wrong(2)).unwrap();
    let refused = wbs_virtual_clips::Renderer::new(plan, &Wrong(2), 480).err().unwrap();
    assert!(refused.to_string().contains("it is locked"));
}
