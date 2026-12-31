// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of what goes out of the cache.

use crate::cache::LISTENING;
use crate::tests::{all_free, made, noise, record, Place, STEREO};
use crate::{Answer, Guard, Proxies, Rule, Settings};
use serde_json::{json, Value};
use std::fs::File;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use uuid::Uuid;

const DAY: Duration = Duration::from_secs(24 * 3600);

/// Three recordings in the cache, which were used 30, 20 and 10 days ago, and the holds on them.
struct Three {
    place: Place,
    identifiers: Vec<Uuid>,
    held: Arc<Mutex<Vec<Uuid>>>,
}

impl Three {
    fn new() -> Three {
        let place = Place::new();
        let identifiers = (0..3u64).map(|number| {
            let path = place.take(&format!("{number}.wav"));
            let identifier = record(&path, STEREO, &noise(STEREO, 480_000, number as u32));
            assert_eq!(made(&place.proxies(), &path)["state"], "ready");
            File::options().append(true).open(place.cached(identifier).join("record.json")).unwrap().set_modified(SystemTime::now() - DAY * (30 - 10 * number as u32)).unwrap();
            identifier
        }).collect();
        Three { place, identifiers, held: Arc::default() }
    }

    fn guard(&self) -> Guard {
        let held = self.held.clone();
        Box::new(move |identifiers| identifiers.iter().map(|identifier| (*identifier, if held.lock().unwrap().contains(identifier) { Err("a legal hold".into()) } else { Ok(()) })).collect())
    }

    fn proxies(&self, change: impl FnOnce(&mut Settings)) -> Proxies {
        let mut settings = self.place.settings();
        change(&mut settings);
        Proxies::new(settings, Box::new(|_| Vec::new()), self.guard())
    }

    /// Gives which of the three are in the cache.
    fn there(&self, proxies: &Proxies) -> Vec<usize> {
        let contents = proxies.0.cache.contents();
        (0..3).filter(|number| contents.iter().any(|(key, ..)| key.identifier == self.identifiers[*number])).collect()
    }

    fn numbers(&self, list: &Value) -> Vec<usize> {
        list.as_array().unwrap().iter().map(|line| self.identifiers.iter().position(|identifier| line["uuid"] == identifier.to_string()).unwrap()).collect()
    }
}

fn older_than(days: u32) -> Rule {
    Rule { unused_for: Some(DAY * days), most_bytes: None }
}

#[test]
fn a_dry_run_names_what_then_goes_by_age_and_by_size() {
    let three = Three::new();
    let proxies = three.proxies(|_| {});
    let plan = proxies.expire(older_than(15), true).unwrap();
    assert_eq!((three.numbers(&plan["goes"]), &plan["goes"][0]["by"], three.there(&proxies)), (vec![0, 1], &json!("age"), vec![0, 1, 2]));
    let size = plan["goes"][0]["bytes"].as_u64().unwrap();
    // By size: room for two and a half, and the oldest one goes.
    let by_size = Rule { unused_for: None, most_bytes: Some(size * 5 / 2) };
    let plan = proxies.expire(by_size, true).unwrap();
    assert_eq!((three.numbers(&plan["goes"]), &plan["goes"][0]["by"], &plan["dry_run"]), (vec![0], &json!("size"), &json!(true)));
    let done = proxies.expire(by_size, false).unwrap();
    assert_eq!((&done["goes"][0]["uuid"], &done["bytes"], &done["dry_run"], three.there(&proxies)), (&plan["goes"][0]["uuid"], &plan["bytes"], &json!(false), vec![1, 2]));
    proxies.expire(older_than(15), false).unwrap();
    assert_eq!(three.there(&proxies), [2]);
    assert!(proxies.expire(Rule::default(), false).is_err(), "no rule names everything");
    // The recordings themselves are never touched.
    assert_eq!(std::fs::read_dir(three.place.0.join("recordings")).unwrap().count(), 3);
}

