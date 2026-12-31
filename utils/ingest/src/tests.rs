// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The files and folders that the tests make.

mod formats;
mod hostile;
mod imports;
mod releases;
mod stops;

use crate::{Allowed, Control, Failure, Hooks, Outcome, Record, Source, Store};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// A folder with a `card` and a `store` in it. It goes away with this value.
struct Place(PathBuf);

impl Place {
    fn new() -> Place {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let folder = std::env::temp_dir().canonicalize().unwrap().join(format!("wbs-ingest-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(folder.join("card")).unwrap();
        std::fs::create_dir_all(folder.join("store")).unwrap();
        Place(folder)
    }

    fn card(&self) -> PathBuf { self.0.join("card") }
    fn store_folder(&self) -> PathBuf { self.0.join("store") }

    fn allowed(&self) -> Allowed {
        Allowed::new(vec![self.card()], vec![self.store_folder()]).unwrap()
    }

    fn store(&self) -> Store {
        Store::open(&self.allowed(), &self.store_folder(), 0).unwrap()
    }

    /// Puts a file on the card.
    fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.card().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn import(&self, store: &Store, path: &Path) -> Result<Outcome, Failure> {
        self.import_with(store, path, &Hooks::default())
    }

    fn import_with(&self, store: &Store, path: &Path, hooks: &Hooks) -> Result<Outcome, Failure> {
        store.import(&Source::open(&self.allowed(), path)?, hooks, &Control::default())
    }

    /// Imports a file that is not there yet.
    fn arrive(&self, store: &Store, path: &Path) -> (Record, PathBuf) {
        match self.import(store, path).unwrap() {
            Outcome::Arrived(record, path) => (*record, path),
            other => panic!("{other:?}"),
        }
    }

    /// Gives the names in the work folder, without the lock.
    fn left_over(&self) -> Vec<String> {
        let entries = std::fs::read_dir(self.store_folder().join(".wbs-import")).unwrap().flatten();
        entries.map(|entry| entry.file_name().to_string_lossy().into_owned()).filter(|name| name != "lock").collect()
    }

    /// Gives the names in the store, in order, without the work folder.
    fn stored(&self) -> Vec<String> {
        let entries = std::fs::read_dir(self.store_folder()).unwrap().flatten();
        let mut names: Vec<String> = entries.map(|entry| entry.file_name().to_string_lossy().into_owned()).filter(|name| name != ".wbs-import").collect();
        names.sort();
        names
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn chunk(name: &[u8; 4], content: &[u8]) -> Vec<u8> {
    let mut bytes = name.to_vec();
    bytes.extend((content.len() as u32).to_le_bytes());
    bytes.extend(content);
    bytes.extend(vec![0; content.len() % 2]);
    bytes
}

/// Makes a file of `chunks` with the right size in front.
fn riff(chunks: &[Vec<u8>]) -> Vec<u8> {
    let content = chunks.concat();
    [b"RIFF".as_slice(), &(content.len() as u32 + 4).to_le_bytes(), b"WAVE", &content].concat()
}

/// The format chunk of 24-bit audio at 48 kilohertz.
fn format(channels: u16) -> Vec<u8> {
    let frame = channels * 3;
    let content = [&1u16.to_le_bytes()[..], &channels.to_le_bytes(), &48_000u32.to_le_bytes(), &(48_000 * u32::from(frame)).to_le_bytes(), &frame.to_le_bytes(), &24u16.to_le_bytes()].concat();
    chunk(b"fmt ", &content)
}

/// Some audio that depends on `seed`.
fn audio(seed: u8, bytes: usize) -> Vec<u8> {
    (0..bytes).map(|place| (place as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}

fn bext(description: &str, version: u16) -> Vec<u8> {
    let mut content = vec![0; 602];
    let mut put = |at: usize, bytes: &[u8]| content[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, description.as_bytes());
    put(256, b"Foreign Recorder 8");
    put(288, b"CAABC1234567");
    put(320, b"2026-11-05");
    put(330, b"14:03:22");
    put(338, &2_430_000_000u64.to_le_bytes());
    put(346, &version.to_le_bytes());
    if version > 0 {
        put(348, &[6, 10, 43, 52]);
    }
    if version > 1 {
        for (at, value) in [(412, -2301i16), (414, 540), (416, -112), (418, 0x7FFF), (420, -1850)] {
            put(at, &value.to_le_bytes());
        }
    }
    content.extend(b"A=PCM,F=48000,W=24,M=mono,T=Foreign\r\n");
    chunk(b"bext", &content)
}

fn ixml(inside: &str) -> Vec<u8> {
    chunk(b"iXML", format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><BWFXML>{inside}</BWFXML>").as_bytes())
}

/// A plain good file.
fn plain(seed: u8) -> Vec<u8> {
    riff(&[format(1), chunk(b"data", &audio(seed, 300))])
}
