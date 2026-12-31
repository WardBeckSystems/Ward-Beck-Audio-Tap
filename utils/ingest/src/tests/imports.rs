// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What an import does: the copy, the record, the identity, and a file that is there already.

use super::*;
use crate::{Follower, Gate, IdentifierFrom, State, Way};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

const IDENTIFIER: &str = "019b7000-0000-7000-8000-000000000001";

fn checksum(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A file with an identifier. `scene` changes only the headers.
fn identified(identifier: &str, scene: &str, seed: u8) -> Vec<u8> {
    riff(&[format(1), ixml(&format!("<SCENE>{scene}</SCENE><FILE_UID>{identifier}</FILE_UID>")), chunk(b"data", &audio(seed, 300))])
}

/// The "Done when" of the issue: a Broadcast WAVE of another maker is found by its own metadata, also after a restart.
#[test]
fn a_foreign_broadcast_wave_is_found_by_its_own_metadata() {
    let place = Place::new();
    let store = place.store();
    let bytes = riff(&[bext("Loon on the lake", 1), format(1), ixml("<SCENE>Harbour 7</SCENE><NOTE>wind &lt; 10</NOTE>"), chunk(b"data", &audio(1, 300)), chunk(b"axml", b"<x/>")]);
    let (record, path) = place.arrive(&store, &place.put("ZOOM0001.WAV", &bytes));
    place.arrive(&store, &place.put("other.wav", &plain(9)));
    assert_eq!(std::fs::read(&path).unwrap(), bytes, "not one chunk is stripped or changed");
    assert_eq!((record.asset.uuid_from, record.source.way), (IdentifierFrom::Import, Way::Folder));
    assert_eq!(record.asset.audio_sha256, Some(checksum(&audio(1, 300))));
    let look = |store: &Store| {
        for words in ["loon", "LAKE harbour", "foreign recorder", "wind <", "zoom0001"] {
            let found = store.search(words, 10);
            assert_eq!(found.iter().map(|found| found.uuid).collect::<Vec<_>>(), [record.asset.uuid], "{words}");
        }
        assert!(store.search("loon desert", 10).is_empty() && store.search(" ", 10).is_empty());
        assert_eq!(store.record(&record.asset.uuid).as_ref(), Some(&record));
    };
    look(&store);
    drop(store);
    look(&place.store());
}

#[test]
fn an_identifier_stays_and_other_audio_cannot_take_it() {
    let place = Place::new();
    let store = place.store();
    let (first, path) = place.arrive(&store, &place.put("a.wav", &identified(IDENTIFIER, "1", 1)));
    assert_eq!((first.asset.uuid.to_string().as_str(), first.asset.uuid_from), (IDENTIFIER, IdentifierFrom::File));
    // Another program changed the audio and kept the identifier.
    let (second, _) = place.arrive(&store, &place.put("b.wav", &identified(IDENTIFIER, "1", 2)));
    assert_ne!(second.asset.uuid, first.asset.uuid);
    assert_eq!((second.asset.uuid_refused, second.state), (Some(first.asset.uuid), State::Imported));
    // The text of another maker is no UUID (Universally Unique Identifier): it stays in the record.
    let (third, _) = place.arrive(&store, &place.put("c.wav", &identified("SDaRy1", "1", 3)));
    assert_eq!((third.asset.uuid_from, third.headers.ixml.unwrap().file_identifier.as_deref()), (IdentifierFrom::Import, Some("SDaRy1")));
    assert_eq!(std::fs::read(path).unwrap(), identified(IDENTIFIER, "1", 1), "the file is not changed");
}

#[test]
fn a_renamed_file_and_a_file_with_other_headers_are_known_by_their_audio() {
    let place = Place::new();
    let store = place.store();
    let (first, _) = place.arrive(&store, &place.put("a.wav", &identified(IDENTIFIER, "1", 1)));
    let again = |name: &str, bytes: &[u8]| match place.import(&store, &place.put(name, bytes)).unwrap() {
        Outcome::AlreadyThere { uuid, file, headers_differ, .. } => {
            assert_eq!((uuid, file.as_str()), (first.asset.uuid, "a.wav"));
            headers_differ
        }
        other => panic!("{other:?}"),
    };
    assert!(!again("a.wav", &identified(IDENTIFIER, "1", 1)));
    assert!(!again("renamed.wav", &identified(IDENTIFIER, "1", 1)));
    assert!(again("edited.wav", &identified(IDENTIFIER, "2", 1)), "the answer says that the headers are not the same");
    assert_eq!(place.stored(), ["a.wav", "a.wav.json"]);
    // The same bytes in another format are other audio: 100 frames of one channel, and 50 of two.
    let two_channels = riff(&[format(2), chunk(b"data", &audio(1, 300))]);
    place.arrive(&store, &place.put("two.wav", &two_channels));
}

/// Why: a person empties the card after "already there".
#[test]
fn a_damaged_or_lost_file_in_the_store_is_not_already_there() {
    let place = Place::new();
    let store = place.store();
    let source = place.put("a.wav", &identified(IDENTIFIER, "1", 1));
    let (_, path) = place.arrive(&store, &source);
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)] // A file of this test.
    permissions.set_readonly(false);
    std::fs::set_permissions(&path, permissions).unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    let (second, second_path) = place.arrive(&store, &source);
    assert_eq!((second.asset.uuid.to_string().as_str(), second_path.file_name().unwrap().to_str().unwrap()), (IDENTIFIER, "a (2).wav"));
    std::fs::remove_file(&second_path).unwrap();
    std::fs::remove_file(&path).unwrap();
    place.arrive(&store, &source);
}

