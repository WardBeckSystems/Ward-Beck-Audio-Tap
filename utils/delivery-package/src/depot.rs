// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The folder of the packages, and the way of one package into it.
//!
//! ```text
//!   <folder>/<title>/                              a finished package: the files, manifest.json, checksums.sha256
//!   <folder>/.wbs-delivery/<uuid>.unfinished/      a package at work. It has no manifest until its files passed
//!   <folder>/.wbs-delivery/lock                    held while a Tap has the folder open
//! ```
//!
//! The rename at the end is one step. So a stop at any moment leaves a finished package, or nothing with a name.

use crate::check::{CheckReport, Fault};
use crate::header::date_and_time;
use crate::manifest::{verify, DeliveredDocument, DeliveredFile, Manifest, CHECKSUMS_NAME, MANIFEST_NAME, METADATA_NAME, SCHEMA};
use crate::profile::{DeliveryProfile, DeliveryProfiles};
use crate::recordings::{Library, Recordings};
use crate::render::{whole_checksum, Order, PlannedFile};
use crate::request::DeliveryRequest;
use crate::{disk_failure, Failure};
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use uuid::Uuid;
use wbs_ingest::{free_bytes, rename_new, safe_name, settle_folder};

const WORK_FOLDER: &str = ".wbs-delivery";
const UNFINISHED_ENDING: &str = "unfinished";
/// The most names that are tried for one package.
const MOST_NAMES: usize = 1000;
const MADE_BY: &str = concat!("Ward-Beck Audio Tap, wbs-delivery-package ", env!("CARGO_PKG_VERSION"));

/// A finished package.
#[derive(Clone, Debug)]
pub struct Delivered {
    pub folder: PathBuf,
    pub manifest: Manifest,
}

/// A package in the folder, by its name.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct PackageName {
    pub package: String,
    pub uuid: Uuid,
    pub title: String,
    pub made_at: String,
    pub profile: String,
}

/// The folder of the packages. While it is open, no other Tap can open it.
pub struct Depot {
    folder: PathBuf,
    /// The bytes that a delivery leaves free on the disk.
    reserve_bytes: u64,
    _lock: File,
}

/// A package at work. What is not finished goes away with this value.
struct Unfinished {
    folder: PathBuf,
    is_placed: bool,
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if !self.is_placed {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }
}

/// Makes a file that is not there yet, and waits until the disk has it.
fn write_new(path: &Path, bytes: &[u8]) -> Result<(), Failure> {
    File::create_new(path).and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all())).map_err(disk_failure(path))
}

/// Makes the file at `path` read-only. A disk that has no permissions is not an error: the checksums stay.
fn make_read_only(path: &Path) {
    if let Ok(metadata) = path.metadata() {
        let mut permissions = metadata.permissions();
        permissions.set_readonly(true);
        let _ = std::fs::set_permissions(path, permissions);
    }
}

impl Unfinished {
    /// Renders and checks each file. All of them are checked, so that a person sees every fault at once.
    fn make_files(&self, files: &[PlannedFile], order: &Order, library: &Library, stop: &dyn Fn() -> bool) -> Result<Vec<DeliveredFile>, Failure> {
        let (mut made, mut faults) = (Vec::new(), Vec::new());
        for file in files {
            let (delivered, findings) = file.make(&self.folder, order, library, stop)?;
            faults.extend(findings.faults.into_iter().map(|reason| Fault { file: delivered.name.clone(), reason }));
            made.push(delivered);
        }
        library.check_unchanged().map_err(Failure::Failed)?;
        if faults.is_empty() { Ok(made) } else { Err(Failure::Checks(Box::new(CheckReport { faults, files: made }))) }
    }

    /// Writes the metadata document of `asset`.
    fn add_metadata(&self, asset: Uuid, profile: &DeliveryProfile, recordings: &dyn Recordings) -> Result<DeliveredDocument, Failure> {
        let refuse = |why: String| Failure::Refused(format!("the metadata of {asset}: {why}"));
        let document = recordings.document(asset, &profile.metadata.value).map_err(refuse)?;
        // The catalogue leaves them out already. This is the last place that can stop them.
        if ["<ebucore:rights", "<dc:rights", "<rights"].iter().any(|element| document.contains(element)) {
            return Err(refuse("it has rights, which never go into a package".into()));
        }
        let path = self.folder.join(METADATA_NAME);
        write_new(&path, document.as_bytes())?;
        let (bytes, file_sha256) = whole_checksum(&path).map_err(disk_failure(&path))?;
        Ok(DeliveredDocument { name: METADATA_NAME.into(), asset, bytes, file_sha256 })
    }

    /// Writes the manifest, reads the whole package again, and makes its files read-only.
    fn seal(&self, manifest: &Manifest) -> Result<(), Failure> {
        let (text, list) = manifest.write().map_err(Failure::Failed)?;
        write_new(&self.folder.join(CHECKSUMS_NAME), list.as_bytes())?;
        write_new(&self.folder.join(MANIFEST_NAME), text.as_bytes())?;
        settle_folder(&self.folder);
        let verification = verify(&self.folder).map_err(Failure::Failed)?;
        if !verification.is_whole {
            return Err(Failure::Failed(format!("the package does not read as it was written: {}", verification.problems.join("; "))));
        }
        for entry in std::fs::read_dir(&self.folder).map_err(disk_failure(&self.folder))?.flatten() {
            make_read_only(&entry.path());
        }
        Ok(())
    }

