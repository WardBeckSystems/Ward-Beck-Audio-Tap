// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A file that the writer of SPROCKETS made goes to a storage tier by the routes of the catalogue, its old copy goes, and it
//! resolves and verifies from its new tier (WBSps.ca-Site-building-tools#148). It starts no Tap.
//!
//! Why here: a plugin does not depend on another one, and the host has them all.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::{Duration, Instant};
use wbs_plugin::reply::Reply;

const TIERS: &str = "/api/catalogue/tiers";

fn read(reply: Option<wbs_plugin::RouteResult>) -> Value {
    let Some(Ok(Reply::Json(status, body))) = reply else { panic!("no JSON (JavaScript Object Notation) answer") };
    let answer = serde_json::from_slice(&body).unwrap();
    assert_eq!(status, 200, "{answer}");
    answer
}

fn get(path: &str, query: &str) -> Value {
    read(wbs_plugin::route_get(path, query))
}

fn post(path: &str, body: Value) -> Value {
    read(wbs_plugin::route_post(path, &body.to_string()))
}

/// Puts a file with the header of SPROCKETS in the bin, and lets its writer make an export of it. Gives the UUID (Universally
/// Unique Identifier) and the path of the export.
fn export(bin: &Path) -> (String, String) {
    let audio: Vec<u8> = (0..30_000u32).map(|place| (place.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    let identifier = uuid::Uuid::from_u128(0x019b_7212_0000_7000_8000_0000_0000_0148);
    let header = wbs_sprockets::broadcast_wave_header(&["ONE".into()], 0, "2026-12-31", "00:00:00:00", "100", &identifier);
    let mut file = header.bytes.clone();
    file[header.size_at as usize..][..4].copy_from_slice(&(audio.len() as u32).to_le_bytes());
    let checksum: String = Sha256::digest(&audio).iter().map(|byte| format!("{byte:02x}")).collect();
    file[header.checksum_at as usize..][..64].copy_from_slice(checksum.as_bytes());
    file.extend(audio);
    std::fs::write(bin.join("source.wav"), file).unwrap();
    let made = post("/api/sprockets/asset", json!({"uuid": identifier.to_string(), "make": "export"}));
    assert_eq!(made["in_catalogue"], json!(true), "{made}");
    (made["uuid"].as_str().or_else(|| made["asset"]["uuid"].as_str()).unwrap().into(), made["path"].as_str().unwrap().into())
}

fn wait_for_the_move() -> Value {
    let started = Instant::now();
    loop {
        let last = get(TIERS, "moves=1")["moves"][0].clone();
        if !["queued", "copying", "copied", "removing"].contains(&last["state"].as_str().unwrap()) {
            return last;
        }
        assert!(started.elapsed() < Duration::from_secs(60), "{last}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_file_of_sprockets_resolves_and_verifies_from_its_new_tier() {
    // Nothing may look at the recordings or the settings of the user.
    let home = std::env::temp_dir().join(format!("wbs-storage-tiers-host-{}", std::process::id()));
    for name in ["HOME", "USERPROFILE", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "WBS_SHM_BASE"] {
        std::env::set_var(name, home.join(name));
    }
    let bin = home.join("HOME/Recordings/WBS Sprockets");
    let cold = home.join("cold");
    [&bin, &cold].iter().for_each(|folder| std::fs::create_dir_all(folder).unwrap());
    let cold = cold.canonicalize().unwrap();
    std::env::set_var("WBS_STORAGE_FOLDERS", &cold);
    std::env::set_var("WBS_STORAGE_OLD_COPIES_GO", "1");
    wbs_sprockets::plug();
    wbs_catalogue::plug();
    let (asset, old) = export(&bin);
    let bytes = std::fs::read(&old).unwrap();
    post(TIERS, json!({"action": "tier", "name": "Shelf", "folder": cold, "speed": "cold", "always_there": false, "most_full_percent": null}));
    post(TIERS, json!({"action": "take_old_away", "on": true}));
    post(TIERS, json!({"action": "move", "uuid": asset, "tier": "Shelf"}));
    wbs_catalogue::move_all().unwrap();
    let last = wait_for_the_move();
    assert_eq!((&last["state"], &last["old_copy"]), (&json!("done"), &json!("taken away")), "{last}");
    assert!(!Path::new(&old).exists() && !Path::new(&format!("{old}.json")).exists());
    // It resolves.
    let found = get("/api/catalogue", &format!("address=urn:uuid:{asset}"));
    assert_eq!((&found["state"], &found["files"][0]["path"], &found["files"][0]["tier"]), (&json!("found"), &last["to"], &json!("Shelf")), "{found}");
    // It verifies: SPROCKETS itself checks the audio, in the tier as its bin.
    let path = Path::new(last["to"].as_str().unwrap());
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    post("/api/sprockets", json!({"folder": cold}));
    let checked = get("/api/sprockets/asset", &format!("uuid={asset}&check=1"));
    assert_eq!((&checked["files"][0]["path"], &checked["files"][0]["check"]["state"]), (&last["to"], &json!("unchanged")), "{checked}");
    let _ = std::fs::remove_dir_all(home);
}
