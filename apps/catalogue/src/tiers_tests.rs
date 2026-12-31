// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the storage tiers on the routes, with a take that SPROCKETS wrote. The routes have one database, so lib.rs calls
//! this from its test.

use super::*;
use crate::tests::{act, get, get_at, post_at};

const REAL: &[u8] = include_bytes!("../../../utils/ingest/src/tests/sprockets-take.wav");
pub(crate) const TAKE: &str = "00000526-5fe8-7b40-b40a-7f6a0016d3ef";

fn post(body: Value) -> (u16, Value) {
    post_at("/api/catalogue/tiers", body)
}

#[track_caller]
fn done(body: Value) -> Value {
    let (status, answer) = post(body);
    assert_eq!(status, 200, "{answer}");
    answer
}

#[track_caller]
fn refusal(status: u16, body: Value) -> String {
    let (found, answer) = post(body);
    assert_eq!(found, status, "{answer}");
    answer["error"].as_str().unwrap().into()
}

fn tiers(query: &str) -> Value {
    get_at("/api/catalogue/tiers", query).1
}

fn address() -> Value {
    get(&format!("address=urn:uuid:{TAKE}")).1
}

/// Does the work of the thread.
fn work() {
    run_all(&store().unwrap()).unwrap();
}

/// Makes the tiers, and checks what the owner has to say first.
fn make_tiers(folder: &Path) {
    let cold = |limit: Value| json!({"action": "tier", "name": "Shelf disk", "folder": folder.join("cold"), "speed": "cold", "always_there": false, "most_full_percent": limit});
    assert_eq!((&tiers("")["tiers"], &tiers("")["takes_old_away"]), (&json!([]), &json!(false)), "none is there by itself");
    assert!(refusal(400, cold(Value::Null)).contains(FOLDERS));
    std::env::set_var(FOLDERS, folder);
    assert!(refusal(400, cold(json!("90"))).contains("1 to 100"));
    let mut forgotten = cold(Value::Null);
    forgotten.as_object_mut().unwrap().remove("most_full_percent");
    assert!(refusal(400, forgotten).contains("most_full_percent"));
    assert_eq!(done(cold(Value::Null))["connected"], json!(true));
    assert!(refusal(404, json!({"action": "recall", "uuid": TAKE})).contains("no such asset"));
    done(json!({"action": "tier", "name": "Fast disk", "folder": folder.join("hot"), "speed": "hot", "always_there": true, "most_full_percent": null}));
}

