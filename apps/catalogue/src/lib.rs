// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The asset catalogue of the Tap: what is known of each recording, apart from its audio
//! (WardBeckSystems/WBSps.ca-Site-building-tools#140). The crate wbs-asset-catalogue does the work; this one has the
//! routes and the thread of the write-back queue. The database is catalogue.sqlite beside the log.
//!
//! ```text
//! GET  /api/catalogue                    {state, assets, write_back, data_types, profiles}: no metadata, as every
//!                                        control protocol reads it
//! GET  /api/catalogue?uuid=…             the asset with its files and values
//! GET  /api/catalogue?search=words       {found: [{uuid, entry_id, data_type, language, text}]}; &language= &data_type= &limit=
//! GET  /api/catalogue?identifier=<value>  {assets: [uuid]}: the assets that have exactly this identifier, such as a house
//!                                        number; &scheme=<label>: only with this scheme
//! GET  /api/catalogue?lineage=<uuid>     {relations, ancestors, descendants, complete}: the relations from both ends
//! GET  /api/catalogue?address=<urn:uuid:…>  {address, uuid, state, files: [{path, from, tier?}], reason, away, absent, not_asked}: which file
//!                                        has the address now, wherever it was moved to
//! GET  /api/catalogue?affected=1         {sources: [{uuid, faults}], affected, count, complete, without_identity, not_known}:
//!                                        everything that a quarantined or damaged recording affects; &limit= &offset=
//! GET  /api/catalogue?affected=<uuid>    {count, complete, affected: [{uuid, steps, source, through, in_catalogue, files}]}:
//!                                        the same for one asset, whatever its state
//! GET  /api/catalogue?assets=<offset>    {assets: [{uuid, role, revision, changed_at}]}, the last changed one first; &limit=
//! GET  /api/catalogue?reconcile=<uuid>   {planned: [{planned, as_run, matched_by, late_seconds, longer_seconds}], not_planned}:
//!                                        the plan of the asset beside what was published; &tolerance=<seconds>
//! GET  /api/catalogue?provider=1         {provider}: who provides the EBUCore documents, or null
//! GET  /api/catalogue?broadcast_day=…    {dates: [{uuid, entry_id, kind, broadcast_day, date, time}]}: that day in its order
//! GET  /api/catalogue?queue=1            {queue: [{path, uuid, state, revision, attempts, message, changed_at}]}
//! GET  /api/catalogue?sidecars=1         {folders, sidecars}: where sidecars are written, and the state of each (sidecars.rs)
//! GET  /api/catalogue?sidecar=<path>     {sidecar_sha256, differences, not_read, …}: the sidecar beside this recording, compared with
//!                                        the catalogue
//! GET  /api/catalogue?fields=1           {data_types: [{name, tier, fields: [{field, tier}]}], stacks: [{field, tier}]}: the tier of every field
//! GET  /api/catalogue?roles=1            {roles, callers, from, has_token, error}: who may do a privileged action
//! GET  /api/catalogue?export=<offset>&reason=…  {schema, count, next, provider, profiles, left_out, assets}: the records of the
//!                                        catalogue as one JSON (JavaScript Object Notation) document, with the rights and every name: a
//!                                        privileged action of a role that has every tier; &limit= (200, at most 1000); `next` is the
//!                                        offset of the next part
//! GET  /api/catalogue?history=<uuid>     {history: [{record, uuid, entry_id, data_type, action, tiers, old, new, revision, changed_at,
//!                                        authority, caller, role, client, declared_name, source_kind, reason}]}, the newest first: every
//!                                        change of the technical and the rights tier; 1: of all assets; &before=<record> &limit=
//! GET  /api/catalogue?propagate=<uuid>&data_type=…  {plan, complete, needs, not_passed_on, count, files, changes, unchanged_count, unchanged}:
//!                                        what a correction of this asset would change in everything made from it, and what stays and
//!                                        why; &delivered=1: also in what was delivered; &limit= &offset=
//! GET  /api/catalogue?lifecycle=<uuid> {state, may_become, history, held, reason, holds, hold_history}: who, when and why
//! GET  /api/catalogue?purge=<offset>     {count, candidates: [{uuid, since, by, why, held, files}]}: a list for a person; &limit=
//! GET  /api/catalogue?holds=1            {active, lost, may_be_lifted, lifted_by, files}: the legal holds, and the held files that are gone
//! GET  /api/catalogue?held=<uuid,…>      {answers: [{asset, may_go, reason}]}: may a file be deleted, moved or replaced?
//!                                        &source=<uuid>&path=; `unknown`: the file does not say which asset it is
//! GET  /api/catalogue/ebucore?uuid=…     the EBUCore XML (Extensible Markup Language) document; &form=rdf: as linked data,
//!                                        RDF (Resource Description Framework); &data_types=titles,languages: XML with these
//!                                        data types only, never rights
//! GET, POST /api/catalogue/unregistered: the media files that the catalogue does not know (unregistered.rs)
//! GET, POST /api/catalogue/takes, /categories (takes.rs), /music, /alike (listener.rs), /tiers (tiers.rs)
//! POST /api/catalogue {"action": "register", path | uuid}
//!                     {"action": "add",      uuid, data_type, value, source?, revision?, privileged?}
//!                     {"action": "change",   uuid, entry_id, value, source?, revision?, privileged?}
//!                     {"action": "remove",   uuid, entry_id, source?, revision?, privileged?}
//!                     {"action": "import",   uuid, xml, source?, revision?, privileged?}
//!                     {"action": "propagate", uuid, data_type, plan, delivered?, source?, privileged?}   does what the preview with this
//!                                        plan shows; 409 when anything changed since
//!                     {"action": "inheritance", uuid, data_type, kind?, local, revision?, privileged?}   local true: no correction changes
//!                                        this field of the asset; false: the next one does
//!                     {"action": "import_catalogue", document, privileged}   the assets of an export of a catalogue that this one
//!                                        does not have; one that is there stays as it is: {assets, added, entries, already_there, not_kept}
//!                     {"action": "deleted",  uuid}                       a person deleted the files of this purge candidate: the asset
//!                                        ledger gets `deleted`, and the scrubber does not report them as missing (trail.rs)
//!                     {"action": "archive",  uuid}                       an export becomes archived, for good
//!                     {"action": "clip_parts", clip, source?}            each piece of the virtual clip of this record becomes a part of
//!                                        its recording: {clip, parts: [{asset, entry_id, position, known}], not_kept}
//!                     {"action": "measured", uuid}                       the loudness in the stored profile of the audio of this asset
//!                                        becomes its `loudness` (measured.rs); the request carries no reading
//!                     {"action": "profile",  name, data_types | null}    null removes it
//!                     {"action": "file_profile", path, profile | null}   null: nothing is written to the file any more
//!                     {"action": "retry",    path}
//!                     {"action": "sidecar_folder", folder, profile | null}   writes a sidecar beside each archived recording there;
//!                                        null: no more
//!                     {"action": "sidecar_import", path, sidecar_sha256, choices?, revision?, privileged?}   what is empty is filled;
//!                                        choices: {titles: "add" | "replace"}
//!                     {"action": "sidecar_fill", folder, offset?, limit?, privileged?}   the same for each sidecar in a folder
//!                     {"action": "sidecar_accept", path, sidecar_sha256}   lets the catalogue write over this sidecar
//!                     {"action": "provider", provider | null}           who provides the documents; null: nobody
//!                     {"action": "state",    uuid, state, by, why}       the next state of an asset
//!                     {"action": "hold",     uuid | path, by, why}       a legal hold; everybody may place one
//!                     {"action": "lift",     hold, by, why}              only from a caller whose role has the rights tier (roles.rs):
//!                                        this computer with the token; WBS_HOLD_LIFTED_BY narrows it to names
//!                     {"action": "look_at_held"}                        looks now whether the held files are there
//! ```
//! Each registration and each change of an asset is an entry of the asset ledger, with no name and no value in it (trail.rs).
//! `privileged` is `{"reason": "…"}`: the only way to change a field of the technical or the rights tier (roles.rs).
//! The version stacks and the comparison of two recordings are `/api/catalogue/stacks`: stacks.rs.
//! The review notes have a route of their own, /api/catalogue/notes (notes.rs).
//! So has the Audio Definition Model of a recording, /api/catalogue/adm (audio_definition_model.rs).
//! The picker of terms, and what the lists say of a term, are /api/catalogue/terms (terms.rs).
//!
//! 400: a wrong request. 404: no such asset. 409: somebody else changed the asset. 503: the database is locked or damaged.
//!
//! Every call runs on a thread of the HTTP (HyperText Transfer Protocol) pool, and the queue on its own. None is near the audio.

