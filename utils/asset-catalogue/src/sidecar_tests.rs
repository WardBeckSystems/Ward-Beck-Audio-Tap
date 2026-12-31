// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the sidecars: when one is written, what is in it, and which file is never replaced.

use super::*;
use crate::tests::files::{every_type_for_a_file, state};
use crate::tests::{check_schema, declared, main_title, operator, privileged, sha256, write_wave, Folder, EXPORT, TAKE};

pub(crate) const AUDIO: &[u8] = &[1, 2, 3, 4, 5, 6];

/// Makes a catalogue with a take in the folder `bin`. No sidecar is asked for yet.
pub(crate) fn take_in(folder: &Folder) -> (Store, PathBuf) {
    let bin = folder.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let take = bin.join("take.wav");
    write_wave(&take, TAKE, None, AUDIO, &[]);
    let store = folder.store();
    store.register_file(&take).unwrap();
    store.set_profile("archive", &every_type_for_a_file()).unwrap();
    (store, take)
}

/// Asks for sidecars in the folder of this recording.
pub(crate) fn ask_beside(store: &Store, take: &Path) {
    store.set_sidecar_folder(take.parent().unwrap(), Some("archive")).unwrap();
}

/// Works through the queue. Gives the state of each sidecar and its message.
pub(crate) fn run(store: &Store) -> Vec<(&'static str, String)> {
    std::iter::from_fn(|| store.run_sidecar().unwrap()).map(|outcome| (outcome.state, outcome.message.unwrap_or_default())).collect()
}

pub(crate) fn text_beside(take: &Path) -> String {
    std::fs::read_to_string(sidecar_of(take)).unwrap()
}

fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

fn add_title(store: &Store, text: &str) {
    store.add(TAKE, "titles", &json!({"kind": "alternative", "texts": [{"text": text}]}), &operator()).unwrap();
}

#[test]
fn nothing_is_written_until_a_person_asks_and_then_each_edit_renews_it() {
    let folder = Folder::new("sidecar");
    let (store, take) = take_in(&folder);
    // The sidecar of SPROCKETS has another name.
    std::fs::write(folder.0.join("bin/take.wav.json"), "{}").unwrap();
    store.add(TAKE, "titles", &main_title("en", "Winter"), &operator()).unwrap();
    assert!(run(&store).is_empty() && store.next_sidecar().unwrap().is_none());
    assert_eq!(names_in(take.parent().unwrap()), ["take.wav", "take.wav.json"]);
    let before = state(&take);
    ask_beside(&store, &take);
    assert_eq!(store.next_sidecar().unwrap(), Some(Duration::ZERO));
    assert_eq!(run(&store), [("done", String::new())]);
    let first = text_beside(&take);
    assert!(first.contains(">Winter</dc:title>") && first.contains(&format!("documentId=\"urn:uuid:{TAKE}\"")) && first.contains(&sha256(AUDIO)), "{first}");
    check_schema(&folder, &first);
    // A second name for the old file: it keeps the old text, so the new one was a whole file before it took the place.
    let old = folder.0.join("old.xml");
    std::fs::hard_link(sidecar_of(&take), &old).unwrap();
    add_title(&store, "Snow");
    assert_eq!(run(&store), [("done", String::new())]);
    assert!(text_beside(&take).contains("Snow") && std::fs::read_to_string(&old).unwrap() == first);
    assert_eq!(names_in(take.parent().unwrap()), ["take.wav", "take.wav.ebucore.xml", "take.wav.json"]);
    assert_eq!((state(&take), std::fs::read_to_string(folder.0.join("bin/take.wav.json")).unwrap()), (before, "{}".into()));
    let listed = store.sidecars().unwrap();
    assert_eq!((&listed["folders"][0]["profile"], &listed["sidecars"][0]["state"], &listed["sidecars"][0]["uuid"]), (&json!("archive"), &json!("done"), &json!(TAKE)));
    // Switched off: what is there stays, and nothing is written any more.
    store.set_sidecar_folder(take.parent().unwrap(), None).unwrap();
    add_title(&store, "Ice");
    assert!(run(&store).is_empty() && !text_beside(&take).contains("Ice"));
    assert!(matches!(store.set_sidecar_folder(take.parent().unwrap(), None), Err(Error::NotFound(_))));
}

