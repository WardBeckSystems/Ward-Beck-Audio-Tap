// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the way back: a lost catalogue, a person's own entries, and sidecars that nobody should trust.

use super::*;
use crate::sidecar::tests::{ask_beside, run, take_in, text_beside, AUDIO};
use crate::sidecar::LONGEST;
use crate::tests::{loudness, main_title, operator, privileged, sha256, values_of, write_wave, Folder, EXPORT, TAKE};
use crate::Source;

/// Makes a take with a sidecar that has several data types, and gives a second catalogue that knows nothing.
fn lost(name: &str) -> (Folder, PathBuf, Store) {
    let folder = Folder::new(name);
    let (store, take) = take_in(&folder);
    let party = json!({"who": "person", "names": [{"text": "A. Composer"}], "agreed": true});
    for (data_type, value) in [
        ("titles", main_title("en", "Winter")),
        ("titles", json!({"kind": "alternative", "texts": [{"text": "Snow"}]})),
        ("subjects", json!({"kind": "subject", "texts": [{"text": "ice"}]})),
        ("people", json!({"kind": "creator", "party": party})),
        ("events", json!({"kind": "event", "names": [{"text": "Cue 1"}], "position": {"sample": 4, "sample_rate": 48_000}})),
        ("loudness", loudness(-23.0)),
    ] {
        store.add(TAKE, data_type, &value, &privileged("operator")).unwrap();
    }
    ask_beside(&store, &take);
    assert_eq!(run(&store)[0].0, "done");
    let new = Store::open(&folder.0.join("new.sqlite")).unwrap();
    (folder, take, new)
}

fn import(store: &Store, take: &Path, choices: &[(&str, Choice)], edit: &Edit) -> Result<Value> {
    let seen = store.compare_sidecar(take)?["sidecar_sha256"].as_str().unwrap().to_string();
    let choices = choices.iter().map(|(name, choice)| (name.to_string(), *choice)).collect();
    store.import_sidecar(SidecarImport { path: take, sidecar_sha256: &seen, choices: &choices }, edit)
}

/// Gives (data type, kind, state) of each difference.
fn differences(comparison: &Value) -> Vec<(&str, &str, &str)> {
    comparison["differences"].as_array().unwrap().iter().map(|one| (one["data_type"].as_str().unwrap(), one["kind"].as_str().unwrap(), one["state"].as_str().unwrap())).collect()
}

fn titles(store: &Store) -> Vec<Value> {
    values_of(&store.asset(TAKE).unwrap(), "titles")
}

#[test]
fn a_lost_catalogue_is_filled_from_the_sidecars_and_does_not_write_over_them_before() {
    let (folder, take, new) = lost("fill");
    let sidecar = text_beside(&take);
    // The new catalogue is asked for sidecars too early: the only record of the old one stays.
    new.set_profile("archive", &["titles".into()]).unwrap();
    ask_beside(&new, &take);
    new.register_file(&take).unwrap();
    assert_eq!(run(&new)[0].0, "refused");
    assert_eq!(text_beside(&take), sidecar);
    let compared = new.compare_sidecar(&take).unwrap();
    assert_eq!((&compared["uuid"], &compared["in_catalogue"], &compared["is_of_this_catalogue"]), (&json!(TAKE), &json!(true), &json!(false)));
    assert!(differences(&compared).iter().all(|(_, _, state)| *state == "only_in_sidecar"), "{compared}");
    let filled = new.fill_from_sidecars(&folder.0, 0, 100, &privileged("import")).unwrap();
    assert_eq!((&filled["count"], &filled["recordings"][0]["added"], &filled["recordings"][0]["reason"]), (&json!(1), &json!(6), &Value::Null));
    let asset = new.asset(TAKE).unwrap();
    assert_eq!(values_of(&asset, "titles").len(), 2);
    assert_eq!(asset["entries"]["titles"][0]["source"]["kind"], "import");
    // The name is private again, so this catalogue would leave it out of the sidecar: it waits for a person.
    assert_eq!((&asset["entries"]["people"][0]["may_leave"], &filled["recordings"][0]["left"]), (&json!(false), &json!(1)));
    assert_eq!((run(&new)[0].0, text_beside(&take) == sidecar), ("refused", true));
    let again = new.fill_from_sidecars(&folder.0, 0, 100, &privileged("import")).unwrap();
    assert_eq!(again["recordings"][0]["added"], 0, "a second time adds nothing");
    let seen = new.compare_sidecar(&take).unwrap();
    assert_eq!(differences(&seen), [("people", "creator", "differs")]);
    assert!(matches!(new.accept_sidecar(&take, &"0".repeat(64)), Err(Error::Conflict(_))));
    new.accept_sidecar(&take, seen["sidecar_sha256"].as_str().unwrap()).unwrap();
    assert_eq!(run(&new)[0].0, "done");
    assert_ne!(text_beside(&take), sidecar);
}

