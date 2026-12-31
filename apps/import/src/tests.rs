// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The queue, as the routes use it. The tests call the worker themselves, so nothing waits.

use crate::desk::Desk;
use crate::watch::Watch;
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

    /// A place whose desk tells the other parts of each new file, and whose guard knows of no hold.
    fn telling() -> Place {
        let mut place = Place::new();
        let allowed = Allowed::new(vec![place.folder.join("card")], vec![place.folder.join("store")]);
        let hooks = Hooks { guard: Some(Box::new(NoHolds)), gates: vec![Box::new(wbs_asset_checks::Checks::default())], followers: vec![Box::new(crate::follow::Tell), Box::new(crate::trail::Trail)] };
        place.desk = Desk::new(allowed, hooks, 0);
        place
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

    /// Keeps what the import tells the catalogue and the proxies of a new file.
    fn post(&self, path: &str, body: &str) -> Option<wbs_plugin::RouteResult> {
        if !["/api/catalogue/unregistered", "/api/proxies"].contains(&path) {
            return None;
        }
        TOLD.lock().unwrap().push((path.to_string(), serde_json::from_str(body).unwrap()));
        Some(Ok(wbs_plugin::json_reply(&json!({}))))
    }
}

/// What the import told the other parts: the route and the body.
static TOLD: std::sync::Mutex<Vec<(String, Value)>> = std::sync::Mutex::new(Vec::new());

/// Gives the routes that were told of the file with this name.
fn told_of(name: &str) -> Vec<String> {
    TOLD.lock().unwrap().iter().filter(|(_, body)| body["path"].as_str().is_some_and(|path| path.ends_with(name))).map(|(route, _)| route.clone()).collect()
}

/// A good file is told to the catalogue and to the proxies. A file in the quarantine is told to nobody, until a person takes it out:
/// then the ledger of the assets has the override, with no name and no reason in it.
#[test]
fn the_catalogue_the_proxies_and_the_ledger_are_told_of_a_new_file() {
    let place = Place::telling();
    wbs_plugin::register(&Catalogue);
    place.put("told good.wav", 21);
    let mut wrong_rate = wave(22);
    let at = wrong_rate.windows(4).position(|window| window == 48_000u32.to_le_bytes()).unwrap();
    wrong_rate[at..at + 4].copy_from_slice(&47_952u32.to_le_bytes());
    std::fs::write(place.folder.join("card/told slow.wav"), wrong_rate).unwrap();
    place.post(json!({"action": "import", "store": place.path("store"), "folder": place.path("card")})).unwrap();
    assert!(place.desk.run_next());
    assert_eq!(told_of("store/told good.wav"), ["/api/catalogue/unregistered", "/api/proxies"]);
    assert_eq!(told_of("told slow.wav"), Vec::<String>::new(), "a file in the quarantine is no asset yet");
    let record = place.desk.status()["jobs"][0]["results"].as_array().unwrap().iter().find(|result| result["outcome"] == "quarantined").unwrap().clone();
    let asset = Uuid::parse_str(record["uuid"].as_str().unwrap()).unwrap();
    let ledger = wbs_asset_ledger::shared();
    let events = |asset| -> Vec<Value> { ledger.history(asset, None, 10).unwrap().lines.iter().map(|line| line.entry.clone()).collect() };
    assert!(events(asset).iter().all(|entry| entry["event"] != json!("override")), "no override before a person asked");
    // The answer for the hold asks for the name of the other test: this one has a guard that knows of no hold.
    place.post(json!({"action": "override", "store": place.path("store"), "file": "told slow.wav", "by": "A. Person", "why": "the Smith matter"})).unwrap();
    assert!(place.desk.run_next());
    assert_eq!(place.desk.status()["jobs"][0]["results"][0]["outcome"], json!("imported"), "{}", place.desk.status());
    assert_eq!(told_of("store/told slow.wav"), ["/api/catalogue/unregistered", "/api/proxies"]);
    let overrides: Vec<Value> = events(asset).into_iter().filter(|entry| entry["event"] == json!("override")).collect();
    assert_eq!(overrides.len(), 1, "one writer of the ledger, one entry");
    let entry = &overrides[0];
    assert_eq!((&entry["event"], &entry["code"], &entry["actor"]["kind"], &entry["actor"]["program"]), (&json!("override"), &json!("quarantine"), &json!("person"), &json!("import")));
    assert!(entry["place"].is_string() && entry["audio_sha256"].as_str().is_some_and(|checksum| checksum.len() == 64), "{entry}");
    let text = entry.to_string();
    assert!(!text.contains("Person") && !text.contains("Smith"), "{text}");
}

