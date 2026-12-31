// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A recording of the real catalogue in the rundown of a stand-in newsroom system: the catalogue, MOS (Media Object Server
//! protocol) and the records of virtual clips together (WardBeckSystems/WBSps.ca-Site-building-tools#167). The player is a
//! stand-in for the route /api/recording-player. Nothing here is one of the real newsroom systems. It starts no Tap.
//!
//! Why here: a plugin does not depend on another one, and the host has them all.

#[path = "../../modules/SUB MODULE - MOS.WBSps.ca/rust/tests/stand_in/mod.rs"]
#[allow(dead_code)]
mod stand_in;

use serde_json::{json, Value};
use stand_in::{done, inside, refused, until, NEWSROOM, TAP};
use std::path::Path;
use std::sync::Mutex;
use wbs_plugin::reply::json_reply;
use wbs_plugin::{Plugin, RouteResult};
use wbs_virtual_clips::{Clip, Fade, Piece, Shape, Source, SourceKind};

const TAKE: &str = "019b7212-0000-7000-8000-00000000000a";
const CLIP: &str = "019b7212-0000-7000-8000-0000000000c1";
const CATALOGUE: &str = "/api/catalogue";

/// The route of the players: it writes down each request, and plays what it is told to.
struct Players;

static ASKED: Mutex<Vec<Value>> = Mutex::new(Vec::new());
static NOW: Mutex<(Option<String>, &str)> = Mutex::new((None, "empty"));

impl Plugin for Players {
    fn name(&self) -> &'static str {
        "stand-in players"
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        let now = NOW.lock().unwrap();
        (path == "/api/recording-player").then(|| Ok(json_reply(&json!({"players": [{"player": 1, "uuid": null, "state": "empty"}, {"player": 2, "uuid": now.0, "state": now.1}]}))))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        if path != "/api/recording-player" {
            return None;
        }
        let body: Value = serde_json::from_str(body).unwrap();
        let mut now = NOW.lock().unwrap();
        match body["action"].as_str().unwrap() {
            "load" => *now = (body["uuid"].as_str().or(body["clip"]["uuid"].as_str()).map(str::to_string), "stopped"),
            "play" => now.1 = "playing",
            _ => now.1 = "stopped",
        }
        ASKED.lock().unwrap().push(body);
        Some(Ok(json_reply(&json!({}))))
    }
}

/// Writes a WAVE file with the identity that SPROCKETS gives: 48 000 hertz, one track, 24 bits, 48 000 samples.
fn write_take(path: &Path, is_finished: bool) {
    let checksum = if is_finished { format!("<AUDIO_SHA256>{}</AUDIO_SHA256>", "ab".repeat(32)) } else { String::new() };
    let identity = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><BWFXML><FILE_UID>{TAKE}</FILE_UID><WARD_BECK>{checksum}</WARD_BECK></BWFXML>");
    let format = [1, 0, 1, 0, 0x80, 0xBB, 0, 0, 0x80, 0x32, 2, 0, 3, 0, 24, 0];
    let mut body = b"WAVE".to_vec();
    for (name, content) in [(b"fmt ", format.to_vec()), (b"iXML", identity.into_bytes()), (b"data", vec![0; 144_000])] {
        body.extend_from_slice(name);
        body.extend((content.len() as u32).to_le_bytes());
        body.extend_from_slice(&content);
        body.extend(vec![0; content.len() % 2]);
    }
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((body.len() as u32).to_le_bytes());
    bytes.extend(body);
    std::fs::write(path, bytes).unwrap();
}

fn catalogue(body: Value) {
    let (status, answer) = stand_in::answer(wbs_plugin::route_post(CATALOGUE, &body.to_string()));
    assert_eq!(status, 200, "{answer}");
}

/// A clip with a gap and a crossfade, written by the crate of the virtual clips.
fn clip() -> Clip {
    let piece = |first, last| Piece::new(Source::new(SourceKind::Asset, TAKE.parse().unwrap(), 48_000), first, last, vec![Some(1)]);
    let (mut second, mut third) = (piece(0, 9_999), piece(20_000, 29_999));
    second.gap_before_samples = Some(500);
    third.crossfade_before = Some(Fade::new(960, Shape::EqualPower));
    Clip { uuid: CLIP.parse().unwrap(), name: Some("The gulls".into()), sample_rate: 48_000, timecode_origin_samples: None, pieces: vec![piece(1_000, 1_999), second, third], other: Default::default() }
}