mod address;
mod affected;
mod audio_definition_model;
mod holds;
mod listener;
mod notes;
mod plugin;
mod queue;
mod roles;
mod sidecars;
mod stacks;
mod takes;
mod measured;
mod terms;
mod tiers;
mod trail;
mod unregistered;

pub use plugin::plug;

use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use wbs_asset_catalogue::types::lifecycle::State;
use wbs_asset_catalogue::types::people::Party;
use wbs_asset_catalogue::types::DATA_TYPES;
use wbs_asset_catalogue::{Authority, Correction, DataType, Declaration, Edit, Error, Result, Search, Source, Store, Tier};
use wbs_plugin::reply::query_value;

/// The route of the catalogue, as the guard of the Tap and the asset ledger know it.
const ROUTE: &str = "/api/catalogue";
/// The most assets that a correction reaches whose change the asset ledger gets one by one.
const MOST_REACHED: usize = 1000;
/// The most seconds between a planned event and a publication that does not name it, when the request does not say it.
const RECONCILE_TOLERANCE: u32 = 1800;

/// Gives the path of the database, beside the log.
fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("catalogue.sqlite")
}

/// Opens the database. Its folder is made first: the log can still be missing.
fn open() -> Result<Store> {
    let path = file();
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|error| Error::Storage(format!("{}: {error}", folder.display())))?;
    }
    Store::open(&path)
}

