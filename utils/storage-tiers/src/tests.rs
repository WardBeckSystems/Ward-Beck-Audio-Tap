// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the moves, with files that the code of SPROCKETS wrote, in a folder that goes away.

mod faults;
mod interruptions;
mod moves;
mod old_copies;

use crate::{make_mark, shelf_of, Guard, Moved, Mover, Shelf, Step};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use wbs_asset_catalogue::{Error, MoveState, Purpose, Question, RecordingFacts, Speed, StorageTier, Store};

/// A take of SPROCKETS with 480 samples (utils/ingest has it for its own tests), and the UUID (Universally Unique Identifier) in it.
const REAL: &[u8] = include_bytes!("../../ingest/src/tests/sprockets-take.wav");
const REAL_ASSET: &str = "00000526-5fe8-7b40-b40a-7f6a0016d3ef";
pub(crate) const OTHER_ASSET: &str = "00000526-5fe8-7b40-b40a-7f6a0016d3f0";

pub(crate) fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Gives the bytes of the file of SPROCKETS with another UUID and other audio.
pub(crate) fn recording(asset: &str, audio: &[u8]) -> Vec<u8> {
    let start = REAL.windows(4).position(|name| name == b"data").unwrap();
    let mut text = REAL[..start].to_vec();
    for (old, new) in [(REAL_ASSET.to_string(), asset.to_string()), (sha256(&REAL[start + 8..]), sha256(audio))] {
        let place = text.windows(old.len()).position(|part| part == old.as_bytes()).unwrap();
        text[place..place + old.len()].copy_from_slice(new.as_bytes());
    }
    let length = (text.len() + audio.len()) as u32;
    text[4..8].copy_from_slice(&length.to_le_bytes());
    [&text[..], b"data", &(audio.len() as u32).to_le_bytes(), audio].concat()
}

/// Gives the same recording in the form for more than 4 gigabytes, RF64, as SPROCKETS writes it (long_wave.rs of the module).
pub(crate) fn long_form(recording: &[u8]) -> Vec<u8> {
    let data = recording.windows(4).position(|name| name == b"data").unwrap();
    let audio = (recording.len() - data - 8) as u64;
    let mut long = b"RF64\xff\xff\xff\xffWAVEds64\x1c\0\0\0".to_vec();
    for number in [recording.len() as u64 + 36 - 8, audio, audio / 3] {
        long.extend(number.to_le_bytes());
    }
    long.extend([0; 4]);
    long.extend(&recording[12..data]);
    long.extend(b"data\xff\xff\xff\xff");
    long.extend(&recording[data + 8..]);
    long
}

/// A folder with a catalogue, recordings and tiers. It goes away at the end of the test.
pub(crate) struct Bench {
    pub folder: PathBuf,
    is_owner: bool,
}

impl Drop for Bench {
    fn drop(&mut self) {
        if self.is_owner {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }
}

pub(crate) fn free(_: &Question) -> Result<(), String> {
    Ok(())
}

impl Bench {
    pub fn new() -> Bench {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let folder = std::env::temp_dir().join(format!("wbs-storage-tiers-{}-{}", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(folder.join("recordings")).unwrap();
        Bench { folder: folder.canonicalize().unwrap(), is_owner: true }
    }

    /// Opens what another process made.
    pub fn at(folder: &str) -> Bench {
        Bench { folder: folder.into(), is_owner: false }
    }

    pub fn store(&self) -> Store {
        Store::open(&self.folder.join("catalogue.sqlite")).unwrap()
    }

    pub fn tier(&self, name: &str, speed: Speed) -> StorageTier {
        let folder = self.folder.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let tier = StorageTier { identifier: make_mark(&folder).unwrap(), name: name.into(), speed, folder, always_there: false, most_full_percent: None };
        self.store().set_storage_tier(&tier).unwrap();
        tier
    }

    /// Writes a finished recording with its sidecars and its journal, and registers it.
    pub fn record(&self, name: &str, asset: &str, bytes: &[u8]) -> PathBuf {
        let path = self.folder.join("recordings").join(name);
        std::fs::write(&path, bytes).unwrap();
        let mut permissions = path.metadata().unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&path, permissions).unwrap();
        std::fs::write(path.with_file_name(format!("{name}.json")), format!("{{\"schema\": \"wbs-sprockets-sidecar/1\", \"file\": \"{name}\"}}")).unwrap();
        std::fs::write(path.with_file_name(format!("{name}.av.json")), "{\"picture\": null}").unwrap();
        self.write_journal(&path, &[asset], true);
        self.store().register_file(&path).unwrap();
        path
    }

    pub fn write_journal(&self, recording: &Path, assets: &[&str], has_end: bool) {
        let mut text = "{\"type\":\"header\"}\n{\"audio\":[],\"type\":\"keyframe\"}\n".to_string();
        assets.iter().for_each(|asset| text.push_str(&format!("{{\"file\":\"take.wav\",\"type\":\"audio\",\"uuid\":\"{asset}\"}}\n")));
        if has_end {
            text.push_str("{\"type\":\"end\"}\n");
        }
        std::fs::write(recording.with_extension("edl.jsonl"), text).unwrap();
    }

    /// Asks for a move and does it.
    pub fn go(&self, asset: &str, tier: &str, purpose: Purpose) -> Moved {
        self.store().queue_storage_move(asset, tier, purpose).unwrap();
        self.run().unwrap()
    }

    pub fn run(&self) -> Option<Moved> {
        self.run_with(&free, &shelf_of, &|_| {})
    }

    pub fn run_with(&self, guard: Guard, shelf_of: &dyn Fn(&StorageTier) -> Box<dyn Shelf>, watch: &dyn Fn(Step)) -> Option<Moved> {
        let store = self.store();
        self.mover(&store, guard, shelf_of, watch).run_next().unwrap()
    }

    pub fn mover<'mover>(&self, store: &'mover Store, guard: Guard<'mover>, shelf_of: &'mover dyn Fn(&StorageTier) -> Box<dyn Shelf>, watch: &'mover dyn Fn(Step)) -> Mover<'mover> {
        Mover { store, lock: self.folder.join("moves.lock"), guard, shelf_of, stop: &|| false, watch }
    }

    pub fn places(&self, asset: &str) -> Vec<PathBuf> {
        self.store().places(asset).unwrap().0
    }

    /// Checks that nothing of an unfinished move is in the tier.
    pub fn check_nothing_left(&self, tier: &StorageTier) {
        assert!(!tier.folder.join(".wbs-moving").exists());
    }
}

/// Gives the names of the files in a folder, in their order.
pub(crate) fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// The files that `Bench::record` makes for `take.wav`.
pub(crate) const FILES: [&str; 4] = ["take.edl.jsonl", "take.wav", "take.wav.av.json", "take.wav.json"];

/// Checks that the file at `path` is this recording, byte for byte, and that its audio has its checksum.
pub(crate) fn check_whole(path: &Path, bytes: &[u8]) {
    let found = std::fs::read(path).unwrap();
    assert!(found == bytes, "{}: other bytes", path.display());
    let facts = RecordingFacts::read(path).unwrap();
    let (start, length) = facts.audio.unwrap();
    assert_eq!(facts.audio_sha256.unwrap(), sha256(&found[start as usize..(start + length) as usize]));
}

pub(crate) fn failure(moved: &Moved, state: MoveState) -> &str {
    assert_eq!(moved.storage_move.state, state, "{moved:?}");
    moved.storage_move.message.as_deref().unwrap()
}

pub(crate) fn reason<Good>(result: Result<Good, Error>) -> String {
    result.err().unwrap().to_string()
}