/// Knows of no legal hold.
struct NoHolds;

impl wbs_ingest::Guard for NoHolds {
    fn may_move(&self, _: &Record, _: &std::path::Path) -> Result<(), String> {
        Ok(())
    }
}

/// A place whose desk watches the folder `card/in`, and takes a file that stayed the same for one second.
fn watching(place: &Place) -> Desk {
    std::fs::create_dir_all(place.folder.join("card/in")).unwrap();
    let allowed = Allowed::new(vec![place.folder.join("card")], vec![place.folder.join("store")]).unwrap();
    let watch = Watch::of(&allowed, vec![place.folder.join("card/in")], None, Some("1"));
    let hooks = Hooks { guard: Some(Box::new(NoHolds)), gates: vec![Box::new(wbs_asset_checks::Checks::default())], ..Hooks::default() };
    Desk::new(Ok(allowed), hooks, 0).with_watch(watch, &place.folder.join("import-watch.json"))
}

/// The watch folder: a file that grows is left alone, one that stopped is imported once, a changed one again, and a refused one is
/// in the quarantine with its reason. A new start does not read the files again.
#[test]
fn a_file_in_the_watch_folder_is_imported_when_it_stopped_growing() {
    let place = Place::new();
    let desk = watching(&place);
    let start = std::time::Instant::now();
    let after = |milliseconds: u64| start + std::time::Duration::from_millis(milliseconds);
    let watch = |desk: &Desk| desk.status()["watch"].clone();
    let take = place.folder.join("card/in/take.wav");
    let bytes = wave(31);
    // The first half of the file is there, and the look sees it grow.
    std::fs::write(&take, &bytes[..30]).unwrap();
    desk.look_at_watch(after(0));
    desk.look_at_watch(after(900));
    assert!(!desk.run_next(), "it did not stay the same for a second yet");
    std::fs::write(&take, &bytes).unwrap();
    desk.look_at_watch(after(1500));
    desk.look_at_watch(after(2400));
    assert_eq!((desk.run_next(), &watch(&desk)["waiting"]), (false, &json!(1)), "it grew at 1.5 s: the second starts again");
    desk.look_at_watch(after(2600));
    assert_eq!(watch(&desk)["importing"], json!(1));
    assert!(desk.run_next());
    desk.look_at_watch(after(2700));
    assert_eq!((std::fs::read(place.folder.join("store/take.wav")).unwrap(), std::fs::read(&take).unwrap()), (bytes.clone(), bytes), "the copy is whole, and the file in the watch folder stays");
    assert_eq!((&watch(&desk)["taken"], &watch(&desk)["waiting"], &watch(&desk)["failed"]), (&json!(1), &json!(0), &json!([])));
    // It is not taken a second time, also not by a Tap that starts again.
    desk.look_at_watch(after(9000));
    desk.look_at_watch(after(19_000));
    assert!(!desk.run_next());
    drop(desk);
    let desk = watching(&place);
    desk.look_at_watch(after(20_000));
    desk.look_at_watch(after(30_000));
    assert_eq!((desk.run_next(), &watch(&desk)["taken"]), (false, &json!(1)), "the memory beside the log has it");
    // A file that IMPORT refuses goes to the quarantine with its reason, and is not tried again and again.
    std::fs::write(place.folder.join("card/in/bad.wav"), "bad").unwrap();
    std::fs::write(place.folder.join("card/in/notes.txt"), "no audio file").unwrap();
    desk.look_at_watch(after(31_000));
    desk.look_at_watch(after(32_500));
    assert!(desk.run_next());
    desk.look_at_watch(after(33_000));
    let quarantine = desk.quarantine();
    assert_eq!(quarantine["quarantine"][0]["path"], json!(place.path("store/Quarantine/bad.wav")));
    assert!(quarantine["quarantine"][0]["reasons"][0].is_string(), "{quarantine}");
    desk.look_at_watch(after(40_000));
    assert_eq!((desk.run_next(), &watch(&desk)["taken"]), (false, &json!(2)));
    // The file changed: it is another file now, and it comes in beside the first.
    std::fs::write(&take, wave(32)).unwrap();
    desk.look_at_watch(after(41_000));
    desk.look_at_watch(after(42_500));
    assert!(desk.run_next());
    assert_eq!(std::fs::read(place.folder.join("store/take (2).wav")).unwrap(), wave(32));
    // A file that left the watch folder is forgotten.
    desk.look_at_watch(after(43_000));
    std::fs::remove_file(&take).unwrap();
    desk.look_at_watch(after(44_000));
    assert_eq!(watch(&desk)["taken"], json!(1));
}

