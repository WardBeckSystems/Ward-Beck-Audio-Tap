// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The states, the holds and the purge list on the routes, and the thread that looks at the held files
//! (WardBeckSystems/WBSps.ca-Site-building-tools#153).
//!
//! - The catalogue has who, when and why. The asset ledger (#154) gets each change too, with no name and no reason in it: a second
//!   record, which nobody can change without a sign.
//! - A hold that is open in the ledger and that the catalogue does not know means that the database was lost or replaced. Then nobody
//!   knows what it covers, and nothing may go until a person has put it right.

use crate::{file, open, store};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;
use uuid::Uuid;
use wbs_asset_catalogue::types::lifecycle::State;
use wbs_asset_catalogue::{Declaration, Difference, Error, MoveState, Place, Question, Result, StorageMove, Store, Tier};
use wbs_asset_ledger::{place_of, ActorKind, Entry, Event, Ledger, Outcome, TAKEN_AWAY};

/// The name of this program in the ledger.
const PROGRAM: &str = "catalogue";
/// What the codes of the ledger start with. The UUID (Universally Unique Identifier) of the hold comes after it.
const PLACED: &str = "hold-placed-";
const LIFTED: &str = "hold-lifted-";
/// The names of the persons who may lift a hold, with commas between them. Without it the name is free, and the caller alone
/// decides: a privileged action on this computer with the token.
const LIFTED_BY: &str = "WBS_HOLD_LIFTED_BY";
/// The word for a file that does not say which asset it is, as wbs-hold-gate sends it.
const UNKNOWN: &str = "unknown";
/// How long the thread waits before its first look, and between two looks.
const FIRST_LOOK: Duration = Duration::from_secs(120);
const BETWEEN_LOOKS: Duration = Duration::from_secs(3600);

/// Gives the ledger that every part of the Tap writes into.
pub(crate) fn ledger() -> &'static Ledger {
    static LEDGER: OnceLock<Ledger> = OnceLock::new();
    LEDGER.get_or_init(|| Ledger::new(&wbs_log::log_path().with_file_name("asset-ledger")))
}

fn storage(error: impl std::fmt::Display) -> Error {
    Error::Storage(format!("the asset ledger: {error}"))
}

/// Writes that a person changed something of the asset.
fn record(asset: &str, code: &str) -> Result<()> {
    let asset = Uuid::parse_str(asset).map_err(storage)?;
    let entry = Entry { code: Some(code.into()), ..Entry::new(Event::Changed, asset, ActorKind::Person, PROGRAM) };
    ledger().record(&entry).map(|_| ()).map_err(storage)
}

/// Writes a move between storage tiers (#148): the new copy, and each old place that was taken away.
pub fn note_move(storage_move: &StorageMove, removed: &[PathBuf]) -> Result<()> {
    let Some(to) = storage_move.to.as_ref().filter(|_| storage_move.state == MoveState::Done) else { return Ok(()) };
    let asset = Uuid::parse_str(&storage_move.asset).map_err(storage)?;
    let entry = |event, place: &Path, code: &str| Entry { place: Some(place_of(place)), code: Some(code.into()), ..Entry::new(event, asset, ActorKind::Person, PROGRAM) };
    ledger().record(&entry(Event::Copied, Path::new(to), "storage-tier")).map_err(storage)?;
    // The recording only: its sidecars are no assets.
    if let Some(from) = storage_move.from.as_ref().map(Path::new).filter(|from| removed.iter().any(|path| path == from)) {
        ledger().record(&entry(Event::Moved, from, TAKEN_AWAY)).map_err(storage)?;
    }
    Ok(())
}

/// The holds that are open in the ledger: the asset of each.
#[derive(Debug, Clone, Default, PartialEq)]
struct Open {
    holds: BTreeMap<String, String>,
    /// The lines that could not be read: a hold can be in one of them.
    unreadable: u64,
}

/// Reads the holds of the whole ledger.
fn read_open(ledger: &Ledger) -> Result<Open> {
    let code = |entry: &Value| entry["code"].as_str().unwrap_or_default().to_string();
    let found = ledger.chain.read(None, usize::MAX, |line| line.entry["actor"]["program"] == PROGRAM && [PLACED, LIFTED].iter().any(|start| code(&line.entry).starts_with(start))).map_err(storage)?;
    let mut open = Open { unreadable: found.unreadable, ..Open::default() };
    let lifted: HashSet<String> = found.lines.iter().filter_map(|line| code(&line.entry).strip_prefix(LIFTED).map(String::from)).collect();
    for line in &found.lines {
        if let Some(hold) = code(&line.entry).strip_prefix(PLACED).filter(|hold| !lifted.contains(*hold)) {
            open.holds.insert(hold.into(), line.entry["asset"].as_str().unwrap_or_default().into());
        }
    }
    Ok(open)
}

