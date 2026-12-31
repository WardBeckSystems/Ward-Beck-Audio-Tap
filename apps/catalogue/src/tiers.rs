// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The storage tiers on the routes, and the thread that moves (WardBeckSystems/WBSps.ca-Site-building-tools#148). The crate
//! wbs-storage-tiers does the work.
//!
//! ```text
//! GET  /api/catalogue/tiers              {tiers: [{name, speed, folder, always_there, most_full_percent, connected, reason, bytes,
//!                                        free_bytes, files}], rules: {state: tier}, takes_old_away, folders, running}
//! GET  /api/catalogue/tiers?plan=<offset>  the dry run: {count, there_already, bytes, moves: [{asset, state, since, tier, why, from,
//!                                        files, bytes, is_there, blocked, old_copy_goes, old_copy}]}; &limit= (100, at most 1000)
//! GET  /api/catalogue/tiers?moves=<limit>  {moves: [{identifier, asset, tier, purpose, state, from, to, files, message, old_copy, …}]}
//! POST /api/catalogue/tiers
//!      {"action": "tier", name, folder, speed, always_there, most_full_percent}   null: no limit. The folder gets a mark
//!      {"action": "remove_tier", name}   forgets it; its files stay
//!      {"action": "rule", state, tier}   null: assets in this state stay where they are. It moves nothing
//!      {"action": "take_old_away", on}   only when the Tap was started with WBS_STORAGE_OLD_COPIES_GO=1
//!      {"action": "move", uuid, tier}    {"action": "recall", uuid, tier?}
//!      {"action": "run", assets: […]}    moves these assets of the dry run
//!      {"action": "cancel", move}        {"action": "retry", move}
//! ```
//!
//! Nothing moves without a request. A move that a stop of the Tap interrupted goes on at the next start.

use crate::{file, holds, number, open, store};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;
use wbs_asset_catalogue::types::lifecycle::State;
use wbs_asset_catalogue::{Error, Purpose, Question, Result, Speed, StorageMove, StorageTier, Store};
use wbs_plugin::reply::query_value;
use wbs_storage_tiers::{away, make_mark, shelf_of, tier_of, Away, FolderShelf, Moved, Mover, Step};

/// The folders that can be tiers, or have tiers in them, with the separator of the system between them. Without it there can be none.
const FOLDERS: &str = "WBS_STORAGE_FOLDERS";
/// `1`: the owner lets old copies go. Without it the route cannot switch that on.
const OLD_COPIES_GO: &str = "WBS_STORAGE_OLD_COPIES_GO";
/// The longest sleep of the thread: another program can ask for a move without waking it.
const LONGEST_SLEEP: Duration = Duration::from_secs(60);
/// The most assets of one answer or of one request.
const MOST_LISTED: usize = 1000;

/// True: a move may wait.
static WORK: Mutex<bool> = Mutex::new(false);
static WOKEN: Condvar = Condvar::new();
/// The bytes that the running move has read and written, and whether one runs.
static RUNNING: Mutex<Option<u64>> = Mutex::new(None);

fn wake() {
    *WORK.lock().unwrap_or_else(PoisonError::into_inner) = true;
    WOKEN.notify_one();
}

fn running() -> std::sync::MutexGuard<'static, Option<u64>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Asks the hold gate, as every other part of the Tap does.
fn ask_gate(question: &Question) -> std::result::Result<(), String> {
    wbs_hold_gate::may_go(&wbs_hold_gate::File { uuid: question.uuid.as_deref(), source: question.source.as_deref(), path: question.path.as_deref().map(Path::new) })
}

fn note_step(step: Step) {
    let mut running = running();
    match step {
        Step::Begun => *running = Some(0),
        Step::Bytes(count) => *running = Some(running.unwrap_or(0) + count),
        Step::Ended => *running = None,
        _ => {}
    }
}

fn mover(store: &Store) -> Mover<'_> {
    Mover { store, lock: file().with_file_name("catalogue-moves.lock"), guard: &ask_gate, shelf_of: &shelf_of, stop: &wbs_common::is_shutting_down, watch: &note_step }
}

// ── the questions ────────────────────────────────────────────────────────────────────────────────────────────────────