/// A file that could not be read at all is told with its reason and tried again later, not at every look.
#[test]
fn a_watched_file_that_fails_is_told_and_tried_again_later() {
    let place = Place::new();
    let desk = watching(&place);
    let start = std::time::Instant::now();
    let after = |seconds: u64| start + std::time::Duration::from_secs(seconds);
    std::fs::write(place.folder.join("card/in/a.wav"), wave(41)).unwrap();
    // Another Tap holds the store.
    let allowed = Allowed::new(vec![], vec![place.folder.join("store")]).unwrap();
    let other = wbs_ingest::Store::open(&allowed, &place.folder.join("store"), 0).unwrap();
    desk.look_at_watch(after(0));
    desk.look_at_watch(after(2));
    assert!(desk.run_next());
    desk.look_at_watch(after(3));
    let failed = desk.status()["watch"]["failed"].clone();
    assert!(failed[0]["path"].as_str().unwrap().ends_with("card/in/a.wav") && failed[0]["reason"].as_str().unwrap().contains("another Audio Tap"), "{failed}");
    drop(other);
    desk.look_at_watch(after(100));
    desk.look_at_watch(after(200));
    assert!(!desk.run_next(), "not before ten minutes");
    desk.look_at_watch(after(700));
    desk.look_at_watch(after(702));
    assert!(desk.run_next());
    desk.look_at_watch(after(703));
    assert_eq!((&desk.status()["watch"]["taken"], &desk.status()["watch"]["failed"]), (&json!(1), &json!([])));
}

#[test]
fn the_settings_of_the_watch_folder_are_checked() {
    let folder = |name: &str| PathBuf::from("/media").join(name);
    let allowed = Allowed::new(vec![folder("cards")], vec![folder("store"), folder("second")]).unwrap();
    let one_store = Allowed::new(vec![folder("cards")], vec![folder("store")]).unwrap();
    assert_eq!(Watch::of(&allowed, vec![], Some(folder("store")), None), Ok(None), "nothing is watched until a folder is named");
    let watch = Watch::of(&one_store, vec![folder("cards/in")], None, None).unwrap().unwrap();
    assert_eq!((watch.store, watch.settle.as_secs()), (folder("store"), 30));
    assert_eq!(Watch::of(&allowed, vec![folder("cards")], Some(folder("second")), Some(" 5 ")).unwrap().unwrap().settle.as_secs(), 5);
    let wrong = [
        (Watch::of(&allowed, vec![folder("other")], Some(folder("store")), None), "not inside a folder of WBS_IMPORT_SOURCES"),
        (Watch::of(&allowed, vec![folder("cards/in")], None, None), "say which store"),
        (Watch::of(&allowed, vec![folder("cards/in")], Some(folder("cards")), None), "not a folder of WBS_IMPORT_STORES"),
        (Watch::of(&one_store, vec![folder("cards/in")], None, Some("0")), "a whole number of seconds"),
        (Watch::of(&one_store, vec![folder("cards/in")], None, Some("soon")), "a whole number of seconds"),
    ];
    for (result, reason) in wrong {
        assert!(result.as_ref().is_err_and(|error| error.contains(reason)), "{result:?}");
    }
    // Wrong settings watch nothing, and the status tells why.
    let desk = Desk::new(Ok(one_store.clone()), Hooks::default(), 0).with_watch(Err("the reason".into()), &folder("memory.json"));
    assert_eq!((desk.has_watch(), &desk.status()["watch"]), (false, &json!({"error": "the reason"})));
    assert_eq!(Desk::new(Ok(one_store), Hooks::default(), 0).status()["watch"], json!(null));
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
