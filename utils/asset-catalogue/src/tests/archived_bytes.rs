// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The "done when" of WardBeckSystems/WBSps.ca-Site-building-tools#163: no way to edit the metadata of an archived recording changes a
//! byte of its file. Each test is one way. The whole file is compared, with its time and its permissions, for each form that
//! is archived: WAVE, WAVE above 4 gigabytes (RF64) and FLAC (Free Lossless Audio Codec).

use super::files::{every_type_for_a_file, flac_copy, state};
use super::*;
use crate::{Choice, Correction, SidecarImport};
use std::collections::BTreeMap;

const LONG: &str = "019b7212-0000-7000-8000-000000000051";
const SMALL: &str = "019b7212-0000-7000-8000-000000000052";
const ASSETS: [&str; 3] = [TAKE, LONG, SMALL];

/// The three recordings in a catalogue that writes sidecars, and exports as they were made.
struct Archive {
    folder: Folder,
    store: Store,
    paths: [PathBuf; 3],
}

impl Archive {
    fn new(name: &str) -> Archive {
        let folder = Folder::new(&format!("archived-{name}"));
        let paths = ["take.wav", "long.wav", "small.flac"].map(|name| folder.0.join(name));
        write_wave(&paths[0], TAKE, None, &[1, 2, 3], &[]);
        // A small file in the long form: the sizes are in the chunk ds64.
        let short = folder.0.join("short.wav");
        write_wave(&short, LONG, None, &[4, 5, 6], &[]);
        let bytes = std::fs::read(&short).unwrap();
        let sizes: Vec<u8> = [bytes.len() as u64 + 28, 3, 1].iter().flat_map(|size| size.to_le_bytes()).chain([0; 4]).collect();
        let long = [&b"RF64\xFF\xFF\xFF\xFFWAVEds64\x1C\0\0\0"[..], &sizes, &bytes[12..]].concat();
        std::fs::write(&paths[1], long).unwrap();
        std::fs::write(&paths[2], flac_copy(SMALL, TAKE)).unwrap();
        let store = folder.store();
        store.set_profile("archive", &every_type_for_a_file()).unwrap();
        store.set_sidecar_folder(&folder.0, Some("archive")).unwrap();
        paths.iter().for_each(|path| drop(store.register_file(path).unwrap()));
        ASSETS.iter().for_each(|asset| assert_eq!(store.asset(asset).unwrap()["role"], "archived"));
        Archive { folder, store, paths }
    }

    /// Does `edit`, lets both queues work, and compares every byte.
    fn unchanged_by(&self, edit: impl FnOnce(&Store)) {
        let before = self.paths.clone().map(|path| state(&path));
        edit(&self.store);
        work(&self.store);
        assert!(self.paths.clone().map(|path| state(&path)) == before, "a recording was changed");
        for path in &self.paths {
            // Seen again, the catalogue finds the same checksum in it.
            self.store.register_file(path).unwrap();
        }
    }

    fn sidecar(&self, place: usize) -> String {
        std::fs::read_to_string(crate::sidecar::sidecar_of(&self.paths[place])).unwrap()
    }
}

/// Lets both queues work until nothing is due.
fn work(store: &Store) {
    while store.run_write_back().unwrap().is_some() {}
    while let Some(outcome) = store.run_sidecar().unwrap() {
        assert_eq!(outcome.state, "done", "{outcome:?}");
    }
}

fn entry_of(store: &Store, asset: &str) -> i64 {
    store.asset(asset).unwrap()["entries"]["titles"][0]["entry_id"].as_i64().unwrap()
}

#[test]
fn an_edit_in_the_catalogue() {
    let archive = Archive::new("edit");
    archive.unchanged_by(|store| {
        for asset in ASSETS {
            store.add(asset, "titles", &main_title("en", "First"), &operator()).unwrap();
            store.change(asset, entry_of(store, asset), &main_title("en", "Second"), &operator()).unwrap();
            store.add(asset, "loudness", &loudness(-23.0), &privileged("operator")).unwrap();
        }
    });
    // It did arrive beside the files.
    (0..3).for_each(|place| assert!(archive.sidecar(place).contains(">Second<")));
    archive.unchanged_by(|store| ASSETS.iter().for_each(|asset| drop(store.remove(asset, entry_of(store, asset), &operator()).unwrap())));
    assert!(!archive.sidecar(0).contains(">Second<"));
}