#[test]
fn what_is_held_or_read_or_in_work_stays() {
    let three = Three::new();
    let proxies = three.proxies(|_| {});
    three.held.lock().unwrap().push(three.identifiers[0]);
    let reading = proxies.reading(three.identifiers[1]);
    let everything = Rule { unused_for: None, most_bytes: Some(0) };
    for is_dry_run in [true, false] {
        let answer = proxies.expire(everything, is_dry_run).unwrap();
        assert_eq!((three.numbers(&answer["goes"]), three.numbers(&answer["stays"])), (vec![2], vec![0, 1]));
        assert_eq!((&answer["stays"][0]["reason"], &answer["stays"][1]["reason"]), (&json!("a legal hold"), &json!("somebody reads it now")));
    }
    assert_eq!(proxies.clear().len(), 2);
    assert_eq!(three.there(&proxies), [0, 1]);
    drop(reading);
    // Its turn comes: it is in the queue.
    proxies.state().queue.push_back((three.identifiers[1], three.place.take("1.wav")));
    assert_eq!(proxies.expire(everything, false).unwrap()["stays"][1]["reason"], "it is being made");
    proxies.state().queue.clear();
    assert_eq!(proxies.clear(), [json!({"uuid": three.identifiers[0].to_string(), "reason": "a legal hold"})]);
    // A guard that says nothing about a recording is no yes.
    let silent = Proxies::new(three.place.settings(), Box::new(|_| Vec::new()), Box::new(|_| Default::default()));
    three.held.lock().unwrap().clear();
    assert!(silent.expire(everything, false).unwrap()["stays"][0]["reason"].as_str().unwrap().contains("nobody can tell"));
    assert_eq!(three.there(&proxies), [0]);
}

#[test]
fn nothing_goes_by_itself_until_the_owner_sets_a_period() {
    let three = Three::new();
    let bytes = three.proxies(|_| {}).status()["cache"]["bytes"].as_u64().unwrap();
    let full = |days: Option<u64>| three.proxies(|settings| { settings.expire_days = days; settings.size_limit = bytes + 100_000 });
    let path = three.place.take("new.wav");
    let new = record(&path, STEREO, &noise(STEREO, 480_000, 9));
    let off = full(None);
    assert_eq!((off.expire_by_itself(), off.status()["cache"]["expire_days"].clone()), (None, json!(null)));
    let state = made(&off, &path);
    assert!(state["reason"].as_str().unwrap().contains("nothing is deleted by itself"), "{state}");
    assert_eq!(three.there(&off), [0, 1, 2]);
    // With a period the oldest one that is not held makes room.
    three.held.lock().unwrap().extend([three.identifiers[0], three.identifiers[1], three.identifiers[2]]);
    assert!(made(&full(Some(25)), &path)["reason"].as_str().unwrap().contains("legal hold"));
    three.held.lock().unwrap().retain(|identifier| *identifier != three.identifiers[1] && *identifier != three.identifiers[2]);
    let on = full(Some(25));
    assert_eq!(made(&on, &path)["state"], "ready");
    let there = three.there(&on);
    assert!(there.contains(&0) && !there.contains(&1), "{there:?}");
    three.held.lock().unwrap().clear();
    assert_eq!(three.numbers(&on.expire_by_itself().unwrap()["goes"]), [0]);
    assert!(matches!(on.picture(new), Answer::Ready(_)));
}

#[test]
fn a_held_proxy_is_not_replaced_when_it_is_damaged_or_of_another_bit_rate() {
    let three = Three::new();
    let (identifier, path) = (three.identifiers[0], three.place.take("0.wav"));
    three.held.lock().unwrap().push(identifier);
    let folder = three.place.cached(identifier);
    let listening = std::fs::read(folder.join(LISTENING)).unwrap();
    let other_rate = three.proxies(|settings| settings.bit_rate = 96_000);
    let state = made(&other_rate, &path);
    assert!(state["reason"].as_str().unwrap().contains("not replaced: a legal hold"), "{state}");
    assert_eq!(std::fs::read(folder.join(LISTENING)).unwrap(), listening);
    // Damaged, in a new start of the Tap.
    std::fs::write(folder.join("picture.png"), "damaged").unwrap();
    let proxies = three.proxies(|_| {});
    let Answer::Failed(state) = proxies.picture(identifier) else { panic!("it is held") };
    assert!(state["reason"].as_str().unwrap().contains("a legal hold"), "{state}");
    assert_eq!(std::fs::read(folder.join("picture.png")).unwrap(), b"damaged");
    // A record that cannot be read: the job would make all of it again.
    std::fs::write(folder.join("record.json"), "{").unwrap();
    assert!(made(&proxies, &path)["reason"].as_str().unwrap().contains("not replaced"));
    assert!(folder.join("record.json").exists() && folder.join(LISTENING).exists());
    three.held.lock().unwrap().clear();
    assert_eq!(made(&Proxies::new(three.place.settings(), Box::new(|_| Vec::new()), all_free()), &path)["state"], "ready");
}
