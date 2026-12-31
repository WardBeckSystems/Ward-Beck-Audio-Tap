// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the notes along the lineage (WardBeckSystems/WBSps.ca-Site-building-tools#157).

use super::*;
use crate::tests::{operator, write_wave_of, Folder, EXPORT, TAKE};
use crate::write_back::NOTE_MARKERS;

const SECOND: &str = "019b7212-0000-7000-8000-000000000021";
const THIRD: &str = "019b7212-0000-7000-8000-000000000022";
const AUDIO: &[u8] = &[1, 2, 3, 4, 5, 6];

/// Writes a file of `asset` that was made from `source`, at `rate`, and registers it.
fn make(folder: &Folder, store: &Store, asset: &str, source: Option<&str>, rate: u32, recipe: &Value) -> std::path::PathBuf {
    let path = folder.0.join(format!("{asset}.wav"));
    write_wave_of(&path, asset, source.map(|source| (source, recipe.clone())), rate, AUDIO, &[]);
    store.register_file(&path).unwrap();
    path
}

fn export(first: u64, end: u64) -> Value {
    json!({"make": "export", "first_sample": first, "end_sample": end, "gain_db": 0.0})
}

/// Adds a note. Its text is its identifier.
fn write(store: &Store, asset: &str, text: &str, sample: i64, duration: Option<i64>, rate: u32) {
    let mut position = json!({"sample": sample, "sample_rate": rate});
    if let Some(duration) = duration {
        position["duration_samples"] = json!(duration);
    }
    store.add_note(asset, &json!({"identifier": text, "text": text, "position": position}), &operator()).unwrap();
}

/// Gives the text and the places of each note.
fn places(answer: &Value) -> Vec<(String, Value)> {
    answer["notes"].as_array().unwrap().iter().map(|note| (note["note"]["text"].as_str().unwrap().into(), note["places"].clone())).collect()
}

fn at(sample: i64, rate: u32) -> Value {
    json!({"sample": sample, "sample_rate": rate, "certainty": "exact"})
}

/// The "done when" of the issue: the source is rendered again, and its notes are in each render, at the sample that they are about.
#[test]
fn a_note_survives_a_new_render() {
    let folder = Folder::new("follow-done-when");
    let store = folder.store();
    make(&folder, &store, TAKE, None, 48_000, &Value::Null);
    for (text, sample) in [("before", 999), ("first", 1000), ("last", 4999), ("after", 5000)] {
        write(&store, TAKE, text, sample, None, 48_000);
    }
    make(&folder, &store, EXPORT, Some(TAKE), 48_000, &export(1000, 5000));
    let first = store.notes(EXPORT).unwrap();
    assert_eq!(places(&first), [("first".into(), json!([at(0, 48_000)])), ("last".into(), json!([at(3999, 48_000)]))]);
    assert_eq!((&first["cut_away"], &first["sample_rate"], &first["notes"][0]["asset"], &first["notes"][0]["steps"]), (&json!(2), &json!(48_000), &json!(TAKE), &json!(1)));
    // The new render has another cut.
    make(&folder, &store, SECOND, Some(TAKE), 48_000, &export(400, 1200));
    assert_eq!(places(&store.notes(SECOND).unwrap()), [("before".into(), json!([at(599, 48_000)])), ("first".into(), json!([at(600, 48_000)]))]);
    // A file made from the first render: two steps.
    make(&folder, &store, THIRD, Some(EXPORT), 48_000, &export(3000, 4000));
    write(&store, EXPORT, "on the render", 3001, None, 48_000);
    assert_eq!(places(&store.notes(THIRD).unwrap()), [("on the render".into(), json!([at(1, 48_000)])), ("last".into(), json!([at(999, 48_000)]))]);
    assert_eq!(places(&store.notes(TAKE).unwrap()).len(), 4, "a note does not go up to the source");
}

