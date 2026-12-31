// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The routes of the search for takes, of the picker, of tempo and key, and of the trial, on the database of the test program.

use super::*;
use crate::tests::{act, get_at, post_at};
use std::path::Path;
use std::time::{Duration, Instant};

const SONG: &str = "019b7212-0000-7000-8000-0000000001a1";
const COPY: &str = "019b7212-0000-7000-8000-0000000001a2";
const NOISE: &str = "019b7212-0000-7000-8000-0000000001a3";

/// Writes 16 seconds at 16 kilohertz with the UUID (Universally Unique Identifier) of an asset, as a recorder does.
fn write_wave(path: &Path, uuid: &str, sound: impl Fn(f64) -> f64) {
    let audio: Vec<u8> = (0..16 * 16_000).flat_map(|sample| ((sound(f64::from(sample) / 16_000.0) * 20_000.0) as i16).to_le_bytes()).collect();
    let ixml = format!("<BWFXML><FILE_UID>{uuid}</FILE_UID></BWFXML>");
    let ixml = format!("{ixml}{}", " ".repeat(ixml.len() % 2));
    let format = [&[1u8, 0, 1, 0][..], &16_000u32.to_le_bytes(), &32_000u32.to_le_bytes(), &[2, 0, 16, 0]].concat();
    let mut body = b"WAVE".to_vec();
    for (name, content) in [(b"fmt ", &format[..]), (b"iXML", ixml.as_bytes()), (b"data", &audio)] {
        body.extend([&name[..], &(content.len() as u32).to_le_bytes(), content].concat());
    }
    std::fs::write(path, [b"RIFF", &(body.len() as u32).to_le_bytes()[..], &body].concat()).unwrap();
}

/// Four chords of A minor with a kick, at 100 beats per minute.
fn song(time: f64) -> f64 {
    let beat = time % 0.6;
    let chord: [f64; 4] = [[0.0, 3.0, 7.0, 12.0], [5.0, 8.0, 12.0, 0.0], [7.0, 11.0, 14.0, 2.0], [0.0, 3.0, 7.0, 12.0]][(time / 2.4) as usize % 4];
    let notes: f64 = chord.iter().flat_map(|semitones| [1.0, 2.0, 3.0].map(|overtone| (std::f64::consts::TAU * 220.0 * (semitones / 12.0).exp2() * overtone * time).sin() / overtone)).sum();
    0.12 * notes * (-beat / 0.3).exp() + 0.4 * (-beat / 0.04).exp() * (std::f64::consts::TAU * 55.0 * beat).sin()
}

