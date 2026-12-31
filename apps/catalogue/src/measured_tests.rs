// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The test of the loudness that comes from a stored profile (WardBeckSystems/WBSps.ca-Site-building-tools#180), with a real
//! measurement of `wbs-audio-profile` on a tone of one second.

use crate::tests::{act, get};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

const TAKE: &str = "019b7212-0000-7000-8000-0000000000f1";
const WITHOUT_FILE: &str = "019b7212-0000-7000-8000-0000000000f2";
const RATE: u32 = 48_000;

/// Writes a finished take of one channel: a tone of 997 hertz for one second, with the checksum of its audio in the iXML chunk.
fn write_take(path: &Path) {
    let samples = (0..RATE).map(|sample| ((f64::from(sample) * 997.0 * std::f64::consts::TAU / f64::from(RATE)).sin() * 3000.0) as i16);
    let audio: Vec<u8> = samples.flat_map(i16::to_le_bytes).collect();
    let checksum: String = Sha256::digest(&audio).iter().map(|byte| format!("{byte:02x}")).collect();
    let identity = format!("<BWFXML><FILE_UID>{TAKE}</FILE_UID><WARD_BECK><AUDIO_SHA256>{checksum}</AUDIO_SHA256></WARD_BECK></BWFXML>");
    let format = [&[1, 0, 1, 0][..], &RATE.to_le_bytes(), &(RATE * 2).to_le_bytes(), &[2, 0, 16, 0]].concat();
    let chunk = |name: &[u8], content: &[u8]| [name, &(content.len() as u32).to_le_bytes(), content, &vec![0; content.len() % 2]].concat();
    let body = [b"WAVE".to_vec(), chunk(b"fmt ", &format), chunk(b"iXML", identity.as_bytes()), chunk(b"data", &audio)].concat();
    std::fs::write(path, chunk(b"RIFF", &body)).unwrap();
}

/// The test. tests.rs calls it, because all tests share the one database of the program.
pub fn check() {
    let path = wbs_log::test_folder().unwrap().join("measured take.wav");
    write_take(&path);
    assert_eq!(act(json!({"action": "register", "path": path})).0, 200);
    let measured = |uuid: &str| act(json!({"action": "measured", "uuid": uuid}));
    // Nothing is measured yet, and an asset with no file has no audio that a profile can be of.
    let (status, answer) = measured(TAKE);
    assert!(status == 404 && answer["error"].as_str().unwrap().contains("no profile"), "{status} {answer}");
    assert_eq!(act(json!({"action": "register", "uuid": WITHOUT_FILE})).0, 200);
    let (status, answer) = measured(WITHOUT_FILE);
    assert!(status == 400 && answer["error"].as_str().unwrap().contains("no checksum of its audio"), "{status} {answer}");
    // A reading in the request is refused: the catalogue reads the stored profile itself.
    assert_eq!(act(json!({"action": "measured", "uuid": TAKE, "measures": {}})).0, 400);

    // The measurement stores its profile where the catalogue looks for it.
    let profile = wbs_audio_profile::profile_file(&path, &wbs_audio_profile::Options::default()).unwrap();
    wbs_audio_profile::store_profile(&wbs_audio_profile::profile_folder(&wbs_log::log_path()), &profile).unwrap();
    let (status, asset) = measured(TAKE);
    assert_eq!(status, 200, "{asset}");
    let entries = asset["entries"]["loudness"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{asset}");
    let value = &entries[0]["value"];
    assert_eq!(entries[0]["source"]["kind"], "measurement");
    assert_eq!(value["tool"]["name"], profile.tool.name);
    // What the profile has is what the catalogue has: the readings are not measured a second time.
    let stored = json!(profile);
    for reading in ["integrated_loudness", "loudness_range", "true_peak", "maximum_momentary", "maximum_short_term"] {
        match stored["measures"].get(reading) {
            Some(of_profile) => assert_eq!(&value[reading], of_profile, "{reading}"),
            None => assert_eq!(value[reading]["state"], "not_measured", "{reading}"),
        }
    }
    assert_eq!(value["true_peak"]["state"], "measured", "{value}");
    // Shown, and in the document; a second hand-over of the same profile changes nothing.
    assert_eq!(get(&format!("uuid={TAKE}")).1["entries"]["loudness"][0]["value"], *value);
    let revision = asset["revision"].clone();
    let (status, again) = measured(TAKE);
    assert_eq!((status, &again["revision"], again["entries"]["loudness"].as_array().map(Vec::len)), (200, &revision, Some(1)));
    let document = wbs_plugin::route_get("/api/catalogue/ebucore", &format!("uuid={TAKE}")).unwrap().unwrap();
    let wbs_plugin::reply::Reply::Raw(200, _, document) = document else { panic!("the document of the asset") };
    let document = String::from_utf8(document).unwrap();
    assert!(document.contains("loudnessMetadata") && document.contains("maxTruePeak"), "{document}");
    let _: Value = stored;
}
