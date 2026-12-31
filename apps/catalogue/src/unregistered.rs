// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The media files on this computer that the catalogue does not know, and how a person registers one
//! (WardBeckSystems/WBSps.ca-Site-building-tools#141). What is not registered is not an asset, and may be lost.
//!
//! ```text
//! GET  /api/catalogue/unregistered[?limit=&offset=]
//!      {files: [{path, folder, bytes, uuid, in_catalogue}], count, complete, being_recorded, folders: [{folder, holds, is_there}],
//!      not_read}: `uuid` null: the file has no identity yet. `in_catalogue`: the asset is known, and only this place is new
//! POST /api/catalogue/unregistered {"path"} | {"uuid"}   the asset
//! ```
//!
//! - It looks in the folders of SPROCKETS, IMPORT and MOS (Media Object Server), and in the libraries of the carts, the loops, the
//!   paging, the audience, the LAFF BOX and the player. A link is not followed.
//! - Nothing is registered until somebody asks, and nothing is ever deleted, moved or changed.
//! - A file with no UUID (Universally Unique Identifier) gets one in a record beside it, `<name>.json`, in the form of the import. So
//!   its address works (WBSps.ca-Site-building-tools#149), and the file itself stays as it is.

use crate::affected::ask;
use crate::{address, file, number, store};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;
use wbs_asset_address::identity_of;
use wbs_asset_catalogue::{Error, FilePlace, Result};
use wbs_ingest::{Asset, IdentifierFrom, Origin, Record, State, Way, QUARANTINE_FOLDER, SCHEMA};

/// This route, as the guard of the Tap knows it.
const ROUTE: &str = "/api/catalogue/unregistered";
/// The endings of the names of WAVE files, and of the other media files.
const WAVE_ENDINGS: [&str; 5] = ["wav", "wave", "bwf", "rf64", "bw64"];
const OTHER_ENDINGS: [&str; 19] = ["flac", "aif", "aiff", "mp3", "m4a", "aac", "ogg", "opus", "mp4", "m4v", "mov", "mkv", "webm", "avi", "mpg", "mpeg", "ts", "mxf", "caf"];
/// The most files that are looked at, and the most folders inside each other.
const MOST_FILES: usize = 50_000;
const DEPTH: usize = 12;
/// The files of one answer when the question does not say it, and the most. Why: the headers of each one are read.
const FILES: u32 = 200;
const MOST_IN_ANSWER: u32 = 1000;
/// The longest record that is read.
const MOST_RECORD_BYTES: u64 = 64 << 20;
/// The libraries whose folder is a setting of the start: what it holds, the setting, and its place in the home folder. They are
/// those of docs/DEPLOYMENT.md. Why here again: a plugin does not depend on another one.
const LIBRARIES: [(&str, &str, &[&str]); 6] = [
    ("carts", "WBS_CARTS_DIR", &["Music", "Carts"]),
    ("loops", "WBS_LOOPS_DIR", &["Music", "Loops"]),
    ("paging messages", "WBS_PAGING_DIR", &["Music", "Paging"]),
    ("audience", "WBS_AUDIENCE_DIR", &["Music", "Audience"]),
    ("laughs", "WBS_LAFF_DIR", &["Music", "Laff Box"]),
    ("player", "WBS_AVPLAYER_DIR", &["Videos", "Playout"]),
];

/// The folders to look in, each with what it holds.
#[derive(Default)]
struct Folders {
    folders: Vec<(PathBuf, &'static str)>,
    /// The takes that SPROCKETS writes now.
    open: HashSet<PathBuf>,
    not_read: Vec<String>,
}

impl Folders {
    fn of_the_tap() -> Folders {
        let mut all = Folders::default();
        match ask("/api/sprockets", "") {
            Ok(answer) => {
                all.add(&answer["folders"], |folder| folder, "recordings");
                let takes = answer["files"].as_array().into_iter().flatten().filter(|take| take["open"] == json!(true));
                all.open = takes.filter_map(|take| Path::new(take["path"].as_str()?).canonicalize().ok()).collect();
            }
            Err(reason) => all.not_read.push(reason),
        }
        match ask("/api/import", "") {
            Ok(answer) => all.add(&answer["stores"], |store| &store["store"], "imports"),
            Err(reason) => all.not_read.push(reason),
        }
        all.folders.push((std::env::var_os("WBS_MOS_MEDIA").map_or_else(|| wbs_log::log_path().with_file_name("mos-media"), PathBuf::from), "newsroom media"));
        // The tests never look at the files of the user.
        let home = ["HOME", "USERPROFILE"].into_iter().find_map(std::env::var_os).map(PathBuf::from).filter(|_| !cfg!(test));
        for (holds, setting, place) in LIBRARIES {
            let named = std::env::var_os(setting).filter(|folder| !folder.is_empty()).map(PathBuf::from);
            let folder = named.or_else(|| Some(place.iter().fold(home.clone()?, |folder, part| folder.join(part))));
            all.folders.extend(folder.map(|folder| (folder, holds)));
        }
        all
    }

