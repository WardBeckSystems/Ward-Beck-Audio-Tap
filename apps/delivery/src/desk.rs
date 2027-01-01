// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The queue of the deliveries. One runs at a time.

use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use uuid::Uuid;
use wbs_delivery_package::{verify, DeliveryProfiles, DeliveryRequest, Delivered, Depot, Failure, Recordings};
use wbs_plugin::reply::Reply;

/// The bytes that a delivery leaves free on its disk. Why: a recording can go to the same disk.
const RESERVE_BYTES: u64 = 1 << 30;
/// The most jobs that wait, and the most that the status keeps.
const MOST_WAITING: usize = 32;
const MOST_JOBS: usize = 50;

/// The recordings of this Tap, through the routes of the plugins that know them.
pub(crate) struct TapRecordings;

impl Recordings for TapRecordings {
    fn files(&self, identifier: Uuid) -> Result<Vec<PathBuf>, String> {
        let answer = wbs_plugin::route_get("/api/sprockets/asset", &format!("uuid={identifier}"));
        let Some(Ok(Reply::Json(200, body))) = answer else { return Err("SPROCKETS does not answer, so no recording can be found".into()) };
        let answer: Value = serde_json::from_slice(&body).map_err(|error| error.to_string())?;
        Ok(answer["files"].as_array().into_iter().flatten().filter_map(|file| file["path"].as_str().map(PathBuf::from)).collect())
    }

    fn document(&self, identifier: Uuid, data_types: &[String]) -> Result<String, String> {
        match wbs_plugin::route_get("/api/catalogue/ebucore", &format!("uuid={identifier}&data_types={}", data_types.join(","))) {
            Some(Ok(Reply::Raw(200, _, body))) => String::from_utf8(body).map_err(|error| error.to_string()),
            Some(Ok(Reply::Json(_, body))) => Err(serde_json::from_slice::<Value>(&body).ok().and_then(|answer| answer["error"].as_str().map(String::from)).unwrap_or_else(|| "the catalogue refuses".into())),
            _ => Err("the catalogue does not answer".into()),
        }
    }
}

/// One delivery, as the status shows it.
struct Job {
    number: u64,
    state: &'static str,
    profile: String,
    /// What came of it: the package, or why there is none.
    result: Value,
    stop: Arc<AtomicBool>,
}

impl Job {
    fn is_open(&self) -> bool {
        ["waiting", "running"].contains(&self.state)
    }

    fn json(&self) -> Value {
        let mut value = json!({"job": self.number, "state": self.state, "profile": self.profile});
        for (name, part) in self.result.as_object().into_iter().flatten() {
            value[name] = part.clone();
        }
        value
    }
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    work: VecDeque<(u64, DeliveryRequest)>,
    last_number: u64,
}

/// All the state of the plugin.
pub(crate) struct Desk {
    /// None: the owner named no folder.
    folder: Option<PathBuf>,
    /// An error: the file of the owner cannot be used.
    profiles: Result<DeliveryProfiles, String>,
    reserve_bytes: u64,
    /// The open folder. It stays open, so that no other Tap clears its work.
    depot: Mutex<Option<Arc<Depot>>>,
    queue: Mutex<Queue>,
    wake: Condvar,
}

fn lock<Value>(mutex: &Mutex<Value>) -> MutexGuard<'_, Value> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes into the asset ledger each recording that a package was made from, with the package as the other asset
/// (WardBeckSystems/WBSps.ca-Site-building-tools#154). A ledger that refuses is told in the log: the package is made.
pub(crate) fn note_delivery(package: Uuid, sources: std::collections::BTreeSet<Uuid>) {
    use wbs_asset_ledger::{ActorKind, Entry, Event};
    for source in sources {
        let entry = Entry { code: Some("delivery-package".into()), related: Some(package), ..Entry::new(Event::Exported, source, ActorKind::Person, "delivery") };
        if let Err(error) = wbs_asset_ledger::shared().record(&entry) {
            wbs_log::warn("delivery", &format!("the asset ledger did not take the delivery of {source}: {error}"));
        }
    }
}

