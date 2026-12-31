// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the tiers in the database. The moves themselves are tested in utils/storage-tiers.

use super::*;
use crate::tests::{write_wave, Folder, EXPORT, TAKE};

fn tier(name: &str, folder: &Path) -> StorageTier {
    StorageTier { identifier: Uuid::now_v7().to_string(), name: name.into(), speed: Speed::Cold, folder: folder.into(), always_there: true, most_full_percent: Some(90) }
}

fn refusal<Good>(result: Result<Good>) -> String {
    match result {
        Err(Error::Refused(reason) | Error::Conflict(reason)) => reason,
        Err(error) => panic!("{error:?}"),
        Ok(_) => panic!("it was taken"),
    }
}

#[test]
fn a_tier_is_data_and_none_is_there_at_first() {
    let folder = Folder::new("storage-tiers");
    let store = folder.store();
    assert_eq!((store.storage_tiers().unwrap(), store.storage_tier_rules().unwrap(), store.takes_old_away().unwrap()), (vec![], vec![], false));
    let mut cold = tier("cold", &folder.0.join("cold"));
    store.set_storage_tier(&cold).unwrap();
    store.set_storage_tier(&StorageTier { speed: Speed::Hot, most_full_percent: None, ..tier("a fast disk", &folder.0.join("hot")) }).unwrap();
    let names = || store.storage_tiers().unwrap().into_iter().map(|tier| tier.name).collect::<Vec<_>>();
    assert_eq!(names(), ["a fast disk", "cold"], "the fastest first");
    assert!(refusal(store.set_storage_tier(&tier("inside", &folder.0.join("cold/more")))).contains("one inside the other"));
    assert!(refusal(store.set_storage_tier(&tier("around", &folder.0))).contains("one inside the other"));
    assert!(refusal(store.set_storage_tier(&tier("cold", &folder.0.join("other")))).contains("has this name"));
    assert!(refusal(store.set_storage_tier(&tier("part", Path::new("part")))).contains("whole path"));
    assert!(refusal(store.set_storage_tier(&StorageTier { most_full_percent: Some(101), ..tier("full", &folder.0.join("full")) })).contains("1 to 100"));
    store.set_storage_tier_rule(State::Archived, Some("cold")).unwrap();
    assert!(matches!(store.set_storage_tier_rule(State::Archived, Some("none")), Err(Error::NotFound(_))));
    assert_eq!(store.storage_tier_rules().unwrap(), [(State::Archived, cold.clone())], "a refusal changes nothing");
    // With a file in it the folder stays, and the tier can be forgotten all the same.
    std::fs::create_dir(folder.0.join("cold")).unwrap();
    write_wave(&folder.0.join("cold/take.wav"), TAKE, None, b"audio!", &[]);
    store.register_file(&folder.0.join("cold/take.wav")).unwrap();
    cold.folder = folder.0.join("elsewhere");
    assert!(refusal(store.set_storage_tier(&cold)).contains("its folder stays"));
    store.queue_storage_move(TAKE, "a fast disk", Purpose::Recall).unwrap();
    assert!(refusal(store.remove_storage_tier("a fast disk")).contains("wait or run"));
    assert_eq!((store.remove_storage_tier("cold").unwrap(), store.storage_tier_rules().unwrap(), names()), (1, vec![], vec!["a fast disk".to_string()]));
}

#[test]
fn the_export_profile_goes_with_the_last_place() {
    let folder = Folder::new("tier-profile");
    let store = folder.store();
    let (old, new) = (folder.0.join("export.wav"), folder.0.join("cold/export.wav"));
    write_wave(&old, EXPORT, Some("export"), b"audio!", &[]);
    store.register_file(&old).unwrap();
    store.set_profile("for all", &["titles".into()]).unwrap();
    store.set_file_profile(old.to_str().unwrap(), Some("for all")).unwrap();
    store.set_storage_tier(&tier("cold", &folder.0.join("cold"))).unwrap();
    let identifier = store.queue_storage_move(EXPORT, "cold", Purpose::Request).unwrap().identifier;
    assert!(refusal(store.keep_storage_copy(&identifier, &new, &[])).contains("the move is queued"));
    store.begin_storage_copy(&identifier, &old).unwrap();
    store.keep_storage_copy(&identifier, &new, &[]).unwrap();
    let profiles = || {
        let asset = store.asset(EXPORT).unwrap();
        asset["files"].as_array().unwrap().iter().map(|file| (file["path"].as_str().unwrap().to_string(), file["profile"].as_str().map(String::from))).collect::<Vec<_>>()
    };
    let (old, new) = (old.to_str().unwrap().to_string(), new.to_str().unwrap().to_string());
    assert_eq!(profiles(), [(new.clone(), None), (old, Some("for all".into()))], "nothing is written into a tier while the old copy is there");
    store.begin_storage_removal(&identifier).unwrap();
    store.end_storage_removal(&identifier, "taken away").unwrap();
    assert_eq!(profiles(), [(new, Some("for all".into()))]);
}