/// Does the moves between the storage tiers that wait, on this thread. Why: a test of the host does not start the plugins.
pub fn move_all() -> Result<()> {
    open().and_then(|store| tiers::run_all(&store))
}

/// Gives the store of the routes, opened at the first call. A failure is not kept: the next call tries again.
fn store() -> Result<Arc<Store>> {
    static STORE: Mutex<Option<Arc<Store>>> = Mutex::new(None);
    let mut kept = STORE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(store) = kept.as_ref() {
        return Ok(store.clone());
    }
    let store = Arc::new(open().inspect_err(|error| wbs_log::log_limited(wbs_log::Level::Warn, "catalogue", "open", Duration::from_secs(600), &format!("{}: {error}", file().display())))?);
    *kept = Some(store.clone());
    Ok(store)
}

/// Gives the state of the catalogue, with no metadata in it.
fn status() -> Value {
    let read = || {
        // The control protocols ask for the state many times: that alone does not make a database.
        if !file().exists() {
            return Ok((json!({"assets": 0, "write_back": {}}), json!([])));
        }
        let store = store()?;
        Ok((store.counts()?, store.profiles()?))
    };
    let data_types: Vec<Value> = DATA_TYPES.iter().map(|data_type| json!({"name": data_type.name, "tier": data_type.tier.name(), "elements": data_type.elements, "editable": Authority::Operator.may_edit(data_type.tier)})).collect();
    match read() {
        Ok::<_, Error>((counts, profiles)) => json!({"state": "ready", "assets": counts["assets"], "write_back": counts["write_back"], "data_types": data_types, "profiles": profiles}),
        Err(error) => json!({"state": "unavailable", "error": error.to_string(), "data_types": data_types}),
    }
}

/// Reads a number from the query. It is `otherwise` when it is not there.
fn number(query: &str, key: &str, otherwise: u32) -> Result<u32> {
    query_value(query, key).map_or(Ok(otherwise), |text| text.trim().parse().map_err(|_| Error::Refused(format!("{key} is a whole number"))))
}

/// Gives what every bad recording affects (`1`), or what the asset `which` does.
fn affected(which: &str, query: &str) -> Result<Value> {
    let (offset, limit) = (number(query, "offset", 0)? as usize, number(query, "limit", 1000)? as usize);
    let store = store()?;
    if which == "1" { affected::of_every_fault(&store, offset, limit) } else { store.affected(&[which.to_string()], offset, limit) }
}

/// Gives what a correction of the asset would change in everything that was made from it.
fn preview(uuid: &str, query: &str) -> Result<Value> {
    let data_type = query_value(query, "data_type").ok_or_else(|| Error::Refused("data_type is what is to be corrected, such as titles".into()))?;
    let with_delivered = match query_value(query, "delivered").as_deref() {
        None | Some("0") => false,
        Some("1") => true,
        Some(_) => return Err(Error::Refused("delivered is 1 or 0".into())),
    };
    store()?.preview(Correction { uuid, data_type: &data_type, with_delivered }, number(query, "offset", 0)? as usize, number(query, "limit", 100)? as usize)
}

