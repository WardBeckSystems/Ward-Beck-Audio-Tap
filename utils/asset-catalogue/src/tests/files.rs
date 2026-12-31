// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the files: what is registered, and that the write-back changes export files only.

use super::*;
use crate::{Error, Outcome};
use std::time::SystemTime;

const AUDIO: &[u8] = &[1, 2, 3, 4, 5, 6, 7, 8, 9];

/// Gives all that can tell a change of a file: its bytes, its time and its permissions.
pub(crate) fn state(path: &Path) -> (Vec<u8>, SystemTime, bool) {
    let metadata = path.metadata().unwrap();
    (std::fs::read(path).unwrap(), metadata.modified().unwrap(), metadata.permissions().readonly())
}

/// Makes a store with a take, an export of it, and the profile `interchange` on the export.
fn take_and_export(folder: &Folder) -> (Store, PathBuf, PathBuf) {
    let (take, export) = (folder.0.join("take.wav"), folder.0.join("take export.wav"));
    write_wave(&take, TAKE, None, AUDIO, &[]);
    write_wave(&export, EXPORT, Some("export"), &AUDIO[3..], &[]);
    let store = folder.store();
    store.register_file(&take).unwrap();
    store.register_file(&export).unwrap();
    store.set_profile("interchange", &every_type_for_a_file()).unwrap();
    store.set_file_profile(export.to_str().unwrap(), Some("interchange")).unwrap();
    (store, take, export)
}

/// Gives every data type that a profile takes. The tier Rights goes into no file.
pub(crate) fn every_type_for_a_file() -> Vec<String> {
    crate::types::DATA_TYPES.iter().filter(|data_type| data_type.tier != crate::Tier::Rights).map(|data_type| data_type.name.into()).collect()
}

/// Runs the queue until nothing is due.
fn run_queue(store: &Store) -> Vec<Outcome> {
    std::iter::from_fn(|| store.run_write_back().unwrap()).collect()
}

/// Gives the document in the last chunk of the file.
fn document_in(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).unwrap();
    let at = bytes.windows(4).rposition(|window| window == b"axml")?;
    let length = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
    Some(String::from_utf8(bytes[at + 8..at + 8 + length].to_vec()).unwrap())
}

/// The "done when" of the issue.
#[test]
fn an_edit_is_searchable_at_once_and_changes_no_archived_checksum() {
    let folder = Folder::new("done-when");
    let (store, take, export) = take_and_export(&folder);
    let before = (state(&take), store.asset(TAKE).unwrap()["audio_sha256"].clone());
    let export_before = state(&export);
    for asset in [TAKE, EXPORT] {
        store.add(asset, "titles", &main_title("en", "Winter concert"), &operator()).unwrap();
    }
    assert_eq!(found(&store, "winter").len(), 2, "before the queue runs");
    assert_eq!(state(&export), export_before, "an edit itself writes to no file");
    let outcomes = run_queue(&store);
    assert_eq!(outcomes, [Outcome { path: export.clone(), state: "done", message: None }]);
    assert_eq!((state(&take), store.asset(TAKE).unwrap()["audio_sha256"].clone()), before);
    assert_eq!(before.1, sha256(AUDIO));
    // The export has the metadata; its audio and every other chunk are the same bytes.
    assert!(document_in(&export).unwrap().contains(">Winter concert</dc:title>"));
    let after = state(&export);
    assert_eq!(after.0[8..export_before.0.len()], export_before.0[8..]);
    assert_eq!(after.2, export_before.2, "still read-only");
    assert_eq!(u32::from_le_bytes(after.0[4..8].try_into().unwrap()) as usize, after.0.len() - 8);
    assert_eq!(store.register_file(&export).unwrap()["audio_sha256"], sha256(&AUDIO[3..]));
    let names: Vec<_> = std::fs::read_dir(&folder.0).unwrap().map(|entry| entry.unwrap().file_name()).filter(|name| name.to_string_lossy().contains("write-back")).collect();
    assert!(names.is_empty(), "{names:?}");
}

