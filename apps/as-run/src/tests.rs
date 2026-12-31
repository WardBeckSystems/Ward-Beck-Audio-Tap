// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the routes, in the folder of the test program (wbs_log gives each test program one of its own).

use super::*;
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
}