#[test]
fn an_import_of_a_document() {
    let archive = Archive::new("import");
    let source = Folder::new("archived-import-source");
    let source = super::exchange::full_asset(&source).ebucore(TAKE).unwrap();
    archive.unchanged_by(|store| {
        for asset in ASSETS {
            assert!(store.import_ebucore(asset, &source, &privileged("import")).unwrap().0.added > 0);
        }
    });
    assert!(archive.sidecar(1).contains("Night"));
}

#[test]
fn a_correction_that_goes_down_the_lineage() {
    let archive = Archive::new("propagation");
    // The FLAC copy names the take as its source. The long one gets its relation here.
    archive.store.add(LONG, "relations", &json!({"relation": "isDerivedFrom", "target": {"asset": TAKE}}), &operator()).unwrap();
    archive.unchanged_by(|store| {
        store.add(TAKE, "titles", &main_title("en", "Corrected"), &operator()).unwrap();
        let correction = Correction { uuid: TAKE, data_type: "titles", with_delivered: true };
        let plan = store.preview(correction, 0, 10).unwrap();
        assert_eq!((&plan["count"], &plan["files"]), (&json!(2), &json!(0)));
        store.propagate(correction, plan["plan"].as_str().unwrap(), &operator()).unwrap();
    });
    (0..3).for_each(|place| assert!(archive.sidecar(place).contains(">Corrected<")));
}

#[test]
fn a_restore_of_a_lost_catalogue_from_the_sidecars() {
    let mut archive = Archive::new("restore");
    ASSETS.iter().for_each(|asset| drop(archive.store.add(asset, "titles", &main_title("en", "Kept"), &operator()).unwrap()));
    work(&archive.store);
    archive.store = Store::open(&archive.folder.0.join("new.sqlite")).unwrap();
    archive.store.set_profile("archive", &every_type_for_a_file()).unwrap();
    archive.store.set_sidecar_folder(&archive.folder.0, Some("archive")).unwrap();
    archive.unchanged_by(|store| {
        let filled = store.fill_from_sidecars(&archive.folder.0, 0, 10, &privileged("import")).unwrap();
        assert_eq!(filled["count"], 3);
        filled["recordings"].as_array().unwrap().iter().for_each(|one| assert_eq!((&one["left"], &one["reason"]), (&json!(0), &Value::Null), "{filled}"));
    });
    ASSETS.iter().for_each(|asset| assert_eq!(values_of(&archive.store.asset(asset).unwrap(), "titles"), [main_title("en", "Kept")]));
    // Everything in them is in the catalogue, so it goes on with them, and one that is replaced from its sidecar is no other case.
    archive.unchanged_by(|store| {
        let by_hand = archive.sidecar(0).replace(">Kept<", ">By hand<");
        std::fs::write(crate::sidecar::sidecar_of(&archive.paths[0]), by_hand).unwrap();
        let seen = store.compare_sidecar(&archive.paths[0]).unwrap();
        let import = SidecarImport { path: &archive.paths[0], sidecar_sha256: seen["sidecar_sha256"].as_str().unwrap(), choices: &BTreeMap::from([("titles".to_string(), Choice::Replace)]) };
        assert_eq!(store.import_sidecar(import, &operator()).unwrap()["removed"], 1);
    });
    assert!(archive.sidecar(0).contains(">By hand<"));
}

/// The database is put back as it was before some edits. The newer sidecars are kept until a person decides.
#[test]
fn a_restore_of_an_older_database() {
    let mut archive = Archive::new("backup");
    work(&archive.store);
    let backup = archive.folder.0.join("backup.sqlite");
    archive.store.connection().execute("VACUUM INTO ?1", [backup.to_str().unwrap()]).unwrap();
    archive.store.add(TAKE, "titles", &main_title("en", "After the backup"), &operator()).unwrap();
    work(&archive.store);
    let newer = archive.sidecar(0);
    archive.store = Store::open(&backup).unwrap();
    let before = archive.paths.clone().map(|path| state(&path));
    archive.store.add(TAKE, "subjects", &json!({"kind": "subject", "texts": [{"text": "snow"}]}), &operator()).unwrap();
    assert_eq!(archive.store.run_sidecar().unwrap().unwrap().state, "refused");
    assert!(archive.sidecar(0) == newer && archive.paths.clone().map(|path| state(&path)) == before);
    assert!(archive.store.compare_sidecar(&archive.paths[0]).unwrap()["differences"].to_string().contains("After the backup"));
}