    fn add(&mut self, list: &Value, path_of: impl Fn(&Value) -> &Value, holds: &'static str) {
        self.folders.extend(list.as_array().into_iter().flatten().filter_map(|entry| Some((PathBuf::from(path_of(entry).as_str()?), holds))));
    }

    /// Gives every media file under the folders by its real path, with the folder it is in. False: there are more.
    fn files(&mut self) -> (BTreeMap<PathBuf, PathBuf>, bool) {
        let mut found = BTreeMap::new();
        for (folder, _) in &self.folders {
            let Ok(root) = folder.canonicalize() else { continue };
            let mut waiting = vec![(root, 0)];
            while let Some((inside, depth)) = waiting.pop() {
                let entries = match std::fs::read_dir(&inside) {
                    Ok(entries) => entries,
                    Err(error) => {
                        self.not_read.push(format!("{}: {error}", inside.display()));
                        continue;
                    }
                };
                for entry in entries.flatten() {
                    let (path, name) = (entry.path(), entry.file_name());
                    let Ok(kind) = entry.file_type() else { continue };
                    if name.to_string_lossy().starts_with('.') || kind.is_symlink() {
                        continue;
                    }
                    if kind.is_dir() && depth < DEPTH && name != QUARANTINE_FOLDER {
                        waiting.push((path, depth + 1));
                    } else if kind.is_file() && is_media(&path) {
                        if found.len() == MOST_FILES {
                            return (found, false);
                        }
                        found.entry(path).or_insert_with(|| folder.clone());
                    }
                }
            }
        }
        (found, true)
    }

    /// Gives the real path of a media file in one of the folders. Everything else is refused: a page must not reach the other
    /// files of the computer.
    fn real_path(&self, asked: &Path) -> Result<PathBuf> {
        let path = asked.canonicalize().map_err(|error| Error::NotFound(format!("{}: {error}", asked.display())))?;
        let refuse = |why: &str| Err(Error::Refused(format!("{}: {why}", asked.display())));
        if !self.folders.iter().filter_map(|(folder, _)| folder.canonicalize().ok()).any(|folder| path.starts_with(folder)) {
            return refuse("it is not in a media folder of the Tap");
        }
        if !path.is_file() || !is_media(&path) {
            return refuse("it is not a media file");
        }
        if self.open.contains(&path) {
            return refuse("it is being recorded now");
        }
        Ok(path)
    }
}

fn has_ending(path: &Path, endings: &[&str]) -> bool {
    path.extension().and_then(|ending| ending.to_str()).is_some_and(|ending| endings.contains(&ending.to_ascii_lowercase().as_str()))
}

fn is_media(path: &Path) -> bool {
    has_ending(path, &WAVE_ENDINGS) || has_ending(path, &OTHER_ENDINGS)
}

/// Answers GET /api/catalogue/unregistered.
pub fn read(query: &str) -> Result<Value> {
    let (limit, offset) = (number(query, "limit", FILES)?.min(MOST_IN_ANSWER) as usize, number(query, "offset", 0)? as usize);
    // A question does not make a database.
    let store = if file().exists() { Some(store()?) } else { None };
    let known = store.as_ref().map_or_else(|| Ok(HashSet::new()), |store| store.every_place())?;
    let mut folders = Folders::of_the_tap();
    let (mut files, complete) = folders.files();
    let all = files.len();
    files.retain(|path, _| !folders.open.contains(path));
    let being_recorded = all - files.len();
    files.retain(|path, _| !path.to_str().is_some_and(|path| known.contains(path)));
    let mut listed = Vec::new();
    for (path, folder) in files.iter().skip(offset).take(limit) {
        let uuid = identity_of(path).map(|identity| identity.address.uuid().to_string());
        let in_catalogue = match (&store, &uuid) {
            (Some(store), Some(uuid)) => store.has_asset(uuid)?,
            _ => false,
        };
        listed.push(json!({"path": path, "folder": folder, "bytes": path.metadata().ok().map(|metadata| metadata.len()), "uuid": uuid, "in_catalogue": in_catalogue}));
    }
    let looked_in: Vec<Value> = folders.folders.iter().map(|(folder, holds)| json!({"folder": folder, "holds": holds, "is_there": folder.is_dir()})).collect();
    Ok(json!({"files": listed, "count": files.len(), "complete": complete, "being_recorded": being_recorded, "folders": looked_in, "not_read": folders.not_read}))
}

/// The body of a POST.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    path: Option<PathBuf>,
    uuid: Option<String>,
}