/// Moves a take by the rule for its state, takes the disk away, and brings the take back.
pub(crate) fn a_take_goes_to_a_tier_and_comes_back() {
    let folder = wbs_log::test_folder().unwrap().join("tiers");
    ["cold", "hot", "recordings"].iter().for_each(|name| std::fs::create_dir_all(folder.join(name)).unwrap());
    let folder = folder.canonicalize().unwrap();
    make_tiers(&folder);
    let old = folder.join("recordings/take.wav");
    std::fs::write(&old, REAL).unwrap();
    std::fs::write(folder.join("recordings/take.wav.json"), "{}").unwrap();
    assert_eq!(act(json!({"action": "register", "path": old})).0, 200);
    assert_eq!(done(json!({"action": "recall", "uuid": TAKE}))["there_already"], json!(old));
    // The rule, the dry run, and only then the move.
    act(json!({"action": "state", "uuid": TAKE, "state": "archived", "by": "A. Person", "why": "it is finished"}));
    assert_eq!(done(json!({"action": "rule", "state": "archived", "tier": "Shelf disk"}))["rules"], json!({"archived": "Shelf disk"}));
    work();
    let plan = tiers("plan=0");
    // The first is an asset of the tests of the holds, whose file is gone.
    assert!(plan["count"] == 2 && plan["moves"][0]["blocked"].is_string(), "{plan}");
    assert_eq!((&plan["moves"][1]["from"], &plan["moves"][1]["blocked"], &plan["moves"][1]["old_copy_goes"]), (&json!(old), &json!(null), &json!(false)), "{plan}");
    let switch = json!({"action": "take_old_away", "on": true});
    assert!(refusal(400, switch.clone()).contains(OLD_COPIES_GO));
    std::env::set_var(OLD_COPIES_GO, "1");
    assert_eq!(done(switch)["takes_old_away"], json!(true));
    // A hold: the copy is made, and the old one stays.
    let (_, held) = act(json!({"action": "hold", "uuid": TAKE, "by": "A. Person", "why": "a dispute"}));
    let run = json!({"action": "run", "assets": [TAKE]});
    assert_eq!(done(run.clone())["moves"][0]["tier"], json!("Shelf disk"));
    work();
    let last = tiers("moves=1")["moves"][0].clone();
    assert!(last["state"] == "done" && last["old_copy"].as_str().unwrap().contains(held["hold"].as_str().unwrap()), "{last}");
    assert_eq!(address()["files"][0], json!({"path": old, "from": "catalogue"}), "the fast copy is the first");
    let lift = json!({"action": "lift", "hold": held["hold"], "by": "A. Person", "why": "it is over"});
    assert_eq!(crate::tests::act_as(wbs_common::guard::Caller::ThisComputerWithToken, "/api/catalogue", &lift).0, 200);
    done(run);
    work();
    let slow = folder.join("cold").join(TAKE).join("take.wav");
    assert_eq!(address()["files"], json!([{"path": slow, "from": "catalogue", "tier": "Shelf disk"}]));
    assert!(!old.exists() && std::fs::read(&slow).unwrap() == REAL && slow.with_file_name("take.wav.json").exists());
    let asset = uuid::Uuid::parse_str(TAKE).unwrap();
    assert!(holds::ledger().is_taken_away(asset, &old).unwrap() && !holds::ledger().is_taken_away(asset, &slow).unwrap());
    comes_back(&folder, &slow);
    for query in ["plan=x", "plan=0&limit=x", "moves=x"] {
        assert_eq!(get_at("/api/catalogue/tiers", query).0, 400, "{query}");
    }
    std::env::remove_var(OLD_COPIES_GO);
    std::env::remove_var(FOLDERS);
}

fn comes_back(folder: &Path, slow: &Path) {
    let (cold, shelf) = (folder.join("cold"), folder.join("on the shelf"));
    std::fs::rename(&cold, &shelf).unwrap();
    std::fs::create_dir(&cold).unwrap();
    let answer = address();
    assert_eq!((&answer["state"], &answer["reason"], &answer["files"]), (&json!("away"), &json!("in tier Shelf disk, not connected"), &json!([])));
    assert_eq!(answer["away"], json!([{"tier": "Shelf disk", "path": slow}]));
    // As the carts and the players hear it: they ask again later.
    let asked = wbs_asset_address::ask(&wbs_asset_address::Address::of_uuid(TAKE).unwrap());
    assert_eq!(asked, wbs_asset_address::Answer::Unknown("in tier Shelf disk, not connected".into()));
    let recall = json!({"action": "recall", "uuid": TAKE});
    assert!(refusal(409, recall.clone()).ends_with("in tier Shelf disk, not connected"));
    assert_eq!((&tiers("")["tiers"][1]["connected"], &tiers("")["tiers"][1]["free_bytes"]), (&json!(false), &json!(null)));
    std::fs::remove_dir(&cold).unwrap();
    std::fs::rename(&shelf, &cold).unwrap();
    done(recall);
    work();
    let fast = folder.join("hot").join(TAKE).join("take.wav");
    assert_eq!(address()["files"], json!([{"path": fast, "from": "catalogue", "tier": "Fast disk"}, {"path": slow, "from": "catalogue", "tier": "Shelf disk"}]));
    assert_eq!(std::fs::read(&fast).unwrap(), REAL);
}
