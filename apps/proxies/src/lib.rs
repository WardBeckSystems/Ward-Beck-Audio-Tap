// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The proxies of recordings on the Tap port: peak files, a waveform picture and an Opus file to listen to
//! (WardBeckSystems/WBSps.ca-Site-building-tools#147). The work is in utils/audio-proxies.
//!
//! API (Application Programming Interface). `uuid` is the UUID (Universally Unique Identifier) of a recording:
//! ```text
//! GET  /api/proxies                     the cache, the running job, the queue and what failed
//! GET  /api/proxies?uuid=…              the state of one recording and what is there; what is missing is asked for
//! GET  /api/proxies/peaks?uuid=…[&samples_per_point=…][&from=…][&count=…]     a peak file, or a part of it, from a point on
//! GET  /api/proxies/picture?uuid=…      the waveform picture (PNG (Portable Network Graphics))
//! GET  /api/proxies/listening?uuid=…[&from=…][&seconds=…]     the Ogg Opus file, or a part of it, from a second on
//! POST /api/proxies {"make": uuid} | {"path": …} | {"make": uuid, "path": …} | {"cancel": uuid} | {"clear": true}
//! GET  /api/proxies?expire=1[&days=…][&bytes=…]     a dry run: what would go, and what has to stay with the reason
//! POST /api/proxies {"expire": {"days"?: …, "bytes"?: …}}      the same, and it goes. A legal hold, a reader and a job keep it
//! ```
//! An answer of 202 has the state: the work is not done yet. 404: no such recording. 409: the state, with the reason.
//!
//! A recorder calls `POST {"make": uuid, "path": …}` when it has closed a file. The file is in a folder of SPROCKETS or in a
//! store of the import (WBS_IMPORT_STORES). A recording that is asked for by its UUID
//! alone is looked for with `GET /api/sprockets/asset`; without that route only the recordings that came with a path are known.

use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use uuid::Uuid;
use wbs_audio_proxies::{days_of, Answer, Proxies, Rule, Settings};
use wbs_plugin::reply::{json_error, loads_object, query_value, Reply};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// Asks SPROCKETS where a recording is. Nothing when SPROCKETS is not here or does not know it.
fn ask_sprockets(identifier: Uuid) -> Vec<PathBuf> {
    let answer = wbs_plugin::route_get("/api/sprockets/asset", &format!("uuid={identifier}"));
    let Some(Ok(Reply::Json(200, body))) = answer else { return Vec::new() };
    let answer: Value = serde_json::from_slice(&body).unwrap_or_default();
    answer["files"].as_array().into_iter().flatten().filter_map(|file| file["path"].as_str().map(PathBuf::from)).collect()
}

/// Asks the asset catalogue which recordings are under a legal hold.
fn ask_holds(identifiers: &[Uuid]) -> HashMap<Uuid, Result<(), String>> {
    let texts: Vec<String> = identifiers.iter().map(Uuid::to_string).collect();
    let mut answers = wbs_hold_gate::which_may_go(&texts);
    identifiers.iter().zip(&texts).filter_map(|(identifier, text)| Some((*identifier, answers.remove(text)?))).collect()
}

/// How often the old ones go, when the owner has set after how many days.
const BETWEEN_EXPIRIES: Duration = Duration::from_secs(6 * 3600);

/// Lets the old ones go, for ever. It runs only when `WBS_PROXY_EXPIRE_DAYS` is set.
fn expire_for_ever() {
    loop {
        std::thread::sleep(BETWEEN_EXPIRIES);
        let Some(answer) = proxies().expire_by_itself() else { return };
        let count = |list: &str| answer[list].as_array().map_or(0, Vec::len);
        if count("goes") + count("stays") > 0 {
            wbs_log::information("proxies", &format!("{} recordings went out of the cache ({} bytes), {} have to stay", count("goes"), answer["bytes"], count("stays")));
        }
    }
}

/// Gives the proxies of this Tap.
fn proxies() -> &'static Proxies {
    static PROXIES: OnceLock<Proxies> = OnceLock::new();
    PROXIES.get_or_init(|| Proxies::new(Settings::from_environment(), Box::new(ask_sprockets), Box::new(ask_holds)))
}

/// Gives the UUID in `text`.
fn identifier(text: &str) -> Result<Uuid, String> {
    Uuid::try_parse(text.trim()).map_err(|_| "uuid is the identifier of a recording".to_string())
}

/// Gives the UUID of the query.
fn wanted(query: &str) -> Result<Uuid, String> {
    identifier(&query_value(query, "uuid").unwrap_or_default())
}

/// Gives the whole number `name` of the query. None: it is not there.
fn number<Number: std::str::FromStr>(query: &str, name: &str) -> Result<Option<Number>, String> {
    query_value(query, name).map(|text| text.trim().parse().map_err(|_| format!("{name} is a whole number"))).transpose()
}

/// Turns an answer of the proxies into one of the route.
fn reply<Content>(answer: Answer<Content>, ready: impl FnOnce(Content) -> Reply) -> Reply {
    let with_state = |status: u16, state: Value| Reply::Json(status, state.to_string().into_bytes());
    match answer {
        Answer::Ready(content) => ready(content),
        Answer::Waiting(state) => with_state(202, state),
        Answer::Failed(state) => with_state(409, state),
        Answer::NotFound => json_error(404, "no recording with this uuid was found"),
        Answer::Wrong(reason) => json_error(400, &reason),
    }
}