#[test]
fn a_note_over_a_range_keeps_the_part_that_is_left() {
    let folder = Folder::new("follow-range");
    let store = folder.store();
    make(&folder, &store, TAKE, None, 48_000, &Value::Null);
    for (text, sample, duration) in [("start", 900, 200), ("end", 4900, 200), ("all", 0, 9000), ("inside", 2000, 10), ("gone", 500, 500)] {
        write(&store, TAKE, text, sample, Some(duration), 48_000);
    }
    make(&folder, &store, EXPORT, Some(TAKE), 48_000, &export(1000, 5000));
    let range = |sample: i64, duration: i64, is_cut: bool| {
        let mut place = at(sample, 48_000);
        place["duration_samples"] = json!(duration);
        if is_cut {
            place["cut"] = json!(true);
        }
        json!([place])
    };
    let expected = [("start".into(), range(0, 100, true)), ("all".into(), range(0, 4000, true)), ("inside".into(), range(1000, 10, false)), ("end".into(), range(3900, 100, true))];
    assert_eq!(places(&store.notes(EXPORT).unwrap()), expected);
}

#[test]
fn a_note_is_at_the_same_moment_in_a_file_with_another_sample_rate() {
    let folder = Folder::new("follow-rate");
    let store = folder.store();
    make(&folder, &store, TAKE, None, 96_000, &Value::Null);
    for (text, sample) in [("whole", 96_000 + 960), ("between", 96_000 + 1), ("last", 2 * 96_000 - 1)] {
        write(&store, TAKE, text, sample, None, 96_000);
    }
    make(&folder, &store, EXPORT, Some(TAKE), 44_100, &export(96_000, 2 * 96_000));
    let near = |sample: i64| json!([{"sample": sample, "sample_rate": 44_100, "certainty": "nearest"}]);
    // The last one is nearest to sample 44100, which is after the end.
    assert_eq!(places(&store.notes(EXPORT).unwrap()), [("between".into(), near(0)), ("whole".into(), json!([at(441, 44_100)])), ("last".into(), near(44_099))]);
    // Back to the first rate over two steps: nothing is lost on the way.
    make(&folder, &store, SECOND, Some(EXPORT), 96_000, &export(0, 44_100));
    assert_eq!(places(&store.notes(SECOND).unwrap()), [("between".into(), json!([at(1, 96_000)])), ("whole".into(), json!([at(960, 96_000)])), ("last".into(), json!([at(95_999, 96_000)]))]);
    let wrong = store.add_note(TAKE, &json!({"identifier": "x", "text": "x", "position": {"sample": 1, "sample_rate": 48_000}}), &operator());
    assert!(matches!(&wrong, Err(Error::Refused(reason)) if reason.contains("96000 samples in a second")), "{wrong:?}");
}

/// A clip of the take twice, with a gap, and of another recording.
fn clip() -> Value {
    let piece = |source: &str, first: u64, last: u64| json!({"source": {"kind": "asset", "uuid": source, "sample_rate": 48_000}, "first_sample": first, "last_sample": last, "tracks": [1]});
    let mut second = piece(TAKE, 1050, 1149);
    second["gap_before_samples"] = json!(10);
    json!({"schema": "wbs-virtual-clip/1", "uuid": "019b7212-0000-7000-8000-000000000099", "sample_rate": 48_000, "pieces": [piece(TAKE, 1000, 1099), second, piece(SECOND, 0, 9)]})
}