#[test]
fn two_files_of_one_name_both_stay() {
    let place = Place::new();
    let store = place.store();
    std::fs::create_dir(place.card().join("two")).unwrap();
    let (_, first) = place.arrive(&store, &place.put("a.wav", &plain(1)));
    let (record, second) = place.arrive(&store, &place.put("two/a.wav", &plain(2)));
    assert_eq!((record.file.as_str(), record.source.name.as_str()), ("a (2).wav", "a.wav"));
    assert_eq!((std::fs::read(first).unwrap(), std::fs::read(second).unwrap()), (plain(1), plain(2)));
    // A name of which only the record is there is taken too.
    std::fs::write(place.store_folder().join("b.wav.json"), "somebody's").unwrap();
    assert_eq!(place.arrive(&store, &place.put("b.wav", &plain(3))).0.file, "b (2).wav");
    assert_eq!(std::fs::read_to_string(place.store_folder().join("b.wav.json")).unwrap(), "somebody's");
}

#[test]
fn the_source_keeps_its_bytes_and_times_and_can_be_read_only() {
    let place = Place::new();
    let store = place.store();
    let source = place.put("a.wav", &plain(1));
    let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    std::fs::File::options().write(true).open(&source).unwrap().set_times(std::fs::FileTimes::new().set_accessed(long_ago).set_modified(long_ago)).unwrap();
    let mut permissions = std::fs::metadata(&source).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&source, permissions).unwrap();
    #[cfg(unix)]
    let folder_mode = |mode| std::os::unix::fs::PermissionsExt::from_mode(mode);
    #[cfg(unix)]
    std::fs::set_permissions(place.card(), folder_mode(0o555)).unwrap();
    let before = std::fs::metadata(&source).unwrap();
    let (record, path) = place.arrive(&store, &source);
    let after = std::fs::metadata(&source).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::set_permissions(place.card(), folder_mode(0o755)).unwrap();
        assert_eq!((after.ctime(), after.ctime_nsec(), after.mode()), (before.ctime(), before.ctime_nsec(), before.mode()));
    }
    assert_eq!(after.modified().unwrap(), before.modified().unwrap());
    #[cfg(target_os = "linux")]
    assert_eq!(after.accessed().unwrap(), before.accessed().unwrap());
    assert_eq!(std::fs::read(&source).unwrap(), plain(1));
    assert_eq!(record.source.modified_unix_seconds, Some(1_000_000_000));
    assert!(std::fs::metadata(path).unwrap().permissions().readonly() && record.not_read_only.is_none());
}

/// Audio that is not what the recorder sealed is stopped, and a take that was never closed is told.
#[test]
fn the_seal_of_the_recorder_is_checked() {
    let place = Place::new();
    let store = place.store();
    let sealed = |seal: &str, seed: u8| riff(&[format(1), ixml(&format!("<WARD_BECK><AUDIO_SHA256>{seal}</AUDIO_SHA256></WARD_BECK>")), chunk(b"data", &audio(seed, 300))]);
    let seal = checksum(&audio(1, 300));
    assert_eq!(place.arrive(&store, &place.put("good.wav", &sealed(&seal, 1))).0.state, State::Imported);
    let (changed, _) = place.arrive(&store, &place.put("changed.wav", &sealed(&seal, 2)));
    assert_eq!(changed.state, State::Quarantined);
    assert!(changed.reasons[0].contains("changed since"));
    let (open, _) = place.arrive(&store, &place.put("open.wav", &sealed(&" ".repeat(64), 3)));
    assert_eq!((open.state, open.headers.findings[0].kind), (State::Imported, crate::FindingKind::NotSealed));
}