#[test]
fn rights_and_people_who_did_not_agree_are_never_in_it() {
    let folder = Folder::new("sidecar-private");
    let (store, take) = take_in(&folder);
    let person = |name: &str, agreed: bool| json!({"kind": "creator", "party": {"who": "person", "names": [{"text": name}], "agreed": agreed}});
    for (data_type, value) in [
        ("people", person("Hidden One", false)),
        ("people", person("Named", true)),
        ("subjects", json!({"kind": "subject", "texts": [{"text": "snow"}], "attributor": {"who": "person", "names": [{"text": "Hidden Two"}]}})),
        ("rights", json!({"rights_id": "urn:hidden:3", "may_leave": true})),
        ("planning", json!({"event_id": "urn:plan:1", "date": "2026-12-31", "time": "00:00:00Z", "channel": {"name": "Two"}, "rights_ids": ["urn:hidden:3"]})),
        ("music", json!({"tempo": 120.0, "note": "Hidden Four"})),
    ] {
        store.add(TAKE, data_type, &value, &crate::Edit { source: crate::Source { name: Some("Hidden Five".into()), ..crate::Source::of("operator") }, ..privileged("operator") }).unwrap();
    }
    ask_beside(&store, &take);
    run(&store);
    let text = text_beside(&take);
    assert!(text.contains("Named") && text.contains("snow") && text.contains("urn:plan:1"), "{text}");
    assert!(!text.to_lowercase().contains("hidden") && !text.contains("bin") && !text.contains("take.wav"), "{text}");
    // A profile with fewer data types: the UUID (Universally Unique Identifier) and the checksum stay.
    store.set_profile("archive", &["titles".into()]).unwrap();
    assert_eq!(run(&store), [("done", String::new())]);
    let text = text_beside(&take);
    assert!(!text.contains("snow") && text.contains(TAKE) && text.contains(&sha256(AUDIO)), "{text}");
    assert!(matches!(store.remove_profile("archive"), Err(Error::Refused(reason)) if reason.contains("1 folders")));
}

/// Every file with that name that this catalogue did not write stays as it is.
#[test]
fn a_sidecar_that_somebody_else_wrote_or_changed_is_kept() {
    let folder = Folder::new("sidecar-foreign");
    let (store, take) = take_in(&folder);
    ask_beside(&store, &take);
    run(&store);
    let ours = text_beside(&take);
    let other_asset = ours.replace(TAKE, EXPORT);
    let changed_by_hand = ours.replace("</ebucore:coreMetadata>", "<!-- mine --></ebucore:coreMetadata>");
    for (number, text) in ["a letter", "", &other_asset, &changed_by_hand].into_iter().enumerate() {
        std::fs::write(sidecar_of(&take), text).unwrap();
        add_title(&store, &format!("Edit {number}"));
        let outcomes = run(&store);
        assert!(outcomes.len() == 1 && outcomes[0].0 == "refused" && outcomes[0].1.contains("is kept"), "{outcomes:?}");
        assert_eq!(text_beside(&take), text);
    }
    // Moved away by a person: the next edit writes a new one.
    std::fs::rename(sidecar_of(&take), folder.0.join("away.xml")).unwrap();
    add_title(&store, "Free");
    assert_eq!(run(&store), [("done", String::new())]);
    // An older one of this catalogue came back from a backup: it is one of ours.
    std::fs::write(sidecar_of(&take), &ours).unwrap();
    add_title(&store, "Newest");
    assert_eq!(run(&store), [("done", String::new())]);
    assert!(text_beside(&take).contains("Newest"));
}

#[cfg(unix)]
#[test]
fn a_link_in_the_place_of_a_sidecar_or_of_a_recording_is_refused() {
    let folder = Folder::new("sidecar-link");
    let (store, take) = take_in(&folder);
    let letter = folder.0.join("letter.txt");
    std::fs::write(&letter, "mine").unwrap();
    std::os::unix::fs::symlink(&letter, sidecar_of(&take)).unwrap();
    ask_beside(&store, &take);
    assert!(run(&store)[0].1.contains("a link"));
    assert_eq!(std::fs::read_to_string(&letter).unwrap(), "mine");
    std::fs::remove_file(sidecar_of(&take)).unwrap();
    std::fs::rename(&take, folder.0.join("moved.wav")).unwrap();
    std::os::unix::fs::symlink(folder.0.join("moved.wav"), &take).unwrap();
    add_title(&store, "Again");
    assert!(run(&store)[0].1.contains("a link") && !sidecar_of(&take).exists());
}

#[test]
fn a_recording_that_is_not_the_one_of_the_catalogue_gets_no_sidecar() {
    let folder = Folder::new("sidecar-wrong");
    let (store, take) = take_in(&folder);
    ask_beside(&store, &take);
    let away = folder.0.join("away.wav");
    std::fs::rename(&take, &away).unwrap();
    // The drive is not there: it is tried again later, eight times.
    for attempt in 1..=8 {
        let outcomes = run(&store);
        assert_eq!((outcomes.len(), outcomes[0].0), (1, if attempt < 8 { "queued" } else { "failed" }));
        store.connection().execute("UPDATE sidecar SET due = 0", []).unwrap();
    }
    // Registered again, it is written.
    std::fs::rename(&away, &take).unwrap();
    store.register_file(&take).unwrap();
    assert_eq!(run(&store), [("done", String::new())]);
    for (uuid, audio, reason) in [(EXPORT, AUDIO, "another asset"), (TAKE, &AUDIO[1..], "another checksum")] {
        std::fs::remove_file(&take).unwrap();
        write_wave(&take, uuid, None, audio, &[]);
        add_title(&store, reason);
        let outcomes = run(&store);
        assert!(outcomes[0].0 == "refused" && outcomes[0].1.contains(reason), "{outcomes:?}");
    }
}

