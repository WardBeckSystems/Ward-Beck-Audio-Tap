// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the routes, in the folder of the test program (wbs_log gives each test program one of its own).

use super::*;
use std::sync::Mutex;
use wbs_plugin::reply::Reply;

/// Sends a request to the plugin. Gives the status and the answer.
fn send(method: &str, text: &str) -> (u16, Value) {
    static PLUGGED: std::sync::Once = std::sync::Once::new();
    PLUGGED.call_once(plug);
    let result = if method == "GET" { wbs_plugin::route_get("/api/as-run", text) } else { wbs_plugin::route_post("/api/as-run", text) };
    match result.unwrap().unwrap() {
        Reply::Json(status, body) => (status, serde_json::from_slice(&body).unwrap()),
        _ => panic!("not JSON"),
    }
}

fn get(query: &str) -> Value {
    let (status, answer) = send("GET", query);
    assert_eq!(status, 200, "{query}: {answer}");
    answer
}

fn act(body: Value) -> (u16, Value) {
    send("POST", &body.to_string())
}

/// One test, because every part of it works on the one log of the program.
#[test]
fn the_routes_show_compare_and_hand_over_a_day() {
    let own = wbs_log::test_folder().unwrap();
    assert!(folder().starts_with(&own), "never the log of the user");
    assert_eq!(get(""), json!({"state": "ready", "head": null, "missed": null, "lost_notes": 0}));
    assert_eq!(get("verify=1")["intact"], true);
    assert!(!folder().exists(), "reading makes nothing");

    let (asset, airing) = ("019b7212-0000-7000-8000-00000000000a", "019b7212-0000-7000-8000-00000000000b");
    let output = "wbs-carts-pl400-1";
    chain().append(&json!({"event": "ended", "airing": airing, "player": "carts", "output": output, "item": "001234.wav", "asset": asset, "started_at": "2025-12-31T23:58:10-05:00", "ended_at": "2025-12-31T23:58:40-05:00", "played_samples": 1_440_000, "sample_rate": 48_000, "played_through": true})).unwrap();
    chain().append(&json!({"event": "lost", "notes": 3})).unwrap();
    assert_eq!(get("")["lost_notes"], 3);
    chain().append(&json!({"event": "lost", "notes": 1})).unwrap();
    assert_eq!(get("")["lost_notes"], 4);
    assert_eq!(get("day=2025-12-31")["airings"][0]["status"], "completed");
    assert_eq!(get("entries=1&limit=1")["lines"][0]["entry"]["notes"], 1);
    assert_eq!(send("GET", "day=yesterday").0, 400);

    let text = format!("{:<10}{:<15}{:<34} {:<9}{:<32} {:<32}\n", "23:58:00", "001234", "Sponsor", "00:00:30", "", "return-7");
    let compare = json!({"action": "compare_text", "text": text, "layout": "rivendell-counterpoint", "service": "CKUT", "date": "2025-12-31"});
    let (status, answer) = act(compare.clone());
    assert!(status == 400 && answer.to_string().contains("no output is declared"), "{answer}");
    let (status, answer) = act(json!({"action": "settings", "outputs": {output: {"service": "CKUT"}}, "day_start": "05:00:00"}));
    assert_eq!((status, &answer["tolerance_seconds"]), (200, &json!(1800)));
    assert_eq!(get("settings=1"), answer);
    for wrong in [json!({"day_start": "24:00:00"}), json!({"outputs": {output: {"service": " "}}}), json!({"notes_folder": "notes"}), json!({"prices": 1})] {
        let mut body = wrong.clone();
        body["action"] = json!("settings");
        assert_eq!(act(body).0, 400, "{wrong}");
    }
    let (status, answer) = act(compare);
    assert_eq!((status, &answer["rows"][0]["state"], &answer["rows"][0]["late_seconds"]), (200, &json!("completed"), &json!(10.0)), "{answer}");
    // The answer has the whole record: the same log without its results can be sent again.
    let mut log = answer["log"].clone();
    log.as_object_mut().unwrap().remove("as_run");
    assert_eq!(act(json!({"action": "compare", "log": log})).1["rows"], answer["rows"]);
    assert_eq!(act(json!({"action": "compare_text", "text": "x", "layout": "guess", "service": "CKUT", "date": "2025-12-31"})).0, 400);

    let hand_over = json!({"action": "hand_over", "day": "2025-12-31"});
    assert_eq!(act(hand_over.clone()).0, 400, "no catalogue is made");
    Store::open(&own.join("catalogue.sqlite")).unwrap().register_asset(asset).unwrap();
    assert_eq!(act(hand_over.clone()).1["added"], json!([airing]));
    assert_eq!(act(hand_over).1["there_already"], 1);

    let notes = own.join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    assert_eq!(act(json!({"action": "note"})).0, 400);
    act(json!({"action": "settings", "notes_folder": notes}));
    assert_eq!(act(json!({"action": "note"})).1["added"], true);
    assert_eq!(get("verify=1")["notes_agreed"], 1);
    assert_eq!(act(json!({"action": "add", "item": "never.wav"})).0, 400, "no route adds an airing");
    the_plan_and_the_markers_go_through_the_routes(asset, &text);
}