/// Gives the folders that the owner named.
fn folders() -> Vec<PathBuf> {
    let named: Vec<PathBuf> = std::env::var_os(FOLDERS).map(|list| std::env::split_paths(&list).filter(|folder| folder.is_absolute()).collect()).unwrap_or_default();
    named.into_iter().map(|folder| folder.canonicalize().unwrap_or(folder)).collect()
}

fn describe(store: &Store, tier: &StorageTier) -> Result<Value> {
    let away = shelf_of(tier).check_connected().err().map(|error| error.to_string());
    // The size of an empty mount point is that of the system disk.
    let room = FolderShelf::of(tier).room().filter(|_| away.is_none());
    let mut told = json!(tier);
    told["connected"] = json!(away.is_none());
    told["reason"] = json!(away);
    told["bytes"] = json!(room.map(|room| room.bytes));
    told["free_bytes"] = json!(room.map(|room| room.free));
    told["files"] = json!(store.files_in_tier(tier)?);
    Ok(told)
}

fn status() -> Result<Value> {
    // A question does not make a database.
    if !file().exists() {
        return Ok(json!({"tiers": [], "rules": {}, "takes_old_away": false, "folders": folders(), "running": null}));
    }
    let store = store()?;
    let tiers = store.storage_tiers()?.iter().map(|tier| describe(&store, tier)).collect::<Result<Vec<Value>>>()?;
    let rules: Map<String, Value> = store.storage_tier_rules()?.into_iter().map(|(state, tier)| (state.name().into(), json!(tier.name))).collect();
    let bytes = *running();
    Ok(json!({"tiers": tiers, "rules": rules, "takes_old_away": store.takes_old_away()?, "folders": folders(), "running": bytes.map(|bytes| json!({"bytes": bytes}))}))
}

/// Gives a move with the name of its tier.
fn told(tiers: &[StorageTier], storage_move: &StorageMove) -> Value {
    let mut told = json!(storage_move);
    told["tier"] = json!(tiers.iter().find(|tier| tier.identifier == storage_move.tier).map(|tier| &tier.name));
    told
}

/// Answers GET /api/catalogue/tiers.
pub fn read(query: &str) -> Result<Value> {
    let limit = |otherwise| Ok::<_, Error>((number(query, "limit", otherwise)? as usize).min(MOST_LISTED));
    if query_value(query, "plan").is_some() {
        let store = store()?;
        let plan = mover(&store).plan(number(query, "plan", 0)? as usize, limit(100)?)?;
        Ok(json!(plan))
    } else if query_value(query, "moves").is_some() {
        let store = store()?;
        let tiers = store.storage_tiers()?;
        let moves = store.storage_moves(number(query, "moves", 50)?.min(MOST_LISTED as u32))?;
        Ok(json!({"moves": moves.iter().map(|storage_move| told(&tiers, storage_move)).collect::<Vec<Value>>()}))
    } else {
        status()
    }
}

/// What an address says of the places in tiers.
#[derive(Default)]
pub struct Tiers(Vec<StorageTier>);

impl Tiers {
    pub fn of(store: &Store) -> Tiers {
        Tiers(store.storage_tiers().unwrap_or_default())
    }

    /// Puts the places in the order in which they are looked at: the fastest first.
    pub fn sort(&self, places: &mut [PathBuf]) {
        wbs_storage_tiers::fastest_first(places, &self.0);
    }

    pub fn name_of(&self, path: &Path) -> Option<&str> {
        tier_of(path, &self.0).map(|tier| tier.name.as_str())
    }

    pub fn away(&self, places: &[PathBuf]) -> Vec<Away> {
        away(places, &self.0)
    }
}

// ── the requests ─────────────────────────────────────────────────────────────────────────────────────────────────────

