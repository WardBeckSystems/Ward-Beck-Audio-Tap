// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The list of the files that nobody registered, and what registering does to the disk: nothing but a record.

use super::*;
use crate::tests::{get, get_at, post_at, REPORTS};

const ROUTE: &str = "/api/catalogue/unregistered";
const TAKE: &str = "019b7141-0000-7000-8000-00000000000a";

/// A WAVE file of a little audio. With `uuid` it has an iXML chunk with this UUID (Universally Unique Identifier).
fn wave(seed: u8, uuid: Option<&str>) -> Vec<u8> {
    let format = [&b"fmt \x10\0\0\0\x01\0\x01\0"[..], &48_000u32.to_le_bytes(), &96_000u32.to_le_bytes(), b"\x02\0\x10\0"].concat();
    let ixml = uuid.map_or_else(Vec::new, |uuid| {
        let text = format!("<BWFXML><FILE_UID>{uuid}</FILE_UID></BWFXML>  ");
        let text = &text[..text.len() / 2 * 2];
        [&b"iXML"[..], &(text.len() as u32).to_le_bytes(), text.as_bytes()].concat()
    });
    let content = [b"WAVE".to_vec(), format, ixml, b"data\x04\0\0\0".to_vec(), vec![seed, 1, 2, 3]].concat();
    [&b"RIFF"[..], &(content.len() as u32).to_le_bytes(), &content].concat()
}

/// Gives every file under `folder` with its bytes, without the records.
fn sounds(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(folder).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(sounds(&path));
        } else if path.extension().is_none_or(|ending| ending != "json") {
            found.insert(path.clone(), std::fs::read(&path).unwrap());
        }
    }
    found
}

fn paths(answer: &Value) -> Vec<&str> {
    answer["files"].as_array().unwrap().iter().map(|file| Path::new(file["path"].as_str().unwrap()).file_name().unwrap().to_str().unwrap()).collect()
}

/// Called by the one test of the routes, on the database of the program.
pub(crate) fn what_nobody_registered_is_listed_and_kept() {
    let folder = wbs_log::test_folder().unwrap().join("unregistered");
    let media = folder.join("media");
    for part in ["media/Night", "media/Quarantine", "media/.hidden", "elsewhere"] {
        std::fs::create_dir_all(folder.join(part)).unwrap();
    }
    let (folder, media) = (folder.canonicalize().unwrap(), media.canonicalize().unwrap());
    let put = |name: &str, bytes: &[u8]| std::fs::write(folder.join(name), bytes).unwrap();
    put("media/Night/take.wav", &wave(1, Some(TAKE)));
    put("media/horn.WAV", &wave(2, None));
    put("media/<b>song.mp3", b"ID3 not audio");
    put("media/broken.wav", b"RIFF");
    put("media/notes.txt", b"text");
    put("media/Quarantine/bad.wav", b"bad");
    put("media/.hidden/part.wav", b"part");
    put("elsewhere/private.wav", &wave(3, None));
    #[cfg(unix)]
    std::os::unix::fs::symlink(folder.join("elsewhere/private.wav"), media.join("link.wav")).unwrap();
    let before = sounds(&folder);
    // The recorder and the import are not there: that is told, and the list is not taken for everything.
    let (status, answer) = get_at(ROUTE, "");
    assert_eq!((status, &answer["count"], answer["not_read"].as_array().unwrap().len()), (200, &json!(0), 2), "{answer}");
    *REPORTS.lock().unwrap() = [Some(json!({"stores": [{"store": media}]})), None, None];
    let list = |query: &str| get_at(ROUTE, query).1;
    let answer = list("");
    assert_eq!(paths(&answer), ["<b>song.mp3", "take.wav", "broken.wav", "horn.WAV"], "no link, no quarantine, no hidden folder");
    assert_eq!((&answer["files"][1]["uuid"], &answer["files"][1]["in_catalogue"], &answer["files"][3]["uuid"]), (&json!(TAKE), &json!(false), &json!(null)));
    let part = list("limit=1&offset=3");
    assert_eq!((paths(&part), &part["count"], &part["complete"]), (vec!["horn.WAV"], &json!(4), &json!(true)));
    refusals(&folder);

    let register = |name: &str| post_at(ROUTE, json!({"path": media.join(name)}));
    let (status, take) = register("Night/take.wav");
    assert_eq!((status, &take["uuid"]), (200, &json!(TAKE)));
    assert!(!media.join("Night/take.wav.json").exists(), "its UUID is in the file");
    let (status, horn) = register("horn.WAV");
    assert!(status == 200 && horn["audio_sha256"].is_string(), "{horn}");
    let (status, song) = register("<b>song.mp3");
    assert_eq!(status, 200, "{song}");
    assert_eq!(register("horn.WAV").1["uuid"], horn["uuid"], "a second time gives the same asset");
    assert_eq!(paths(&list("")), ["broken.wav"]);
    assert_eq!(sounds(&folder), before, "no sound was changed, moved or deleted");
    the_identity_does_not_need_the_catalogue(&media, &horn, &before);
    *REPORTS.lock().unwrap() = [None, None, None];
}