/// The catalogue and the cart rack of the test: they keep what this plugin asks of them by their routes.
struct Others;

static ASKED: Mutex<Vec<(String, Value)>> = Mutex::new(Vec::new());
/// The values that the catalogue of the test has of its one asset: the number of each entry, its data type and its value.
static KEPT: Mutex<Vec<(i64, String, Value)>> = Mutex::new(Vec::new());
const KNOWN: &str = "019b7212-0000-7000-8000-00000000000a";

impl wbs_plugin::Plugin for Others {
    fn name(&self) -> &'static str {
        "others"
    }

    fn get(&self, path: &str, query: &str) -> Option<wbs_plugin::RouteResult> {
        if path != "/api/catalogue" {
            return None;
        }
        let answer = if let Some(value) = query_value(query, "identifier") {
            json!({"assets": if value == "001234" { vec![KNOWN] } else { Vec::new() }})
        } else if query_value(query, "uuid").as_deref() == Some(KNOWN) {
            let mut entries = json!({});
            for (entry, data_type, value) in KEPT.lock().unwrap().iter() {
                entries[data_type].as_array_mut().map(|list| list.push(json!({"entry_id": entry, "value": value}))).unwrap_or_else(|| entries[data_type] = json!([{"entry_id": entry, "value": value}]));
            }
            json!({"uuid": KNOWN, "entries": entries})
        } else {
            return Some(Ok(wbs_plugin::reply::json_error(404, "the catalogue does not know this asset")));
        };
        Some(Ok(wbs_plugin::json_reply(&answer)))
    }

    fn post(&self, path: &str, body: &str) -> Option<wbs_plugin::RouteResult> {
        if !["/api/catalogue", "/api/carts"].contains(&path) {
            return None;
        }
        let body: Value = serde_json::from_str(body).unwrap();
        ASKED.lock().unwrap().push((path.to_string(), body.clone()));
        let mut kept = KEPT.lock().unwrap();
        match body["action"].as_str() {
            Some("add") => {
                let entry = kept.iter().map(|(entry, _, _)| *entry).max().unwrap_or(0) + 1;
                kept.push((entry, body["data_type"].as_str().unwrap().to_string(), body["value"].clone()));
            }
            Some("remove") => kept.retain(|(entry, _, _)| Some(*entry) != body["entry_id"].as_i64()),
            _ => {}
        }
        Some(Ok(wbs_plugin::json_reply(&json!({"log": {"player": body["log"]["player"], "state": "loading"}}))))
    }
}