/// Waits until the thread has nothing to do.
fn wait() -> Value {
    let started = Instant::now();
    loop {
        let state = get_at("/api/catalogue/music", "").1;
        if state["running"].is_null() && state["waiting"] == 0 {
            return state;
        }
        assert!(started.elapsed() < Duration::from_secs(120), "{state}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Called by the test of the other routes, because all of them work on the one database of the program.
pub(crate) fn a_take_is_listened_to_found_and_compared() {
    let folder = wbs_log::test_folder().unwrap().join("listener");
    std::fs::create_dir_all(&folder).unwrap();
    let value = |time: f64| ((time * 16_000.0).round() * 12.9898).sin() * 43_758.545_3;
    write_wave(&folder.join("song.wav"), SONG, song);
    write_wave(&folder.join("copy.wav"), COPY, |time| 0.3 * song(time));
    write_wave(&folder.join("noise.wav"), NOISE, |time| 0.4 * (value(time) - value(time).floor() - 0.5));
    for name in ["song.wav", "copy.wav", "noise.wav"] {
        assert_eq!(act(json!({"action": "register", "path": folder.join(name)})).0, 200);
    }
    tempo_and_key();
    the_search();
    the_picker();
    the_trial();
}

fn tempo_and_key() {
    let heard = |uuid: &str| get_at("/api/catalogue/music", &format!("uuid={uuid}")).1["heard"].clone();
    assert_eq!(heard(SONG), Value::Null);
    let revision = |uuid: &str| crate::tests::get(&format!("uuid={uuid}")).1["revision"].clone();
    let before = revision(SONG);
    assert_eq!(post_at("/api/catalogue/music", json!({"listen": SONG.to_uppercase()})).0, 200);
    assert_eq!(wait()["failed"], 0);
    let song = heard(SONG);
    assert!((song["tempo"]["beats_per_minute"].as_f64().unwrap() - 100.0).abs() < 1.0 && song["key"]["name"] == "A minor" && song["is_whole"] == true, "{song}");
    assert_eq!(revision(SONG), before, "nobody who edits the asset is disturbed");
    // The others: the song is not listened to again.
    let first = song["heard_at"].clone();
    assert_eq!(post_at("/api/catalogue/music", json!({"listen_all": true})).0, 200);
    wait();
    assert_eq!(heard(SONG)["heard_at"], first);
    let noise = heard(NOISE);
    assert!(noise["tempo"]["unknown"].is_string() && noise["key"]["unknown"].is_string(), "{noise}");
    for (body, status) in [(json!({}), 400), (json!({"listen": "x"}), 400), (json!({"listen": SONG, "stop": true}), 400), (json!({"play": SONG}), 400), (json!({"listen": "019b7212-0000-7000-8000-0000000001af"}), 404), (json!({"stop": true}), 200)] {
        assert_eq!(post_at("/api/catalogue/music", body.clone()).0, status, "{body}");
    }
}

fn the_search() {
    let (status, answer) = get_at("/api/catalogue/takes", "key=Am&tempo=100&words=&limit=10");
    assert_eq!((status, &answer["count"]), (200, &json!(2)), "{answer}");
    let take = &answer["takes"][0];
    assert_eq!(take["audition"], json!({"uuid": take["uuid"], "first_sample": 0, "last_sample": 255_999, "sample_rate": 16_000, "is_part": false}));
    assert!(take["reasons"].as_array().unwrap().iter().all(|reason| reason["confidence"].is_number()));
    // What a person says goes before what was heard.
    assert_eq!(act(json!({"action": "add", "uuid": COPY, "data_type": "music", "value": {"tempo": 50.0}})).0, 200);
    assert_eq!(get_at("/api/catalogue/takes", "tempo=100").1["count"], 1);
    for query in ["", "words=", "tempo=fast", "bpm=100", "key=H", "first_day=today", "tempo=100&limit=x"] {
        assert_eq!(get_at("/api/catalogue/takes", query).0, 400, "{query}");
    }
}

fn the_picker() {
    let path = "/api/catalogue/categories";
    assert!(get_at(path, "").1["help"].as_str().unwrap().contains("_categorylist.csv"));
    // Made up, and not from UCS (Universal Category System).
    let list = "Category,SubCategory,CatID\nTESTBED,THUD,TSTThd\nTESTBED,SQUEAK,TSTSqk\n";
    assert_eq!(post_at(path, json!({"list": list, "version": "1.0"})).1["list"]["count"], 2);
    assert_eq!(post_at(path, json!({"list": "a,b\n1,2"})).0, 400);
    assert_eq!(get_at(path, "").1["top"], json!([{"category": "TESTBED", "name": "TESTBED", "count": 2}]), "the wrong list changed nothing");
    // As after a new start.
    crate::takes::forget();
    let picked = get_at(path, "words=thud").1["categories"][0]["value"].clone();
    assert_eq!(act(json!({"action": "add", "uuid": SONG, "data_type": "subjects", "value": picked})).0, 200);
    assert_eq!(get_at("/api/catalogue/takes", "category=testbed").1["takes"][0]["uuid"], SONG);
    assert_eq!((post_at(path, json!({"remove": true})).0, get_at(path, "").1["list"].clone()), (200, Value::Null));
    assert_eq!(post_at(path, json!({})).0, 400);
    assert!(wbs_plugin::quiet_post(path, "{}"), "the list does not go into the log");
}

fn the_trial() {
    let path = "/api/catalogue/alike";
    std::env::remove_var("WBS_LIKENESS_TRIAL");
    assert_eq!((get_at(path, &format!("uuid={SONG}")).0, post_at(path, json!({"listen_all": true})).0), (404, 404), "it is off");
    std::env::set_var("WBS_LIKENESS_TRIAL", "1");
    assert!(!numbers_file().exists());
    assert_eq!(get_at(path, &format!("uuid={SONG}")).0, 404);
    assert_eq!(post_at(path, json!({"listen_all": true})).0, 200);
    wait();
    // As after a new start, with a line that was cut.
    std::fs::OpenOptions::new().append(true).open(numbers_file()).unwrap().write_all(b"{\"uuid\": \"01").unwrap();
    *NUMBERS.lock().unwrap() = None;
    let (status, answer) = get_at(path, &format!("uuid={SONG}"));
    let alike = answer["alike"].as_array().unwrap();
    assert_eq!((status, alike.len(), &alike[0]["uuid"], &alike[1]["uuid"]), (200, 2, &json!(COPY), &json!(NOISE)), "{answer}");
    assert!(alike[0]["likeness"].as_f64().unwrap() > 0.95 && alike[0]["audition"]["last_sample"] == 255_999, "{answer}");
    std::env::remove_var("WBS_LIKENESS_TRIAL");
}
