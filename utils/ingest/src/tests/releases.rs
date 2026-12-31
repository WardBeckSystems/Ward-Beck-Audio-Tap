// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The way out of the quarantine.

use super::*;
use crate::{Follower, Gate, Guard, Permission, State};
use std::sync::{Arc, Mutex};

/// Rejects every file, and notes the state of each file that it is told of.
#[derive(Clone, Default)]
struct No(Arc<Mutex<Vec<State>>>);

impl Gate for No {
    fn reasons(&self, _: &Record, _: &Path) -> Vec<String> { vec!["no".into()] }
}

impl Follower for No {
    fn arrived(&self, record: &Record, file: &Path) {
        assert!(file.is_file());
        self.0.lock().unwrap().push(record.state);
    }
}

/// Knows of no hold, or of one on every file.
struct Holds(bool);

impl Guard for Holds {
    fn may_move(&self, record: &Record, path: &Path) -> Result<(), String> {
        assert!(path.is_file() && record.state == State::Quarantined, "the file as it is before the move");
        if self.0 { Err("it is under a legal hold".into()) } else { Ok(()) }
    }
}

fn hooks(no: &No) -> Hooks {
    Hooks { guard: Some(Box::new(Holds(false))), gates: vec![Box::new(no.clone())], followers: vec![Box::new(no.clone())] }
}

fn permission() -> Permission {
    Permission::new(" Editor ", "the only take").unwrap()
}

fn release(store: &Store, file: &str, hooks: &Hooks) -> Result<Outcome, Failure> {
    store.release(file, &permission(), hooks, &Control::default())
}

#[test]
fn a_release_moves_the_file_and_keeps_the_audit_entry() {
    let (place, no) = (Place::new(), No::default());
    let (store, hooks) = (place.store(), hooks(&no));
    // The name is taken in the store: the file from the quarantine gets the next one.
    place.arrive(&store, &place.put("a.wav", &plain(1)));
    let source = place.put("a.wav", &plain(2));
    let Outcome::Arrived(rejected, _) = place.import_with(&store, &source, &hooks).unwrap() else { panic!() };
    let Outcome::Arrived(record, path) = release(&store, "a.wav", &hooks).unwrap() else { panic!() };
    assert_eq!((path, std::fs::read(place.store_folder().join("a (2).wav")).unwrap()), (place.store_folder().join("a (2).wav"), plain(2)));
    let entry = &record.overrides[0];
    assert_eq!((entry.by.as_str(), entry.why.as_str(), &entry.reasons[..]), ("Editor", "the only take", &["no".to_string()][..]));
    assert!(entry.unix_seconds >= rejected.imported_unix_seconds && record.reasons.is_empty());
    assert_eq!((&record.asset, record.state), (&rejected.asset, State::Imported));
    assert_eq!(*no.0.lock().unwrap(), [State::Quarantined, State::Imported]);
    assert_eq!((std::fs::read_dir(place.store_folder().join("Quarantine")).unwrap().count(), place.left_over().len(), store.count()), (0, 0, 2));
    assert!(matches!(release(&store, "a.wav", &hooks), Err(Failure::Refused(_))), "one time only");
    assert!(matches!(place.import_with(&store, &source, &hooks).unwrap(), Outcome::AlreadyThere { state: State::Imported, .. }));
    drop(store);
    assert_eq!(place.store().record(&record.asset.uuid).as_ref(), Some(&*record), "after a restart");
}

#[test]
fn what_must_not_come_out_stays() {
    let (place, no) = (Place::new(), No::default());
    let (store, hooks) = (place.store(), hooks(&no));
    std::fs::write(place.store_folder().join("outside.wav"), plain(9)).unwrap();
    for (name, bytes) in [("bad.wav", b"bad".to_vec()), ("changed.wav", plain(1)), ("twin.wav", plain(2))] {
        place.import_with(&store, &place.put(name, &bytes), &hooks).unwrap();
    }
    let quarantine = place.store_folder().join("Quarantine");
    for name in ["../outside.wav", "outside.wav", "", "bad.wav.json", "bad.wav"] {
        assert!(matches!(release(&store, name, &hooks), Err(Failure::Refused(_))), "{name}");
    }
    std::fs::rename(quarantine.join("changed.wav"), quarantine.join("old")).unwrap();
    std::fs::write(quarantine.join("changed.wav"), plain(7)).unwrap();
    assert!(matches!(release(&store, "changed.wav", &hooks), Err(Failure::Failed(_))));
    // The same audio with other headers came in later.
    place.arrive(&store, &place.put("good.wav", &riff(&[format(1), ixml("<SCENE>1</SCENE>"), chunk(b"data", &audio(2, 300))])));
    assert!(matches!(release(&store, "twin.wav", &hooks).unwrap(), Outcome::AlreadyThere { headers_differ: true, .. }));
    assert!(["bad.wav", "changed.wav", "twin.wav"].iter().all(|name| quarantine.join(name).is_file()));
    assert!(Permission::new(" ", "why").is_err() && Permission::new("by", "").is_err() && Permission::new("by", &"x".repeat(1001)).is_err());
}

/// A stop after the file has its name in the store, and before its record has.
#[test]
fn a_stop_during_a_release_leaves_one_file_with_its_record() {
    let (place, no) = (Place::new(), No::default());
    let store = place.store();
    place.import_with(&store, &place.put("a.wav", &plain(1)), &hooks(&no)).unwrap();
    let old_record = std::fs::read(place.store_folder().join("Quarantine/a.wav.json")).unwrap();
    let Outcome::Arrived(record, path) = release(&store, "a.wav", &hooks(&no)).unwrap() else { panic!() };
    drop(store);
    std::fs::rename(place.store_folder().join("a.wav.json"), place.store_folder().join(".wbs-import/019b7000-0000-7000-8000-000000000001.json")).unwrap();
    std::fs::write(place.store_folder().join("Quarantine/a.wav.json"), old_record).unwrap();
    let store = place.store();
    assert_eq!(store.record(&record.asset.uuid).as_ref(), Some(&*record));
    assert!(path.is_file() && store.count() == 1 && place.left_over().is_empty());
    assert!(matches!(release(&store, "a.wav", &hooks(&no)), Err(Failure::Refused(_))));
}

/// A file under a legal hold stays in the quarantine as it is, and so does every file when nobody can be asked.
#[test]
fn a_held_file_is_not_moved() {
    let (place, no) = (Place::new(), No::default());
    let store = place.store();
    place.import_with(&store, &place.put("a.wav", &plain(1)), &hooks(&no)).unwrap();
    let files = || {
        let mut files: Vec<_> = std::fs::read_dir(place.store_folder().join("Quarantine")).unwrap().flatten().map(|entry| (entry.file_name(), std::fs::read(entry.path()).unwrap())).collect();
        files.sort();
        files
    };
    let before = files();
    for (guard, reason) in [(Some(Box::new(Holds(true)) as Box<dyn Guard>), "under a legal hold"), (None, "nobody can tell")] {
        let Err(Failure::Refused(why)) = release(&store, "a.wav", &Hooks { guard, ..hooks(&no) }) else { panic!("it was moved") };
        assert!(why.contains(reason), "{why}");
        assert_eq!(files(), before);
    }
    assert!(matches!(release(&store, "a.wav", &hooks(&no)).unwrap(), Outcome::Arrived(..)), "after the hold");
}
