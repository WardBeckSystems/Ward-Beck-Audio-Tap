// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The queue, as the routes use it. The tests call the worker themselves, so nothing waits.

use crate::desk::Desk;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use uuid::Uuid;
use wbs_ingest::{Allowed, Gate, Hooks, Record};

/// A folder with a card, a store and a desk. It goes away with this value.
struct Place {
    folder: PathBuf,
    desk: Desk,
}

impl Place {
    fn new() -> Place {
        Place::with_gate(Box::new(wbs_asset_checks::Checks::default()))
    }

    /// A place whose imports go into the asset ledger, as in the running Tap.
    fn with_ledger() -> Place {
        let mut place = Place::new();
        place.desk = Desk::new(Allowed::new(vec![place.folder.join("card")], vec![place.folder.join("store")]), Hooks { guard: Some(Box::new(crate::desk::Holds)), gates: vec![Box::new(wbs_asset_checks::Checks::default())], followers: vec![Box::new(crate::trail::Trail)] }, 0);
        place
    }

    fn with_gate(gate: Box<dyn Gate>) -> Place {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let folder = std::env::temp_dir().canonicalize().unwrap().join(format!("wbs-import-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        for part in ["card", "store"] {
            std::fs::create_dir_all(folder.join(part)).unwrap();
        }
        let allowed = Allowed::new(vec![folder.join("card")], vec![folder.join("store")]);
        let hooks = Hooks { guard: Some(Box::new(crate::desk::Holds)), gates: vec![gate], ..Hooks::default() };
        Place { desk: Desk::new(allowed, hooks, 0), folder }
    }

    fn path(&self, name: &str) -> String {
        self.folder.join(name).to_string_lossy().into_owned()
    }

    fn post(&self, body: Value) -> Result<Value, String> {
        self.desk.post(body.as_object().unwrap())
    }

    fn put(&self, name: &str, seed: u8) {
        std::fs::write(self.folder.join("card").join(name), wave(seed)).unwrap();
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// A mono file of 16-bit audio with a title.
fn wave(seed: u8) -> Vec<u8> {
    let format = [&b"fmt \x10\0\0\0\x01\0\x01\0"[..], &48_000u32.to_le_bytes(), &96_000u32.to_le_bytes(), b"\x02\0\x10\0"].concat();
    let content = [b"WAVE".to_vec(), format, b"LIST\x12\0\0\0INFOINAM\x06\0\0\0Night\0".to_vec(), b"data\x04\0\0\0".to_vec(), vec![seed, 1, 2, 3]].concat();
    [&b"RIFF"[..], &(content.len() as u32).to_le_bytes(), &content].concat()
}

/// A check with a fault in its program, that shows with the first file only. It counts the files.
struct Broken(AtomicU32);

impl Gate for Broken {
    fn reasons(&self, _: &Record, _: &std::path::Path) -> Vec<String> {
        assert_ne!(self.0.fetch_add(1, Ordering::Relaxed), 0, "the fault");
        Vec::new()
    }
}

/// The file is told as failed, and the files and jobs after it are imported.
#[test]
fn a_file_on_which_the_program_fails_does_not_end_the_imports() {
    let place = Place::with_gate(Box::new(Broken(AtomicU32::new(0))));
    place.put("a.wav", 1);
    place.put("b.wav", 2);
    place.post(json!({"action": "import", "store": place.path("store"), "folder": place.path("card")})).unwrap();
    assert!(place.desk.run_next());
    let job = &place.desk.status()["jobs"][0];
    assert_eq!((&job["state"], &job["counts"]), (&json!("done"), &json!({"imported": 1, "quarantined": 0, "already_there": 0, "failed": 1})));
}

#[test]
fn a_folder_is_imported_and_the_job_tells_what_became_of_each_file() {
    let place = Place::new();
    place.put("a.wav", 1);
    place.put("b.wav", 2);
    place.put("same as a.wav", 1);
    std::fs::write(place.folder.join("card/bad.wav"), "bad").unwrap();
    let answer = place.post(json!({"action": "import", "store": place.path("store"), "folder": place.path("card")})).unwrap();
    assert_eq!(place.desk.status()["jobs"][0]["state"], json!("waiting"));
    assert!(place.desk.run_next() && !place.desk.run_next());
    let status = place.desk.status();
    let job = &status["jobs"][0];
    assert_eq!((&job["job"], &job["state"], &job["files"]), (&answer["job"], &json!("done"), &json!(4)));
    assert_eq!(job["counts"], json!({"imported": 2, "quarantined": 1, "already_there": 1, "failed": 0}));
    assert_eq!(status["stores"][0]["assets"], json!(2));
    let found = place.desk.find("night a.wav");
    assert_eq!(found["found"].as_array().unwrap().len(), 1, "{found}");
    let identifier = Uuid::parse_str(found["found"][0]["uuid"].as_str().unwrap()).unwrap();
    assert_eq!(place.desk.record(&identifier).unwrap().file, "a.wav");
}

#[test]
fn a_request_outside_the_named_folders_is_refused_at_once() {
    let place = Place::new();
    place.put("a.wav", 1);
    for body in [
        json!({"action": "import", "store": place.path("card"), "folder": place.path("card")}),
        json!({"action": "import", "store": place.path("store"), "files": ["/etc/passwd"]}),
        json!({"action": "import", "store": place.path("store"), "files": []}),
        json!({"action": "import", "store": place.path("store")}),
        json!({"action": "upload", "store": "/tmp", "name": "a.wav", "bytes": 5}),
        json!({"action": "stop", "job": "one"}),
        json!({"action": "dance"}),
        json!({}),
    ] {
        assert!(place.post(body.clone()).is_err(), "{body}");
    }
    assert_eq!(place.desk.status()["jobs"], json!([]));
    let nothing_set = Desk::new(Ok(Allowed::default()), Hooks::default(), 0);
    assert!(nothing_set.status()["error"].as_str().unwrap().contains("WBS_IMPORT_STORES"));
    assert!(nothing_set.post(json!({"action": "import", "store": "/", "folder": "/"}).as_object().unwrap()).is_err());
}

#[test]
fn a_waiting_job_and_the_uploads_can_be_stopped() {
    let place = Place::new();
    place.put("a.wav", 1);
    let import = json!({"action": "import", "store": place.path("store"), "files": [place.path("card/a.wav")]});
    let first = place.post(import.clone()).unwrap()["job"].clone();
    place.post(import).unwrap();
    assert_eq!(place.post(json!({"action": "stop", "job": first})).unwrap(), json!({"stopped": [first]}));
    let upload = place.post(json!({"action": "upload", "store": place.path("store"), "name": "up.wav", "bytes": 50})).unwrap();
    let identifier = Uuid::parse_str(upload["upload"].as_str().unwrap()).unwrap();
    place.post(json!({"action": "stop"})).unwrap();
    assert!(!place.desk.run_next());
    assert!(place.desk.add_part(&identifier, 0, b"x").is_err());
    let left: Vec<_> = std::fs::read_dir(place.folder.join("store/.wbs-import")).unwrap().flatten().map(|entry| entry.file_name()).collect();
    assert_eq!(left, ["lock"]);
}

#[test]
fn an_upload_in_parts_becomes_a_job() {
    let place = Place::new();
    let bytes = wave(5);
    let upload = place.post(json!({"action": "upload", "store": place.path("store"), "name": "up.wav", "bytes": bytes.len()})).unwrap();
    let identifier = Uuid::parse_str(upload["upload"].as_str().unwrap()).unwrap();
    assert_eq!(place.desk.add_part(&identifier, 0, &bytes[..20]).unwrap(), json!({"received": 20}));
    assert!(place.desk.add_part(&identifier, 0, &bytes[..20]).unwrap_err().contains("byte 20"));
    assert!(place.desk.add_part(&identifier, 20, &bytes[20..]).unwrap()["job"].is_u64());
    assert!(place.desk.run_next());
    assert_eq!(std::fs::read(place.folder.join("store/up.wav")).unwrap(), bytes);
}

/// Each kind of work ends in a job that is done, also when the store is held by another Tap.
#[test]
fn a_store_that_another_tap_holds_is_told_in_the_job() {
    let place = Place::new();
    place.put("a.wav", 1);
    let allowed = Allowed::new(vec![], vec![place.folder.join("store")]).unwrap();
    let other = wbs_ingest::Store::open(&allowed, &place.folder.join("store"), 0).unwrap();
    let import = json!({"action": "import", "store": place.path("store"), "folder": place.path("card")});
    place.post(import.clone()).unwrap();
    place.desk.run_next();
    let job = place.desk.status()["jobs"][0].clone();
    assert!(job["results"][0]["error"].as_str().unwrap().contains("another Audio Tap"), "{job}");
    assert_eq!(place.desk.quarantine(), json!({"quarantine": [], "closed": [place.path("store")]}), "not known is not empty");
    drop(other);
    place.post(import).unwrap();
    place.desk.run_next();
    assert_eq!(place.desk.status()["jobs"][0]["counts"]["imported"], json!(1));
}

/// What the catalogue of the test answers for every file. None: it does not run.
static MAY_GO: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

struct Catalogue;

impl wbs_plugin::Plugin for Catalogue {
    fn name(&self) -> &'static str {
        "catalogue"
    }

    fn get(&self, path: &str, query: &str) -> Option<wbs_plugin::RouteResult> {
        let may_go = (*MAY_GO.lock().unwrap()).filter(|_| path == "/api/catalogue")?;
        let asset = query.strip_prefix("held=")?.split('&').next()?;
        assert!(query.contains("&path=/") && query.contains("Quarantine/slow.wav"), "{query}");
        Some(Ok(wbs_plugin::json_reply(&json!({"answers": [{"asset": asset, "may_go": may_go, "reason": if may_go { None } else { Some("a legal hold") }}]}))))
    }
}

/// A file with a wrong value goes to the quarantine. A person takes it out, and the record says who and why.
#[test]
fn a_rejected_file_comes_in_with_an_override() {
    let place = Place::with_ledger();
    let rate = 47_952u32.to_le_bytes();
    let mut bytes = wave(1);
    let at = bytes.windows(4).position(|window| window == 48_000u32.to_le_bytes()).unwrap();
    bytes[at..at + 4].copy_from_slice(&rate);
    std::fs::write(place.folder.join("card/slow.wav"), bytes).unwrap();
    place.post(json!({"action": "import", "store": place.path("store"), "folder": place.path("card")})).unwrap();
    assert!(place.desk.run_next());
    let result = place.desk.status()["jobs"][0]["results"][0].clone();
    assert_eq!(result["outcome"], json!("quarantined"));
    assert!(result["reasons"][0].as_str().unwrap().contains("47952 Hz"), "{result}");
    let quarantine = place.desk.quarantine();
    let file = &quarantine["quarantine"][0];
    assert_eq!((&file["uuid"], &file["path"], &file["reasons"], &quarantine["closed"]), (&result["uuid"], &json!(place.path("store/Quarantine/slow.wav")), &result["reasons"], &json!([])));
    assert!(file["uuid"].is_string(), "{quarantine}");
    for (by, why) in [("", "why"), ("Editor", "")] {
        assert!(place.post(json!({"action": "override", "store": place.path("store"), "file": "slow.wav", "by": by, "why": why})).is_err());
    }
    assert!(place.post(json!({"action": "override", "store": "/tmp", "file": "slow.wav", "by": "Editor", "why": "wanted"})).is_err());
    let take_out = json!({"action": "override", "store": place.path("store"), "file": "slow.wav", "by": "Editor", "why": "wanted"});
    // Not while the catalogue does not run, and not while there is a hold.
    wbs_plugin::register(&Catalogue);
    for (may_go, reason) in [(None, "does not run"), (Some(false), "a legal hold")] {
        *MAY_GO.lock().unwrap() = may_go;
        place.post(take_out.clone()).unwrap();
        assert!(place.desk.run_next());
        let status = place.desk.status();
        assert!(status["jobs"][0]["results"][0]["error"].as_str().unwrap().contains(reason), "{status}");
        assert!(place.folder.join("store/Quarantine/slow.wav").is_file());
    }
    *MAY_GO.lock().unwrap() = Some(true);
    place.post(take_out).unwrap();
    assert!(place.desk.run_next());
    let result = place.desk.status()["jobs"][0]["results"][0].clone();
    assert_eq!((&result["outcome"], &result["overrides"][0]["by"], &result["overrides"][0]["why"]), (&json!("imported"), &json!("Editor"), &json!("wanted")));
    assert!(place.folder.join("store/slow.wav").is_file());
    assert_eq!(place.desk.quarantine(), json!({"quarantine": [], "closed": []}));
    // The asset ledger has both, with no name and no reason (WardBeckSystems/WBSps.ca-Site-building-tools#154).
    let asset = Uuid::parse_str(result["uuid"].as_str().unwrap()).unwrap();
    let entries: Vec<Value> = wbs_asset_ledger::shared().history(asset, None, 10).unwrap().lines.iter().rev().map(|line| line.entry.clone()).collect();
    let told: Vec<(&Value, &Value)> = entries.iter().map(|entry| (&entry["event"], &entry["code"])).collect();
    assert_eq!(told, [(&json!("ingested"), &json!("quarantined")), (&json!("override"), &json!("quarantine"))], "{entries:?}");
    assert!(!format!("{entries:?}").contains("Editor") && !format!("{entries:?}").contains("wanted"), "{entries:?}");
}

#[test]
fn an_asset_comes_back_as_it_went_in_and_a_file_in_the_quarantine_does_not() {
    let place = Place::new();
    place.put("a.wav", 1);
    std::fs::write(place.folder.join("card/bad.wav"), "bad").unwrap();
    place.post(json!({"action": "import", "store": place.path("store"), "folder": place.path("card")})).unwrap();
    assert!(place.desk.run_next());
    let status = place.desk.status();
    let identifier = |outcome: &str| {
        let results = status["jobs"][0]["results"].as_array().unwrap();
        Uuid::parse_str(results.iter().find(|result| result["outcome"] == outcome).unwrap()["uuid"].as_str().unwrap()).unwrap()
    };
    let good = identifier("imported");
    assert_eq!(place.desk.part_of_file(&good, 0), Ok(Some(wave(1))));
    assert_eq!(place.desk.part_of_file(&good, 10), Ok(Some(wave(1)[10..].to_vec())));
    assert_eq!(place.desk.part_of_file(&good, 1 << 40), Ok(Some(vec![])));
    assert_eq!(place.desk.part_of_file(&identifier("quarantined"), 0), Ok(None));
    std::fs::remove_file(place.folder.join("store/a.wav")).unwrap();
    assert!(place.desk.part_of_file(&good, 0).unwrap_err().contains("a.wav"));
}

/// The store keeps the sound: another Tap that starts with nothing but the store gives it back.
#[test]
fn a_sound_that_was_kept_outlives_every_memory_of_the_tap() {
    let place = Place::new();
    place.put("a.wav", 1);
    place.post(json!({"action": "import", "store": place.path("store"), "folder": place.path("card")})).unwrap();
    assert!(place.desk.run_next());
    let identifier = Uuid::parse_str(place.desk.status()["jobs"][0]["results"][0]["uuid"].as_str().unwrap()).unwrap();
    let folder = &place.folder;
    // The first desk holds the store until it goes, so its files are copied to a second store.
    let second = folder.join("second");
    std::fs::create_dir(&second).unwrap();
    for name in ["a.wav", "a.wav.json"] {
        std::fs::copy(folder.join("store").join(name), second.join(name)).unwrap();
    }
    let later = Desk::new(Allowed::new(vec![], vec![second]), Hooks::default(), 0);
    later.open_stores();
    assert_eq!(later.part_of_file(&identifier, 0), Ok(Some(wave(1))));
}

/// Files that could not be read do not fill the memory, and are counted.
#[test]
fn the_results_of_one_job_have_a_limit() {
    let mut job = crate::job::Job::new(1, PathBuf::from("store"));
    (0..3000).for_each(|_| job.note("a.wav", &Err(wbs_ingest::Failure::Failed("no such file".into()))));
    let status = job.json();
    assert_eq!((status["results"].as_array().unwrap().len(), &status["counts"]["failed"]), (1000, &json!(3000)));
}

/// Each file that comes in is in the asset ledger (WardBeckSystems/WBSps.ca-Site-building-tools#154). The override is in the
/// test of the quarantine.
#[test]
fn an_import_is_in_the_asset_ledger() {
    let place = Place::with_ledger();
    place.put("good.wav", 7);
    place.post(json!({"action": "import", "store": place.path("store"), "folder": place.path("card")})).unwrap();
    assert!(place.desk.run_next());
    let asset = Uuid::parse_str(place.desk.status()["jobs"][0]["results"][0]["uuid"].as_str().unwrap()).unwrap();
    let ledger = wbs_asset_ledger::shared();
    let entries: Vec<Value> = ledger.history(asset, None, 10).unwrap().lines.iter().map(|line| line.entry.clone()).collect();
    assert_eq!((entries.len(), &entries[0]["event"], &entries[0]["code"], &entries[0]["actor"]), (1, &json!("ingested"), &json!("imported"), &json!({"kind": "person", "program": "import"})), "{entries:?}");
    assert_eq!(entries[0]["place"], json!(wbs_asset_ledger::place_of(&place.folder.join("store/good.wav"))));
    assert!(entries[0]["audio_sha256"].is_string());
    assert!(ledger.chain.verify(&[]).unwrap().intact);
}