/// Gives a file. Why not kept by the page: at the next question the source can be another one.
fn file_reply(kind: &str, bytes: Vec<u8>) -> Reply {
    let headers = [("Content-Type", kind), ("Cache-Control", "no-cache")];
    Reply::Raw(200, headers.map(|(name, value)| (name.to_string(), value.to_string())).to_vec(), bytes)
}

/// Turns a question that cannot be read into an answer of 400.
fn or_wrong(result: Result<Reply, String>) -> RouteResult {
    Ok(result.unwrap_or_else(|reason| json_error(400, &reason)))
}

/// Reads how much has to go. Nothing given: the period of the owner, when there is one.
fn rule(days: Option<u64>, bytes: Option<u64>) -> Rule {
    let days = days.or_else(|| Settings::from_environment().expire_days.filter(|_| bytes.is_none()));
    Rule { unused_for: days.map(days_of), most_bytes: bytes }
}

fn state(query: &str) -> Result<Reply, String> {
    if query_value(query, "expire").is_some() {
        return Ok(json_reply(&proxies().expire(rule(number(query, "days")?, number(query, "bytes")?), true)?));
    }
    if query_value(query, "uuid").is_none() {
        return Ok(json_reply(&proxies().status()));
    }
    Ok(proxies().state_of(wanted(query)?).map_or_else(|| reply(Answer::<Value>::NotFound, |state| json_reply(&state)), |state| json_reply(&state)))
}

fn peaks(query: &str) -> Result<Reply, String> {
    let answer = proxies().peaks(wanted(query)?, number(query, "samples_per_point")?, number(query, "from")?.unwrap_or(0), number(query, "count")?);
    Ok(reply(answer, |bytes| file_reply("application/octet-stream", bytes)))
}

fn picture(query: &str) -> Result<Reply, String> {
    Ok(reply(proxies().picture(wanted(query)?), |bytes| file_reply("image/png", bytes)))
}

fn listening(query: &str) -> Result<Reply, String> {
    let answer = proxies().listening(wanted(query)?, number(query, "from")?.unwrap_or(0), number(query, "seconds")?);
    Ok(reply(answer, |bytes| file_reply("audio/ogg", bytes)))
}

/// Gives the folders with recordings: those of SPROCKETS and the stores of the import.
fn folders() -> Vec<PathBuf> {
    let stores = std::env::var_os("WBS_IMPORT_STORES").unwrap_or_default();
    let mut folders = wbs_asset_ledger::recording_folders();
    folders.extend(std::env::split_paths(&stores).filter(|folder| folder.is_absolute()));
    folders
}

/// Gives the real path of a recording. Why only in these folders: the answers give the sound of the file. A file in
/// another place and one that is not there get the same words.
fn recording_at(asked: &Path) -> Result<PathBuf, String> {
    let real = asked.canonicalize().ok();
    let is_inside = |real: &PathBuf| folders().iter().filter_map(|folder| folder.canonicalize().ok()).any(|folder| real.starts_with(folder));
    real.filter(is_inside).ok_or_else(|| "path: no file in a folder with recordings".to_string())
}

/// Reads `{"days"?, "bytes"?}`. A wrong name is refused: a rule that was not understood must not delete.
fn asked_rule(wanted: &Value) -> Result<Rule, String> {
    let wanted = wanted.as_object().filter(|wanted| wanted.keys().all(|name| ["days", "bytes"].contains(&name.as_str()))).ok_or("expire has days, bytes or both")?;
    let whole = |name: &str| wanted.get(name).map(|value| value.as_u64().ok_or_else(|| format!("{name} is a whole number"))).transpose();
    Ok(rule(whole("days")?, whole("bytes")?))
}

/// Does what a POST asks for.
fn act(request: &Map<String, Value>) -> Result<Reply, String> {
    let text = |name: &str| request.get(name).map(|value| value.as_str().ok_or_else(|| format!("{name} is a text"))).transpose();
    if let Some(uuid) = text("cancel")? {
        return Ok(json_reply(&json!({"cancelled": proxies().cancel(identifier(uuid)?)})));
    }
    if request.get("clear") == Some(&Value::Bool(true)) {
        let stays = proxies().clear();
        let mut status = proxies().status();
        status["stays"] = json!(stays);
        return Ok(json_reply(&status));
    }
    if let Some(wanted) = request.get("expire") {
        return Ok(json_reply(&proxies().expire(asked_rule(wanted)?, false)?));
    }
    let path = text("path")?.map(|path| recording_at(Path::new(path))).transpose()?;
    let answer = proxies().make(text("make")?.map(identifier).transpose()?, path.as_deref());
    Ok(reply(answer, |state| json_reply(&state)))
}

/// The proxies as a host plugin.
struct ProxiesPlugin;

impl Plugin for ProxiesPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "proxies"
    }

    fn start(&self) {
        if Settings::from_environment().expire_days.is_some() {
            wbs_common::spawn_named("proxies-expiry", expire_for_ever);
        }
    }

    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/proxies" => Some(or_wrong(state(query))),
            "/api/proxies/peaks" => Some(or_wrong(peaks(query))),
            "/api/proxies/picture" => Some(or_wrong(picture(query))),
            "/api/proxies/listening" => Some(or_wrong(listening(query))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/proxies" => Some(or_wrong(loads_object(body).and_then(|request| act(&request)))),
            _ => None,
        }
    }
}

/// Plugs the proxies into the host. Nothing runs until somebody asks for a proxy, or the owner sets when the old ones go.
pub fn plug() {
    wbs_plugin::register(&ProxiesPlugin);
}

#[cfg(test)]
mod tests;
