// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The queue of the imports, the open stores and the uploads.

use crate::job::{path_text, Job, Phase};
use crate::watch::{Watch, Watcher};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;
use uuid::Uuid;
use wbs_asset_checks::Checks;
use wbs_ingest::{waves_in, Allowed, Failure, Guard, Hooks, Outcome, Permission, Record, Source, Store, Upload};

/// The bytes that an import leaves free on the disk of the store. Why: a recording can go to the same disk.
const RESERVE_BYTES: u64 = 1 << 30;
/// The most jobs that wait, and the most that the status keeps.
const MOST_WAITING: usize = 32;
const MOST_JOBS: usize = 50;
/// The most uploads at one time, and how long one may be silent.
const MOST_UPLOADS: usize = 4;
const LONGEST_SILENCE: Duration = Duration::from_secs(600);
const LOOK_AT_UPLOADS: Duration = Duration::from_secs(60);
/// The most bytes of a file that one answer has: as many as one part of an upload.
const MOST_PART_BYTES: u64 = 4 << 20;
/// The most assets that a search gives.
const MOST_FOUND: usize = 200;

/// Asks the asset catalogue for the legal holds (WBSps.ca-Site-building-tools#153).
pub struct Holds;

impl Guard for Holds {
    fn may_move(&self, record: &Record, path: &Path) -> Result<(), String> {
        // The UUID (Universally Unique Identifier) that the file itself has can be another one: the file is then a copy of that asset.
        let own = record.headers.ixml.as_ref().and_then(|ixml| ixml.file_identifier.as_deref()).and_then(|text| Uuid::parse_str(text).ok()).map(|uuid| uuid.to_string());
        wbs_hold_gate::may_go(&wbs_hold_gate::File { uuid: Some(&record.asset.uuid.to_string()), source: own.as_deref(), path: Some(path) })
    }
}

/// What a job has to do.
enum Work {
    Files(Vec<PathBuf>),
    Folder(PathBuf),
    Upload(Box<Upload>),
    /// The name of a file in the quarantine, and who takes it out.
    Override(String, Permission),
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    work: VecDeque<(u64, Work)>,
    last_number: u64,
}

impl Queue {
    fn job(&mut self, number: u64) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|job| job.number == number)
    }

    /// Puts work in the queue and gives the number of its job.
    fn add(&mut self, store: PathBuf, work: Work) -> Result<u64, String> {
        if self.work.len() == MOST_WAITING {
            return Err(format!("{MOST_WAITING} imports are waiting already"));
        }
        self.last_number += 1;
        self.jobs.push_back(Job::new(self.last_number, store));
        self.work.push_back((self.last_number, work));
        // The oldest finished job goes.
        while self.jobs.len() > MOST_JOBS {
            let Some(place) = self.jobs.iter().position(|job| matches!(job.phase, Phase::Done | Phase::Stopped)) else { break };
            self.jobs.remove(place);
        }
        Ok(self.last_number)
    }
}

/// An upload that is not complete.
struct Incoming {
    upload: Upload,
    store: PathBuf,
}

/// All the state of the plugin.
pub(crate) struct Desk {
    /// An error: a folder in the settings that cannot be used.
    allowed: Result<Allowed, String>,
    hooks: Hooks,
    reserve_bytes: u64,
    queue: Mutex<Queue>,
    wake: Condvar,
    /// The open stores, by the path in the settings. A store stays open, so that no other Tap clears its work folder.
    stores: Mutex<HashMap<PathBuf, Arc<Store>>>,
    uploads: Mutex<HashMap<Uuid, Incoming>>,
    /// The watch folder. An error: its settings cannot be used. None: the owner set none.
    watch: Mutex<Result<Option<Watcher>, String>>,
}

