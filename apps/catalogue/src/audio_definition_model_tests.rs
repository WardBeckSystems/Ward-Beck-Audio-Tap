// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The test of the route /api/catalogue/adm, with a small recording of its own.

use crate::tests::{get_at, post_at};
use serde_json::{json, Value};

/// The test of this route. tests.rs calls it, because all tests share the one database of the program.
pub fn check() {
    const PATH: &str = "/api/catalogue/adm";
    const TAKE: &str = "019b7212-0000-7000-8000-0000000000fa";
    let folder = std::env::temp_dir().join(format!("wbs-catalogue-adm-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let take = folder.join("take.wav");
    // Three tracks of 24-bit PCM (Pulse-Code Modulation) at 48 kHz, with an identity and no stored checksum.
    let format = [&1u16.to_le_bytes()[..], &3u16.to_le_bytes(), &48_000u32.to_le_bytes(), &432_000u32.to_le_bytes(), &9u16.to_le_bytes(), &24u16.to_le_bytes()].concat();
    let identity = format!("<BWFXML><FILE_UID>{TAKE}</FILE_UID></BWFXML>");
    let audio = [7u8; 900];
    let chunk = |name: &[u8], content: &[u8]| [name, &(content.len() as u32).to_le_bytes(), content, &vec![0; content.len() % 2]].concat();
    let body = [b"WAVE".to_vec(), chunk(b"fmt ", &format), chunk(b"iXML", identity.as_bytes()), chunk(b"data", &audio)].concat();
    std::fs::write(&take, chunk(b"RIFF", &body)).unwrap();
    // Not written just now: a file that still changes is refused.
    std::fs::File::options().write(true).open(&take).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60)).unwrap();
    let bytes = std::fs::read(&take).unwrap();
    let path = take.to_str().unwrap();
    let query = format!("path={path}");

    let (status, shown) = get_at(PATH, &query);
    assert_eq!((status, &shown["uuid"], &shown["model"], &shown["declaration"], &shown["audio"]["channel_count"]), (200, &json!(null), &json!(null), &json!(null), &json!(3)), "{shown}");
    assert_eq!(post_at(PATH, json!({"action": "make", "path": path})).0, 400);
    let mut declaration = json!({"sources": [
        {"name": "Stage", "audio": {"bed": {"pack": "AP_00010002", "tracks": [1, 2]}}},
        {"name": "Host", "audio": {"object": {"track": 4, "position": {"azimuth": 0.0, "elevation": 0.0}}}, "performer": {"name": "A. Person"}},
    ]});
    let (status, refused) = post_at(PATH, json!({"action": "declare", "path": path, "declaration": declaration}));
    assert!(status == 400 && refused["error"].as_str().unwrap().contains("track 4"), "{refused}");
    declaration["sources"][1]["audio"]["object"]["track"] = json!(3);
    let (status, kept) = post_at(PATH, json!({"action": "declare", "path": path, "declaration": declaration}));
    assert_eq!((status, &kept["declaration"], &kept["undeclared_tracks"]), (200, &declaration, &json!([])), "{kept}");
    // A change takes the place of the declaration; an old revision is refused.
    declaration["sources"][0]["name"] = json!("Room");
    let change = |revision: &Value| post_at(PATH, json!({"action": "declare", "path": path, "declaration": declaration, "revision": revision}));
    assert_eq!(change(&json!(0)).0, 409);
    assert_eq!(change(&kept["revision"]).1["declaration"]["sources"][0]["name"], "Room");

    let (status, made) = post_at(PATH, json!({"action": "make", "path": path}));
    assert_eq!((status, &made["in_catalogue"]), (200, &json!(true)), "{made}");
    assert_eq!(std::fs::read(&take).unwrap(), bytes, "the recording keeps every byte");
    let new_file = made["made"]["path"].as_str().unwrap();
    assert!(new_file.ends_with("take adm.wav"), "{new_file}");
    let (_, shown) = get_at(PATH, &format!("path={new_file}"));
    let sources = &shown["model"]["sources"];
    assert_eq!((&sources[0]["name"], &sources[0]["tracks"], &sources[0]["layout"], &sources[1]["tracks"]), (&json!("Room"), &json!([1, 2]), &json!("stereo_(0+2+0)"), &json!([3])), "{shown}");
    // Nobody declared that the person agreed, so the name is not in the file. The catalogue keeps it.
    assert_eq!(sources[1]["tags"], json!([]));
    assert_eq!(shown["declaration"]["sources"][1]["performer"]["name"], "A. Person");
    let lineage = get_at("/api/catalogue", &format!("lineage={TAKE}")).1;
    assert!(lineage["descendants"].to_string().contains(made["made"]["uuid"].as_str().unwrap()), "{lineage}");
    let _ = std::fs::remove_dir_all(&folder);
}