/// The row "write-back" of the table in docs/METADATA-IN-FILES.md: one chunk more, and the others as they were.
#[test]
fn the_write_back_adds_the_chunk_axml_and_no_other() {
    let folder = Folder::new("chunks");
    let (store, _, export) = take_and_export(&folder);
    let chunks = || {
        let (bytes, mut position, mut names) = (std::fs::read(&export).unwrap(), 12, Vec::new());
        while position < bytes.len() {
            names.push(String::from_utf8(bytes[position..position + 4].to_vec()).unwrap());
            let length = u32::from_le_bytes(bytes[position + 4..position + 8].try_into().unwrap()) as usize;
            position += 8 + length + length % 2;
        }
        names
    };
    assert_eq!(chunks(), ["bext", "fmt ", "iXML", "data"]);
    run_queue(&store);
    assert_eq!(chunks(), ["bext", "fmt ", "iXML", "data", "axml"]);
}

#[test]
fn a_file_is_found_by_its_uuid_after_it_was_renamed_and_a_copy_is_the_same_asset() {
    let folder = Folder::new("register");
    let (one, two) = (folder.0.join("one.wav"), folder.0.join("two.wav"));
    write_wave(&one, TAKE, None, AUDIO, &[]);
    let store = folder.store();
    store.register_file(&one).unwrap();
    store.add(TAKE, "titles", &main_title("en", "Kept"), &operator()).unwrap();
    std::fs::rename(&one, &two).unwrap();
    let asset = store.register_file(&two).unwrap();
    assert_eq!((asset["uuid"].as_str(), asset["role"].as_str()), (Some(TAKE), Some("archived")));
    assert_eq!(asset["entries"]["titles"][0]["value"], main_title("en", "Kept"));
    assert_eq!(asset["files"].as_array().unwrap().len(), 2);
    // Another asset takes the place of the first one.
    write_wave(&one, EXPORT, Some("export"), AUDIO, &[]);
    let export = store.register_file(&one).unwrap();
    assert_eq!((export["role"].as_str(), export["derived_from"].as_str()), (Some("export"), Some(TAKE)));
    assert_eq!(store.asset(TAKE).unwrap()["files"].as_array().unwrap().len(), 1);
}

#[test]
fn a_file_with_no_identity_or_with_other_audio_is_refused() {
    let folder = Folder::new("no-identity");
    let store = folder.store();
    let path = folder.0.join("file.wav");
    std::fs::write(&path, b"RIFF\x16\0\0\0WAVEdata\x02\0\0\0\x01\x02").unwrap();
    assert!(matches!(store.register_file(&path), Err(Error::Refused(reason)) if reason.contains("no UUID")));
    std::fs::write(&path, b"a letter").unwrap();
    assert!(matches!(store.register_file(&path), Err(Error::Refused(reason)) if reason.contains("not a WAVE file")));
    assert!(matches!(store.register_file(&folder.0.join("nowhere.wav")), Err(Error::NotFound(_))));
    assert!(matches!(store.register_file(&folder.0), Err(Error::Refused(reason)) if reason.contains("not a file")));
    std::fs::write(&path, [&b"RIFF\0\0\0\0WAVE"[..], &[0; 80_000]].concat()).unwrap();
    assert!(matches!(store.register_file(&path), Err(Error::Refused(_))));
    let (one, two) = (folder.0.join("one.wav"), folder.0.join("two.wav"));
    write_wave(&one, TAKE, None, AUDIO, &[]);
    write_wave(&two, TAKE, None, &AUDIO[1..], &[]);
    store.register_file(&one).unwrap();
    assert!(matches!(store.register_file(&two), Err(Error::Conflict(_))));
    assert_eq!(store.asset(TAKE).unwrap()["files"].as_array().unwrap().len(), 1);
}

#[test]
fn an_archived_file_gets_no_profile_and_an_export_that_is_archived_is_never_written_again() {
    let folder = Folder::new("archived");
    let (store, take, export) = take_and_export(&folder);
    let repaired = folder.0.join("take repair.wav");
    let repair = "019b7212-0000-7000-8000-000000000003";
    write_wave(&repaired, repair, Some("repair"), AUDIO, &[]);
    assert_eq!(store.register_file(&repaired).unwrap()["role"], "archived");
    for path in [&take, &repaired] {
        assert!(matches!(store.set_file_profile(path.to_str().unwrap(), Some("interchange")), Err(Error::Refused(reason)) if reason.contains("archived")));
    }
    let before = state(&export);
    let asset = store.archive(EXPORT).unwrap();
    assert_eq!((asset["role"].as_str(), &asset["files"][0]["profile"]), (Some("archived"), &Value::Null));
    store.add(EXPORT, "titles", &main_title("en", "Late"), &operator()).unwrap();
    assert!(run_queue(&store).is_empty());
    assert_eq!(state(&export), before);
    // Seen again, it stays archived, although the file says that it is an export.
    assert_eq!(store.register_file(&export).unwrap()["role"], "archived");
    // An asset that was known by its identifier alone gets its role from its first file.
    let (other, path) = ("019b7212-0000-7000-8000-000000000004", folder.0.join("other export.wav"));
    assert_eq!(store.register_asset(other).unwrap()["role"], "archived");
    write_wave(&path, other, Some("export"), AUDIO, &[]);
    assert_eq!(store.register_file(&path).unwrap()["role"], "export");
}