/// Does POST /api/catalogue/unregistered.
pub fn register(fields: Map<String, Value>) -> Result<Value> {
    let request: Request = serde_json::from_value(Value::Object(fields)).map_err(|error| Error::Refused(error.to_string()))?;
    let asked = match (request.path, request.uuid) {
        (Some(path), None) => path,
        (None, Some(uuid)) => {
            let found = address::resolve(&uuid, store().map(Some))?;
            let path = found["files"][0]["path"].as_str().map(PathBuf::from);
            path.ok_or_else(|| Error::NotFound(format!("{uuid}: {}", found["reason"].as_str().unwrap_or("no file has this UUID"))))?
        }
        _ => return Err(Error::Refused("a file is registered by its path or by its uuid".into())),
    };
    let path = Folders::of_the_tap().real_path(&asked)?;
    let asset = register_file(&path)?;
    wbs_log::information("catalogue", &format!("registered {}", asset["uuid"].as_str().unwrap_or_default()));
    Ok(asset)
}

/// Registers the file at the real path `path`.
fn register_file(path: &Path) -> Result<Value> {
    let place = path.to_str().ok_or_else(|| Error::Refused(format!("{}: the name is not Unicode text", path.display())))?;
    let identity = identity_of(path);
    if identity.as_ref().is_some_and(|identity| identity.is_quarantined) {
        return Err(Error::Refused(format!("{place}: it is in the quarantine of IMPORT")));
    }
    // The record counts when the file is the one that it was made for: identity_of has looked at that.
    let record = read_record(path).filter(|record| record.asset.uuid_from == IdentifierFrom::Import && identity.as_ref().is_some_and(|identity| identity.address.uuid() == record.asset.uuid.to_string()));
    let record = match (identity, record) {
        (_, Some(record)) => record,
        // The file has its UUID inside.
        (Some(_), None) => return crate::trail::register_file(ROUTE, &*store()?, path),
        (None, None) => make_record(path)?,
    };
    let (mut asset, told) = store()?.register_place_told(&FilePlace { path: place, uuid: &record.asset.uuid.to_string(), audio_sha256: record.asset.audio_sha256.as_deref() })?;
    crate::trail::registered(ROUTE, &mut asset, &told, path);
    Ok(asset)
}

fn record_path(path: &Path) -> PathBuf {
    let mut text = path.as_os_str().to_owned();
    text.push(".json");
    text.into()
}

/// Reads the record beside a file. None: there is none, or it is something else, such as the sidecar of a take.
fn read_record(path: &Path) -> Option<Record> {
    let mut text = String::new();
    File::open(record_path(path)).ok()?.take(MOST_RECORD_BYTES).read_to_string(&mut text).ok()?;
    serde_json::from_str(&text).ok().filter(|record: &Record| record.schema == SCHEMA)
}

fn disk_error(path: &Path) -> impl Fn(std::io::Error) -> Error + '_ {
    move |error| Error::Storage(format!("{}: {error}", path.display()))
}

/// Gives the checksum of the whole file, and that of `audio`, which is the first byte and the number of bytes.
fn checksums(path: &Path, audio: Option<(u64, u64)>) -> Result<(String, Option<String>)> {
    let fail = disk_error(path);
    let (mut file, mut bytes, mut position) = (File::open(path).map_err(&fail)?, vec![0u8; 1 << 20], 0u64);
    let (mut whole, mut part) = (Sha256::new(), Sha256::new());
    let text = |checksum: Sha256| checksum.finalize().iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    loop {
        let count = file.read(&mut bytes).map_err(&fail)?;
        if count == 0 {
            return Ok((text(whole), audio.map(|_| text(part))));
        }
        whole.update(&bytes[..count]);
        if let Some((start, length)) = audio {
            let within = |place: u64| place.clamp(position, position + count as u64) - position;
            part.update(&bytes[within(start) as usize..within(start.saturating_add(length)) as usize]);
        }
        position += count as u64;
    }
}