/// Gives the records of an asset, or of all of them (`1`).
fn history(which: &str, query: &str) -> Result<Value> {
    let before = query_value(query, "before").map(|text| text.trim().parse().map_err(|_| Error::Refused("before is the number of a record".into()))).transpose()?;
    Ok(json!({"history": store()?.history(Some(which).filter(|which| *which != "1"), before, number(query, "limit", 50)?)?}))
}

/// Checks that the caller may read and write every tier, for this reason. Why: the records of the whole catalogue have the rights and
/// the names of people who did not agree to be named.
fn check_every_tier(reason: &str) -> Result<()> {
    let authority = roles::authority(Some(reason))?;
    match Tier::ALL.into_iter().find(|tier| !authority.may_edit(*tier)) {
        Some(tier) => Err(Error::Refused(format!("the records of the whole catalogue are not for this caller: its role does not have the {} tier", tier.name()))),
        None => Ok(()),
    }
}

/// Gives a part of the records of the catalogue as one document, and writes each asset of it into the asset ledger as read.
fn export(query: &str) -> Result<Value> {
    let reason = query_value(query, "reason").ok_or_else(|| Error::Refused("reason says why the records of the whole catalogue are read: they have the rights and every name. The document of one asset that may leave is /api/catalogue/ebucore".into()))?;
    check_every_tier(&reason)?;
    let document = store()?.export_whole(number(query, "export", 0)?, number(query, "limit", 0)?)?;
    let assets = document["assets"].as_array().map_or(0, Vec::len);
    for asset in document["assets"].as_array().into_iter().flatten() {
        trail::accessed(ROUTE, asset["uuid"].as_str().unwrap_or_default(), "catalogue-export");
    }
    wbs_log::information("catalogue", &format!("export of {assets} assets from {}", document["offset"]));
    Ok(document)
}

/// Gives every field of every data type with its tier.
fn fields() -> Value {
    let of_type = |data_type: &DataType| {
        let fields: Vec<Value> = data_type.every_field().into_iter().map(|(field, tier)| json!({"field": field, "tier": tier})).collect();
        json!({"name": data_type.name, "tier": data_type.tier, "fields": fields})
    };
    let stacks: Vec<Value> = wbs_asset_catalogue::fields_of_a_stack().into_iter().map(|(field, tier)| json!({"field": field, "tier": tier})).collect();
    json!({"data_types": DATA_TYPES.iter().map(of_type).collect::<Vec<_>>(), "stacks": stacks})
}

/// Answers the questions about the states and the holds. None: the query is another question.
fn read_life(query: &str) -> Option<Result<Value>> {
    let asked = |key: &str| query_value(query, key);
    if let Some(assets) = asked("held") {
        Some(holds::may_go(&assets, asked("source"), asked("path")))
    } else if let Some(uuid) = asked("lifecycle") {
        Some(store().and_then(|store| store.life(&uuid)))
    } else if asked("purge").is_some() {
        Some((|| store()?.purge_candidates(number(query, "purge", 0)? as usize, number(query, "limit", 50)? as usize))())
    } else if asked("holds").is_some() {
        Some(holds::holds())
    } else {
        None
    }
}