/// The last safeguard: a database that says "export" of a capture does not get it written.
#[test]
fn the_file_itself_must_say_that_it_is_this_export() {
    let folder = Folder::new("file-says");
    let (store, take, _) = take_and_export(&folder);
    let before = state(&take);
    let path = take.to_str().unwrap();
    store.connection().execute_batch(&format!("UPDATE asset SET role = 'export' WHERE uuid = '{TAKE}'")).unwrap();
    store.set_file_profile(path, Some("interchange")).unwrap();
    let outcomes = run_queue(&store);
    assert!(outcomes.iter().any(|outcome| outcome.path == take && outcome.state == "refused" && outcome.message.as_ref().unwrap().contains("does not say that it is an export")), "{outcomes:?}");
    assert_eq!(state(&take), before);
}

#[test]
fn what_stands_at_the_place_now_is_looked_at_again() {
    let folder = Folder::new("swapped");
    let (store, take, export) = take_and_export(&folder);
    let before = state(&take);
    // Somebody put the take at the place of the export.
    std::fs::rename(&take, &export).unwrap();
    let outcomes = run_queue(&store);
    assert_eq!((outcomes[0].state, outcomes[0].message.as_deref()), ("refused", Some("another asset is at this place now")));
    assert_eq!(state(&export), before);
}

#[cfg(unix)]
#[test]
fn a_link_is_not_followed_and_a_hard_link_keeps_its_bytes() {
    let folder = Folder::new("links");
    let (store, _, export) = take_and_export(&folder);
    let other_name = folder.0.join("archive of the export.wav");
    std::fs::hard_link(&export, &other_name).unwrap();
    let before = state(&other_name);
    assert_eq!(run_queue(&store)[0].state, "done");
    assert_ne!(state(&export).0, before.0);
    assert_eq!(state(&other_name), before);
    std::fs::rename(&export, folder.0.join("moved.wav")).unwrap();
    std::os::unix::fs::symlink(&other_name, &export).unwrap();
    store.add(EXPORT, "titles", &main_title("en", "Next"), &operator()).unwrap();
    assert_eq!(run_queue(&store)[0].state, "refused");
    assert_eq!(state(&other_name), before);
}

#[test]
fn an_export_with_changed_audio_or_metadata_of_another_program_is_refused() {
    let folder = Folder::new("changed-audio");
    let (store, _, export) = take_and_export(&folder);
    let mut bytes = std::fs::read(&export).unwrap();
    std::fs::remove_file(&export).unwrap();
    let at = bytes.windows(4).position(|window| window == b"data").unwrap();
    bytes[at + 8] ^= 1;
    std::fs::write(&export, &bytes).unwrap();
    let outcome = run_queue(&store).remove(0);
    assert!(outcome.state == "refused" && outcome.message.unwrap().contains("changed since the export was made"));
    assert_eq!(std::fs::read(&export).unwrap(), bytes);
    std::fs::remove_file(&export).unwrap();
    // The audio definition model of a mix is in the same chunk.
    let model = b"<ebuCoreMain xmlns=\"urn:ebu:metadata-schema:ebuCore_2014\"><coreMetadata><format><audioFormatExtended/></format></coreMetadata></ebuCoreMain>";
    write_wave(&export, EXPORT, Some("export"), &AUDIO[3..], &[(b"axml", model)]);
    let before = state(&export);
    store.retry_write_back(export.to_str().unwrap()).unwrap();
    let outcome = run_queue(&store).remove(0);
    assert!(outcome.state == "refused" && outcome.message.unwrap().contains("another program"));
    assert_eq!(state(&export), before);
}