#[test]
fn a_recording_of_the_catalogue_plays_from_a_rundown() {
    let folder = std::env::temp_dir().join(format!("wbs-catalogue-newsroom-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    wbs_catalogue::plug();
    let newsroom = stand_in::start(&folder);
    let path = folder.join("private-place.wav");
    let publish = json!({"action": "publish", "uuid": TAKE});

    // while it is still written, and before it has a title, it is not offered
    write_take(&path, false);
    catalogue(json!({"action": "register", "path": path}));
    refused(409, "not finished", publish.clone());
    write_take(&path, true);
    catalogue(json!({"action": "register", "path": path}));
    refused(409, "no title", publish.clone());
    catalogue(json!({"action": "add", "uuid": TAKE, "data_type": "titles", "value": {"kind": "main", "texts": [{"language": "en", "text": "Harbour"}]}}));
    done(publish);
    until("the recording at the newsroom", || newsroom.heard(&["<objSlug>Harbour</objSlug>", "<objTB>48000</objTB>", "<objDur>48000</objDur>"]).len() == 1);

    let clip = clip();
    let record: Value = serde_json::from_str(&clip.write().unwrap()).unwrap();
    done(json!({"action": "publish", "clip": record}));
    let length = format!("<objDur>{}</objDur>", clip.sample_count().unwrap());
    until("the clip at the newsroom, as long as its crate says", || newsroom.heard(&["<objSlug>The gulls</objSlug>", &length]).len() == 1);
    assert!(newsroom.heard(&["private-place"]).is_empty() && newsroom.heard(&["objPath"]).is_empty());

    // the reporter puts both on lines, and the newsroom system asks to play one
    let item = |number: u32, object: &str, part: &str| format!("<story><storyID>S{number}</storyID><item><itemID>{number}</itemID><objID>{object}</objID><mosID>{TAP}</mosID>{part}</item></story>");
    let order = format!("<roCreate><roID>SIX</roID><roSlug>SIX</roSlug>{}{}</roCreate>", item(1, TAKE, "<itemEdStart>4800</itemEdStart>"), item(2, CLIP, ""));
    assert_eq!(inside(&newsroom.say(&order), "roStatus"), "OK");
    let ask = "<roCtrl><roID>SIX</roID><storyID>S1</storyID><itemID>1</itemID><command>EXECUTE</command></roCtrl>";
    assert!(inside(&newsroom.say(ask), "roStatus").starts_with("held"));
    let line = |number: u32| json!({"action": "play", "arm": true, "ncs": NEWSROOM, "roID": "SIX", "storyID": format!("S{number}"), "itemID": number.to_string()});
    refused(409, "no player for recordings", { done(json!({"action": "player", "player": 2})); line(1) });
    wbs_plugin::register(&Players);

    let held = stand_in::page()["held"][0]["identifier"].clone();
    assert!(ASKED.lock().unwrap().is_empty(), "nothing played by itself");
    done(json!({"action": "confirm", "identifier": held, "arm": true}));
    assert_eq!(*ASKED.lock().unwrap(), [json!({"action": "load", "player": 2, "uuid": TAKE, "first_sample": 4800, "last_sample": 47_999}), json!({"action": "play", "players": [2]})]);
    until("PLAY at the newsroom", || newsroom.statuses("1", "PLAY") == 1);
    NOW.lock().unwrap().1 = "ended";
    until("STOP at the newsroom", || newsroom.statuses("1", "STOP") == 1);
    ASKED.lock().unwrap().clear();
    done(line(2));
    assert_eq!(*ASKED.lock().unwrap(), [json!({"action": "load", "player": 2, "clip": record, "clips": []}), json!({"action": "play", "players": [2]})]);
    std::fs::remove_dir_all(&folder).unwrap();
}
