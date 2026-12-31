// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The permission tiers (WardBeckSystems/WBSps.ca-Site-building-tools#161): a person at a page cannot change the timecode or the rights, by
//! any way in, and every change of them is in the history.

use super::*;
use crate::types::DATA_TYPES;
use crate::{Authority, Error, Roles, Source, Tier};

const AUDIO: &[u8] = &[1, 2, 3, 4, 5, 6];
const RIGHTS: &str = "urn:example:rights:1";

fn marker(sample: u32, timecode: Option<&str>) -> Value {
    let mut marker = json!({"kind": "event", "type": {"label": "cue"}, "position": {"sample": sample, "sample_rate": 48_000}});
    if let Some(timecode) = timecode {
        marker["position"]["timecode"] = json!({"value": timecode});
    }
    marker
}

fn plan(rights: &[&str]) -> Value {
    let mut plan = json!({"event_id": "urn:example:plan:1", "date": "2026-12-31", "channel": {"name": "Two"}});
    if !rights.is_empty() {
        plan["rights_ids"] = json!(rights);
    }
    plan
}

/// Checks that the edit is refused for this tier.
#[track_caller]
fn check_refused<Good: std::fmt::Debug>(result: crate::Result<Good>, tier: Tier) {
    let expected = format!("the {} tier cannot be edited here", tier.name());
    assert!(matches!(&result, Err(Error::Refused(reason)) if reason.ends_with(&expected)), "{result:?}");
}

fn entry_of(asset: &Value, data_type: &str) -> i64 {
    asset["entries"][data_type][0]["entry_id"].as_i64().unwrap()
}

/// Gives an edit with a role that has only these tiers.
fn with_role(role: &str) -> Edit {
    let mut roles = json!(Roles::delivered());
    roles["callers"]["this-computer"] = json!(role);
    let privilege = Roles::parse(&roles.to_string()).unwrap().privilege("this-computer", None, "a test").unwrap();
    Edit { authority: Authority::Privileged(privilege), ..operator() }
}

/// Writes a finished take whose recording starts `start` samples after midnight.
fn write_take(path: &Path, start: u64, has_checksum: bool) {
    let mut bext = vec![0u8; 602];
    bext[338..346].copy_from_slice(&start.to_le_bytes());
    let checksum = if has_checksum { format!("<WARD_BECK><AUDIO_SHA256>{}</AUDIO_SHA256></WARD_BECK>", sha256(AUDIO)) } else { String::new() };
    let mut ixml = format!("<BWFXML><FILE_UID>{TAKE}</FILE_UID>{checksum}</BWFXML>");
    ixml.push_str(&" ".repeat(ixml.len() % 2));
    let format = [1, 0, 1, 0, 0x80, 0xBB, 0, 0, 0x80, 0x32, 2, 0, 3, 0, 24, 0];
    let mut body = b"WAVE".to_vec();
    for (name, content) in [(b"bext", &bext[..]), (b"fmt ", &format), (b"iXML", ixml.as_bytes()), (b"data", AUDIO)] {
        body.extend_from_slice(name);
        body.extend((content.len() as u32).to_le_bytes());
        body.extend_from_slice(content);
    }
    std::fs::write(path, [&b"RIFF"[..], &(body.len() as u32).to_le_bytes(), &body].concat()).unwrap();
}