#[test]
fn many_edits_give_one_write_and_the_same_metadata_gives_none() {
    let folder = Folder::new("coalesce");
    let (store, _, export) = take_and_export(&folder);
    for number in 0..5 {
        store.add(EXPORT, "titles", &main_title("en", &format!("Title {number}")), &operator()).unwrap();
    }
    assert_eq!(run_queue(&store).len(), 1);
    let document = document_in(&export).unwrap();
    assert!((0..5).all(|number| document.contains(&format!("Title {number}<"))));
    assert_eq!(document, store.read(|transaction| crate::ebucore::document(transaction, EXPORT, Some(&every_type_for_a_file()))).unwrap());
    let before = state(&export);
    store.retry_write_back(export.to_str().unwrap()).unwrap();
    assert_eq!(run_queue(&store)[0].state, "done");
    assert_eq!(state(&export), before, "the file has it already");
    // The next edit takes the place of the first document.
    store.add(EXPORT, "titles", &main_title("en", "Title 5"), &operator()).unwrap();
    run_queue(&store);
    let bytes = std::fs::read(&export).unwrap();
    assert_eq!(bytes.windows(4).filter(|window| window == b"axml").count(), 1);
    assert!(document_in(&export).unwrap().contains("Title 5<"));
}

#[test]
fn a_profile_says_what_goes_into_the_file() {
    let folder = Folder::new("profile");
    let (store, _, export) = take_and_export(&folder);
    store.add(EXPORT, "titles", &main_title("en", "Inside only"), &operator()).unwrap();
    store.add(EXPORT, "identifiers", &json!({"value": "HOUSE-1", "scheme": {"label": "house number"}}), &operator()).unwrap();
    store.set_profile("interchange", &["identifiers".into()]).unwrap();
    run_queue(&store);
    let document = document_in(&export).unwrap();
    assert!(document.contains("HOUSE-1") && document.contains(EXPORT) && !document.contains("Inside only"));
    assert!(matches!(store.set_profile("wrong", &["shoes".into()]), Err(Error::Refused(_))));
    assert!(matches!(store.remove_profile("interchange"), Err(Error::Refused(_))));
    store.set_file_profile(export.to_str().unwrap(), None).unwrap();
    store.remove_profile("interchange").unwrap();
    assert_eq!(store.profiles().unwrap(), json!([]));
    store.add(EXPORT, "titles", &main_title("en", "After"), &operator()).unwrap();
    assert!(run_queue(&store).is_empty());
}

#[test]
fn a_file_that_is_away_is_tried_again_later_and_then_told() {
    let folder = Folder::new("away");
    let (store, _, export) = take_and_export(&folder);
    let away = folder.0.join("away.wav");
    std::fs::rename(&export, &away).unwrap();
    for attempt in 1..=8 {
        let outcome = run_queue(&store);
        assert_eq!(outcome.len(), 1, "attempt {attempt}: not tried again at once");
        assert_eq!(outcome[0].state, if attempt < 8 { "queued" } else { "failed" });
        assert_eq!(store.next_write_back().unwrap().is_some_and(|wait| wait.as_secs() >= 9), attempt < 8);
        store.connection().execute("UPDATE write_back SET due = 0", []).unwrap();
    }
    std::fs::rename(&away, &export).unwrap();
    assert!(run_queue(&store).is_empty());
    store.retry_write_back(export.to_str().unwrap()).unwrap();
    assert_eq!(run_queue(&store)[0].state, "done");
}

#[test]
fn two_workers_do_not_take_the_same_file_and_a_job_that_was_left_is_taken_again() {
    let folder = Folder::new("workers");
    let (store, _, export) = take_and_export(&folder);
    // A program that stopped in the middle: the row is running, and half a file is beside the export.
    store.connection().execute("UPDATE write_back SET state = 'running', claim = 'gone', due = unixepoch()", []).unwrap();
    std::fs::write(folder.0.join(".take export.wav.wbs-write-back"), b"half").unwrap();
    assert!(folder.store().run_write_back().unwrap().is_none());
    store.connection().execute("UPDATE write_back SET due = unixepoch() - 3600", []).unwrap();
    assert_eq!(run_queue(&folder.store())[0].state, "done");
    assert!(document_in(&export).is_some());
    assert!(!folder.0.join(".take export.wav.wbs-write-back").exists());
}

