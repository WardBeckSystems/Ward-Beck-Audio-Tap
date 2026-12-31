// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Copies that do not reach their end: stopped, cut by a crash, a full disk, a source that fails or changes.

use super::*;
use crate::copy::{check_space, copy_bytes, rename_new, Partial};
use crate::record::record_path;
use std::io::{Read, Write};
use std::sync::atomic::Ordering;

/// Nothing in the store, and nothing left over.
fn assert_nothing(place: &Place) {
    assert_eq!((place.stored(), place.left_over()), (vec![], vec![]));
}

#[test]
fn a_stopped_copy_leaves_nothing() {
    let place = Place::new();
    let store = place.store();
    let source = Source::open(&place.allowed(), &place.put("a.wav", &plain(1))).unwrap();
    let control = Control::default();
    control.stop.store(true, Ordering::Relaxed);
    assert_eq!(store.import(&source, &Hooks::default(), &control).unwrap_err(), Failure::Stopped);
    assert_nothing(&place);
}

/// A crash runs no code: what it leaves is made by hand here.
#[test]
fn what_a_crash_leaves_is_cleared_when_the_store_opens() {
    let place = Place::new();
    let source = place.put("a.wav", &plain(1));
    let work = place.store_folder().join(".wbs-import");
    std::fs::create_dir(&work).unwrap();
    std::fs::write(work.join("019b7000-0000-7000-8000-000000000001.partial"), &plain(1)[..50]).unwrap();
    // The stop came between the record and the name.
    for ending in ["partial", "json"] {
        std::fs::write(work.join(format!("019b7000-0000-7000-8000-000000000002.{ending}")), "x").unwrap();
    }
    std::fs::write(work.join("a note.txt"), "not made here").unwrap();
    let store = place.store();
    assert_eq!((place.stored(), place.left_over()), (vec![], vec!["a note.txt".to_string()]));
    place.arrive(&store, &source);
}

#[test]
fn a_crash_between_the_file_and_its_record_is_finished_at_the_next_open() {
    let place = Place::new();
    let store = place.store();
    let (record, path) = place.arrive(&store, &place.put("a.wav", &plain(1)));
    drop(store);
    let waiting = place.store_folder().join(".wbs-import/019b7000-0000-7000-8000-000000000001.json");
    std::fs::rename(record_path(&path), &waiting).unwrap();
    let store = place.store();
    assert_eq!(store.record(&record.asset.uuid), Some(record));
    assert_eq!(place.left_over(), Vec::<String>::new());
    drop(store);
    // A record whose file is not the one it was made for is not put beside it.
    std::fs::rename(record_path(&path), &waiting).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, plain(2)).unwrap();
    assert_eq!(place.store().count(), 0);
    assert_eq!(place.stored(), ["a.wav"]);
}

#[test]
fn two_taps_cannot_open_one_store() {
    let place = Place::new();
    let store = place.store();
    assert!(Store::open(&place.allowed(), &place.store_folder(), 0).is_err());
    drop(store);
    place.store();
}

#[test]
fn a_store_that_is_not_there_is_not_made() {
    let place = Place::new();
    std::fs::remove_dir(place.store_folder()).unwrap();
    assert!(Store::open(&place.allowed(), &place.store_folder(), 0).is_err());
    assert!(!place.store_folder().exists());
}

/// The device of Linux that is always full.
#[cfg(target_os = "linux")]
#[test]
fn a_full_disk_stops_the_copy() {
    let mut full = std::fs::File::options().write(true).open("/dev/full").unwrap();
    let why = copy_bytes(&mut plain(1).as_slice(), &mut full, plain(1).len() as u64, &Control::default()).unwrap_err().to_string();
    assert!(why.contains("store cannot be written") && why.contains("No space left"), "{why}");
}

#[cfg(unix)]
#[test]
fn a_store_without_room_is_refused_before_the_copy() {
    let place = Place::new();
    let store = Store::open(&place.allowed(), &place.store_folder(), u64::MAX / 2).unwrap();
    let why = place.import(&store, &place.put("a.wav", &plain(1))).unwrap_err().to_string();
    assert!(why.contains("the store is full"), "{why}");
    assert_nothing(&place);
    assert!(check_space(&place.0, 1, 0).is_ok());
}