/// The "done when" of the issue, at every edit.
#[test]
fn a_normal_user_cannot_change_timecode_or_rights() {
    let folder = Folder::new("tiers-edit");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let by_program = Edit::by_system(Source::of("measurement"));
    store.add(TAKE, "rights", &json!({"rights_id": RIGHTS}), &by_program).unwrap();
    store.add(TAKE, "formats", &json!({"start": {"units": 7, "rate": 48_000}}), &by_program).unwrap();
    store.add(TAKE, "events", &marker(1, Some("10:00:00:00")), &by_program).unwrap();
    let before = store.add(TAKE, "planning", &plan(&[RIGHTS]), &by_program).unwrap();
    // What a page says of the source of its value gives it no right.
    for edit in [operator(), Edit { source: Source::of("measurement"), ..operator() }, Edit { source: Source::of("file"), ..operator() }] {
        for (data_type, value, tier) in [
            ("rights", json!({"rights_id": "urn:example:rights:2"}), Tier::Rights), ("formats", json!({"start": {"units": 8, "rate": 48_000}}), Tier::Technical),
            ("events", marker(1, Some("11:00:00:00")), Tier::Technical), ("planning", plan(&["urn:example:rights:2"]), Tier::Rights),
        ] {
            let entry = entry_of(&before, data_type);
            check_refused(store.change(TAKE, entry, &value, &edit), tier);
            check_refused(store.remove(TAKE, entry, &edit), tier);
            check_refused(store.add(TAKE, data_type, &value, &edit), tier);
        }
        // To leave the field out is a change of it too.
        check_refused(store.change(TAKE, entry_of(&before, "events"), &marker(1, None), &edit), Tier::Technical);
        check_refused(store.change(TAKE, entry_of(&before, "planning"), &plan(&[]), &edit), Tier::Rights);
    }
    assert_eq!(store.asset(TAKE).unwrap(), before);
    // The other fields of the same values are for everybody, and so is a marker with no timecode.
    let mut moved = marker(9, Some("10:00:00:00"));
    moved["note"] = json!("late");
    store.change(TAKE, entry_of(&before, "events"), &moved, &operator()).unwrap();
    store.add(TAKE, "events", &marker(20, None), &operator()).unwrap();
    assert_eq!(store.history(None, None, 100).unwrap().as_array().unwrap().len(), 4, "the four values of the program");
}

#[test]
fn a_document_of_a_normal_user_brings_no_timecode_and_no_rights() {
    let folder = Folder::new("tiers-import");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    for (data_type, value) in [
        ("rights", json!({"rights_id": RIGHTS, "may_leave": true})), ("formats", json!({"start": {"units": 7, "rate": 48_000}})), ("events", marker(1, Some("10:00:00:00"))),
        ("events", marker(2, None)), ("planning", plan(&[RIGHTS])), ("titles", main_title("en", "Winter")),
    ] {
        store.add(TAKE, data_type, &value, &privileged("operator")).unwrap();
    }
    let document = store.ebucore(TAKE).unwrap();
    let edit = Edit { source: Source::of("import"), ..operator() };
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &edit).unwrap();
    for data_type in ["rights", "formats", "planning"] {
        assert_eq!(asset["entries"][data_type], json!([]), "{data_type}");
    }
    assert_eq!((values_of(&asset, "events"), values_of(&asset, "titles")), (vec![marker(2, None)], vec![main_title("en", "Winter")]));
    let told: Vec<_> = imported.not_read.iter().filter(|reason| reason.ends_with("cannot be edited here")).collect();
    assert_eq!(told.len(), 4, "{:?}", imported.not_read);
    assert_eq!(store.history(Some(EXPORT), None, 10).unwrap(), json!([]));
    // A privileged import takes them, and each has its record.
    let (imported, _) = store.import_ebucore(EXPORT, &document, &privileged("import")).unwrap();
    assert_eq!((imported.added, imported.not_read), (4, vec![]));
    let history = store.history(Some(EXPORT), None, 10).unwrap();
    assert!(history.as_array().unwrap().iter().all(|record| record["revision"] == 2 && record["source_kind"] == "import" && record["reason"] == "a test"), "{history}");
    assert_eq!(history.as_array().unwrap().len(), 4);
    // Not from a file, not even as a privileged action.
    assert!(matches!(store.add(EXPORT, "rights", &json!({"rights_id": "urn:example:rights:3"}), &privileged("file")), Err(Error::Refused(reason)) if reason.contains("never taken from a file")));
}