/// With no asset in the catalogue at all, and by a person without a privileged action.
#[test]
fn an_import_registers_the_recording_and_tells_what_its_tier_does_not_allow() {
    let (_folder, take, new) = lost("tiers");
    assert_eq!(new.compare_sidecar(&take).unwrap()["in_catalogue"], false);
    assert_eq!(new.assets(0, 10).unwrap(), json!([]), "a comparison writes nothing");
    let done = import(&new, &take, &[], &Edit { source: Source::of("import"), ..operator() }).unwrap();
    assert_eq!(done["added"], 5);
    assert!(done["not_taken"].as_array().unwrap().iter().any(|reason| reason.as_str().unwrap().contains("loudness: the technical tier")), "{}", done["not_taken"]);
    assert_eq!(done["asset"]["role"], "archived");
    assert!(differences(&done["left"]).contains(&("loudness", "", "only_in_sidecar")));
}

#[test]
fn a_persons_entry_is_replaced_only_when_the_person_says_so() {
    let (_folder, take, new) = lost("choices");
    new.register_file(&take).unwrap();
    new.add(TAKE, "titles", &main_title("en", "Typed by a person"), &operator()).unwrap();
    new.add(TAKE, "subjects", &json!({"kind": "subject", "texts": [{"text": "mine"}]}), &operator()).unwrap();
    let hidden = json!({"kind": "creator", "party": {"who": "person", "names": [{"text": "Hidden"}]}});
    new.add(TAKE, "people", &hidden, &operator()).unwrap();
    let edit = privileged("import");
    let compared = new.compare_sidecar(&take).unwrap();
    let main = &compared["differences"][0];
    assert_eq!((&main["state"], &main["sidecar"][0], &main["catalogue"][0]["value"], &main["catalogue"][0]["source"]["kind"]), (&json!("differs"), &main_title("en", "Winter"), &main_title("en", "Typed by a person"), &json!("operator")));
    let done = import(&new, &take, &[], &edit).unwrap();
    // The alternative title was free. The main title, the subjects and the creators were not.
    assert_eq!(titles(&new), [main_title("en", "Typed by a person"), json!({"kind": "alternative", "texts": [{"text": "Snow"}]})]);
    let mut left = differences(&done["left"]);
    left.sort_unstable();
    assert_eq!(left, [("people", "creator", "differs"), ("subjects", "subject", "differs"), ("titles", "main", "differs")]);
    let done = import(&new, &take, &[("titles", Choice::Replace), ("subjects", Choice::Add), ("people", Choice::Replace)], &edit).unwrap();
    assert_eq!((&done["added"], &done["removed"]), (&json!(3), &json!(1)));
    assert!(titles(&new).contains(&main_title("en", "Winter")) && titles(&new).len() == 2);
    assert_eq!(values_of(&done["asset"], "subjects").len(), 2);
    assert!(values_of(&done["asset"], "people").contains(&hidden), "a private value stays");
    // A wrong name, an old comparison and an old revision change nothing.
    let before = new.asset(TAKE).unwrap();
    assert!(import(&new, &take, &[("title", Choice::Add)], &edit).is_err());
    let old = SidecarImport { path: &take, sidecar_sha256: "old", choices: &BTreeMap::new() };
    assert!(matches!(new.import_sidecar(old, &edit), Err(Error::Conflict(_))));
    new.add(TAKE, "titles", &main_title("fr", "Hiver"), &operator()).unwrap();
    let with_old_revision = Edit { revision: before["revision"].as_i64(), ..edit };
    assert!(matches!(import(&new, &take, &[("titles", Choice::Replace)], &with_old_revision), Err(Error::Conflict(_))));
    assert_eq!(titles(&new).len(), 3);
    // The sidecar has only one of the two main titles, so the other one goes.
    let done = import(&new, &take, &[("titles", Choice::Replace)], &privileged("import")).unwrap();
    assert_eq!((&done["added"], &done["removed"], titles(&new).len()), (&json!(0), &json!(1), 2));
}

/// What was asked for is done as a whole: a value that may not go keeps everything.
#[test]
fn a_replacement_that_is_refused_changes_nothing() {
    let (_folder, take, new) = lost("whole");
    new.register_file(&take).unwrap();
    new.add(TAKE, "loudness", &loudness(-20.0), &privileged("operator")).unwrap();
    let before = new.asset(TAKE).unwrap();
    let refused = import(&new, &take, &[("loudness", Choice::Replace)], &Edit { source: Source::of("import"), ..operator() });
    assert!(matches!(refused, Err(Error::Refused(reason)) if reason.contains("technical tier")));
    assert_eq!(new.asset(TAKE).unwrap(), before);
}

