// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One saved list on three systems (WardBeckSystems/WBSps.ca-Site-building-tools#149): a list of carts, loops or clips that was
//! saved on Windows or on macOS has the paths of that computer in it. On this one those paths lead nowhere, and the list still
//! opens, because each entry also has the address of its file.
//!
//! These tests run on Linux with the paths as Windows and macOS write them. They do not run a Tap on those systems: that needs a
//! person there.

use crate::tests::write_wave;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use wbs_asset_address::References;

const STING: &str = "019b7212-0000-7000-8000-0000000001a1";
const BED: &str = "019b7212-0000-7000-8000-0000000001a2";
const GONE: &str = "019b7212-0000-7000-8000-0000000001a3";

fn address(uuid: &str) -> String {
    format!("urn:uuid:{uuid}")
}

/// Makes the library of this computer: two files with a UUID (Universally Unique Identifier) and one without.
fn library(name: &str) -> PathBuf {
    let folder = wbs_log::test_folder().unwrap().join(name);
    std::fs::create_dir_all(folder.join("beds")).unwrap();
    let folder = folder.canonicalize().unwrap();
    write_wave(&folder.join("sting.wav"), STING);
    write_wave(&folder.join("beds/bed.wav"), BED);
    std::fs::write(folder.join("plain.wav"), b"RIFF\x04\0\0\0WAVE").unwrap();
    folder
}

const FILES: [&str; 3] = ["sting.wav", "beds/bed.wav", "plain.wav"];

/// Gives what stands beside the paths of a saved list: the address of each entry that has one.
fn assets_of(entries: &[(&str, Option<&str>)]) -> Value {
    json!(entries.iter().map(|(path, uuid)| uuid.map_or(Value::Null, |uuid| json!({"track": path, "address": address(uuid)}))).collect::<Vec<_>>())
}

fn open(folder: &Path, entries: &[(&str, Option<&str>)]) -> (References, Vec<String>) {
    let paths: Vec<String> = entries.iter().map(|(path, _)| path.to_string()).collect();
    let mut references = References::default();
    let tracks = references.load(folder, &paths, &assets_of(entries), FILES.into_iter());
    (references, tracks)
}

/// A list from Windows: whole paths with a drive letter and backslashes, a path on a server, and tracks of the library, which every
/// system writes with `/`.
#[test]
fn a_list_that_was_saved_on_windows_opens_here() {
    let folder = library("address-windows");
    let entries = [
        (r"C:\Users\Operator\Music\Carts\sting.wav", Some(STING)),
        ("beds/bed.wav", Some(BED)),
        (r"D:\Shows\Friday\gone.wav", Some(GONE)),
        (r"\\studio-nas\media\plain.wav", None),
        ("", None),
    ];
    let (references, tracks) = open(&folder, &entries);
    assert_eq!(tracks[..2], ["sting.wav", "beds/bed.wav"], "found by what the files say, not by where they were");
    assert_eq!((references.problem(&tracks[0]), references.problem(&tracks[1])), (None, None));
    // A file that is not on this computer: the entry stays, says where it was, and is not played from another file.
    assert_eq!(tracks[2], address(GONE));
    assert_eq!(references.shown(&tracks[2]), r"D:\Shows\Friday\gone.wav");
    assert!(references.problem(&tracks[2]).unwrap().contains(r"it was last at D:\Shows\Friday\gone.wav"));
    // A file with no UUID has only its path, which means nothing here. It is kept as it is.
    assert_eq!((tracks[3].as_str(), tracks[4].as_str()), (r"\\studio-nas\media\plain.wav", ""));
    // What this computer saves opens on Windows again: the entry that was not found has its Windows path, and each address stays.
    let (paths, assets) = references.saved(&tracks);
    assert_eq!(paths, ["sting.wav", "beds/bed.wav", r"D:\Shows\Friday\gone.wav", r"\\studio-nas\media\plain.wav", ""]);
    assert_eq!(assets, assets_of(&[("sting.wav", Some(STING)), ("beds/bed.wav", Some(BED)), (r"D:\Shows\Friday\gone.wav", Some(GONE)), ("", None), ("", None)]));
}

/// A list from macOS: whole paths below /Users and /Volumes. They are whole paths here too, and no file is there.
#[test]
fn a_list_that_was_saved_on_macos_opens_here() {
    let folder = library("address-macos");
    let entries = [
        ("/Users/operator/Music/Carts/sting.wav", Some(STING)),
        ("/Volumes/Media Drive/Carts/beds/bed.wav", Some(BED)),
        ("/Volumes/Media Drive/Shows/gone.wav", Some(GONE)),
        ("/Users/operator/Music/Carts/plain.wav", None),
    ];
    let (references, tracks) = open(&folder, &entries);
    assert_eq!(tracks[..2], ["sting.wav", "beds/bed.wav"]);
    assert_eq!((tracks[2].clone(), references.shown(&tracks[2])), (address(GONE), "/Volumes/Media Drive/Shows/gone.wav"));
    assert_eq!(tracks[3], "/Users/operator/Music/Carts/plain.wav");
    let (paths, assets) = references.saved(&tracks);
    assert_eq!((paths[2].as_str(), &assets[2]["address"], &assets[0]["address"]), ("/Volumes/Media Drive/Shows/gone.wav", &json!(address(GONE)), &json!(address(STING))));
}

/// The other way: a list that this computer saved, with a whole Linux path in it, as Windows or macOS would read it. The path leads
/// nowhere there, and the address beside it is the one of the file.
#[test]
fn a_list_that_was_saved_here_has_what_another_system_needs() {
    let folder = library("address-linux");
    let elsewhere = folder.join("sting.wav").to_string_lossy().into_owned();
    let mut references = References::default();
    let tracks = references.open(&folder, &[elsewhere.clone(), "beds/bed.wav".into(), "plain.wav".into()], &Value::Null);
    let (paths, assets) = references.saved(&tracks);
    assert_eq!(paths, [elsewhere.as_str(), "beds/bed.wav", "plain.wav"], "the tracks of the library have / on every system");
    assert_eq!((&assets[0]["address"], &assets[1]["address"], &assets[2]), (&json!(address(STING)), &json!(address(BED)), &Value::Null));
    assert!(!paths[1].contains('\\'));
}
