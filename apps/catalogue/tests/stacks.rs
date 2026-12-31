// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The routes of the version stacks, with a stand-in for the players of recordings that notes its orders. The real players with
//! files of SPROCKETS are in host/tests/version_stacks.rs.
//!
//! One test, because every part of it works on the one database of the program.

use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Mutex;
use wbs_plugin::Reply;

const ROUTE: &str = "/api/catalogue/stacks";
const FIRST: &str = "019b7212-0000-7000-8000-0000000000a1";
const SECOND: &str = "019b7212-0000-7000-8000-0000000000a2";
const SURROUND: &str = "019b7212-0000-7000-8000-0000000000a3";
const OTHER_RATE: &str = "019b7212-0000-7000-8000-0000000000a4";
const HOUR: u64 = 48_000 * 3600;

/// What the stand-in was told, and what it says.
struct Stage {
    orders: Vec<Value>,
    states: [&'static str; 2],
    loudness: [Option<f64>; 2],
    /// The player that refuses its load.
    refuses: Option<u64>,
}

static STAGE: Mutex<Stage> = Mutex::new(Stage { orders: Vec::new(), states: ["empty"; 2], loudness: [None; 2], refuses: None });

struct Players;

fn state(stage: &Stage) -> Value {
    let player = |number: usize| json!({"player": number + 1, "state": stage.states[number], "match": {"loudness": stage.loudness[number], "gain_decibels": 0.0, "reason": stage.loudness[number].is_none().then_some("the recording was not measured yet")}});
    json!({"players": [player(0), player(1)], "compare": {"equally_loud": false}})
}

impl wbs_plugin::Plugin for Players {
    fn name(&self) -> &'static str {
        "players"
    }

    fn get(&self, path: &str, _query: &str) -> Option<wbs_plugin::RouteResult> {
        (path == "/api/recording-player").then(|| Ok(wbs_plugin::json_reply(&state(&STAGE.lock().unwrap()))))
    }

    fn post(&self, path: &str, body: &str) -> Option<wbs_plugin::RouteResult> {
        if path != "/api/recording-player" {
            return None;
        }
        let mut stage = STAGE.lock().unwrap();
        let order: Value = serde_json::from_str(body).unwrap();
        let is_refused = order["action"] == "load" && order["player"].as_u64() == stage.refuses;
        stage.orders.push(order);
        Some(Ok(if is_refused { wbs_plugin::reply::json_error(409, "the file has changed") } else { wbs_plugin::json_reply(&state(&stage)) }))
    }
}

fn read(result: Option<wbs_plugin::RouteResult>) -> (u16, Value) {
    let Some(Ok(Reply::Json(status, body))) = result else { panic!("no JSON (JavaScript Object Notation) answer") };
    (status, serde_json::from_slice(&body).unwrap())
}

fn get(query: &str) -> (u16, Value) {
    read(wbs_plugin::route_get(ROUTE, query))
}

fn post(path: &str, body: Value) -> (u16, Value) {
    read(wbs_plugin::route_post(path, &body.to_string()))
}

#[track_caller]
fn done(body: Value) -> Value {
    let (status, answer) = post(ROUTE, body);
    assert_eq!(status, 200, "{answer}");
    answer
}

#[track_caller]
fn refused((status, answer): (u16, Value), expected: u16, reason: &str) {
    assert!(status == expected && answer["error"].as_str().unwrap().contains(reason), "{status} {answer}");
}

/// Registers a WAVE file of silence.
fn register(uuid: &str, sample_rate: u32, channels: u16, samples: u32, samples_of_day: u64) {
    let folder: PathBuf = wbs_log::test_folder().expect("never the database of the user").join("files");
    std::fs::create_dir_all(&folder).unwrap();
    let mut broadcast = vec![0; 602];
    broadcast[338..346].copy_from_slice(&samples_of_day.to_le_bytes());
    let frame_size = u32::from(channels) * 3;
    let format = [&1u16.to_le_bytes()[..], &channels.to_le_bytes(), &sample_rate.to_le_bytes(), &(sample_rate * frame_size).to_le_bytes(), &(frame_size as u16).to_le_bytes(), &24u16.to_le_bytes()].concat();
    let text = format!("<BWFXML><FILE_UID>{uuid}</FILE_UID><WARD_BECK><AUDIO_SHA256>{}</AUDIO_SHA256></WARD_BECK></BWFXML>", "a".repeat(64));
    let audio = vec![0; (samples * frame_size) as usize];
    let mut body = b"WAVE".to_vec();
    for (name, content) in [(b"bext", &broadcast[..]), (b"fmt ", &format), (b"iXML", text.as_bytes()), (b"data", &audio)] {
        body.extend(name);
        body.extend((content.len() as u32).to_le_bytes());
        body.extend(content);
        body.resize(body.len().next_multiple_of(2), 0);
    }
    let path = folder.join(format!("{uuid}.wav"));
    std::fs::write(&path, [&b"RIFF"[..], &(body.len() as u32).to_le_bytes(), &body].concat()).unwrap();
    let (status, answer) = post("/api/catalogue", json!({"action": "register", "path": path}));
    assert_eq!(status, 200, "{answer}");
}