/// Anybody can edit a header and register the file again.
#[test]
fn a_file_that_says_another_timecode_later_does_not_change_the_catalogue() {
    let folder = Folder::new("tiers-register");
    let store = folder.store();
    let path = folder.0.join("take.wav");
    let start = |asset: &Value| values_of(asset, "formats").iter().map(|format| format["start"]["units"].as_i64().unwrap()).collect::<Vec<_>>();
    // While the take is written it has no checksum.
    write_take(&path, 100, false);
    assert_eq!(start(&store.register_file(&path).unwrap()), [100]);
    write_take(&path, 150, false);
    let asset = store.register_file(&path).unwrap();
    assert_eq!((start(&asset), asset["not_kept"].as_array().unwrap().len()), (vec![100], 1));
    assert_eq!(store.history(None, None, 10).unwrap(), json!([]), "what a file gives first is no change");
    // It is finished: this is the truth, and the history says that the program took it.
    write_take(&path, 200, true);
    let asset = store.register_file(&path).unwrap();
    assert_eq!((start(&asset), &asset["not_kept"]), (vec![200], &Value::Null));
    let record = store.history(Some(TAKE), None, 10).unwrap()[0].clone();
    assert_eq!((&record["authority"], &record["action"], &record["old"]["start"]["units"], &record["new"]["start"]["units"], &record["caller"]), (&json!("program"), &json!("change"), &json!(100), &json!(200), &Value::Null));
    // From here on a header says nothing new, with the checksum or without it.
    for has_checksum in [true, false] {
        write_take(&path, 300, has_checksum);
        let asset = store.register_file(&path).unwrap();
        assert_eq!((start(&asset), &asset["revision"]), (vec![200], &json!(1)));
        assert!(asset["not_kept"][0].as_str().unwrap().contains("only a privileged action"), "{asset}");
    }
    // A privileged correction stays too, when the file is seen again.
    let mut corrected = values_of(&asset, "formats").remove(0);
    corrected["start"]["units"] = json!(250);
    store.change(TAKE, entry_of(&asset, "formats"), &corrected, &privileged("operator")).unwrap();
    write_take(&path, 200, true);
    assert_eq!(start(&store.register_file(&path).unwrap()), [250]);
}

#[test]
fn a_privileged_action_is_recorded_with_who_when_what_and_why() {
    let folder = Folder::new("tiers-history");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let named = Edit { source: Source { name: Some("A. Person".into()), ..Source::of("operator") }, ..privileged("operator") };
    let asset = store.add(TAKE, "events", &marker(1, Some("10:00:00:00")), &named).unwrap();
    let entry = entry_of(&asset, "events");
    store.change(TAKE, entry, &marker(1, Some("10:00:00:01")), &named).unwrap();
    // A failure keeps no record, and neither does a conflict.
    assert!(store.change(TAKE, entry, &json!({"kind": "event"}), &named).is_err());
    assert!(store.remove(TAKE, entry, &Edit { revision: Some(1), ..named.clone() }).is_err());
    let asset = store.remove(TAKE, entry, &named).unwrap();
    let history = store.history(Some(TAKE), None, 10).unwrap();
    let actions: Vec<_> = history.as_array().unwrap().iter().map(|record| (record["action"].as_str().unwrap(), record["revision"].as_i64().unwrap())).collect();
    assert_eq!(actions, [("remove", 3), ("change", 2), ("add", 1)]);
    assert_eq!(asset["revision"], 3);
    let mut change = history[1].clone();
    let at = change["changed_at"].take();
    assert!(crate::shared::is_time(at.as_str().unwrap().split_once('T').unwrap().1), "{at}");
    assert_eq!(change, json!({
        "record": 2, "uuid": TAKE, "entry_id": entry, "data_type": "events", "action": "change", "tiers": [{"tier": "technical", "field": "position.timecode.value"}],
        "old": marker(1, Some("10:00:00:00")), "new": marker(1, Some("10:00:00:01")), "revision": 2, "changed_at": null, "authority": "privileged", "caller": "this-computer-with-token",
        "role": "keeper", "client": "page of the test", "declared_name": "A. Person", "source_kind": "operator", "reason": "a test"
    }));
    assert_eq!(store.history(None, Some(2), 10).unwrap().as_array().unwrap().len(), 1);
    // No statement changes the history, also not when the asset goes.
    for sql in ["UPDATE change_record SET reason = 'another'", "DELETE FROM change_record"] {
        assert!(store.connection().execute(sql, []).is_err_and(|error| error.to_string().contains("history is never")), "{sql}");
    }
    store.connection().execute("DELETE FROM asset", []).unwrap();
    assert_eq!(store.history(Some(TAKE), None, 10).unwrap(), history);
    // The names in it are for nobody's document.
    assert!(!store.counts().unwrap().to_string().contains("Person"));
}