/// Answers GET /api/catalogue.
fn read(query: &str) -> Result<Value> {
    if let Some(answer) = read_life(query) {
        answer
    } else if let Some(uuid) = query_value(query, "uuid") {
        store()?.asset(&uuid)
    } else if let Some(uuid) = query_value(query, "lineage") {
        store()?.lineage(&uuid)
    } else if let Some(text) = query_value(query, "address") {
        // A question where a file is does not make a database.
        address::resolve(text.trim(), if file().exists() { store().map(Some) } else { Ok(None) })
    } else if let Some(which) = query_value(query, "affected") {
        affected(which.trim(), query)
    } else if let Some(words) = query_value(query, "search") {
        let search = Search { words, language: query_value(query, "language"), data_type: query_value(query, "data_type"), limit: number(query, "limit", 0)? };
        Ok(json!({"found": store()?.search(&search)?}))
    } else if let Some(value) = query_value(query, "identifier") {
        Ok(json!({"assets": store()?.assets_with_identifier(&value, query_value(query, "scheme").as_deref())?}))
    } else if query_value(query, "assets").is_some() {
        Ok(json!({"assets": store()?.assets(number(query, "assets", 0)?, number(query, "limit", 50)?)?}))
    } else if let Some(uuid) = query_value(query, "reconcile") {
        store()?.reconcile(&uuid, f64::from(number(query, "tolerance", RECONCILE_TOLERANCE)?))
    } else if query_value(query, "provider").is_some() {
        Ok(json!({"provider": store()?.provider()?}))
    } else if let Some(day) = query_value(query, "broadcast_day") {
        Ok(json!({"dates": store()?.broadcast_day(&day)?}))
    } else if query_value(query, "sidecars").is_some() {
        Ok(store()?.sidecars()?)
    } else if let Some(path) = query_value(query, "sidecar") {
        store()?.compare_sidecar(Path::new(&path))
    } else if query_value(query, "fields").is_some() {
        Ok(fields())
    } else if query_value(query, "roles").is_some() {
        Ok(roles::status())
    } else if query_value(query, "export").is_some() {
        export(query)
    } else if let Some(which) = query_value(query, "history") {
        history(which.trim(), query)
    } else if let Some(uuid) = query_value(query, "propagate") {
        preview(uuid.trim(), query)
    } else if query_value(query, "queue").is_some() {
        Ok(json!({"queue": store()?.write_backs()?}))
    } else {
        Ok(status())
    }
}

/// Gives the EBUCore document of the asset in the query, as `form` says.
fn ebucore(query: &str) -> Result<String> {
    let uuid = query_value(query, "uuid").ok_or_else(|| Error::Refused("uuid is the UUID of an asset".into()))?;
    // query_value takes an empty value for an absent one. Here that would give the whole document, with the rights.
    if query.split('&').any(|part| part == "data_types" || part.starts_with("data_types=")) {
        let names = query_value(query, "data_types").unwrap_or_default();
        let names: Vec<String> = names.split(',').map(|name| name.trim().to_string()).collect();
        let document = store()?.ebucore_of(&uuid, &names)?;
        trail::accessed("/api/catalogue/ebucore", &uuid, "ebucore-document");
        return Ok(document);
    }
    let (document, code) = match query_value(query, "form").as_deref() {
        None | Some("xml") => (store()?.ebucore(&uuid)?, "ebucore-document"),
        Some("rdf") => (store()?.ebucore_linked_data(&uuid)?, "ebucore-linked-data"),
        Some(_) => return Err(Error::Refused("form is xml or rdf".into())),
    };
    trail::accessed("/api/catalogue/ebucore", &uuid, code);
    Ok(document)
}

/// The wish to do a privileged action. Why its own object: nobody asks for one by accident.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Privileged {
    reason: String,
}

/// The body of a POST. A wrong name or a missing value is refused with its name.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Register { path: Option<PathBuf>, uuid: Option<String> },
    Add { uuid: String, data_type: String, value: Value, source: Option<Source>, revision: Option<i64>, privileged: Option<Privileged> },
    Change { uuid: String, entry_id: i64, value: Value, source: Option<Source>, revision: Option<i64>, privileged: Option<Privileged> },
    Remove { uuid: String, entry_id: i64, source: Option<Source>, revision: Option<i64>, privileged: Option<Privileged> },
    Import { uuid: String, xml: String, source: Option<Source>, revision: Option<i64>, privileged: Option<Privileged> },
    /// `plan` is that of the preview. `delivered` as in the preview: also what was delivered.
    Propagate { uuid: String, data_type: String, plan: String, #[serde(default)] delivered: bool, source: Option<Source>, privileged: Option<Privileged> },
    /// `local` has no default: a request that forgot it must not open a field.
    Inheritance { uuid: String, data_type: String, kind: Option<String>, local: bool, revision: Option<i64>, privileged: Option<Privileged> },
    Archive { uuid: String },
    /// `clip` is the written record of a virtual clip.
    ClipParts { clip: Value, source: Option<Source> },
    /// The audio of the asset has a stored profile: its loudness is kept. No reading is in the request.
    Measured { uuid: String },
    /// The privileged action has no default: the document sets every tier.
    ImportCatalogue { document: Value, privileged: Privileged },
    Deleted { uuid: String },
    Profile { name: String, data_types: Option<Vec<String>> },
    FileProfile { path: String, profile: Option<String> },
    Retry { path: String },
    /// A `Value`, so that a request that forgot the provider does not remove it.
    Provider { provider: Value },
    State { uuid: String, state: State, by: String, why: String },
    Hold { uuid: Option<String>, path: Option<PathBuf>, by: String, why: String },
    Lift { hold: String, by: String, why: String },
    LookAtHeld {},
    /// A `Value`, so that a request that forgot the profile does not switch the sidecars off.
    SidecarFolder { folder: PathBuf, profile: Value },
    SidecarImport(sidecars::Import),
    SidecarFill(sidecars::Fill),
    SidecarAccept { path: PathBuf, sidecar_sha256: String },
}