/// The plan and the markers go to the catalogue by its route, and the short log to the cart rack by its own
/// (WardBeckSystems/WBSps.ca-Site-building-tools#165, #166, #188).
fn the_plan_and_the_markers_go_through_the_routes(asset: &str, text: &str) {
    let resolve = |text: &str| act(json!({"action": "resolve_text", "text": text, "layout": "rivendell-counterpoint", "service": "CKUT", "date": "2025-12-31"}));
    assert!(resolve(text).1["error"].as_str().unwrap().contains("the asset catalogue does not run"), "without a catalogue nothing is guessed");
    wbs_plugin::register(&Others);
    let unknown = format!("{:<10}{:<15}{:<34} {:<9}{:<32} {:<32}\n", "23:59:00", "001235", "Unknown", "00:00:30", "", "");
    let (status, resolved) = resolve(&format!("{text}{unknown}"));
    assert_eq!((status, &resolved["resolved"], &resolved["not_found"], &resolved["is_ready"]), (200, &json!(1), &json!([2]), &json!(false)), "{resolved}");
    assert_eq!(resolved["log"]["lines"][0]["asset"], asset);
    assert_eq!(act(json!({"action": "resolve", "log": resolved["log"]})).1["resolved"], 1);

    act(json!({"action": "settings", "outputs": {"wbs-carts-pl400-1": {"service": "CKUT", "channel": "90.3 FM"}}}));
    let (status, plan) = act(json!({"action": "hand_over_plan", "log": resolved["log"]}));
    assert_eq!((status, plan["added"].as_array().unwrap().len(), &plan["not_taken"][0]["position"]), (200, 1, &json!(2)), "{plan}");
    let told = ASKED.lock().unwrap().last().unwrap().clone();
    assert_eq!((told.0.as_str(), &told.1["data_type"], &told.1["value"]["channel"]["name"], &told.1["source"]["kind"]), ("/api/catalogue", &json!("planning"), &json!("90.3 FM"), &json!("import")));
    assert_eq!(act(json!({"action": "hand_over_plan", "log": resolved["log"]})).1["there_already"], 1);

    assert_eq!(get(&format!("markers={asset}"))["markers"], json!(null));
    let record = json!({"schema": "wbs-cue-markers/1", "asset": asset, "sample_rate": 48_000, "markers": {"segue_start": {"sample": 96_000, "set_by": {"kind": "person", "name": "Host"}}}});
    assert_eq!(act(json!({"action": "markers", "record": record})).1, json!({"kept": 1}));
    assert_eq!(act(json!({"action": "markers", "record": record})).1, json!({"kept": 1}));
    let kept = get(&format!("markers={asset}"));
    assert_eq!((&kept["markers"]["schema"], &kept["markers"]["markers"]["segue_start"]["sample"]), (&json!("wbs-cue-markers/1"), &json!(96_000)));
    assert_eq!(KEPT.lock().unwrap().iter().filter(|(_, data_type, _)| data_type == "parts").count(), 1, "the new markers took the place of the old ones");
    let mut newer = record.clone();
    newer["schema"] = json!("wbs-cue-markers/2");
    assert_eq!(act(json!({"action": "markers", "record": newer})).0, 400);
    assert_eq!(send("GET", "markers=one").0, 400);

    let (status, sent) = act(json!({"action": "cart_log", "log": resolved["log"], "player": 2, "play": true}));
    assert_eq!((status, &sent["carts"]["state"], &sent["left_out"][0]["position"]), (200, &json!("loading"), &json!(2)), "{sent}");
    let told = ASKED.lock().unwrap().last().unwrap().clone();
    assert_eq!(told, ("/api/carts".to_string(), json!({"log": {"player": 2, "play": true, "items": [{"asset": format!("urn:uuid:{asset}"), "position": 1, "title": "Sponsor", "sample_rate": 48_000, "markers": {"segue_start": 96_000}}]}})));
    assert_eq!(act(json!({"action": "cart_log", "log": resolved["log"], "player": 0, "from": 2})).0, 400, "nothing from there can be played");
}