/// The schema of the sidecar that SPROCKETS writes beside a take, at the name that the record would have.
const SPROCKETS_SIDECAR: &str = "wbs-sprockets-sidecar/";

/// Gives what a person can do when the name of the record is taken by the sidecar of a take of SPROCKETS: a take from before the
/// recorder gave each file a UUID. Why not here: the sidecar is not replaced, and the take is never written to.
fn advice_for(beside: &Path) -> &'static str {
    let mut text = String::new();
    let is_read = File::open(beside).and_then(|file| file.take(1 << 20).read_to_string(&mut text)).is_ok();
    let schema = serde_json::from_str::<Value>(&text).ok().filter(|_| is_read).and_then(|sidecar| sidecar["schema"].as_str().map(String::from));
    match schema {
        Some(schema) if schema.starts_with(SPROCKETS_SIDECAR) => ". It is the sidecar of an older take of SPROCKETS. The import (POST /api/import) copies the take into a store and gives the copy its UUID and its checksum in a record; the take stays as it is",
        _ => "",
    }
}

/// Gives a file with no UUID one, in a new record beside it. The file is only read. A record that is there is never replaced.
fn make_record(path: &Path) -> Result<Record> {
    let (fail, beside) = (disk_error(path), record_path(path));
    if beside.symlink_metadata().is_ok() {
        return Err(Error::Refused(format!("{}: there is a file of this name, and it is not the record of this sound{}", beside.display(), advice_for(&beside))));
    }
    let stamp = || path.metadata().map(|metadata| (metadata.len(), metadata.modified().ok())).map_err(&fail);
    let before = stamp()?;
    let headers = wbs_ingest::read_headers(&mut BufReader::new(File::open(path).map_err(&fail)?), before.0).map_err(&fail)?;
    let severe = headers.severe();
    if has_ending(path, &WAVE_ENDINGS) && !severe.is_empty() {
        return Err(Error::Refused(format!("{}: the file is damaged: {}", path.display(), severe.join("; "))));
    }
    let audio = headers.audio.as_ref().filter(|audio| audio.bytes > 0).map(|audio| (audio.start, audio.bytes));
    let (file_sha256, audio_sha256) = checksums(path, audio)?;
    if stamp()? != before {
        return Err(Error::Conflict(format!("{}: the file changed while it was read", path.display())));
    }
    let seconds = |time: Option<SystemTime>| time.and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map(|time| time.as_secs());
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let record = Record {
        schema: SCHEMA.into(),
        state: State::Imported,
        reasons: Vec::new(),
        warnings: Vec::new(),
        overrides: Vec::new(),
        file: name.clone(),
        asset: Asset { uuid: Uuid::now_v7(), uuid_from: IdentifierFrom::Import, uuid_refused: None, audio_sha256, file_sha256 },
        source: Origin { way: Way::Folder, name: name.clone(), path: Some(path.to_string_lossy().into_owned()), modified_unix_seconds: seconds(before.1) },
        imported_unix_seconds: seconds(Some(SystemTime::now())).unwrap_or_default(),
        not_read_only: Some("it was registered where it is, and the user owns it".into()),
        headers,
    };
    write_record(&beside, &name, &record)?;
    Ok(record)
}

/// Writes the record under another name first: a full disk must not leave half a record.
fn write_record(beside: &Path, name: &str, record: &Record) -> Result<()> {
    let waiting = beside.with_file_name(format!(".{name}.{}.new", record.asset.uuid));
    let write = || {
        let mut file = File::create_new(&waiting)?;
        file.write_all(&serde_json::to_vec_pretty(record)?)?;
        file.sync_all()?;
        wbs_ingest::rename_new(&waiting, beside)
    };
    write().map_err(|error| {
        let _ = std::fs::remove_file(&waiting);
        disk_error(beside)(error)
    })
}

#[cfg(test)]
pub(crate) mod tests;