    /// Gives the package its name in `folder`: the title, or `<title> (2)` when that is taken.
    fn place(mut self, folder: &Path, title: &str) -> Result<PathBuf, Failure> {
        let name = safe_name(title);
        for number in 1..=MOST_NAMES {
            let path = folder.join(if number == 1 { name.clone() } else { format!("{name} ({number})") });
            // An empty folder would be replaced on a disk that knows no other rename.
            if path.symlink_metadata().is_ok() {
                continue;
            }
            match rename_new(&self.folder, &path) {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(disk_failure(&path)(error)),
                Ok(()) => {
                    self.is_placed = true;
                    settle_folder(folder);
                    return Ok(path);
                }
            }
        }
        Err(Failure::Failed(format!("{name}: {MOST_NAMES} packages have this name")))
    }
}

impl Depot {
    /// Opens the folder, which has to be there, and removes what a stop left.
    ///
    /// Why it is never made: the folder of a drive that is not connected would fill the disk of the system.
    pub fn open(folder: &Path, reserve_bytes: u64) -> Result<Depot, Failure> {
        if !folder.is_absolute() {
            return Err(Failure::Refused(format!("{}: the folder of the deliveries is a whole path", folder.display())));
        }
        let folder = folder.canonicalize().map_err(disk_failure(folder))?;
        let work = folder.join(WORK_FOLDER);
        match std::fs::create_dir(&work) {
            Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(disk_failure(&work)(error)),
            _ => {}
        }
        if !work.symlink_metadata().is_ok_and(|metadata| metadata.is_dir()) {
            return Err(Failure::Failed(format!("{}: not a folder", work.display())));
        }
        let lock_path = work.join("lock");
        let lock = File::options().create(true).truncate(false).write(true).open(&lock_path).map_err(disk_failure(&lock_path))?;
        lock.try_lock().map_err(|error| Failure::Failed(format!("{}: another Audio Tap has this folder open, or the disk has no locks ({error})", folder.display())))?;
        clear(&work);
        Ok(Depot { folder, reserve_bytes, _lock: lock })
    }

    /// Makes a package. `stop` is asked again and again; when it says true, the work ends and nothing stays.
    pub fn deliver(&self, request: &DeliveryRequest, profiles: &DeliveryProfiles, recordings: &dyn Recordings, stop: &dyn Fn() -> bool) -> Result<Delivered, Failure> {
        let profile = profiles.named(&request.profile).map_err(Failure::Refused)?;
        let order = Order { request, profile, target: profiles.target(profile).map_err(Failure::Refused)? };
        let library = Library::new(recordings, &request.clips).map_err(Failure::Refused)?;
        let (files, bytes) = order.plan(&library).map_err(Failure::Refused)?;
        if free_bytes(&self.folder).is_some_and(|free| free < bytes.saturating_add(self.reserve_bytes)) {
            return Err(Failure::Failed(format!("the disk is full: the package needs {bytes} bytes, with {} kept free", self.reserve_bytes)));
        }
        let uuid = Uuid::now_v7();
        let folder = self.folder.join(WORK_FOLDER).join(format!("{uuid}.{UNFINISHED_ENDING}"));
        std::fs::create_dir(&folder).map_err(disk_failure(&folder))?;
        let unfinished = Unfinished { folder, is_placed: false };
        // First, because it is quick to refuse.
        let metadata = request.metadata_of.map(|asset| unfinished.add_metadata(asset, profile, recordings)).transpose()?;
        let files = unfinished.make_files(&files, &order, &library, stop)?;
        let (date, time) = date_and_time(SystemTime::now());
        let manifest = Manifest { schema: SCHEMA.into(), uuid, title: request.title.trim().into(), made_at: format!("{date}T{time}Z"), made_by: MADE_BY.into(), profile: profile.clone(), accepted_warnings: request.accept_warnings, files, metadata };
        unfinished.seal(&manifest)?;
        if stop() {
            return Err(Failure::Stopped);
        }
        let folder = unfinished.place(&self.folder, &manifest.title)?;
        Ok(Delivered { folder, manifest })
    }

    /// Lists the finished packages, the newest first.
    pub fn packages(&self) -> Vec<PackageName> {
        let entries = std::fs::read_dir(&self.folder).into_iter().flatten().flatten();
        let mut packages: Vec<PackageName> = entries
            .filter(|entry| entry.file_name() != WORK_FOLDER && entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter_map(|entry| {
                let manifest = Manifest::read(&entry.path()).ok()?;
                Some(PackageName { package: entry.file_name().to_string_lossy().into_owned(), uuid: manifest.uuid, title: manifest.title, made_at: manifest.made_at, profile: manifest.profile.name })
            })
            .collect();
        packages.sort_by_key(|package| std::cmp::Reverse(package.uuid));
        packages
    }

    /// Gives the folder of the package `name`.
    pub fn package(&self, name: &str) -> Result<PathBuf, String> {
        let known = self.packages().into_iter().any(|package| package.package == name);
        if known { Ok(self.folder.join(name)) } else { Err(format!("{name}: no such package")) }
    }
}

/// Removes the packages that a stop left. Only folders with the names that this makes are touched.
fn clear(work: &Path) {
    for entry in std::fs::read_dir(work).into_iter().flatten().flatten() {
        let path = entry.path();
        let is_ours = path.extension().is_some_and(|ending| ending == UNFINISHED_ENDING) && path.file_stem().and_then(|stem| stem.to_str()).is_some_and(|stem| Uuid::parse_str(stem).is_ok());
        if is_ours && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}