/// The steps of `run_write_back` one by one, with something in between.
#[test]
fn an_asset_that_is_archived_or_edited_while_its_file_is_written_keeps_the_old_file() {
    let folder = Folder::new("in-between");
    let (store, _, export) = take_and_export(&folder);
    let before = state(&export);
    let job = store.claim().unwrap().unwrap();
    store.add(EXPORT, "titles", &main_title("en", "Newer"), &operator()).unwrap();
    assert!(matches!(store.write_file(&job), Err(Error::Conflict(_))));
    assert_eq!(state(&export), before);
    let job = store.claim().unwrap().expect("the edit has put it into the queue again");
    folder.store().archive(EXPORT).unwrap();
    assert!(matches!(store.write_file(&job), Err(Error::Conflict(_))));
    assert_eq!(state(&export), before);
    assert!(run_queue(&store).is_empty());
}

/// A FLAC copy as SPROCKETS writes it: it has a UUID (Universally Unique Identifier) of its own, and names its source.
pub(crate) fn flac_copy(uuid: &str, source: &str) -> Vec<u8> {
    let comments = [format!("FILE_UID={uuid}"), format!("PARENT_UID={source}"), format!("AUDIO_SHA256={}", "a".repeat(64)), r#"RECIPE={"make":"flac","first_track":1}"#.to_string()];
    let mut block = [&4u32.to_le_bytes()[..], b"test", &(comments.len() as u32).to_le_bytes()].concat();
    for comment in &comments {
        block.extend([&(comment.len() as u32).to_le_bytes()[..], comment.as_bytes()].concat());
    }
    [&b"fLaC\0\0\0\x22"[..], &[0; 34], &[0x84], &(block.len() as u32).to_be_bytes()[1..], &block].concat()
}

/// Every copy that SPROCKETS makes has its edge. The catalogue never writes into this one.
#[test]
fn a_flac_copy_is_registered_with_its_source_and_is_archived() {
    let folder = Folder::new("flac");
    let store = folder.store();
    let path = folder.0.join("take.flac");
    std::fs::write(&path, flac_copy(EXPORT, TAKE)).unwrap();
    let asset = store.register_file(&path).unwrap();
    assert_eq!((&asset["role"], &asset["derived_from"], &asset["audio_sha256"]), (&json!("archived"), &json!(TAKE), &json!("a".repeat(64))));
    assert_eq!(store.affected(&[TAKE.into()], 0, 10).unwrap()["affected"][0]["files"], json!([path]));
    store.set_profile("all", &every_type_for_a_file()).unwrap();
    assert!(store.set_file_profile(path.to_str().unwrap(), Some("all")).is_err());
    std::fs::write(&path, &flac_copy(EXPORT, TAKE)[..60]).unwrap();
    assert!(matches!(store.register_file(&path), Err(Error::Refused(reason)) if reason.contains("FLAC")));
}

/// A file for more than 4 gigabytes, here a small one: the size of its audio is in another chunk.
#[test]
fn a_long_wave_file_is_registered_and_never_written() {
    let folder = Folder::new("long");
    let store = folder.store();
    for (form, size) in [(b"RF64", AUDIO.len() as u64), (b"BW64", u64::MAX)] {
        let path = folder.0.join("long.wav");
        let _ = std::fs::remove_file(&path);
        write_wave(&path, EXPORT, Some("export"), AUDIO, &[]);
        let mut bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let audio = bytes.windows(4).position(|window| window == b"data").unwrap();
        bytes[audio + 4..audio + 8].copy_from_slice(&u32::MAX.to_le_bytes());
        bytes[..4].copy_from_slice(form);
        let sizes = [&b"ds64\x18\0\0\0"[..], &0u64.to_le_bytes(), &size.to_le_bytes(), &0u64.to_le_bytes()].concat();
        std::fs::write(&path, [&bytes[..12], &sizes, &bytes[12..]].concat()).unwrap();
        let asset = store.register_file(&path).unwrap();
        assert_eq!((&asset["uuid"], &asset["derived_from"]), (&json!(EXPORT), &json!(TAKE)));
        store.set_profile("all", &every_type_for_a_file()).unwrap();
        let place = path.to_str().unwrap();
        let before = std::fs::read(&path).unwrap();
        store.set_file_profile(place, Some("all")).unwrap();
        let outcomes = run_queue(&store);
        assert!(outcomes.len() == 1 && outcomes[0].state == "refused" && outcomes[0].message.as_deref().unwrap_or_default().contains("4 gigabytes"), "{outcomes:?}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        store.set_file_profile(place, None).unwrap();
    }
}