/// A card that is pulled out.
struct Pulled(usize);
impl Read for Pulled {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        self.0 = self.0.checked_sub(1).ok_or_else(|| std::io::Error::other("no such device"))?;
        bytes[..10].fill(1);
        Ok(10)
    }
}

#[test]
fn a_source_that_fails_or_has_other_bytes_than_it_said_is_an_error() {
    let copy = |source: &mut dyn Read, expected| copy_bytes(&mut Box::new(source), &mut std::io::sink(), expected, &Control::default());
    assert!(copy(&mut Pulled(3), 100).unwrap_err().to_string().contains("after 30 bytes"));
    assert!(copy(&mut [0u8; 9].as_slice(), 10).is_err(), "too few");
    assert!(copy(&mut [0u8; 11].as_slice(), 10).is_err(), "too many: it is still written");
    assert!(copy(&mut [0u8; 10].as_slice(), 10).is_ok());
}

#[test]
fn a_source_that_changes_during_the_copy_is_an_error() {
    let place = Place::new();
    let store = place.store();
    let path = place.put("a.wav", &plain(1));
    let source = Source::open(&place.allowed(), &path).unwrap();
    std::fs::File::options().append(true).open(&path).unwrap().write_all(b"more").unwrap();
    assert!(matches!(store.import(&source, &Hooks::default(), &Control::default()), Err(Failure::Failed(_))));
    assert_nothing(&place);
}

/// A disk that writes something else than it was given.
#[test]
fn a_copy_that_is_not_the_same_is_removed() {
    let place = Place::new();
    let store = place.store();
    let bytes = plain(1);
    let mut upload = store.begin_upload("a.wav", bytes.len() as u64, None).unwrap();
    upload.add(0, &bytes).unwrap();
    let partial = place.left_over().pop().unwrap();
    let mut wrong = bytes.clone();
    wrong[200] ^= 1;
    std::fs::write(place.store_folder().join(".wbs-import").join(partial), wrong).unwrap();
    let why = store.import_upload(upload, &Hooks::default(), &Control::default()).unwrap_err().to_string();
    assert!(why.contains("not the same as the source"), "{why}");
    assert_nothing(&place);
}

#[test]
fn a_file_is_never_renamed_over_another() {
    let place = Place::new();
    let (from, to) = (place.put("from", b"new"), place.put("to", b"old"));
    assert_eq!(rename_new(&from, &to).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!((std::fs::read(&from).unwrap(), std::fs::read(&to).unwrap()), (b"new".to_vec(), b"old".to_vec()));
    let mut partial = Partial::create(&place.card()).unwrap();
    assert!(partial.place(&to).is_err());
    drop(partial);
    assert_eq!(std::fs::read_dir(place.card()).unwrap().count(), 2);
}

/// A disk that fills up during the copy. It needs a disk of one mebibyte at TMPDIR, so it does not run by itself:
/// `docker run --rm --tmpfs /small:size=1m,mode=1777 -e TMPDIR=/small … <test program> --ignored`.
#[test]
#[ignore = "needs a disk of one mebibyte at TMPDIR"]
fn a_disk_that_fills_up_loses_nothing_that_was_there() {
    let place = Place::new();
    let store = place.store();
    let small = riff(&[format(1), chunk(b"data", &audio(1, 300_000))]);
    let (_, first) = place.arrive(&store, &place.put("a.wav", &small));
    // Each of the two has room when it starts, and both together have not.
    let bytes = vec![1; 300_000];
    let mut uploads: Vec<_> = (0..2).map(|_| store.begin_upload("b.wav", 300_000, None).unwrap()).collect();
    let results: Vec<_> = uploads.iter_mut().map(|upload| upload.add(0, &bytes)).collect();
    assert!(results[0].is_ok() && results[1].as_ref().unwrap_err().to_string().contains("No space left"), "{results:?}");
    assert!(place.import(&store, &place.card().join("a.wav")).is_err(), "no room for the copy");
    drop(uploads);
    assert_eq!((place.left_over(), place.stored()), (vec![], vec!["a.wav".to_string(), "a.wav.json".to_string()]));
    assert_eq!(std::fs::read(first).unwrap(), small);
}