#[test]
fn a_folder_is_a_folder_and_not_the_start_of_a_name_and_the_nearest_one_decides() {
    let folder = Folder::new("sidecar-folders");
    let (store, take) = take_in(&folder);
    let place = |path: &str| {
        let path = folder.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        path
    };
    let (beside, inner, export) = (place("bin 2/a.wav"), place("bin/inner/b.wav"), place("bin/c export.wav"));
    let asset = |number: u32| format!("019b7212-0000-7000-8000-0000000001{number:02}");
    write_wave(&beside, &asset(1), None, AUDIO, &[]);
    write_wave(&inner, &asset(2), None, AUDIO, &[]);
    write_wave(&export, EXPORT, Some("export"), AUDIO, &[]);
    ask_beside(&store, &take);
    store.set_profile("bare", &[]).unwrap();
    store.set_sidecar_folder(inner.parent().unwrap(), Some("bare")).unwrap();
    [&beside, &inner, &export].into_iter().for_each(|path| drop(store.register_file(path).unwrap()));
    store.add(&asset(2), "titles", &main_title("en", "Inner"), &operator()).unwrap();
    run(&store);
    assert_eq!([&take, &beside, &inner, &export].map(|path| sidecar_of(path).exists()), [true, false, true, false]);
    assert!(!text_beside(&inner).contains(">Inner<"));
    // An export that a person archives is an archived recording from then on.
    store.archive(EXPORT).unwrap();
    run(&store);
    assert!(sidecar_of(&export).exists());
    // With the inner folder out, the outer one decides.
    store.set_sidecar_folder(inner.parent().unwrap(), None).unwrap();
    store.add(&asset(2), "titles", &json!({"kind": "alternative", "texts": [{"text": "Outer"}]}), &operator()).unwrap();
    run(&store);
    assert!(text_beside(&inner).contains(">Inner<"));
    for (wrong, reason) in [(folder.0.join("nowhere"), "nowhere"), (take.clone(), "a folder"), (PathBuf::from("/"), "whole disk")] {
        assert!(store.set_sidecar_folder(&wrong, Some("archive")).unwrap_err().to_string().contains(reason));
    }
    assert!(matches!(store.set_sidecar_folder(take.parent().unwrap(), Some("no such")), Err(Error::NotFound(_))));
}

/// The steps of `run_sidecar` one by one, with something in between.
#[test]
fn an_edit_a_stop_and_a_hold_in_between_leave_no_wrong_sidecar() {
    let folder = Folder::new("sidecar-between");
    let (store, take) = take_in(&folder);
    ask_beside(&store, &take);
    let job = store.take_sidecar().unwrap().unwrap();
    add_title(&store, "Newer");
    assert!(matches!(store.write_sidecar(&job), Err(Error::Conflict(_))) && !sidecar_of(&take).exists());
    // Two workers take the same one: the first to finish is right, and the other sees it.
    let (one, other) = (store.take_sidecar().unwrap().unwrap(), folder.store().take_sidecar().unwrap().unwrap());
    store.write_sidecar(&one).unwrap();
    assert!(matches!(store.write_sidecar(&other), Err(Error::Conflict(_))));
    // A stop after the rename and before the end of the transaction, with half a file left beside it, and then an edit.
    add_title(&store, "Stopped");
    let job = store.take_sidecar().unwrap().unwrap();
    std::fs::write(sidecar_of(&take), &job.document).unwrap();
    std::fs::write(folder.0.join("bin/.take.wav.ebucore.xml.wbs-sidecar"), "half").unwrap();
    add_title(&store, "After the stop");
    assert_eq!(run(&store), [("done", String::new())]);
    assert!(text_beside(&take).contains("After the stop"));
    assert_eq!(names_in(take.parent().unwrap()), ["take.wav", "take.wav.ebucore.xml"]);
    // A hold that comes while the sidecar waits: it stays as it was.
    let before = text_beside(&take);
    add_title(&store, "Held");
    let hold = store.place_hold(TAKE, &declared("a claim")).unwrap();
    let outcomes = run(&store);
    assert!(outcomes[0].0 == "refused" && outcomes[0].1.contains(&hold) && text_beside(&take) == before, "{outcomes:?}");
    // It is written as soon as the hold is lifted.
    store.lift_hold(&hold, &declared("settled"), |_| Ok(())).unwrap();
    assert_eq!(run(&store), [("done", String::new())]);
    assert!(text_beside(&take).contains("Held"));
}