#[test]
fn a_note_is_in_every_piece_of_a_virtual_clip_and_in_the_file_made_from_it() {
    let folder = Folder::new("follow-clip");
    let store = folder.store();
    make(&folder, &store, TAKE, None, 48_000, &Value::Null);
    make(&folder, &store, SECOND, None, 48_000, &Value::Null);
    write(&store, TAKE, "twice", 1060, None, 48_000);
    write(&store, TAKE, "once", 1099 + 50, None, 48_000);
    write(&store, TAKE, "never", 1150, None, 48_000);
    write(&store, SECOND, "other", 9, None, 48_000);
    let expected = [("twice".into(), json!([at(60, 48_000), at(120, 48_000)])), ("once".into(), json!([at(209, 48_000)])), ("other".into(), json!([at(219, 48_000)]))];
    let answer = store.notes_of_clip(&clip()).unwrap();
    assert_eq!((&places(&answer)[..], &answer["cut_away"]), (&expected[..], &json!(1)));
    // The file names one source, and its clip names both.
    make(&folder, &store, EXPORT, Some(TAKE), 48_000, &json!({"make": "export", "clip": clip()}));
    assert_eq!(places(&store.notes(EXPORT).unwrap()), expected);
    // A clip in a clip is told.
    let mut nested = clip();
    nested["pieces"][2]["source"]["kind"] = json!("clip");
    assert!(store.notes_of_clip(&nested).unwrap()["not_followed"][0].as_str().unwrap().contains("inside another one"));
    assert!(matches!(store.notes_of_clip(&json!({"pieces": []})), Err(Error::Refused(_))));
}

#[test]
fn a_place_that_is_not_certain_is_told_and_not_guessed() {
    let folder = Folder::new("follow-uncertain");
    let store = folder.store();
    make(&folder, &store, TAKE, None, 48_000, &Value::Null);
    write(&store, TAKE, "note", 1000, None, 48_000);
    let reason = |asset: &str| {
        let answer = store.notes(asset).unwrap();
        assert_eq!((answer["notes"].as_array().unwrap().len(), &answer["notes"][0]["places"], &answer["cut_away"]), (1, &json!([]), &json!(0)), "{answer}");
        answer["notes"][0]["reason"].as_str().unwrap().to_string()
    };
    // A person says what it was made from, and there is no file.
    store.register_asset(THIRD).unwrap();
    store.add(THIRD, "relations", &json!({"relation": "isDerivedFrom", "target": {"asset": TAKE}}), &operator()).unwrap();
    assert!(reason(THIRD).contains("no file of"));
    // A recipe of another program, and one with no cut.
    make(&folder, &store, SECOND, Some(TAKE), 48_000, &json!({"make": "stretch", "factor": 1.1}));
    assert!(reason(SECOND).contains("the recipe"));
    let export_path = make(&folder, &store, EXPORT, Some(TAKE), 48_000, &export(500, 2000));
    assert_eq!(places(&store.notes(EXPORT).unwrap()), [("note".into(), json!([at(500, 48_000)]))]);
    // The file is not there now: a drive that is not connected.
    std::fs::rename(&export_path, folder.0.join("elsewhere")).unwrap();
    assert!(reason(EXPORT).contains("can be read"));
}

#[test]
fn a_repaired_copy_and_a_lost_source_keep_the_notes() {
    let folder = Folder::new("follow-repair");
    let store = folder.store();
    // Only its UUID (Universally Unique Identifier) is known: the rate is that of its note.
    store.register_asset(TAKE).unwrap();
    write(&store, TAKE, "note", 88_200, None, 88_200);
    make(&folder, &store, SECOND, Some(TAKE), 48_000, &json!({"make": "repair", "samples": 96_000}));
    make(&folder, &store, EXPORT, Some(TAKE), 48_000, &export(44_100, 176_400));
    assert_eq!(places(&store.notes(SECOND).unwrap()), [("note".into(), json!([at(48_000, 48_000)]))]);
    assert_eq!(places(&store.notes(EXPORT).unwrap()), [("note".into(), json!([at(24_000, 48_000)]))]);
}

#[test]
fn numbers_that_are_too_large_give_a_reason_and_no_fault() {
    let folder = Folder::new("follow-large");
    let store = folder.store();
    make(&folder, &store, TAKE, None, 767_999, &Value::Null);
    write(&store, TAKE, "note", i64::MAX - 1, Some(1), 767_999);
    make(&folder, &store, EXPORT, Some(TAKE), 767_997, &export(0, u64::MAX));
    make(&folder, &store, SECOND, Some(EXPORT), 767_991, &export(1, u64::MAX));
    for asset in [TAKE, EXPORT, SECOND] {
        let note = store.notes(asset).unwrap()["notes"][0].clone();
        assert!(note["places"][0]["sample"].is_i64() || note["reason"].is_string(), "{note}");
    }
}