/// Gives the state and the result of a job for the status.
fn outcome_of(result: Result<Delivered, Failure>) -> (&'static str, Value) {
    match result {
        Ok(delivered) => {
            let package = delivered.folder.file_name().unwrap_or_default().to_string_lossy();
            ("delivered", json!({"package": package, "uuid": delivered.manifest.uuid, "files": delivered.manifest.files}))
        }
        Err(Failure::Checks(report)) => ("not_passed", json!({"faults": report.faults, "files": report.files})),
        Err(Failure::Stopped) => ("stopped", json!({})),
        Err(failure @ Failure::Refused(_)) => ("refused", json!({"error": failure.to_string()})),
        Err(failure @ Failure::Failed(_)) => ("failed", json!({"error": failure.to_string()})),
    }
}

impl Desk {
    pub fn new(folder: Option<PathBuf>, profiles: Result<DeliveryProfiles, String>, reserve_bytes: u64) -> Desk {
        Desk { folder, profiles, reserve_bytes, depot: Mutex::default(), queue: Mutex::default(), wake: Condvar::new() }
    }

    /// Makes the desk of the running Tap.
    pub fn from_environment() -> Desk {
        let path = |name: &str| std::env::var_os(name).filter(|text| !text.is_empty()).map(PathBuf::from);
        let profiles = path("WBS_DELIVERY_PROFILES").map_or_else(|| Ok(DeliveryProfiles::delivered()), |file| DeliveryProfiles::read(&file));
        Desk::new(path("WBS_DELIVERY_FOLDER"), profiles, RESERVE_BYTES)
    }

    fn profiles(&self) -> Result<&DeliveryProfiles, String> {
        self.profiles.as_ref().map_err(String::clone)
    }

    /// Gives the open folder. It opens the folder when that is not done yet.
    fn depot(&self) -> Result<Arc<Depot>, Failure> {
        let folder = self.folder.as_ref().ok_or_else(|| Failure::Refused("no folder is set: start the Tap with WBS_DELIVERY_FOLDER".into()))?;
        let mut kept = lock(&self.depot);
        if let Some(depot) = kept.as_ref() {
            return Ok(depot.clone());
        }
        let depot = Arc::new(Depot::open(folder, self.reserve_bytes)?);
        *kept = Some(depot.clone());
        Ok(depot)
    }

    // ── The requests ────────────────────────────────────────────────────────────────────────────────────────────────

    /// Answers a GET. An error is a wrong request.
    pub fn get(&self, query: &str) -> Result<Value, String> {
        let asked = |name: &str| wbs_plugin::reply::query_value(query, name);
        let depot = || self.depot().map_err(|failure| failure.to_string());
        if asked("profiles").is_some() {
            Ok(json!({"profiles": self.profiles()?.profiles}))
        } else if asked("packages").is_some() {
            Ok(json!({"packages": depot()?.packages()}))
        } else if let Some(name) = asked("verify") {
            Ok(json!(verify(&depot()?.package(&name)?)?))
        } else {
            Ok(self.status())
        }
    }

    /// Gives the state, with no path in it. It opens nothing: the control protocols ask for it many times.
    fn status(&self) -> Value {
        let trouble = self.profiles().err().or_else(|| self.folder.is_none().then(|| "no folder is set: start the Tap with WBS_DELIVERY_FOLDER".to_string()));
        let profiles: Vec<Value> = self.profiles.iter().flat_map(|profiles| &profiles.profiles).map(|profile| json!({"name": profile.name, "confirmed_by_owner": profile.confirmed_by_owner})).collect();
        let jobs: Vec<Value> = lock(&self.queue).jobs.iter().rev().map(Job::json).collect();
        json!({"error": trouble, "profiles": profiles, "jobs": jobs})
    }

    /// Answers a POST. An error is a wrong request.
    pub fn post(&self, mut fields: Map<String, Value>) -> Result<Value, String> {
        let action = fields.remove("action").and_then(|action| action.as_str().map(String::from)).unwrap_or_default();
        match action.as_str() {
            "deliver" => {
                // The audio model that the catalogue has declared of a recording goes along (audio_models.rs).
                let rule = fields.get("profile").and_then(Value::as_str).and_then(|name| self.profiles().ok()?.named(name).ok()).map(|profile| profile.audio_model.value);
                if let Some(rule) = rule {
                    crate::audio_models::fill(&mut fields, rule, &crate::audio_models::declared_in_catalogue);
                }
                self.ask(serde_json::from_value(Value::Object(fields)).map_err(|error| error.to_string())?)
            }
            "stop" => {
                let number = fields.get("job").filter(|job| !job.is_null()).map(|job| job.as_u64().ok_or("job is the number of a job")).transpose()?;
                Ok(self.stop(number))
            }
            _ => Err("action is deliver or stop".into()),
        }
    }

