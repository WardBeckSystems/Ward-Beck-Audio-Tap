// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the routes, in the folder of the test program (wbs_log gives each test program one of its own).

use super::*;
use wbs_plugin::reply::Reply;

/// Sends a request to the plugin. Gives the status and the answer.
fn send(method: &str, path: &str, text: &str) -> (u16, Value) {
    static PLUGGED: std::sync::Once = std::sync::Once::new();
    PLUGGED.call_once(plug);
    let result = if method == "GET" { wbs_plugin::route_get(path, text) } else { wbs_plugin::route_post(path, text) };
    match result.unwrap().unwrap() {
        Reply::Json(status, body) => (status, serde_json::from_slice(&body).unwrap()),
        _ => panic!("not JSON"),
    }
}

fn get(query: &str) -> Value {
    let (status, answer) = send("GET", "/api/ledger", query);
    assert_eq!(status, 200, "{query}: {answer}");
    answer
}

fn act(body: Value) -> (u16, Value) {
    send("POST", "/api/ledger", &body.to_string())
}

/// One test, because every part of it works on the one ledger of the program.
#[test]
fn the_routes_scrub_and_read_the_ledger() {
    let own = wbs_log::test_folder().unwrap();
    assert!(folder().starts_with(&own), "never the ledger of the user");
    let status = get("");
    assert_eq!((&status["state"], &status["head"], &status["scrub"]["run"]), (&json!("ready"), &Value::Null, &Value::Null));
    assert_eq!(get("verify=1")["intact"], true);
    assert!(!folder().exists(), "reading makes nothing");

    let (bin, notes) = (own.join("bin"), own.join("notes"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&notes).unwrap();
    // The folders of SPROCKETS are known from its settings.
    std::fs::write(own.join("sprockets.json"), json!({"folder": bin, "recent": [bin, own.join("not made")]}).to_string()).unwrap();
    assert_eq!(settings::read().unwrap().searched(), [bin.clone(), own.join("not made")]);
    assert_eq!(act(json!({"action": "note"})).0, 400);
    let (status, answer) = act(json!({"action": "settings", "notes_folder": notes, "megabytes_per_second": 0}));
    assert_eq!((status, &answer), (200, &json!({"scrub": true, "interval_days": 30, "megabytes_per_second": 0, "folders": null, "notes_folder": notes})));
    assert_eq!(get("settings=1"), answer);

    let asset = "019b7212-0000-7000-8000-00000000000a";
    std::fs::write(bin.join("lost.wav.json"), json!({"asset": {"uuid": asset, "audio_sha256": "0".repeat(64)}}).to_string()).unwrap();
    scrubbing::pass(None).unwrap();
    let (_, report) = send("GET", "/api/ledger/scrub", "");
    assert_eq!((&report["problems"][0]["path"], &report["outcomes"]), (&json!(bin.join("lost.wav")), &json!({"missing": 1})));
    assert!(report["run"]["finished"].is_string() && report["running"] == false && report["error"].is_null());
    let status = get("");
    assert_eq!((&status["scrub"]["problem_count"], &status["head"]["sequence"]), (&json!(1), &json!(1)));
    assert!(!status.to_string().contains("lost.wav"), "the short state has no paths");
    assert_eq!(get(&format!("asset={asset}"))["lines"][0]["entry"]["outcome"], "missing");
    let lines = get("entries=1&limit=5");
    assert_eq!((lines["lines"].as_array().unwrap().len(), &lines["unreadable"]), (1, &json!(0)));
    assert!(!lines.to_string().contains("lost.wav"), "the ledger has no paths");
    assert_eq!(get("entries=1&before=1")["lines"], json!([]));

    notes_find_a_ledger_without_its_end(&own, &notes);
    wrong_requests_are_refused();
    a_scrubber_that_is_off_runs_only_when_asked();
}

/// The pass noted the latest hash in the folder `notes`.
fn notes_find_a_ledger_without_its_end(own: &std::path::Path, notes: &std::path::Path) {
    // The pass noted the hash in the other folder; a ledger without its end is found with it.
    assert_eq!((get("verify=1")["notes_agreed"].clone(), act(json!({"action": "note"})).1["added"].clone()), (json!(1), json!(false)));
    let file = folder().join("ledger-000001.jsonl");
    let text = std::fs::read(&file).unwrap();
    std::fs::write(&file, "").unwrap();
    assert_eq!(get("verify=1")["problems"][0]["kind"], "noted_missing");
    std::fs::write(&file, text).unwrap();
    std::fs::rename(notes, own.join("unplugged")).unwrap();
    let answer = get("verify=1");
    assert!(answer["intact"] == true && answer["notes_error"].as_str().unwrap().contains("notes"), "{answer}");
    assert_eq!(act(json!({"action": "note"})).0, 503);
    assert!(scrubbing::pass(None).is_err() && get("")["scrub"]["error"].is_string(), "notes that cannot be written are told");
}

/// Each wrong request gets its reason.
fn wrong_requests_are_refused() {
    for (body, reason) in [
        (json!({"action": "dance"}), "unknown variant"),
        (json!({"action": "record", "event": "deleted"}), "unknown variant"),
        (json!({"action": "scrub", "sure": true}), "unknown field"),
        (json!({"action": "settings", "speed": 1}), "unknown field"),
        (json!({"action": "settings", "interval_days": 0}), "1 or more"),
        (json!({"action": "settings", "folders": ["here"]}), "whole path"),
        (json!({}), "action"),
    ] {
        let (status, answer) = act(body.clone());
        assert!(status == 400 && answer["error"].as_str().unwrap().contains(reason), "{body}: {status} {answer}");
    }
    assert_eq!(send("GET", "/api/ledger", "asset=x").0, 400);
    assert_eq!(send("GET", "/api/ledger", "entries=1&limit=x").0, 400);
    assert_eq!(send("POST", "/api/ledger", "[]").0, 400);
}

/// The last part: it leaves damaged settings behind.
fn a_scrubber_that_is_off_runs_only_when_asked() {
    // Switched off, it runs only when a person asks.
    act(json!({"action": "settings", "scrub": false, "notes_folder": null}));
    let number = get("")["scrub"]["run"]["number"].as_u64().unwrap();
    scrubbing::pass(None).unwrap();
    assert_eq!(get("")["scrub"]["run"]["number"], number);
    scrubbing::pass(Some(false)).unwrap();
    assert_eq!(get("")["scrub"]["run"]["number"], number + 1);
    assert_eq!((act(json!({"action": "scrub", "all": true})).0, act(json!({"action": "stop"})).0), (200, 200));
    std::fs::write(folder().join("settings.json"), "{").unwrap();
    assert_eq!(send("GET", "/api/ledger", "settings=1").0, 503);
}