/// Gives each marker in the file: its sample, its length and its text.
fn markers_in(path: &Path) -> Vec<(u32, u32, String)> {
    let bytes = std::fs::read(path).unwrap();
    let number = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let (mut position, mut points, mut texts, mut lengths) = (12, Vec::new(), HashMap::new(), HashMap::new());
    while position < bytes.len() {
        let (name, length) = (&bytes[position..position + 4], number(position + 4) as usize);
        let start = position + 8;
        if name == b"cue " {
            points = (0..number(start) as usize).map(|place| (number(start + 4 + place * 24), number(start + 24 + place * 24))).collect();
        }
        if name == b"LIST" && &bytes[start..start + 4] == b"adtl" {
            let mut at = start + 4;
            while at < start + length {
                let part = number(at + 4) as usize;
                match &bytes[at..at + 4] {
                    b"labl" => drop(texts.insert(number(at + 8), String::from_utf8(bytes[at + 12..at + 8 + part - 1].to_vec()).unwrap())),
                    _ => drop(lengths.insert(number(at + 8), number(at + 12))),
                }
                at += 8 + part + part % 2;
            }
        }
        position = start + length + length % 2;
    }
    points.into_iter().map(|(marker, sample)| (sample, lengths.get(&marker).copied().unwrap_or_default(), texts[&marker].clone())).collect()
}

#[test]
fn the_notes_go_into_an_exported_copy_as_markers_and_never_into_the_recording() {
    let folder = Folder::new("follow-markers");
    let store = folder.store();
    let take = make(&folder, &store, TAKE, None, 48_000, &Value::Null);
    let copy = make(&folder, &store, EXPORT, Some(TAKE), 48_000, &export(1000, 5000));
    let recording = std::fs::read(&take).unwrap();
    let text = copy.to_str().unwrap();
    assert!(matches!(store.set_profile("review", &["markers".into()]), Err(Error::Refused(_))));
    store.set_profile("review", &[NOTE_MARKERS.into()]).unwrap();
    store.set_file_profile(text, Some("review")).unwrap();
    assert!(matches!(store.set_file_profile(take.to_str().unwrap(), Some("review")), Err(Error::Refused(_))));
    let run = |state: &str| {
        let outcomes: Vec<_> = std::iter::from_fn(|| store.run_write_back().unwrap()).collect();
        assert!(matches!(&outcomes[..], [outcome] if outcome.state == state), "{outcomes:?}");
        markers_in(&copy)
    };
    assert_eq!(run("done"), []);
    // A note on the recording puts its export into the queue.
    let agent = json!({"who": "person", "names": [{"text": "Testa Undeclared"}]});
    store.add_note(TAKE, &json!({"identifier": "one", "text": "Too loud", "agent": agent, "position": {"sample": 1480, "sample_rate": 48_000, "duration_samples": 20}}), &operator()).unwrap();
    assert_eq!(run("done"), [(480, 20, "Too loud".into())]);
    write(&store, EXPORT, "own", 3, None, 48_000);
    assert_eq!(run("done"), [(3, 0, "own".into()), (480, 20, "Too loud".into())]);
    assert!(!String::from_utf8_lossy(&std::fs::read(&copy).unwrap()).contains("Undeclared"));
    // One that is done leaves the file. The audio is the same all the time: the write-back checks it.
    let revision = store.notes(TAKE).unwrap()["notes"][0]["revision"].as_i64().unwrap();
    store.change_note(TAKE, "one", &crate::NoteChange { state: Some(State::Done), text: None }, revision, &operator()).unwrap();
    assert_eq!(run("done"), [(3, 0, "own".into())]);
    // Without the markers in its profile the file loses ours.
    store.set_profile("review", &["titles".into()]).unwrap();
    assert_eq!(run("done"), []);
    assert_eq!(std::fs::read(&take).unwrap(), recording, "the recording is never changed");
}