struct NoMono;
impl Gate for NoMono {
    fn reasons(&self, record: &Record, copy: &Path) -> Vec<String> {
        assert!(copy.is_file());
        record.headers.format.iter().filter(|format| format.channels == 1).map(|_| "one channel".into()).collect()
    }
}

struct Listener(Arc<Mutex<Vec<(State, String)>>>);
impl Follower for Listener {
    fn arrived(&self, record: &Record, file: &Path) {
        assert!(file.is_file() && crate::record::record_path(file).is_file());
        self.0.lock().unwrap().push((record.state, record.file.clone()));
    }
}

#[test]
fn a_gate_stops_a_file_and_a_follower_hears_of_each() {
    let place = Place::new();
    let store = place.store();
    let heard = Arc::new(Mutex::new(Vec::new()));
    let hooks = Hooks { guard: None, gates: vec![Box::new(NoMono)], followers: vec![Box::new(Listener(heard.clone()))] };
    place.import_with(&store, &place.put("one.wav", &plain(1)), &hooks).unwrap();
    place.import_with(&store, &place.put("two.wav", &riff(&[format(2), chunk(b"data", &audio(1, 300))])), &hooks).unwrap();
    place.import_with(&store, &place.card().join("two.wav"), &hooks).unwrap();
    assert_eq!(*heard.lock().unwrap(), [(State::Quarantined, "one.wav".to_string()), (State::Imported, "two.wav".to_string())]);
}

#[test]
fn an_upload_comes_in_parts_and_is_checked() {
    let place = Place::new();
    let store = place.store();
    let bytes = plain(1);
    let begin = |checksum| store.begin_upload("../up.wav", bytes.len() as u64, checksum).unwrap();
    let mut upload = begin(Some(checksum(&bytes)));
    assert_eq!(upload.add(0, &bytes[..100]), Ok(100));
    assert!(matches!(upload.add(0, &bytes[..100]), Err(Failure::Refused(_))), "a part that came already");
    assert!(matches!(upload.add(100, &vec![0; bytes.len()]), Err(Failure::Refused(_))), "more than was announced");
    upload.add(100, &bytes[100..]).unwrap();
    let Outcome::Arrived(record, path) = store.import_upload(upload, &Hooks::default(), &Control::default()).unwrap() else { panic!() };
    assert_eq!((record.source.way, path), (Way::Upload, place.store_folder().join("_up.wav")));
    let mut wrong = begin(Some(checksum(b"other")));
    wrong.add(0, &bytes).unwrap();
    assert!(matches!(store.import_upload(wrong, &Hooks::default(), &Control::default()), Err(Failure::Failed(_))));
    let mut half = begin(None);
    half.add(0, &bytes[..9]).unwrap();
    assert!(store.import_upload(half, &Hooks::default(), &Control::default()).is_err());
    assert!(store.begin_upload("empty.wav", 0, None).is_err());
    assert_eq!(place.left_over(), Vec::<String>::new());
}

/// A real take, made by the recorder code of M411-Sprockets (b0d5640): this crate reads its identity as SPROCKETS does.
#[test]
fn a_take_of_sprockets_keeps_its_identity() {
    let place = Place::new();
    let store = place.store();
    let (record, _) = place.arrive(&store, &place.put("take.wav", include_bytes!("sprockets-take.wav")));
    assert_eq!((record.state, record.headers.findings.len()), (State::Imported, 0));
    assert_eq!((record.asset.uuid.to_string().as_str(), record.asset.uuid_from), ("00000526-5fe8-7b40-b40a-7f6a0016d3ef", IdentifierFrom::File));
    assert_eq!(record.asset.audio_sha256, record.headers.ixml.as_ref().unwrap().audio_sha256);
    assert_eq!(record.headers.bext.as_ref().unwrap().time_reference, 48_000);
    assert_eq!(store.search("sprockets trk1", 5).len(), 1);
}
