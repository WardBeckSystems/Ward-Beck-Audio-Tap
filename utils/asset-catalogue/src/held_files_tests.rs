// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the look at the files of the held assets.

use super::*;
use crate::holds::Declaration;
use crate::tests::{write_wave, Folder, EXPORT, TAKE};

/// Gives what changed since the last look: (path, before, now).
fn look(store: &Store) -> Vec<(String, Option<String>, Place)> {
    let mut found: Vec<_> = store.check_held_files().unwrap().into_iter().map(|place| (place.path.rsplit('/').next().unwrap().to_string(), place.before, place.now)).collect();
    found.sort_by(|one, other| one.0.cmp(&other.0));
    found
}

#[test]
fn a_held_file_that_was_deleted_outside_the_tap_is_found() {
    let folder = Folder::new("held-files");
    let store = folder.store();
    let drive = folder.0.join("drive");
    std::fs::create_dir_all(&drive).unwrap();
    let (take, copy, export) = (folder.0.join("take.wav"), drive.join("copy.wav"), folder.0.join("export.wav"));
    write_wave(&take, TAKE, None, &[1; 30], &[]);
    write_wave(&copy, TAKE, None, &[1; 30], &[]);
    write_wave(&export, EXPORT, Some("export"), &[1; 30], &[]);
    [&take, &copy, &export].into_iter().for_each(|path| drop(store.register_file(path).unwrap()));
    assert_eq!(look(&store), [], "nothing is held");
    store.place_hold(TAKE, &Declaration { by: "A. Person".into(), why: "a claim".into() }).unwrap();
    let first: Vec<_> = look(&store).into_iter().map(|place| (place.0, place.2)).collect();
    assert_eq!(first, [("copy.wav".into(), Place::There), ("export.wav".into(), Place::There), ("take.wav".into(), Place::There)]);
    assert_eq!(look(&store), []);
    assert_eq!(store.held_files().unwrap(), json!({"assets": 2, "without_file": [], "files": [], "complete": true}));
    // A person deletes one file, renames the folder of the other, and puts another recording in the place of the export.
    std::fs::remove_file(&take).unwrap();
    std::fs::rename(&drive, folder.0.join("elsewhere")).unwrap();
    std::fs::rename(&export, folder.0.join("moved.wav")).unwrap();
    write_wave(&export, "019b7212-0000-7000-8000-000000000003", None, &[2; 30], &[]);
    // The catalogue forgets the old place of the export here. The look does not.
    store.register_file(&export).unwrap();
    let there = Some("there".to_string());
    assert_eq!(look(&store), [("copy.wav".into(), there.clone(), Place::FolderAbsent), ("export.wav".into(), there.clone(), Place::Replaced), ("take.wav".into(), there, Place::Missing)]);
    let report = store.held_files().unwrap();
    assert_eq!((&report["without_file"], report["files"].as_array().unwrap().len()), (&json!([TAKE, EXPORT]), 3));
    // The drive is back, the export is found at its new place, and a file is no audio any more.
    std::fs::rename(folder.0.join("elsewhere"), &drive).unwrap();
    store.register_file(&folder.0.join("moved.wav")).unwrap();
    std::fs::write(&take, "no audio").unwrap();
    assert_eq!(look(&store).len(), 3);
    let report = store.held_files().unwrap();
    assert_eq!((&report["without_file"], report["files"].as_array().unwrap().len()), (&json!([]), 2), "{report}");
}