/// The body of a POST. A wrong name or a missing value is refused with its name.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    /// The limit is a `Value`, so that a request that forgot it does not set none.
    Tier { name: String, folder: PathBuf, speed: Speed, always_there: bool, most_full_percent: Value },
    RemoveTier { name: String },
    Rule { state: State, tier: Value },
    TakeOldAway { on: bool },
    Move { uuid: String, tier: String },
    Recall { uuid: String, tier: Option<String> },
    Run { assets: Vec<String> },
    Cancel { r#move: String },
    Retry { r#move: String },
}

fn refused<Good>(reason: impl Into<String>) -> Result<Good> {
    Err(Error::Refused(reason.into()))
}

fn set_tier(store: &Store, name: String, folder: &Path, speed: Speed, always_there: bool, limit: &Value) -> Result<Value> {
    let most_full_percent = match limit {
        Value::Null => None,
        limit => Some(limit.as_u64().and_then(|percent| u8::try_from(percent).ok()).ok_or_else(|| Error::Refused("most_full_percent is 1 to 100, or null for no limit".into()))?),
    };
    if most_full_percent.is_some() && !cfg!(unix) {
        return refused("this system does not tell how full a disk is, so no limit can be kept: most_full_percent is null");
    }
    let folder = folder.canonicalize().map_err(|error| Error::NotFound(format!("{}: {error}", folder.display())))?;
    if !folders().iter().any(|named| folder.starts_with(named)) {
        return refused(format!("{}: the owner has not named this folder for tiers: start the Tap with {FOLDERS}", folder.display()));
    }
    let tier = StorageTier { identifier: make_mark(&folder)?, name, speed, folder, always_there, most_full_percent };
    store.set_storage_tier(&tier)?;
    describe(store, &tier)
}

/// Gives the hot tier for a recall: the named one, or the only one.
fn hot_tier(store: &Store, name: Option<&str>) -> Result<StorageTier> {
    let mut hot: Vec<StorageTier> = store.storage_tiers()?.into_iter().filter(|tier| tier.speed == Speed::Hot && name.is_none_or(|name| tier.name == name)).collect();
    match (hot.pop(), hot.is_empty()) {
        (Some(tier), true) => Ok(tier),
        (Some(_), false) => refused("there is more than one hot tier: name one in tier"),
        (None, _) => refused("there is no such hot tier to bring it back to"),
    }
}

/// Asks for the way back to a hot tier. What is in a fast place already stays there, and what cannot be reached is told at once.
fn recall(store: &Store, asset: &str, tier: Option<&str>) -> Result<Value> {
    let (places, _) = store.places(asset)?;
    let tiers = store.storage_tiers()?;
    let away = away(&places, &tiers);
    let is_there = |place: &&PathBuf| !away.iter().any(|away| away.path == **place) && place.is_file();
    let is_fast = |place: &&PathBuf| tier_of(place, &tiers).is_none_or(|tier| tier.speed == Speed::Hot);
    if let Some(place) = places.iter().filter(is_there).find(is_fast) {
        return Ok(json!({"uuid": asset, "there_already": place}));
    }
    if !places.iter().any(|place| is_there(&place)) {
        return Err(Error::Conflict(Away::text(&away).map_or_else(|| format!("{asset}: no file of it is at a known place"), |text| format!("{asset}: {text}"))));
    }
    ask(store, asset, &hot_tier(store, tier)?.name, Purpose::Recall)
}

/// Puts a move into the queue when its tier is there.
fn ask(store: &Store, asset: &str, tier: &str, purpose: Purpose) -> Result<Value> {
    let tiers = store.storage_tiers()?;
    if let Some(error) = tiers.iter().find(|known| known.name == tier).and_then(|tier| shelf_of(tier).check_connected().err()) {
        return Err(Error::Conflict(error.to_string()));
    }
    Ok(json!({"uuid": asset, "move": told(&tiers, &store.queue_storage_move(asset, tier, purpose)?)}))
}

/// Asks for the moves of these assets, when the rules still say so. What is not taken is told with the reason.
fn run_plan(store: &Store, assets: &[String]) -> Result<Value> {
    if assets.is_empty() || assets.len() > MOST_LISTED {
        return refused(format!("assets is a list of 1 to {MOST_LISTED} assets of the dry run"));
    }
    let (rules, mut moves, mut not_taken) = (store.storage_tier_rules()?, Vec::new(), Vec::new());
    for asset in assets {
        let state = store.life(asset)?["state"].as_str().map(String::from);
        let asked = match rules.iter().find(|(known, _)| Some(known.name()) == state.as_deref()) {
            Some((_, tier)) => ask(store, asset, &tier.name, Purpose::Lifecycle),
            None => refused("there is no rule for its state now"),
        };
        match asked {
            Ok(answer) => moves.push(answer["move"].clone()),
            Err(error) => not_taken.push(json!({"uuid": asset, "reason": error.to_string()})),
        }
    }
    Ok(json!({"moves": moves, "not_taken": not_taken}))
}

fn take_old_away(store: &Store, on: bool) -> Result<()> {
    if on && std::env::var(OLD_COPIES_GO).as_deref() != Ok("1") {
        return refused(format!("old copies stay until the owner says otherwise: start the Tap with {OLD_COPIES_GO}=1"));
    }
    store.set_takes_old_away(on)
}

/// Does POST /api/catalogue/tiers.
pub fn post(fields: Map<String, Value>) -> Result<Value> {
    let action = fields.get("action").and_then(Value::as_str).unwrap_or_default().to_string();
    let request: Request = serde_json::from_value(Value::Object(fields)).map_err(|error| Error::Refused(error.to_string()))?;
    let store = store()?;
    let of_move = |storage_move: StorageMove| Ok::<_, Error>(json!({"uuid": storage_move.asset, "move": told(&store.storage_tiers()?, &storage_move)}));
    let answer = match request {
        Request::Tier { name, folder, speed, always_there, most_full_percent } => set_tier(&store, name, &folder, speed, always_there, &most_full_percent),
        Request::RemoveTier { name } => store.remove_storage_tier(&name).map(|files| json!({"done": true, "files": files})),
        Request::Rule { state, tier: Value::Null } => store.set_storage_tier_rule(state, None).and_then(|()| status()),
        Request::Rule { state, tier: Value::String(tier) } => store.set_storage_tier_rule(state, Some(&tier)).and_then(|()| status()),
        Request::Rule { .. } => refused("tier is the name of a tier, or null"),
        Request::TakeOldAway { on } => take_old_away(&store, on).and_then(|()| status()),
        Request::Move { uuid, tier } => ask(&store, &uuid, &tier, Purpose::Request),
        Request::Recall { uuid, tier } => recall(&store, &uuid, tier.as_deref()),
        Request::Run { assets } => run_plan(&store, &assets),
        Request::Cancel { r#move } => store.cancel_storage_move(&r#move).and_then(of_move),
        Request::Retry { r#move } => store.retry_storage_move(&r#move).and_then(of_move),
    }?;
    wbs_log::information("catalogue", &format!("storage tiers: {action} {}", answer["uuid"].as_str().unwrap_or_default()));
    wake();
    Ok(answer)
}

// ── the thread ───────────────────────────────────────────────────────────────────────────────────────────────────────

/// Tells what became of a move: in the log, and in the asset ledger with no path and no name.
fn tell(moved: &Moved) {
    let storage_move = &moved.storage_move;
    let text = format!("the move of {} is {}", storage_move.asset, storage_move.state.name());
    match (&storage_move.message, &storage_move.old_copy) {
        (Some(message), _) => wbs_log::warn("catalogue", &format!("{text}: {message}")),
        (None, old_copy) => wbs_log::information("catalogue", &format!("{text}; the old copy: {}", old_copy.as_deref().unwrap_or("it stays"))),
    }
    if let Err(error) = holds::note_move(storage_move, &moved.removed) {
        wbs_log::warn("catalogue", &format!("the asset ledger did not take a move: {error}"));
    }
}

/// Does every move that waits.
pub(crate) fn run_all(store: &Store) -> Result<()> {
    while let Some(moved) = mover(store).run_next().inspect_err(|_| *running() = None)? {
        tell(&moved);
    }
    *running() = None;
    Ok(())
}

/// Works for ever, behind everything else. It makes no database.
pub fn run() {
    wbs_ingest::lower_this_thread();
    loop {
        if file().exists() {
            if let Err(error) = open().and_then(|store| run_all(&store)) {
                wbs_log::log_limited(wbs_log::Level::Warn, "catalogue", "tiers", Duration::from_secs(600), &format!("storage tiers: {error}"));
            }
        }
        let work = WORK.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut work, _) = WOKEN.wait_timeout_while(work, LONGEST_SLEEP, |work| !*work).unwrap_or_else(PoisonError::into_inner);
        *work = false;
    }
}

#[cfg(test)]
#[path = "tiers_tests.rs"]
pub(crate) mod tests;