#[test]
fn a_role_has_its_own_tiers_and_no_more() {
    let folder = Folder::new("tiers-roles");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let (technician, manager) = (with_role("technician"), with_role("rights-manager"));
    store.add(TAKE, "events", &marker(1, Some("10:00:00:00")), &technician).unwrap();
    check_refused(store.add(TAKE, "rights", &json!({"rights_id": RIGHTS}), &technician), Tier::Rights);
    store.add(TAKE, "rights", &json!({"rights_id": RIGHTS}), &manager).unwrap();
    check_refused(store.add(TAKE, "events", &marker(2, Some("10:00:00:00")), &manager), Tier::Technical);
    // A published event is technical, and the rights that it names are rights: it takes both.
    for (edit, tier) in [(&technician, Tier::Rights), (&manager, Tier::Technical)] {
        check_refused(store.add(TAKE, "publication_history", &plan(&[RIGHTS]), edit), tier);
    }
    store.add(TAKE, "publication_history", &plan(&[RIGHTS]), &privileged("operator")).unwrap();
}

#[test]
fn only_this_computer_with_the_token_has_more_than_the_descriptive_tier_until_the_owner_says_otherwise() {
    let roles = Roles::delivered();
    for caller in crate::CALLERS {
        let privilege = roles.privilege(caller, None, "a reason");
        assert_eq!(privilege.is_ok(), caller == "this-computer-with-token", "{caller}: {privilege:?}");
    }
    assert!(roles.privilege("somebody", None, "a reason").is_err());
    for reason in ["", " \n", &"a".repeat(2001)] {
        assert!(roles.privilege("this-computer-with-token", None, reason).is_err_and(|error| error.to_string().contains("the reason of a privileged action")));
    }
    let with = |change: fn(&mut Value)| {
        let mut roles = json!(Roles::delivered());
        change(&mut roles);
        Roles::parse(&roles.to_string()).unwrap_err().to_string()
    };
    assert!(with(|roles| roles["callers"]["inside"] = json!("keeper")).contains("inside has the descriptive tier only"));
    assert!(with(|roles| roles["callers"]["A. Person"] = json!("keeper")).contains("a caller is one of"));
    assert!(with(|roles| roles["callers"]["this-computer"] = json!("king")).contains("king, which is not there"));
    assert!(with(|roles| drop(roles["callers"].as_object_mut().unwrap().remove("inside"))).contains("inside has no role"));
    assert!(with(|roles| roles["roles"]["editor"] = json!(["everything"])).contains("everything"));
}

/// Issue #185: rights stay in the database, whatever a profile says.
#[test]
fn no_field_about_rights_goes_into_a_file() {
    let folder = Folder::new("tiers-write-back");
    let store = folder.store();
    let export = folder.0.join("export.wav");
    write_wave(&export, EXPORT, Some("export"), AUDIO, &[]);
    store.register_file(&export).unwrap();
    let every: Vec<String> = DATA_TYPES.iter().map(|data_type| data_type.name.to_string()).collect();
    assert!(store.set_profile("all", &every).is_err_and(|error| error.to_string().contains("goes into no file")));
    store.set_profile("all", &["planning".into(), "publication_history".into()]).unwrap();
    store.set_file_profile(export.to_str().unwrap(), Some("all")).unwrap();
    store.add(EXPORT, "rights", &json!({"rights_id": RIGHTS, "may_leave": true}), &privileged("operator")).unwrap();
    store.add(EXPORT, "planning", &plan(&[RIGHTS]), &privileged("operator")).unwrap();
    store.add(EXPORT, "publication_history", &plan(&[RIGHTS]), &privileged("operator")).unwrap();
    // As a database would be that somebody changed by hand.
    store.connection().execute("UPDATE export_profile SET data_types = ?1", [json!(every).to_string()]).unwrap();
    assert_eq!(store.run_write_back().unwrap().unwrap().state, "done");
    let bytes = std::fs::read(&export).unwrap();
    let has = |words: &str| bytes.windows(words.len()).any(|window| window == words.as_bytes());
    assert!(has("urn:example:plan:1") && has("publicationHistory") && !has(RIGHTS) && !has("ebucore:rights"));
    assert_eq!(values_of(&store.asset(EXPORT).unwrap(), "planning"), [plan(&[RIGHTS])], "the catalogue still has it");
}