#[test]
fn the_markers_of_another_program_are_kept() {
    let folder = Folder::new("follow-other-markers");
    let store = folder.store();
    let copy = folder.0.join("copy.wav");
    let theirs = [&1u32.to_le_bytes()[..], &7u32.to_le_bytes(), &9u32.to_le_bytes(), b"data", &[0; 8], &9u32.to_le_bytes()].concat();
    write_wave_of(&copy, EXPORT, Some((TAKE, export(0, 100))), 48_000, AUDIO, &[(b"cue ", &theirs)]);
    store.register_file(&copy).unwrap();
    write(&store, EXPORT, "own", 3, None, 48_000);
    store.set_profile("review", &[NOTE_MARKERS.into()]).unwrap();
    store.set_file_profile(copy.to_str().unwrap(), Some("review")).unwrap();
    let outcome = store.run_write_back().unwrap().unwrap();
    assert!(outcome.state == "refused" && outcome.message.as_ref().unwrap().contains("another program"), "{outcome:?}");
    store.set_profile("review", &["titles".into()]).unwrap();
    assert_eq!(store.run_write_back().unwrap().unwrap().state, "done");
    assert!(std::fs::read(&copy).unwrap().windows(theirs.len()).any(|window| window == theirs));
}

/// Two small files, each with the one before it two thousand times, give a note no four million places.
#[test]
fn a_file_with_very_many_pieces_gives_a_reason() {
    let folder = Folder::new("follow-many-pieces");
    let store = folder.store();
    make(&folder, &store, TAKE, None, 48_000, &Value::Null);
    write(&store, TAKE, "everywhere", 0, None, 48_000);
    for (asset, source, last) in [(SECOND, TAKE, 0), (THIRD, SECOND, 1999)] {
        let piece = json!({"source": {"kind": "asset", "uuid": source, "sample_rate": 48_000}, "first_sample": 0, "last_sample": last, "tracks": [1]});
        let clip = json!({"schema": "wbs-virtual-clip/1", "uuid": "019b7212-0000-7000-8000-000000000099", "sample_rate": 48_000, "pieces": vec![piece; 2000]});
        make(&folder, &store, asset, Some(source), 48_000, &json!({"make": "export", "clip": clip}));
    }
    assert_eq!(store.notes(SECOND).unwrap()["notes"][0]["places"].as_array().unwrap().len(), 2000);
    let answer = store.notes(THIRD).unwrap();
    assert_eq!((&answer["notes"][0]["places"], answer["notes"][0]["reason"].as_str().unwrap().contains("too many pieces")), (&json!([]), true));
}

/// A file with the longest chunk of metadata hundreds of times is not read to its end, and nothing is written into it.
#[test]
fn the_metadata_of_one_file_has_a_limit() {
    let folder = Folder::new("follow-metadata");
    let path = folder.0.join("many.wav");
    write_wave_of(&path, TAKE, None, 48_000, AUDIO, &[]);
    let bytes = std::fs::read(&path).unwrap();
    let (length, path) = (bytes.len() as u64, folder.0.join("larger.wav"));
    std::fs::write(&path, bytes).unwrap();
    let mut file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    let step = 8 + (16u64 << 20);
    for place in 0..6 {
        std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(length + place * step)).unwrap();
        std::io::Write::write_all(&mut file, &[&b"LIST"[..], &(16u32 << 20).to_le_bytes()].concat()).unwrap();
    }
    file.set_len(length + 6 * step).unwrap();
    let wave = WaveFile::read(&path).unwrap();
    assert!(wave.fault.as_deref().is_some_and(|fault| fault.contains("more metadata")), "{:?}", wave.fault);
    assert_eq!(wave.uuid.as_deref(), Some(TAKE));
}