/// What the ledger had when this program first read it. Why once: it is long, and from then on the catalogue itself has every hold.
static OPEN: Mutex<Option<Open>> = Mutex::new(None);

fn open_in_ledger() -> Result<Open> {
    let mut kept = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.is_none() {
        *kept = Some(read_open(ledger())?);
    }
    Ok(kept.clone().unwrap_or_default())
}

/// Gives the holds that the ledger has and the database does not know. None in the place of the store: there is no database.
fn lost(store: Option<&Store>) -> Result<BTreeMap<String, String>> {
    let mut open = open_in_ledger()?;
    let known = match store {
        Some(store) => store.known_holds()?,
        None if open.unreadable > 0 => return Err(Error::Storage("there is no catalogue, and the asset ledger has lines that cannot be read: a hold can be in them".into())),
        None => HashSet::new(),
    };
    open.holds.retain(|hold, _| !known.contains(hold));
    Ok(open.holds)
}

/// Gives why the asset has to stay. None: it may go.
fn why_not(store: Option<&Store>, question: &Question) -> Result<Option<String>> {
    if let Some(hold) = lost(store)?.keys().next() {
        return Ok(Some(format!("the catalogue has lost the legal hold {hold}, which the asset ledger has: restore the database, or lift that hold")));
    }
    store.map_or(Ok(None), |store| store.why_held(question))
}

/// Answers whether files may go: `{answers: [{asset, may_go, reason}]}`. `assets` is a list of UUIDs with commas between them. A
/// question that fails is an error for all of them, and the caller then deletes nothing.
pub fn may_go(assets: &str, source: Option<String>, path: Option<String>) -> Result<Value> {
    let assets: Vec<&str> = assets.split(',').map(str::trim).collect();
    if assets.len() > 1 && (source.is_some() || path.is_some()) {
        return Err(Error::Refused("source and path go with one asset".into()));
    }
    // A question does not make a database.
    let store = if file().exists() { Some(store()?) } else { None };
    let answer = |asset: &&str| {
        let uuid = if *asset == UNKNOWN { None } else { Some(Uuid::parse_str(asset).map_err(|_| Error::Refused("held is the UUID of an asset, or unknown".into()))?.to_string()) };
        let reason = why_not(store.as_deref(), &Question { uuid, source: source.clone(), path: path.clone() })?;
        Ok(json!({"asset": asset, "may_go": reason.is_none(), "reason": reason}))
    };
    Ok(json!({"answers": assets.iter().map(answer).collect::<Result<Vec<Value>>>()?}))
}

/// Gives the names of the owner's list. Empty: the owner made none.
fn named() -> Vec<String> {
    std::env::var(LIFTED_BY).unwrap_or_default().split(',').map(str::trim).filter(|name| !name.is_empty()).map(String::from).collect()
}

/// Tells whether this person may lift a hold. A name is what somebody typed, and everybody can read the names in the history: the
/// Tap has no users. So the caller decides: it has to be one whose role has the tier of the rights (roles.rs, #161), which is
/// this computer with the token as delivered. An owner who made a list of names narrows it to them.
fn check_may_lift(by: &str, why: &str) -> Result<()> {
    if !crate::roles::authority(Some(why))?.may_edit(Tier::Rights) {
        return Err(Error::Refused("the role of this caller may not lift a hold: it has no rights tier".into()));
    }
    let names = named();
    if names.is_empty() || names.iter().any(|name| name == by.trim()) { Ok(()) } else { Err(Error::Refused(format!("this person may not lift a hold ({LIFTED_BY})"))) }
}

/// Changes the state of an asset. Gives its life, and why the ledger did not take it, when it did not.
pub fn set_state(store: &Store, uuid: &str, state: State, declaration: &Declaration) -> Result<Value> {
    let mut life = store.set_state(uuid, state, declaration)?;
    note_in_ledger(&mut life, &format!("state-{}", state.name().replace('_', "-")));
    Ok(life)
}

/// Writes a change that is done into the ledger. When that fails, the change stays, and the answer and the log tell it.
fn note_in_ledger(life: &mut Value, code: &str) {
    if let Err(error) = record(life["uuid"].as_str().unwrap_or_default(), code) {
        wbs_log::warn("catalogue", &format!("{code}: {error}"));
        life["ledger_error"] = json!(error.to_string());
    }
}