#[test]
fn a_sidecar_beside_the_wrong_recording_is_noticed() {
    let (folder, take, new) = lost("wrong-file");
    let sidecar = text_beside(&take);
    let other = folder.0.join("bin/other.wav");
    write_wave(&other, EXPORT, None, AUDIO, &[]);
    let reason = |text: &str| {
        std::fs::write(sidecar_of(&other), text).unwrap();
        new.compare_sidecar(&other).unwrap_err().to_string()
    };
    assert!(reason(&sidecar).contains(&format!("is of the recording {TAKE} and stands beside {EXPORT}")));
    let renamed = sidecar.replace(TAKE, EXPORT);
    assert!(reason(&renamed.replace(&sha256(AUDIO), &sha256(b"other"))).contains("other audio"));
    assert!(reason(&renamed.replace("SHA-256", "MD5")).contains("no checksum"));
    assert!(reason(&renamed.replace("documentId", "documentID")).contains("does not say which"));
    std::fs::write(sidecar_of(&other), &renamed).unwrap();
    assert!(new.compare_sidecar(&other).is_ok());
    // In a folder, one bad sidecar does not stop the others.
    std::fs::write(sidecar_of(&other), &sidecar).unwrap();
    std::fs::write(folder.0.join("bin/gone.wav.ebucore.xml"), &sidecar).unwrap();
    let filled = new.fill_from_sidecars(&folder.0, 0, 100, &privileged("import")).unwrap();
    let reasons: Vec<bool> = filled["recordings"].as_array().unwrap().iter().map(|one| one["reason"].is_null()).collect();
    assert_eq!(reasons, [false, false, true], "gone, other, take: {filled}");
    assert_eq!(new.fill_from_sidecars(&folder.0, 2, 100, &privileged("import")).unwrap()["recordings"].as_array().unwrap().len(), 1);
}

#[test]
fn a_hostile_sidecar_is_refused_or_harmless() {
    let (folder, take, new) = lost("hostile");
    let good = text_beside(&take);
    let secret = folder.0.join("secret.txt");
    std::fs::write(&secret, "the secret").unwrap();
    let body = good.split_once("?>").unwrap().1;
    let inside = |text: &str| good.replace("</ebucore:coreMetadata>", &format!("{text}</ebucore:coreMetadata>"));
    let deep = |depth: usize| inside(&format!("{}{}", "<a>".repeat(depth), "</a>".repeat(depth)));
    for (name, text) in [
        ("an external entity", format!("<!DOCTYPE x [<!ENTITY y SYSTEM \"file://{}\">]>{}", secret.display(), body.replace("Winter", "&y;"))),
        ("entities that grow", format!("<!DOCTYPE x [<!ENTITY a \"aaaaaaaaaa\"><!ENTITY b \"&a;&a;&a;&a;\">]>{}", body.replace("Winter", "&b;"))),
        ("deep", deep(100)),
        ("very deep", deep(1_000_000)),
        ("many namespaces", inside(&"<a xmlns:b='urn:b'/>".repeat(1_001))),
        ("many values", inside(&(0..10_001).map(|number| format!("<ebucore:title><dc:title>Title {number}</dc:title></ebucore:title>")).collect::<String>())),
        ("many elements", inside(&"<a/>".repeat(1_100_000))),
        ("too long", format!("{good}{}", " ".repeat(LONGEST as usize))),
        ("cut short", good[..good.len() / 2].to_string()),
        ("another document", "<html/>".into()),
        ("empty", String::new()),
    ] {
        std::fs::write(sidecar_of(&take), &text).unwrap();
        let answer = new.compare_sidecar(&take);
        assert!(matches!(answer, Err(Error::Refused(_))), "{name}: {answer:?}");
        assert_eq!(text_beside(&take).len(), text.len());
    }
    std::fs::write(sidecar_of(&take), [0xFF, 0xFE, 0]).unwrap();
    assert!(matches!(new.compare_sidecar(&take), Err(Error::Refused(_))));
    assert_eq!(new.assets(0, 10).unwrap(), json!([]));
    // A path and markup in a value are only text, and rights are not taken, also by somebody who may change them.
    let rights = "<ebucore:rights rightsID=\"urn:stolen:1\"><ebucore:rights><dc:rights>All mine</dc:rights></ebucore:rights></ebucore:rights>";
    let text = inside(rights).replace("Winter", "../../secret.txt &lt;script&gt;");
    std::fs::write(sidecar_of(&take), text).unwrap();
    let done = import(&new, &take, &[], &privileged("import")).unwrap();
    assert_eq!(values_of(&done["asset"], "titles")[0]["texts"][0]["text"], "../../secret.txt <script>");
    assert!(values_of(&done["asset"], "rights").is_empty());
    assert!(done["left"]["not_read"].as_array().unwrap().iter().any(|reason| reason.as_str().unwrap().contains("rights are never taken")), "{}", done["left"]);
    assert_eq!(done["asset"]["files"].as_array().unwrap().len(), 1);
}