/// Gives the edit of a person at a page. Without a source of its own it is `kind`, with no name: nobody declared one.
fn edit(kind: &str, source: Option<Source>, revision: Option<i64>, privileged: Option<Privileged>) -> Result<Edit> {
    let authority = roles::authority(privileged.as_ref().map(|privileged| privileged.reason.as_str()))?;
    Ok(Edit { source: source.unwrap_or_else(|| Source::of(kind)), authority, revision })
}

/// Registers a file by its path, or an asset with no file by its UUID (Universally Unique Identifier).
fn register(store: &Store, path: Option<&Path>, uuid: Option<&str>) -> Result<Value> {
    match (path, uuid) {
        (Some(path), None) => trail::register_file(ROUTE, store, path),
        (None, Some(uuid)) => trail::register_asset(ROUTE, store, uuid),
        _ => Err(Error::Refused("register has a path or a uuid".into())),
    }
}

/// Gives the UUID of an asset that is there, or of the file at `path`, which is registered first.
fn register_known(store: &Store, uuid: Option<&str>, path: Option<&Path>) -> Result<String> {
    match (uuid, path) {
        (Some(uuid), None) => Ok(uuid.to_string()),
        (None, Some(path)) => Ok(trail::register_file(ROUTE, store, path)?["uuid"].as_str().unwrap_or_default().to_string()),
        _ => Err(Error::Refused("hold has a uuid or a path".into())),
    }
}

/// Declares who provides the documents. Null: nobody.
fn set_provider(store: &Store, provider: Value) -> Result<()> {
    let provider: Option<Party> = serde_json::from_value(provider).map_err(|error| Error::Refused(error.to_string()))?;
    store.set_provider(provider.as_ref())
}

impl Request {
    /// Gives the code of the change in the asset ledger. None: the action changes no value of an asset, or writes its own entry.
    fn ledger_code(&self) -> Option<String> {
        match self {
            Request::Add { data_type, .. } => Some(format!("added-{data_type}")),
            Request::Change { .. } => Some("changed-value".into()),
            Request::Remove { .. } => Some("removed-value".into()),
            Request::Import { .. } => Some("imported-ebucore".into()),
            Request::Propagate { data_type, .. } => Some(format!("corrected-{data_type}")),
            Request::Inheritance { data_type, local, .. } => Some(format!("{}-{data_type}", if *local { "local" } else { "inherited" })),
            Request::Archive { .. } => Some("archived".into()),
            Request::Measured { .. } => Some("measured-loudness".into()),
            Request::SidecarImport(_) => Some("imported-sidecar".into()),
            _ => None,
        }
    }
}

/// Puts the assets of a document of another catalogue into this one, and each new one into the asset ledger.
fn import_catalogue(store: &Store, document: &Value, reason: &str) -> Result<Value> {
    check_every_tier(reason)?;
    let mut answer = store.import_whole(document)?;
    trail::imported(ROUTE, &mut answer);
    Ok(answer)
}

/// Keeps a virtual clip as parts of its recordings, and writes each recording that got a part into the asset ledger.
fn clip_parts(store: &Store, clip: &Value, edit: &Edit) -> Result<Value> {
    let mut answer = store.keep_clip_as_parts(clip, edit)?;
    let added = answer["parts"].as_array().into_iter().flatten().filter(|part| part["known"] == false);
    let mut reached: Vec<String> = added.filter_map(|part| part["asset"].as_str().map(String::from)).collect();
    reached.dedup();
    trail::corrected(ROUTE, &mut answer, &reached, "added-parts");
    Ok(answer)
}

/// Does a correction, and writes each asset that it reached into the asset ledger: the plan of before names them.
fn propagate(store: &Store, correction: Correction, plan: &str, edit: &Edit) -> Result<Value> {
    let seen = store.preview(Correction { uuid: correction.uuid, data_type: correction.data_type, with_delivered: correction.with_delivered }, 0, MOST_REACHED)?;
    let reached: Vec<String> = seen["changes"].as_array().into_iter().flatten().filter_map(|change| change["uuid"].as_str().map(String::from)).collect();
    let code = format!("corrected-{}", correction.data_type);
    let mut answer = store.propagate(correction, plan, edit)?;
    trail::corrected(ROUTE, &mut answer, &reached, &code);
    Ok(answer)
}