/// Puts a hold on an asset, or on the file at `path`, which is registered first. Everybody may.
pub fn place(store: &Store, uuid: Option<&str>, path: Option<PathBuf>, declaration: &Declaration) -> Result<Value> {
    let asset = crate::register_known(store, uuid, path.as_deref())?;
    let hold = store.place_hold(&asset, declaration)?;
    let mut life = store.life(&asset)?;
    note_in_ledger(&mut life, &format!("{PLACED}{hold}"));
    // The ledger was read before this hold. Else nobody misses it when the database goes while this program runs.
    if let Some(open) = OPEN.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        open.holds.insert(hold.clone(), asset.clone());
    }
    life["hold"] = json!(hold);
    Ok(life)
}

/// Lifts a hold, when this person and this caller may. It is written into the ledger first: when that fails, the hold stays.
pub fn lift(store: &Store, hold: &str, declaration: &Declaration) -> Result<Value> {
    check_may_lift(&declaration.by, &declaration.why)?;
    let hold = Uuid::parse_str(hold.trim()).map_err(|_| Error::Refused("hold is the UUID of a hold".into()))?.to_string();
    let code = format!("{LIFTED}{hold}");
    let lost = lost(Some(store))?.get(&hold).cloned();
    if let Some(asset) = &lost {
        record(asset, &code)?;
    }
    let answer = match &lost {
        Some(asset) => json!({"uuid": asset, "hold": hold, "was_lost": true}),
        None => store.life(&store.lift_hold(&hold, declaration, |asset| record(asset, &code))?)?,
    };
    if let Some(open) = OPEN.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        open.holds.remove(&hold);
    }
    Ok(answer)
}

/// Gives the active holds and the files of the held assets that are not where they were: `{active, lost, ledger_unreadable, may_be_lifted,
/// lifted_by, files}`. `may_be_lifted` is false while no caller can have the rights tier: the Tap has no token and the owner
/// gave no roles. `lifted_by` is the owner's list of names, empty when every name is taken.
pub fn holds() -> Result<Value> {
    let roles = crate::roles::status();
    let may_be_lifted = roles["has_token"] == json!(true) || roles["from"] == json!("file");
    let store = if file().exists() { Some(store()?) } else { None };
    let lost: Vec<Value> = lost(store.as_deref())?.into_iter().map(|(hold, asset)| json!({"hold": hold, "asset": asset})).collect();
    let (active, files) = match &store {
        Some(store) => (store.active_holds()?, store.held_files()?),
        None => (json!([]), json!({"assets": 0, "without_file": [], "files": [], "complete": true})),
    };
    Ok(json!({"active": active, "lost": lost, "ledger_unreadable": open_in_ledger()?.unreadable, "may_be_lifted": may_be_lifted, "lifted_by": named(), "files": files}))
}

/// Tells what became of one place: in the log always, in the ledger when the file is not there.
fn tell(difference: &Difference) {
    let (outcome, code) = match difference.now {
        Place::There if difference.before.is_none() => return,
        Place::There => return wbs_log::information("catalogue", &format!("a held file is there again: {}", difference.path)),
        Place::Missing => (Outcome::Missing, None),
        Place::FolderAbsent => (Outcome::Missing, Some("folder-absent".to_string())),
        Place::Replaced => (Outcome::Replaced, None),
        Place::Unreadable => (Outcome::Unreadable, None),
    };
    wbs_log::warn("catalogue", &format!("a file under a legal hold is not as it was ({}): {}", difference.now.name(), difference.path));
    let Ok(asset) = Uuid::parse_str(&difference.asset) else { return };
    let entry = Entry { outcome: Some(outcome), place: Some(place_of(difference.path.as_ref())), code, ..Entry::new(Event::Checked, asset, ActorKind::Program, PROGRAM) };
    if let Err(error) = ledger().record(&entry) {
        wbs_log::warn("catalogue", &format!("the asset ledger did not take what became of a held file: {error}"));
    }
}

/// Looks at every file of the held assets now, and tells what is not as it was.
pub fn look(store: &Store) -> Result<()> {
    store.check_held_files()?.iter().for_each(tell);
    Ok(())
}

/// Looks for ever, once in an hour. It has a connection of its own and makes no database.
pub fn run() {
    let mut wait = FIRST_LOOK;
    loop {
        std::thread::sleep(wait);
        wait = BETWEEN_LOOKS;
        if !file().exists() {
            continue;
        }
        if let Err(error) = open().and_then(|store| look(&store)) {
            wbs_log::warn("catalogue", &format!("the files under a legal hold were not looked at: {error}"));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