/// Checks what is refused before the players are asked for anything.
fn check_refusals(stack: &str) {
    let ask = |first: &str, second: &str, more: &str| get(&format!("compare={stack}&first={first}&second={second}{more}"));
    refused(ask(FIRST, OTHER_RATE, ""), 409, "sample rates are not converted");
    refused(ask(FIRST, SURROUND, ""), 409, "name the tracks with second_tracks");
    refused(ask(FIRST, SURROUND, "&second_tracks=7"), 400, "second_tracks names");
    refused(ask(FIRST, SURROUND, "&second_tracks=1,2,3"), 400, "second_tracks names");
    refused(ask(FIRST, SURROUND, "&second_tracks=left"), 400, "a list of tracks");
    refused(ask(FIRST, SECOND, "&offset=near"), 400, "offset is a whole number");
    refused(ask(FIRST, SECOND, "&by=ear"), 400, "by is timecode or place");
    refused(get(&format!("compare={stack}&first={FIRST}")), 400, "second is the UUID");
    refused(get(&format!("compare={FIRST}&first={FIRST}&second={SECOND}")), 404, "no such stack");
    assert_eq!(ask(FIRST, SURROUND, "&second_tracks=3,4").1["clips"][1]["pieces"][0]["tracks"], json!([3, 4]));
    for (body, reason) in [
        (json!({"action": "save"}), "missing field `stack`"),
        (json!({"action": "save", "stack": {"members": [{"uuid": FIRST, "role": "demo"}]}}), "unknown variant"),
        (json!({"action": "place", "uuid": stack, "member": FIRST}), "missing field `sample`"),
        (json!({"action": "place", "uuid": stack, "member": FIRST, "sample": "0"}), "a whole number, or null"),
        (json!({"action": "compare", "stack": stack, "first": FIRST, "second": SECOND, "loud": true}), "unknown field"),
        (json!({"action": "compare", "stack": stack, "first": FIRST, "second": SECOND, "players": [2, 2]}), "two players"),
    ] {
        refused(post(ROUTE, body), 400, reason);
    }
    assert!(STAGE.lock().unwrap().orders.is_empty(), "a refused comparison gives the players no order");
}