/// Does POST /api/catalogue.
fn post(fields: Map<String, Value>) -> Result<Value> {
    let action = fields.get("action").and_then(Value::as_str).unwrap_or_default().to_string();
    let request: Request = serde_json::from_value(Value::Object(fields)).map_err(|error| Error::Refused(error.to_string()))?;
    let store = store()?;
    let nothing = |()| json!({"done": true});
    let code = request.ledger_code();
    let mut answer = match request {
        Request::Register { path, uuid } => register(&store, path.as_deref(), uuid.as_deref()),
        Request::Add { uuid, data_type, value, source, revision, privileged } => store.add(&uuid, &data_type, &value, &edit("operator", source, revision, privileged)?),
        Request::Change { uuid, entry_id, value, source, revision, privileged } => store.change(&uuid, entry_id, &value, &edit("operator", source, revision, privileged)?),
        Request::Remove { uuid, entry_id, source, revision, privileged } => store.remove(&uuid, entry_id, &edit("operator", source, revision, privileged)?),
        Request::Import { uuid, xml, source, revision, privileged } => store.import_ebucore(&uuid, &xml, &edit("import", source, revision, privileged)?).map(|(imported, asset)| json!({"imported": imported, "asset": asset})),
        Request::Propagate { uuid, data_type, plan, delivered, source, privileged } => {
            propagate(&store, Correction { uuid: &uuid, data_type: &data_type, with_delivered: delivered }, &plan, &edit("operator", source, None, privileged)?)
        }
        Request::Inheritance { uuid, data_type, kind, local, revision, privileged } => store.set_inheritance(&uuid, &data_type, kind.as_deref(), local, &edit("operator", None, revision, privileged)?),
        Request::Archive { uuid } => store.archive(&uuid),
        Request::ClipParts { clip, source } => clip_parts(&store, &clip, &edit("operator", source, None, None)?),
        Request::Measured { uuid } => measured::keep(&store, &wbs_audio_profile::profile_folder(&wbs_log::log_path()), &uuid),
        Request::ImportCatalogue { document, privileged } => import_catalogue(&store, &document, &privileged.reason),
        Request::Deleted { uuid } => trail::declare_deleted(ROUTE, &store, &uuid),
        Request::Profile { name, data_types: Some(data_types) } => store.set_profile(&name, &data_types).map(nothing),
        Request::Profile { name, data_types: None } => store.remove_profile(&name).map(nothing),
        Request::FileProfile { path, profile } => store.set_file_profile(&path, profile.as_deref()).map(nothing),
        Request::Retry { path } => store.retry_write_back(&path).map(nothing),
        Request::Provider { provider } => set_provider(&store, provider).map(nothing),
        Request::State { uuid, state, by, why } => holds::set_state(&store, &uuid, state, &Declaration { by, why }),
        Request::Hold { uuid, path, by, why } => holds::place(&store, uuid.as_deref(), path, &Declaration { by, why }),
        Request::Lift { hold, by, why } => holds::lift(&store, &hold, &Declaration { by, why }),
        Request::LookAtHeld {} => holds::look(&store).and_then(|()| holds::holds()),
        Request::SidecarFolder { folder, profile } => sidecars::set_folder(&store, &folder, &profile).map(nothing),
        Request::SidecarImport(request) => request.run(&store),
        Request::SidecarFill(request) => request.run(&store).map(|mut answer| {
            trail::filled(ROUTE, &mut answer);
            answer
        }),
        Request::SidecarAccept { path, sidecar_sha256 } => store.accept_sidecar(&path, &sidecar_sha256).map(nothing),
    }?;
    if let Some(code) = code {
        trail::changed(ROUTE, &mut answer, &code);
    }
    // The UUID and not the values: names and rights do not belong in the log.
    wbs_log::information("catalogue", &format!("{action} {}", answer["uuid"].as_str().or_else(|| answer["asset"]["uuid"].as_str()).unwrap_or_default()));
    queue::wake();
    Ok(answer)
}

#[cfg(test)]
mod address_tests;
#[cfg(test)]
pub(crate) mod tests;
