// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the tests share: a folder of their own, assets, and small Broadcast WAVE files as SPROCKETS writes them.

mod chain;
mod damage;
mod disk;
mod list;
mod scrub;

use crate::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use uuid::Uuid;

/// A folder that goes away with its test.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let folder = wbs_log::test_folder().expect("a test has a folder of its own").join(format!("{name}-{}", COUNT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&folder).unwrap();
        Folder(folder)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn asset(number: u128) -> Uuid {
    Uuid::from_u128(0x019b7212_0000_7000_8000_000000000000 + number)
}

fn entry(number: u128) -> Entry {
    Entry::new(Event::Made, asset(number), ActorKind::Program, "test")
}

/// Records `count` entries and gives the text of the first file.
fn filled(ledger: &Ledger, count: u128) -> String {
    for number in 1..=count {
        ledger.record(&entry(number)).unwrap();
    }
    std::fs::read_to_string(segment(ledger, 1)).unwrap()
}

fn segment(ledger: &Ledger, number: u32) -> PathBuf {
    ledger.chain.folder().join(format!("ledger-{number:06}.jsonl"))
}

fn kinds(verification: &Verification) -> Vec<ProblemKind> {
    verification.problems.iter().map(|problem| problem.kind).collect()
}

/// Gives a WAVE file with `audio`, 24 bits and one channel, and the identity in its iXML chunk.
fn wave_bytes(asset: Option<Uuid>, audio_sha256: Option<&str>, audio: &[u8]) -> Vec<u8> {
    let identity = asset.map(|asset| format!("<FILE_UID>{asset}</FILE_UID>")).unwrap_or_default();
    let checksum = audio_sha256.map(|checksum| format!("<WARD_BECK><AUDIO_SHA256>{checksum}</AUDIO_SHA256></WARD_BECK>")).unwrap_or_default();
    let mut xml = format!("<BWFXML>{identity}{checksum}</BWFXML>").into_bytes();
    xml.resize(xml.len().next_multiple_of(2), b' ');
    let mut bytes = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\x80\x32\x02\0\x03\0\x18\0iXML".to_vec();
    bytes.extend((xml.len() as u32).to_le_bytes());
    bytes.extend(xml);
    bytes.extend(b"data");
    bytes.extend((audio.len() as u32).to_le_bytes());
    bytes.extend(audio);
    let size = bytes.len() as u32 - 8;
    bytes[4..8].copy_from_slice(&size.to_le_bytes());
    bytes
}

/// Writes a finished recording and its sidecar. Gives the checksum of its audio.
fn record_take(path: &Path, asset: Uuid, audio: &[u8]) -> String {
    let checksum = line::hash_of(audio);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, wave_bytes(Some(asset), Some(&checksum), audio)).unwrap();
    write_sidecar(path, json!({"uuid": asset.to_string(), "audio_sha256": checksum}));
    checksum
}

fn sidecar_of(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.json", path.display()))
}

fn write_sidecar(path: &Path, asset: Value) {
    std::fs::write(sidecar_of(path), json!({"schema": "wbs-sprockets-sidecar/1", "asset": asset}).to_string()).unwrap();
}