fn lock<Value>(mutex: &Mutex<Value>) -> MutexGuard<'_, Value> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn text<'fields>(fields: &'fields Map<String, Value>, name: &str) -> Result<&'fields str, String> {
    fields.get(name).and_then(Value::as_str).filter(|text| !text.is_empty()).ok_or_else(|| format!("{name}: a text is needed"))
}

/// Does the work on one file. Why: a damaged file must not end the thread of the imports, and with it every import after it.
fn guarded(work: impl FnOnce() -> Result<Outcome, Failure>) -> Result<Outcome, Failure> {
    wbs_common::guard(work).unwrap_or_else(|| Err(Failure::Failed("the program failed on this file".into())))
}

impl Desk {
    pub fn new(allowed: Result<Allowed, String>, hooks: Hooks, reserve_bytes: u64) -> Desk {
        Desk { allowed, hooks, reserve_bytes, queue: Mutex::default(), wake: Condvar::new(), stores: Mutex::default(), uploads: Mutex::default(), watch: Mutex::new(Ok(None)) }
    }

    /// Gives the desk with a watch folder, whose memory is the file `memory_file`.
    pub fn with_watch(self, watch: Result<Option<Watch>, String>, memory_file: &Path) -> Desk {
        if let Err(reason) = &watch {
            wbs_log::warn("import", &format!("no folder is watched: {reason}"));
        }
        *lock(&self.watch) = watch.map(|watch| watch.map(|watch| Watcher::new(watch, memory_file)));
        self
    }

    /// Makes the desk of the running Tap, with the gate checks (WBSps.ca-Site-building-tools#145), the parts that are told of each
    /// new file (follow.rs: the catalogue and the proxies; trail.rs: the asset ledger) and the watch folder (watch.rs).
    pub fn from_environment() -> Desk {
        let folders = |name: &str| std::env::var_os(name).map(|list| std::env::split_paths(&list).filter(|folder| !folder.as_os_str().is_empty()).collect()).unwrap_or_default();
        let hooks = Hooks { guard: Some(Box::new(Holds)), gates: vec![Box::new(Checks::default())], followers: vec![Box::new(crate::follow::Tell), Box::new(crate::trail::Trail)] };
        let allowed = Allowed::new(folders("WBS_IMPORT_SOURCES"), folders("WBS_IMPORT_STORES"));
        let watch = allowed.as_ref().map_err(String::clone).and_then(Watch::from_environment);
        Desk::new(allowed, hooks, RESERVE_BYTES).with_watch(watch, &wbs_log::log_path().with_file_name("import-watch.json"))
    }

    fn allowed(&self) -> Result<&Allowed, String> {
        let allowed = self.allowed.as_ref().map_err(String::clone)?;
        if allowed.stores().is_empty() { Err("no store is set: start the Tap with WBS_IMPORT_STORES and WBS_IMPORT_SOURCES".into()) } else { Ok(allowed) }
    }

    /// Gives the open store at `asked`. It opens the store when that is not done yet.
    fn store(&self, asked: &Path) -> Result<Arc<Store>, Failure> {
        let allowed = self.allowed().map_err(Failure::Refused)?;
        let mut stores = lock(&self.stores);
        if let Some(store) = stores.get(asked) {
            return Ok(store.clone());
        }
        let store = Arc::new(Store::open(allowed, asked, self.reserve_bytes)?);
        stores.insert(asked.to_path_buf(), store.clone());
        Ok(store)
    }

    /// Opens every store that can be opened. Why: the search works after a restart, and what a stop left is cleared.
    pub fn open_stores(&self) {
        for folder in self.allowed.iter().flat_map(Allowed::stores) {
            if let Err(failure) = self.store(folder) {
                wbs_log::warn("import", &failure.to_string());
            }
        }
    }

    // ── The requests ────────────────────────────────────────────────────────────────────────────────────────────────

    /// Answers a POST. An error is a wrong request.
    pub fn post(&self, fields: &Map<String, Value>) -> Result<Value, String> {
        match text(fields, "action")? {
            "import" => self.ask_import(fields),
            "upload" => self.ask_upload(fields),
            "override" => self.ask_override(fields),
            "stop" => {
                let number = fields.get("job").filter(|job| !job.is_null()).map(|job| job.as_u64().ok_or("job: the number of a job")).transpose()?;
                self.stop(number)
            }
            other => Err(format!("{other}: the actions are import, upload, override and stop")),
        }
    }

    fn ask_import(&self, fields: &Map<String, Value>) -> Result<Value, String> {
        let allowed = self.allowed()?;
        let store = PathBuf::from(text(fields, "store")?);
        allowed.store(&store)?;
        let work = match fields.get("files") {
            None => Work::Folder(text(fields, "folder")?.into()),
            Some(files) => {
                let files: Option<Vec<PathBuf>> = files.as_array().and_then(|files| files.iter().map(|file| file.as_str().map(PathBuf::from)).collect());
                Work::Files(files.filter(|files| !files.is_empty()).ok_or("files: a list of paths")?)
            }
        };
        // A path that is not allowed is told at once. The worker checks each file again when it opens it.
        let asked: Vec<&PathBuf> = match &work {
            Work::Files(files) => files.iter().collect(),
            Work::Folder(folder) => vec![folder],
            Work::Upload(_) | Work::Override(..) => vec![],
        };
        for path in asked {
            allowed.source(path)?;
        }
        self.add(store, work)
    }

    /// Takes a file out of the quarantine. Why in the queue: the file is read again first, which can take minutes.
    fn ask_override(&self, fields: &Map<String, Value>) -> Result<Value, String> {
        let store = PathBuf::from(text(fields, "store")?);
        self.allowed()?.store(&store)?;
        let permission = Permission::new(text(fields, "by")?, text(fields, "why")?)?;
        self.add(store, Work::Override(text(fields, "file")?.into(), permission))
    }

    fn add(&self, store: PathBuf, work: Work) -> Result<Value, String> {
        let number = lock(&self.queue).add(store, work)?;
        self.wake.notify_all();
        Ok(json!({"job": number}))
    }

    /// Puts files in the queue, as the watch folder does. Gives the number of the job. The worker checks each path when it opens it.
    pub(crate) fn add_files(&self, store: &Path, files: Vec<PathBuf>) -> Result<u64, String> {
        self.allowed()?.store(store)?;
        let number = lock(&self.queue).add(store.to_path_buf(), Work::Files(files))?;
        self.wake.notify_all();
        Ok(number)
    }

    /// Gives what became of each file of a job that ended: by its source, the outcome and the error. None: the job waits or runs.
    /// A job that the status has forgotten ended long ago, and has no files any more.
    pub(crate) fn ended(&self, number: u64) -> Option<HashMap<String, (String, String)>> {
        let mut queue = lock(&self.queue);
        match queue.job(number) {
            Some(job) if matches!(job.phase, Phase::Waiting | Phase::Running) => None,
            Some(job) => Some(job.outcomes()),
            None => Some(HashMap::new()),
        }
    }

    /// Looks into the watch folder now. The thread of the watch calls it every few seconds.
    pub fn look_at_watch(&self, now: std::time::Instant) {
        let Ok(allowed) = self.allowed() else { return };
        if let Ok(Some(watcher)) = lock(&self.watch).as_mut() {
            watcher.look(self, allowed, now);
        }
    }

    /// Tells whether a folder is watched.
    pub fn has_watch(&self) -> bool {
        matches!(*lock(&self.watch), Ok(Some(_)))
    }

    fn ask_upload(&self, fields: &Map<String, Value>) -> Result<Value, String> {
        let folder = PathBuf::from(text(fields, "store")?);
        let bytes = fields.get("bytes").and_then(Value::as_u64).ok_or("bytes: the size of the file")?;
        let checksum = fields.get("sha256").and_then(Value::as_str).map(String::from);
        let name = text(fields, "name")?;
        let store = self.store(&folder).map_err(|failure| failure.to_string())?;
        let mut uploads = lock(&self.uploads);
        uploads.retain(|_, incoming| !incoming.upload.is_silent_for(LONGEST_SILENCE));
        if uploads.len() == MOST_UPLOADS {
            return Err(format!("{MOST_UPLOADS} uploads are open already"));
        }
        let upload = store.begin_upload(name, bytes, checksum).map_err(|failure| failure.to_string())?;
        let identifier = Uuid::now_v7();
        uploads.insert(identifier, Incoming { upload, store: folder });
        // The worker looks at the uploads from now on.
        self.wake.notify_all();
        Ok(json!({"upload": identifier, "parts": format!("/api/ingest/import/{identifier}/<offset>")}))
    }

    /// Takes one part of an upload. The last one puts the upload in the queue.
    pub fn add_part(&self, identifier: &Uuid, offset: u64, part: &[u8]) -> Result<Value, String> {
        let mut uploads = lock(&self.uploads);
        let incoming = uploads.get_mut(identifier).ok_or("no such upload: it may have been silent for too long")?;
        let received = match incoming.upload.add(offset, part) {
            Ok(received) => received,
            Err(failure) => {
                if matches!(failure, Failure::Failed(_)) {
                    uploads.remove(identifier);
                }
                return Err(failure.to_string());
            }
        };
        if !incoming.upload.is_complete() {
            return Ok(json!({"received": received}));
        }
        let complete = uploads.remove(identifier).ok_or("no such upload")?;
        drop(uploads);
        let mut answer = self.add(complete.store, Work::Upload(Box::new(complete.upload)))?;
        answer["received"] = json!(received);
        Ok(answer)
    }

    /// Stops one job, or every job and every upload.
    fn stop(&self, number: Option<u64>) -> Result<Value, String> {
        if number.is_none() {
            lock(&self.uploads).clear();
        }
        let mut queue = lock(&self.queue);
        let mut stopped = Vec::new();
        for job in queue.jobs.iter_mut().filter(|job| number.is_none_or(|number| number == job.number) && matches!(job.phase, Phase::Waiting | Phase::Running)) {
            job.control.stop.store(true, Ordering::Relaxed);
            // A running job says so itself, when its copy is gone.
            if job.phase == Phase::Waiting {
                job.phase = Phase::Stopped;
            }
            stopped.push(job.number);
        }
        queue.work.retain(|(number, _)| !stopped.contains(number));
        Ok(json!({"stopped": stopped}))
    }

    pub fn status(&self) -> Value {
        let (sources, stores, trouble) = match &self.allowed {
            Ok(allowed) => (allowed.sources(), allowed.stores(), self.allowed().err()),
            Err(why) => (&[][..], &[][..], Some(why.clone())),
        };
        let open = lock(&self.stores).clone();
        let stores: Vec<Value> = stores.iter().map(|folder| json!({"store": path_text(folder), "open": open.contains_key(folder), "assets": open.get(folder).map(|store| store.count())})).collect();
        let uploads = lock(&self.uploads).len();
        let jobs: Vec<Value> = lock(&self.queue).jobs.iter().rev().map(Job::json).collect();
        let watch = match &*lock(&self.watch) {
            Ok(watcher) => json!(watcher.as_ref().map(Watcher::status)),
            Err(reason) => json!({"error": reason}),
        };
        json!({"error": trouble, "sources": sources.iter().map(|folder| path_text(folder)).collect::<Vec<_>>(), "stores": stores, "uploads": uploads, "watch": watch, "jobs": jobs})
    }

    /// Finds assets in the open stores.
    pub fn find(&self, words: &str) -> Value {
        let open = lock(&self.stores).clone();
        let mut found = Vec::new();
        for (folder, store) in &open {
            for asset in store.search(words, MOST_FOUND - found.len()) {
                let mut asset = json!(asset);
                asset["store"] = json!(path_text(folder));
                found.push(asset);
            }
        }
        json!({"found": found})
    }

    /// Gives every file in the quarantine, and the stores that are not open, whose quarantine is not known.
    pub fn quarantine(&self) -> Value {
        let open = lock(&self.stores).clone();
        let files = open.values().flat_map(|store| store.quarantined()).map(|(file, reasons)| json!({"uuid": file.uuid, "path": path_text(&file.path), "source_name": file.source_name, "reasons": reasons}));
        let closed = self.allowed.iter().flat_map(Allowed::stores).filter(|folder| !open.contains_key(*folder)).map(|folder| path_text(folder));
        let mut answer = json!({"quarantine": files.collect::<Vec<_>>(), "closed": closed.collect::<Vec<_>>()});
        if let Err(reason) = &self.allowed {
            answer["closed"] = json!([reason]);
        }
        answer
    }

    pub fn record(&self, identifier: &Uuid) -> Option<Record> {
        let open = lock(&self.stores).clone();
        open.values().find_map(|store| store.record(identifier))
    }

    /// Gives the part of the file of an asset that starts at byte `from`. None: there is no such asset, or it is in the quarantine.
    pub fn part_of_file(&self, identifier: &Uuid, from: u64) -> Result<Option<Vec<u8>>, String> {
        let open = lock(&self.stores).clone();
        for store in open.values() {
            if let Some(part) = store.read_part(identifier, from, MOST_PART_BYTES).map_err(|failure| failure.to_string())? {
                return Ok(Some(part));
            }
        }
        Ok(None)
    }

    // ── The worker ──────────────────────────────────────────────────────────────────────────────────────────────────

    /// The thread of the imports. It never ends.
    pub fn work(&self) -> ! {
        wbs_ingest::lower_this_thread();
        self.open_stores();
        loop {
            if !self.run_next() {
                self.wait();
            }
        }
    }

    /// Waits for work. While an upload is open, it looks now and then whether the sender is still there.
    fn wait(&self) {
        let silent = {
            let mut uploads = lock(&self.uploads);
            uploads.retain(|_, incoming| !incoming.upload.is_silent_for(LONGEST_SILENCE));
            uploads.is_empty()
        };
        let queue = lock(&self.queue);
        if queue.work.is_empty() {
            // Without uploads nothing can grow old. The long wait only guards against an upload that came just now.
            let _ = self.wake.wait_timeout(queue, if silent { LOOK_AT_UPLOADS * 10 } else { LOOK_AT_UPLOADS });
        }
    }

    /// Does the next job. Gives false when there is none.
    pub fn run_next(&self) -> bool {
        let Some((number, store, work)) = self.take_next() else { return false };
        let store = self.store(&store);
        match work {
            Work::Files(files) => self.run_files(number, store, files),
            Work::Folder(folder) => match self.allowed().map_err(Failure::Refused).and_then(|allowed| waves_in(allowed, &folder)) {
                Ok(files) => self.run_files(number, store, files),
                Err(failure) => self.note(number, &path_text(&folder), &Err(failure)),
            },
            Work::Upload(upload) => {
                self.change(number, |job| job.files = Some(1));
                let control = self.control(number);
                let outcome = guarded(|| store?.import_upload(*upload, &self.hooks, &control));
                self.note(number, "upload", &outcome);
            }
            Work::Override(file, permission) => {
                self.change(number, |job| job.files = Some(1));
                let outcome = guarded(|| store?.release(&file, &permission, &self.hooks, &self.control(number)));
                self.note(number, &file, &outcome);
            }
        }
        self.change(number, |job| {
            job.current = None;
            job.phase = if job.is_stopped() { Phase::Stopped } else { Phase::Done };
            wbs_log::information("import", &format!("job {} into {}: {:?} {:?}", job.number, job.store.display(), job.phase, job.counts));
        });
        true
    }

    fn take_next(&self) -> Option<(u64, PathBuf, Work)> {
        let mut queue = lock(&self.queue);
        let (number, work) = queue.work.pop_front()?;
        let job = queue.job(number)?;
        job.phase = Phase::Running;
        Some((number, job.store.clone(), work))
    }

    fn change(&self, number: u64, change: impl FnOnce(&mut Job)) {
        if let Some(job) = lock(&self.queue).job(number) {
            change(job);
        }
    }

    fn control(&self, number: u64) -> Arc<wbs_ingest::Control> {
        lock(&self.queue).job(number).map(|job| job.control.clone()).unwrap_or_default()
    }

    /// Notes a result in the job. What did not go well is in the log too.
    fn note(&self, number: u64, source: &str, outcome: &Result<Outcome, Failure>) {
        match outcome {
            Err(failure) => wbs_log::warn("import", &format!("{source}: {failure}")),
            Ok(Outcome::Arrived(record, path)) if !record.reasons.is_empty() => wbs_log::warn("import", &format!("{} is in the quarantine: {}", path.display(), record.reasons.join("; "))),
            Ok(_) => {}
        }
        self.change(number, |job| job.note(source, outcome));
    }

    fn run_files(&self, number: u64, store: Result<Arc<Store>, Failure>, files: Vec<PathBuf>) {
        self.change(number, |job| job.files = Some(files.len()));
        let control = self.control(number);
        for path in files {
            if control.stop.load(Ordering::Relaxed) {
                return;
            }
            let outcome = match &store {
                Ok(store) => guarded(|| self.run_file(number, store, &path, &control)),
                Err(failure) => Err(failure.clone()),
            };
            self.note(number, &path_text(&path), &outcome);
        }
    }

    fn run_file(&self, number: u64, store: &Store, path: &Path, control: &wbs_ingest::Control) -> Result<Outcome, Failure> {
        let source = Source::open(self.allowed().map_err(Failure::Refused)?, path)?;
        control.bytes_done.store(0, Ordering::Relaxed);
        self.change(number, |job| job.current = Some((path_text(path), source.bytes)));
        store.import(&source, &self.hooks, control)
    }
}