fn refusals(folder: &Path) {
    let beside = folder.join("media/horn.WAV.json");
    std::fs::write(&beside, "{}").unwrap();
    for (number, (body, status, reason)) in [
        (json!({"path": folder.join("elsewhere/private.wav")}), 400, "not in a media folder"),
        (json!({"path": folder.join("media/../elsewhere/private.wav")}), 400, "not in a media folder"),
        (json!({"path": folder.join("media/notes.txt")}), 400, "not a media file"),
        (json!({"path": folder.join("media/broken.wav")}), 400, "damaged"),
        (json!({"path": folder.join("media/horn.WAV")}), 400, "not the record of this sound"),
        (json!({"path": folder.join("media/horn.WAV")}), 400, "older take of SPROCKETS. The import (POST /api/import) copies"),
        (json!({"path": folder.join("media/none.wav")}), 404, "none.wav"),
        (json!({"uuid": "019b7141-0000-7000-8000-0000000000ff"}), 404, "not there now"),
        (json!({}), 400, "by its path or by its uuid"),
        (json!({"path": "/a.wav", "delete": true}), 400, "unknown field"),
    ].into_iter().enumerate() {
        // The sixth: the name of the record is taken by the sidecar of a take from before SPROCKETS gave a UUID.
        let content = if number == 5 { r#"{"schema": "wbs-sprockets-sidecar/1", "file": "horn.WAV"}"# } else { "{}" };
        std::fs::write(&beside, content).unwrap();
        let (given, answer) = post_at(ROUTE, body.clone());
        // Which programs were asked changes the last words, not the refusal.
        assert!(given == status && (body["uuid"].is_string() || answer["error"].as_str().unwrap().contains(reason)), "{body}: {given} {answer}");
        assert_eq!(std::fs::read_to_string(&beside).unwrap(), content, "a file that is there is never replaced");
    }
    std::fs::remove_file(&beside).unwrap();
    #[cfg(unix)]
    assert_eq!(post_at(ROUTE, json!({"path": folder.join("media/link.wav")})).0, 400, "a link out of the folder");
}

/// The sound moves, and a catalogue that starts again from nothing knows it by the same UUID.
fn the_identity_does_not_need_the_catalogue(media: &Path, horn: &Value, before: &BTreeMap<PathBuf, Vec<u8>>) {
    let (old, new) = (media.join("horn.WAV"), media.join("Night/horn.WAV"));
    for ending in ["", ".json"] {
        std::fs::rename(format!("{}{ending}", old.display()), format!("{}{ending}", new.display())).unwrap();
    }
    let answer = get_at(ROUTE, "").1;
    let moved = answer["files"].as_array().unwrap().iter().find(|file| file["path"] == json!(new)).unwrap();
    assert_eq!((&moved["uuid"], &moved["in_catalogue"]), (&horn["uuid"], &json!(true)), "only the place is new");
    let uuid = horn["uuid"].as_str().unwrap();
    assert_eq!(get(&format!("address={uuid}")).1["files"][0]["path"], json!(new));
    assert_eq!(post_at(ROUTE, json!({"uuid": uuid})).1["files"].as_array().unwrap().len(), 2);
    let empty = wbs_asset_catalogue::Store::open(&media.join("../later.sqlite")).unwrap();
    let record = read_record(&new).unwrap();
    empty.register_place(&FilePlace { path: new.to_str().unwrap(), uuid: &record.asset.uuid.to_string(), audio_sha256: record.asset.audio_sha256.as_deref() }).unwrap();
    assert!(empty.has_asset(uuid).unwrap());
    assert_eq!(std::fs::read(&new).unwrap(), before[&old]);
}
