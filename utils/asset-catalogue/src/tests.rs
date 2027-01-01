// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the catalogue as a whole. Each data type has its own tests beside its file in types/. Here are also the
//! helpers of all of them: a folder that goes away, and WAVE files as SPROCKETS writes them.

pub(crate) mod archived_bytes;
mod database;
pub(crate) mod every_field;
pub(crate) mod every_type;
pub(crate) mod exchange;
pub(crate) mod files;
mod propagation;
mod tiers;
mod two_editors;

use crate::{Edit, Search, Store};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// A capture, and an export that was made from it.
pub(crate) const TAKE: &str = "019b7212-0000-7000-8000-000000000001";
pub(crate) const EXPORT: &str = "019b7212-0000-7000-8000-000000000002";

/// A folder that goes away at the end of its test.
pub(crate) struct Folder(pub PathBuf);

impl Folder {
    pub(crate) fn new(name: &str) -> Folder {
        let folder = std::env::temp_dir().join(format!("wbs-asset-catalogue-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Folder(folder.canonicalize().unwrap())
    }

    pub(crate) fn database(&self) -> PathBuf {
        self.0.join("catalogue.sqlite")
    }

    pub(crate) fn store(&self) -> Store {
        Store::open(&self.database()).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Writes a finished WAVE file with the chunks of SPROCKETS. `make`: what made it from the capture `TAKE`. `more`: chunks
/// after the audio.
pub(crate) fn write_wave(path: &Path, uuid: &str, make: Option<&str>, audio: &[u8], more: &[(&[u8; 4], &[u8])]) {
    write_wave_of(path, uuid, make.map(|make| (TAKE, json!({"make": make, "gain_db": -6.0}))), 48_000, audio, more);
}

/// Does the work of `write_wave` for a file at any sample rate. `made`: the source and the recipe.
pub(crate) fn write_wave_of(path: &Path, uuid: &str, made: Option<(&str, Value)>, rate: u32, audio: &[u8], more: &[(&[u8; 4], &[u8])]) {
    let history = made.as_ref().map_or(String::new(), |(source, _)| format!("<HISTORY><PARENT_UID>{source}</PARENT_UID><PARENT_FILENAME>a &amp; b.wav</PARENT_FILENAME></HISTORY>"));
    let recipe = made.as_ref().map_or(String::new(), |(_, recipe)| format!("<RECIPE>{recipe}</RECIPE>"));
    let ixml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><BWFXML><FILE_UID>{uuid}</FILE_UID>{history}<WARD_BECK>{recipe}<AUDIO_SHA256>{}</AUDIO_SHA256></WARD_BECK></BWFXML>", sha256(audio));
    let bext = [7u8; 604];
    let format = [&[1, 0, 1, 0][..], &rate.to_le_bytes(), &(rate * 3).to_le_bytes(), &[3, 0, 24, 0]].concat();
    let mut body = b"WAVE".to_vec();
    let first: [(&[u8; 4], &[u8]); 4] = [(b"bext", &bext), (b"fmt ", &format), (b"iXML", ixml.as_bytes()), (b"data", audio)];
    for (name, content) in first.iter().chain(more) {
        body.extend_from_slice(*name);
        body.extend((content.len() as u32).to_le_bytes());
        body.extend_from_slice(content);
        body.extend(vec![0; content.len() % 2]);
    }
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((body.len() as u32).to_le_bytes());
    bytes.extend(body);
    std::fs::write(path, bytes).unwrap();
    // As SPROCKETS leaves a finished file (WardBeckSystems/WBSps.ca-Site-building-tools#138).
    let mut permissions = path.metadata().unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(path, permissions).unwrap();
}

/// Gives a main title in one language.
pub(crate) fn main_title(language: &str, text: &str) -> Value {
    json!({"kind": "main", "texts": [{"language": language, "text": text}]})
}

/// Gives a loudness, which is a value of the technical tier.
pub(crate) fn loudness(integrated: f64) -> Value {
    let reading = |value: f64, unit: &str| json!({"state": "measured", "value": value, "unit": unit});
    json!({"integrated_loudness": reading(integrated, "LUFS"), "loudness_range": reading(4.5, "LU"), "true_peak": reading(-3.0, "dBTP"), "maximum_momentary": reading(-20.5, "LUFS"), "maximum_short_term": reading(-21.0, "LUFS"), "standards": ["ITU-R BS.1770-4"]})
}

/// Gives the texts that the words find.
pub(crate) fn found(store: &Store, words: &str) -> Vec<String> {
    store.search(&Search { words: words.into(), ..Search::default() }).unwrap().into_iter().map(|found| found.text).collect()
}

/// Checks the document against the EBUCore schema when `EBUCORE_SCHEMA` names it (it needs python3 with lxml). The schema is not in this repository:
/// its licence (Creative Commons BY-NC-SA) does not go with the one here. README.md says how to get it.
pub(crate) fn check_schema(folder: &Folder, document: &str) {
    let Some(schema) = std::env::var_os("EBUCORE_SCHEMA") else { return };
    let path = folder.0.join("document.xml");
    std::fs::write(&path, document).unwrap();
    const CHECK: &str = "import sys; from lxml import etree; etree.XMLSchema(etree.parse(sys.argv[1])).assertValid(etree.parse(sys.argv[2]))";
    let output = std::process::Command::new("python3").args(["-I", "-c", CHECK]).arg(schema).arg(&path).output().unwrap();
    assert!(output.status.success(), "{}\n{document}", String::from_utf8_lossy(&output.stderr));
}

/// The edits of a person at a page.
pub(crate) fn operator() -> Edit {
    Edit::by_operator()
}

/// Gives the values of one data type of an asset, as the store gives it.
pub(crate) fn values_of(asset: &Value, data_type: &str) -> Vec<Value> {
    asset["entries"][data_type].as_array().unwrap().iter().map(|entry| entry["value"].clone()).collect()
}

/// Gives the edit of a person who asked for a privileged action, with the role that has every tier.
pub(crate) fn privileged(kind: &str) -> Edit {
    let privilege = crate::Roles::delivered().privilege("this-computer-with-token", Some("page of the test".into()), "a test").unwrap();
    Edit { source: crate::Source::of(kind), authority: crate::Authority::Privileged(privilege), revision: None }
}

/// Says who asks for a hold or another state, and why.
pub(crate) fn declared(why: &str) -> crate::Declaration {
    crate::Declaration { by: "A. Person".into(), why: why.into() }
}
