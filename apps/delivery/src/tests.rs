// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The queue, as the routes use it. The tests call the worker themselves, so nothing waits. What a package is, is tested in
//! wbs-delivery-package.

use crate::desk::{Desk, TapRecordings};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use wbs_delivery_package::{DeliveryProfiles, Recordings};

const TAKE: &str = "0195d3a0-0000-7000-8000-0000000000aa";

/// A folder with a desk. It goes away with this value.
struct Place(PathBuf, Desk);

impl Place {
    fn new() -> Place {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let folder = std::env::temp_dir().canonicalize().unwrap().join(format!("wbs-delivery-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&folder).unwrap();
        Place(folder.clone(), Desk::new(Some(folder), Ok(DeliveryProfiles::delivered()), 0))
    }

    fn post(&self, body: Value) -> Result<Value, String> {
        self.1.post(body.as_object().unwrap().clone())
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A Tap that knows no recording.
struct Nothing;

impl Recordings for Nothing {
    fn files(&self, _: uuid::Uuid) -> Result<Vec<PathBuf>, String> { Ok(Vec::new()) }
    fn document(&self, _: uuid::Uuid, _: &[String]) -> Result<String, String> { Err("none".into()) }
}

/// A part of the Tap with a fault in its program.
struct Broken;

impl Recordings for Broken {
    fn files(&self, _: uuid::Uuid) -> Result<Vec<PathBuf>, String> { panic!("the fault") }
    fn document(&self, _: uuid::Uuid, _: &[String]) -> Result<String, String> { Err("none".into()) }
}

#[test]
fn a_delivery_on_which_the_program_fails_does_not_end_the_others() {
    let place = Place::new();
    place.post(order()).unwrap();
    place.post(order()).unwrap();
    assert!(place.1.run_next(&Broken) && place.1.run_next(&Nothing));
    let status = place.1.get("").unwrap();
    let states = |job: usize| status["jobs"].as_array().unwrap().iter().find(|found| found["job"] == json!(job)).unwrap()["state"].clone();
    assert_eq!((states(1), states(2)), (json!("failed"), json!("refused")), "{status}");
}

fn order() -> Value {
    json!({"action": "deliver", "profile": "EBU R 128 exchange", "title": "Secret title", "files": [{"role": "mix", "layout": "stereo", "asset": TAKE}]})
}

#[test]
fn a_job_waits_runs_and_tells_why_there_is_no_package() {
    let place = Place::new();
    assert_eq!(place.post(order()), Ok(json!({"job": 1})));
    assert_eq!(place.post(order()), Ok(json!({"job": 2})));
    assert_eq!(place.1.get("").unwrap()["jobs"][1]["state"], "waiting");
    assert_eq!(place.post(json!({"action": "stop", "job": 2})), Ok(json!({"stopped": [2]})));
    assert!(place.1.run_next(&Nothing) && !place.1.run_next(&Nothing));
    let status = place.1.get("").unwrap();
    assert_eq!((&status["jobs"][0]["state"], &status["jobs"][1]["state"]), (&json!("stopped"), &json!("refused")));
    assert!(status["jobs"][1]["error"].as_str().unwrap().contains("no such recording"), "{status}");
    assert_eq!(place.1.get("packages=1").unwrap(), json!({"packages": []}));
    assert!(place.1.get("verify=x").is_err());
}

#[test]
fn a_wrong_request_is_refused_at_once() {
    let place = Place::new();
    let mut unknown = order();
    unknown["upload_to"] = json!("somewhere");
    for (body, reason) in [
        (json!({}), "action is"),
        (json!({"action": "deliver"}), "missing field"),
        (unknown, "unknown field"),
        (json!({"action": "deliver", "profile": "x", "title": "x", "files": []}), "no delivery profile"),
        (json!({"action": "stop", "job": "one"}), "number of a job"),
    ] {
        let found = place.post(body).unwrap_err();
        assert!(found.contains(reason), "{found}");
    }
    assert_eq!(place.1.get("").unwrap()["jobs"], json!([]));
}

#[test]
fn without_a_folder_every_delivery_is_refused_and_the_profiles_can_be_read() {
    let desk = Desk::new(None, Ok(DeliveryProfiles::delivered()), 0);
    assert!(desk.post(order().as_object().unwrap().clone()).unwrap_err().contains("WBS_DELIVERY_FOLDER"));
    assert!(desk.get("").unwrap()["error"].as_str().unwrap().contains("WBS_DELIVERY_FOLDER"));
    assert_eq!(desk.get("").unwrap()["profiles"][0], json!({"name": "EBU R 128 exchange", "confirmed_by_owner": false}));
    assert!(desk.get("profiles=1").unwrap()["profiles"][0]["sample_rate"]["document"].as_str().unwrap().contains("R 85"));
}

#[test]
fn without_the_other_plugins_the_reason_is_told() {
    let identifier = uuid::Uuid::parse_str(TAKE).unwrap();
    assert!(TapRecordings.files(identifier).unwrap_err().contains("SPROCKETS does not answer"));
    assert!(TapRecordings.document(identifier, &[]).unwrap_err().contains("catalogue does not answer"));
}

/// Each recording that a package was made from is in the asset ledger, one time, with the package
/// (WardBeckSystems/WBSps.ca-Site-building-tools#154).
#[test]
fn a_delivery_is_in_the_asset_ledger_for_each_recording_in_it() {
    let asset = |number: u128| uuid::Uuid::from_u128(0x0195d3a0_0000_7000_8000_0000000000b0 + number);
    crate::desk::note_delivery(asset(0), [asset(1), asset(2), asset(1)].into_iter().collect());
    let ledger = wbs_asset_ledger::shared();
    for source in [asset(1), asset(2)] {
        let lines = ledger.history(source, None, 10).unwrap().lines;
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].entry, json!({"event": "exported", "asset": source, "actor": {"kind": "person", "program": "delivery"}, "related": asset(0), "code": "delivery-package"}));
    }
    assert!(ledger.history(asset(0), None, 10).unwrap().lines.is_empty() && ledger.chain.verify(&[]).unwrap().intact);
}

/// The deliveries use the rule that follows a review note into a virtual clip: each file of a made package says how many
/// notes lie in it (WardBeckSystems/WBSps.ca-Site-building-tools#157).
#[test]
fn each_file_of_a_delivery_says_how_many_review_notes_lie_in_it() {
    use crate::review_notes::{counts, in_catalogue, of_delivery};
    let note = |state: &str, places: Value| json!({"note": {"identifier": state, "text": "A text that stays in the catalogue", "state": state}, "places": places, "reason": null});
    let place = json!([{"sample": 48, "sample_rate": 48_000, "certainty": "exact"}]);
    let answer = json!({
        "notes": [note("open", place.clone()), note("open", json!([])), note("answered", place.clone()), note("done", place)],
        "cut_away": 3, "not_followed": ["the virtual clip inside another one: its record is not here"],
    });
    let counted = counts(&answer);
    assert_eq!(counted, json!({"notes": 4, "open": 2, "answered": 1, "done": 1, "without_place": 1, "cut_away": 3, "not_followed": 1}));
    assert!(!counted.to_string().contains("stays in the catalogue"), "the text of a note is in the status");
    assert_eq!(counts(&json!({})), json!({"notes": 0, "open": 0, "answered": 0, "done": 0, "without_place": 0, "cut_away": 0, "not_followed": 0}));

    let clip = json!({"uuid": "0195d3a0-0000-7000-8000-0000000000c1"});
    let request: wbs_delivery_package::DeliveryRequest = serde_json::from_value(json!({
        "profile": "EBU R 128 exchange", "title": "Harbour",
        "files": [{"role": "mix", "layout": "stereo", "clip": clip}, {"role": "stem", "layout": "stereo", "asset": TAKE}],
    }))
    .unwrap();
    // A stand-in catalogue: the clip has the notes, and the whole recording is not known there.
    let asked = std::cell::RefCell::new(Vec::new());
    let ask = |file: &wbs_delivery_package::FileRequest| {
        asked.borrow_mut().push((file.clip.clone(), file.asset));
        if file.clip.is_some() { Ok(answer.clone()) } else { Err("no such asset".to_string()) }
    };
    let lines = of_delivery(&request, &ask);
    assert_eq!(lines[0], json!({"role": "mix", "notes": 4, "open": 2, "answered": 1, "done": 1, "without_place": 1, "cut_away": 3, "not_followed": 1}));
    assert_eq!(lines[1], json!({"role": "stem", "reason": "no such asset"}));
    assert_eq!(*asked.borrow(), [(Some(clip), None), (None, Some(uuid::Uuid::parse_str(TAKE).unwrap()))]);
    // Without a catalogue in the program the reason is told, and nothing fails.
    assert_eq!(of_delivery(&request, &in_catalogue)[0], json!({"role": "mix", "reason": "the catalogue does not answer"}));
}