/// Checks the orders that the players get, the level, and MATCH.
fn check_players(stack: &str) {
    let compare = |more: Value| {
        let mut body = json!({"action": "compare", "stack": stack, "first": FIRST, "second": SECOND});
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        post(ROUTE, body)
    };
    STAGE.lock().unwrap().loudness = [Some(-23.0), Some(-17.5)];
    let (status, answer) = compare(json!({}));
    assert_eq!(status, 200, "{answer}");
    let orders = std::mem::take(&mut STAGE.lock().unwrap().orders);
    assert_eq!(orders.iter().map(|order| order["action"].as_str().unwrap()).collect::<Vec<_>>(), ["load", "load", "compare", "match"]);
    let piece = |order: &Value| (order["clip"]["uuid"].clone(), order["clip"]["pieces"][0]["first_sample"].clone(), order["clip"]["pieces"][0]["last_sample"].clone(), order["clip"]["timecode_origin_samples"].clone());
    assert_eq!(piece(&orders[0]), (json!(FIRST), json!(400), json!(999), json!(HOUR + 400)));
    assert_eq!(piece(&orders[1]), (json!(SECOND), json!(0), json!(599), json!(HOUR + 400)));
    assert_eq!((&orders[2]["players"], &orders[3]["on"]), (&json!([1, 2]), &json!(false)), "MATCH is offered, and not put on by itself");
    let level = &answer["level"];
    assert_eq!((&level["difference"], &level["louder"], &level["match"]["possible"]), (&json!(5.5), &json!("second"), &json!(true)));
    assert_eq!(level["match"]["request"], json!({"action": "match", "on": true, "players": [1, 2]}));
    assert_eq!((&answer["offset"], &answer["samples"], &answer["aligned_by"]), (&json!(400), &json!(600), &json!("timecode")));

    assert_eq!(compare(json!({"match": true})).1["level"]["match"]["on"], true);
    assert_eq!(STAGE.lock().unwrap().orders.last().unwrap()["on"], true);
    // Only one was measured: MATCH on that one alone would not be fair.
    STAGE.lock().unwrap().loudness[1] = None;
    let answer = compare(json!({"match": true})).1;
    assert_eq!((&answer["level"]["match"]["on"], &answer["level"]["difference"], &answer["level"]["louder"]), (&json!(false), &json!(null), &json!(null)));
    assert_eq!(answer["level"]["not_known"], json!(["second: the recording was not measured yet"]));
    // The second one is refused: no half comparison stays.
    STAGE.lock().unwrap().refuses = Some(2);
    refused(compare(json!({})), 409, "the file has changed");
    assert_eq!(STAGE.lock().unwrap().orders.last().unwrap(), &json!({"action": "unload", "players": [1, 2]}));
    // A player that sounds is not cut off.
    let mut stage = STAGE.lock().unwrap();
    (stage.refuses, stage.states[1]) = (None, "playing");
    stage.orders.clear();
    drop(stage);
    refused(compare(json!({})), 409, "player 2 plays now");
    refused(compare(json!({"players": [1, 9]})), 404, "no player 9");
    assert!(STAGE.lock().unwrap().orders.is_empty());
}

#[test]
fn stacks_are_proposed_accepted_and_compared() {
    wbs_catalogue::plug();
    register(FIRST, 48_000, 2, 1_000, HOUR);
    register(SECOND, 48_000, 2, 1_000, HOUR + 400);
    register(SURROUND, 48_000, 6, 1_000, HOUR);
    register(OTHER_RATE, 44_100, 2, 1_000, HOUR);
    let (_, answer) = get("proposals=1");
    assert_eq!((&answer["count"], &answer["proposals"][0]["reasons"][0]["reason"]), (&json!(1), &json!("timecode")), "{answer}");
    assert_eq!(get(&format!("proposals={SECOND}")).1["count"], 0);
    let members: Vec<Value> = [(FIRST, "take"), (SECOND, "mix"), (SURROUND, "master"), (OTHER_RATE, "take")].iter().map(|(uuid, role)| json!({"uuid": uuid, "role": role})).collect();
    let made = done(json!({"action": "save", "stack": {"title": {"text": "Winter song"}, "members": members, "current": SECOND, "note": "ask Testa"}}));
    let stack = made["uuid"].as_str().unwrap();
    assert_eq!((get(&format!("uuid={stack}")).1, get("").1, get(&format!("member={SECOND}")).1), (made.clone(), json!({"stacks": [made]}), json!({"stacks": [made]})));
    refused(post(ROUTE, json!({"action": "end", "uuid": stack, "revision": 0})), 409, "somebody changed");
    // Without the players nothing is said to be loaded.
    refused(post(ROUTE, json!({"action": "compare", "stack": stack, "first": FIRST, "second": SECOND})), 503, "do not run");
    wbs_plugin::register(&Players);
    check_refusals(stack);
    check_players(stack);
    // A person corrects the timecode.
    for (member, sample) in [(FIRST, 0), (SECOND, -3)] {
        done(json!({"action": "place", "uuid": stack, "member": member, "sample": sample}));
    }
    let (_, answer) = get(&format!("compare={stack}&first={FIRST}&second={SECOND}"));
    assert_eq!((&answer["aligned_by"], &answer["offset"], &answer["second"]["first_sample"]), (&json!("place"), &json!(-3), &json!(3)));
    assert_eq!(done(json!({"action": "place", "uuid": stack, "member": FIRST, "sample": null}))["members"][0]["place"], json!(null));
    assert_eq!(done(json!({"action": "end", "uuid": stack}))["done"], true);
    refused(get(&format!("uuid={stack}")), 404, "no such stack");
    assert!(wbs_plugin::quiet_post(ROUTE, "{}"), "the body does not go into the log");
    let log = std::fs::read_to_string(wbs_log::log_path()).unwrap_or_default();
    assert!(!log.contains("Winter song") && !log.contains("Testa"), "{log}");
}