    /// Puts a delivery in the queue. What is wrong in the request itself is told at once.
    fn ask(&self, request: DeliveryRequest) -> Result<Value, String> {
        request.check(self.profiles()?.named(&request.profile)?)?;
        self.depot().map_err(|failure| failure.to_string())?;
        let mut queue = lock(&self.queue);
        if queue.work.len() == MOST_WAITING {
            return Err(format!("{MOST_WAITING} deliveries are waiting already"));
        }
        queue.last_number += 1;
        let number = queue.last_number;
        queue.jobs.push_back(Job { number, state: "waiting", profile: request.profile.clone(), result: Value::Null, stop: Arc::default() });
        queue.work.push_back((number, request));
        while queue.jobs.len() > MOST_JOBS {
            let Some(place) = queue.jobs.iter().position(|job| !job.is_open()) else { break };
            queue.jobs.remove(place);
        }
        self.wake.notify_one();
        Ok(json!({"job": number}))
    }

    fn stop(&self, number: Option<u64>) -> Value {
        let mut queue = lock(&self.queue);
        let mut stopped = Vec::new();
        for job in queue.jobs.iter_mut().filter(|job| job.is_open() && number.is_none_or(|number| number == job.number)) {
            job.stop.store(true, Ordering::Relaxed);
            // A running job says so itself, when its files are gone.
            if job.state == "waiting" {
                job.state = "stopped";
            }
            stopped.push(job.number);
        }
        queue.work.retain(|(number, _)| !stopped.contains(number));
        json!({"stopped": stopped})
    }

    // ── The worker ──────────────────────────────────────────────────────────────────────────────────────────────────

    /// The thread of the deliveries. It never ends.
    pub fn work(&self) -> ! {
        wbs_audio_profile::lower_this_thread();
        // A folder that was named is opened at once, so that what a stop left is gone.
        if self.folder.is_some() {
            if let Err(failure) = self.depot() {
                wbs_log::warn("delivery", &failure.to_string());
            }
        }
        loop {
            if !self.run_next(&TapRecordings) {
                let queue = lock(&self.queue);
                drop(self.wake.wait_while(queue, |queue| queue.work.is_empty()));
            }
        }
    }

    /// Does the next delivery. Gives false when there is none.
    pub fn run_next(&self, recordings: &dyn Recordings) -> bool {
        let Some((number, request, stop)) = self.take_next() else { return false };
        let stopped = || stop.load(Ordering::Relaxed) || wbs_common::is_shutting_down();
        // A damaged file must not end the thread, and with it every delivery after it.
        let result = wbs_common::guard(|| self.depot()?.deliver(&request, self.profiles().map_err(Failure::Refused)?, recordings, &stopped));
        let result = result.unwrap_or_else(|| Err(Failure::Failed("the program failed on this delivery".into())));
        if let Ok(Delivered { manifest, .. }) = &result {
            note_delivery(manifest.uuid, manifest.files.iter().flat_map(|file| file.sources.iter().map(|source| source.uuid)).collect());
        }
        let (state, mut value) = outcome_of(result);
        // The review notes that lie in each file of a made package, as counts (review_notes.rs).
        if state == "delivered" {
            value["review_notes"] = crate::review_notes::of_delivery(&request, &crate::review_notes::in_catalogue);
        }
        // No title: it can have a name in it.
        wbs_log::information("delivery", &format!("job {number}: {state} {}", value["uuid"].as_str().unwrap_or_default()));
        if let Some(job) = lock(&self.queue).jobs.iter_mut().find(|job| job.number == number) {
            (job.state, job.result) = (state, value);
        }
        true
    }

    fn take_next(&self) -> Option<(u64, DeliveryRequest, Arc<AtomicBool>)> {
        let mut queue = lock(&self.queue);
        let (number, request) = queue.work.pop_front()?;
        let job = queue.jobs.iter_mut().find(|job| job.number == number)?;
        job.state = "running";
        Some((number, request, job.stop.clone()))
    }
}