/// The one function where a hold refuses (#153): everything that writes asks it.
#[test]
fn a_held_asset_is_not_written_to_by_any_way_in() {
    let folder = Folder::new("tiers-hold");
    let store = folder.store();
    let export = folder.0.join("export.wav");
    write_wave(&export, EXPORT, Some("export"), AUDIO, &[]);
    store.register_file(&export).unwrap();
    store.set_profile("all", &["titles".into()]).unwrap();
    store.set_file_profile(export.to_str().unwrap(), Some("all")).unwrap();
    let before = store.add(EXPORT, "titles", &main_title("en", "Kept"), &operator()).unwrap();
    let document = store.ebucore(EXPORT).unwrap().replace("Kept", "New");
    let bytes = std::fs::read(&export).unwrap();
    // The hold is on the recording that it was made from.
    store.register_asset(TAKE).unwrap();
    let hold = store.place_hold(TAKE, &declared("a claim")).unwrap();
    let entry = entry_of(&before, "titles");
    let is_held = |result: crate::Result<Value>| assert!(matches!(&result, Err(Error::Refused(reason)) if reason.contains(&hold)), "{result:?}");
    is_held(store.add(EXPORT, "titles", &main_title("fr", "Autre"), &operator()));
    is_held(store.add(EXPORT, "rights", &json!({"rights_id": RIGHTS}), &privileged("operator")));
    is_held(store.change(EXPORT, entry, &main_title("fr", "Autre"), &operator()));
    is_held(store.remove(EXPORT, entry, &operator()));
    is_held(store.archive(EXPORT));
    is_held(store.set_inheritance(EXPORT, "titles", Some("main"), true, &operator()));
    let (imported, _) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    assert!(imported.added == 0 && imported.not_read.iter().any(|reason| reason.contains(&hold)), "{imported:?}");
    let outcome = store.run_write_back().unwrap().unwrap();
    assert!(outcome.state == "refused" && outcome.message.unwrap().contains(&hold));
    assert_eq!(std::fs::read(&export).unwrap(), bytes);
    let after = store.asset(EXPORT).unwrap();
    assert_eq!((&after["entries"], &after["revision"]), (&before["entries"], &before["revision"]));
    // What was edited just before the hold goes into the file as soon as it is lifted.
    store.lift_hold(&hold, &declared("settled"), |_| Ok(())).unwrap();
    assert_eq!(store.run_write_back().unwrap().unwrap().state, "done");
    assert_ne!(std::fs::read(&export).unwrap(), bytes);
    store.change(EXPORT, entry, &main_title("fr", "Autre"), &operator()).unwrap();
}

/// The states go on under a hold, and a hold can be lifted: only by their own actions, also for who may do everything else.
#[test]
fn a_privileged_action_writes_no_hold_and_no_state() {
    let folder = Folder::new("tiers-hold-privileged");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let hold = store.place_hold(TAKE, &declared("a claim")).unwrap();
    for (data_type, value) in [("holds", json!({"hold": hold, "event": "lifted", "why": "x"})), ("lifecycle", json!({"number": 1, "state": "archived", "why": "x"}))] {
        let result = store.add(TAKE, data_type, &value, &privileged("operator"));
        assert!(matches!(&result, Err(Error::Refused(reason)) if reason.contains("only its own actions")), "{result:?}");
    }
    assert!(store.covering(TAKE).unwrap().is_held());
    store.set_state(TAKE, crate::types::lifecycle::State::Approved, &declared("for the show")).unwrap();
    store.lift_hold(&hold, &declared("settled"), |_| Ok(())).unwrap();
}

/// A new export of a held recording is held from its first moment, and the catalogue still gets to know what it is.
#[test]
fn a_new_export_of_a_held_recording_is_registered_with_its_facts() {
    let folder = Folder::new("tiers-hold-new");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.place_hold(TAKE, &declared("a claim")).unwrap();
    let export = folder.0.join("export.wav");
    write_wave(&export, EXPORT, Some("export"), AUDIO, &[]);
    let asset = store.register_file(&export).unwrap();
    assert_eq!(asset["not_kept"], Value::Null, "{asset}");
    assert_eq!((values_of(&asset, "formats").len(), values_of(&asset, "relations").len()), (1, 1));
    assert!(store.covering(EXPORT).unwrap().is_held());
    assert_eq!(store.register_file(&export).unwrap()["revision"], asset["revision"]);
}
