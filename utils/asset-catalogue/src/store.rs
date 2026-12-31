// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The database: opening it, the assets with their files, and the edits.
//!
//! Each `Store` has one connection. Two stores, in one program or in two, may work on the same file: the database is in
//! the WAL (Write-Ahead Log) mode, so a reader never waits, and a second writer waits up to `PATIENCE`.

use crate::entry::{DataType, EntryRow, Tier};
use crate::error::{refused, Error, Result};
use crate::fields::changed_tiers;
use crate::history::{self, Change};
use crate::roles::Privilege;
use crate::shared::check_optional;
use crate::types::DATA_TYPES;
use crate::wave::WaveFile;
use crate::{inheritance, migrations, write_back};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// How long a call waits for another writer before it gives `Error::Busy`.
const PATIENCE: Duration = if cfg!(test) { Duration::from_millis(400) } else { Duration::from_secs(5) };
/// The time now, as SQLite writes it: `2026-12-30T23:15:00.123Z`.
pub(crate) const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";
/// The most assets in one answer of `assets`.
const MOST_ASSETS: u32 = 200;

/// Where a value comes from. A name is personal data: it is shown here and goes into no file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// `operator` (a person typed it), `file` (read from the asset's file), `import` (from a document), `measurement`.
    pub kind: String,
    /// Who or what, when it is declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The document or the program, when it is declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
}

impl Source {
    pub const KINDS: [&'static str; 4] = ["operator", "file", "import", "measurement"];

    pub fn of(kind: &str) -> Source {
        Source { kind: kind.into(), name: None, reference: None }
    }

    /// Gives the number of this source in the database, made when it is new.
    fn save(&self, transaction: &Transaction) -> Result<i64> {
        if !Source::KINDS.contains(&self.kind.as_str()) {
            return refused(format!("source: kind is one of {}", Source::KINDS.join(", ")));
        }
        check_optional("the name of the source", &self.name).and_then(|()| check_optional("the reference of the source", &self.reference)).map_err(Error::Refused)?;
        let known = transaction.query_row("SELECT source_id FROM value_source WHERE kind = ?1 AND name IS ?2 AND reference IS ?3", (&self.kind, &self.name, &self.reference), |row| row.get(0)).optional()?;
        if let Some(source) = known {
            return Ok(source);
        }
        transaction.execute("INSERT INTO value_source (kind, name, reference) VALUES (?1, ?2, ?3)", (&self.kind, &self.name, &self.reference))?;
        Ok(transaction.last_insert_rowid())
    }
}

/// Which tiers an edit may change (WardBeckSystems/WBSps.ca-Site-building-tools#161).
#[derive(Debug, Clone, PartialEq)]
pub enum Authority {
    /// A person at a page: the descriptive tier.
    Operator,
    /// A person who asked for a privileged action, with a reason: the tiers of the role. Every change of it is recorded.
    Privileged(Privilege),
    /// A part of the Tap that knows the value, such as an ingest that read it from the file: every tier.
    System,
}

impl Authority {
    pub fn may_edit(&self, tier: Tier) -> bool {
        match self {
            Authority::Operator => tier == Tier::Descriptive,
            Authority::Privileged(privilege) => privilege.tiers.contains(&tier),
            Authority::System => true,
        }
    }
}

/// Who makes an edit, and on what they saw.
#[derive(Debug, Clone)]
pub struct Edit {
    pub source: Source,
    pub authority: Authority,
    /// The revision of the asset that the editor read. When it is no longer the newest, the edit is a conflict. None: the
    /// edit is made in any case.
    pub revision: Option<i64>,
}

impl Edit {
    /// Tells whether a person declares the value: at a page, or with a document that the person imports.
    fn is_by_person(&self) -> bool {
        self.authority != Authority::System && ["operator", "import"].contains(&self.source.kind.as_str())
    }

    pub fn by_operator() -> Edit {
        Edit { source: Source::of("operator"), authority: Authority::Operator, revision: None }
    }

    pub fn by_system(source: Source) -> Edit {
        Edit { source, authority: Authority::System, revision: None }
    }
}

/// What a registration brought that the catalogue did not have before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Registered {
    pub is_new_asset: bool,
    /// The file is at a place where the catalogue did not know this asset.
    pub is_new_place: bool,
    /// The asset has its checksum from this registration: the file was closed.
    pub is_sealed_now: bool,
    /// The file says that it is an export.
    pub is_export: bool,
    /// What the recipe of the file says that it is: `export`, `repair`, `flac`, `adm`. None: it has no recipe.
    pub make: Option<String>,
}

/// Tells whether the catalogue has a file at `place`.
pub(crate) fn has_place(transaction: &Transaction, place: &str) -> Result<bool> {
    Ok(transaction.query_row("SELECT count(*) FROM asset_file WHERE path = ?1", [place], |row| row.get::<_, i64>(0))? > 0)
}

/// The catalogue in one database file.
pub struct Store {
    connection: Mutex<Connection>,
}

/// Gives the UUID (Universally Unique Identifier) in `text` in its one written form.
pub(crate) fn uuid_of(text: &str) -> Result<String> {
    match Uuid::parse_str(text.trim()) {
        Ok(uuid) if !uuid.is_nil() => Ok(uuid.to_string()),
        _ => refused("uuid is the UUID of an asset"),
    }
}

/// Gives the data type with this name.
pub(crate) fn data_type_of(name: &str) -> Result<&'static DataType> {
    DATA_TYPES.iter().find(|data_type| data_type.name == name).ok_or_else(|| Error::Refused(format!("data_type is one of {}", DATA_TYPES.iter().map(|data_type| data_type.name).collect::<Vec<_>>().join(", "))))
}

/// Opens the database and brings it to the tables of this program.
fn connect(path: &Path, data_types: &[DataType]) -> Result<Connection> {
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(PATIENCE)?;
    // Read before anything is written: a damaged file stays exactly as it is.
    let health: String = connection.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    if health != "ok" {
        return Err(Error::Damaged(health));
    }
    connection.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    // FULL: an edit that was answered is on the disk, also when the power fails.
    // The tests make many small edits, and no power fails there.
    connection.pragma_update(None, "synchronous", if cfg!(test) { "NORMAL" } else { "FULL" })?;
    connection.pragma_update(None, "foreign_keys", true)?;
    migrations::run(&mut connection, data_types)?;
    Ok(connection)
}

impl Store {
    /// Opens the catalogue at `path`, made when there is none. A damaged file is never changed or replaced.
    pub fn open(path: &Path) -> Result<Store> {
        Store::open_with(path, DATA_TYPES)
    }

    /// Does the work of `open` for these data types. Why: a test makes the database of an older program.
    pub(crate) fn open_with(path: &Path, data_types: &[DataType]) -> Result<Store> {
        let started = Instant::now();
        loop {
            match connect(path, data_types) {
                // SQLite does not wait by itself when two programs switch a new database to the WAL mode together.
                Err(Error::Busy) if started.elapsed() < PATIENCE => std::thread::sleep(Duration::from_millis(20)),
                result => return result.map(|connection| Store { connection: Mutex::new(connection) }),
            }
        }
    }

    pub(crate) fn connection(&self) -> MutexGuard<'_, Connection> {
        // A panic inside a transaction rolled it back: the connection is still good.
        self.connection.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Does `work` in one transaction that writes: all of it is kept, or nothing.
    pub(crate) fn write<Good>(&self, work: impl FnOnce(&Transaction) -> Result<Good>) -> Result<Good> {
        let mut connection = self.connection();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let good = work(&transaction)?;
        transaction.commit()?;
        Ok(good)
    }

    /// Does `work` in one transaction that reads: all of it sees the same state.
    pub(crate) fn read<Good>(&self, work: impl FnOnce(&Transaction) -> Result<Good>) -> Result<Good> {
        let mut connection = self.connection();
        let transaction = connection.transaction()?;
        work(&transaction)
    }

    // ── the assets ───────────────────────────────────────────────────────────────────────────────────────────────────

    /// Puts the asset with this UUID into the catalogue, archived. One that is there already stays as it is.
    pub fn register_asset(&self, uuid: &str) -> Result<Value> {
        let uuid = uuid_of(uuid)?;
        self.write(|transaction| {
            transaction.execute(&format!("INSERT INTO asset (uuid, role, registered_at, changed_at) VALUES (?1, 'archived', {NOW}, {NOW}) ON CONFLICT DO NOTHING"), [&uuid])?;
            asset(transaction, &uuid)
        })
    }

    /// Reads the identity in the WAVE file at `path` and puts the asset into the catalogue with this place. The file is
    /// only read.
    ///
    /// The asset is an export only when the file says so (it names its source, and its recipe is an export) and nobody
    /// archived it. Everything else is archived. The same file again, or a copy at another place, gives the same asset.
    ///
    /// The first time that a file names its source, the data types keep it (`Entry::from_source`). What they refuse is in
    /// `not_kept` of the answer, and the asset is registered all the same. So is a technical value of the file that is not
    /// the one in the catalogue: a header can be edited, and to register a file is not a privileged action.
    pub fn register_file(&self, path: &Path) -> Result<Value> {
        self.register_file_told(path).map(|(asset, _)| asset)
    }

    /// Does the work of `register_file`, and tells what of it the catalogue did not have before. Why: the asset ledger gets an
    /// entry for what is new, and none for a file that is registered again (WardBeckSystems/WBSps.ca-Site-building-tools#154).
    pub fn register_file_told(&self, path: &Path) -> Result<(Value, Registered)> {
        let path = path.canonicalize().map_err(|error| Error::NotFound(format!("{}: {error}", path.display())))?;
        let place = path.to_str().ok_or_else(|| Error::Refused(format!("{}: the name is not Unicode text", path.display())))?;
        // Not a pipe or a device: reading one can wait for ever.
        if !path.is_file() {
            return refused(format!("{place}: not a file"));
        }
        let file = WaveFile::read(&path)?;
        let uuid = file.uuid.as_ref().ok_or_else(|| Error::Refused(format!("{place}: the file has no UUID, so it has no identity to keep")))?;
        let role = if file.is_export() { "export" } else { "archived" };
        self.write(|transaction| {
            let known_source: Option<String> = transaction.query_row("SELECT source_uuid FROM asset WHERE uuid = ?1", [uuid], |row| row.get(0)).optional()?.flatten();
            let sql = format!("INSERT INTO asset (uuid, role, audio_sha256, source_uuid, registered_at, changed_at) VALUES (?1, ?2, ?3, ?4, {NOW}, {NOW}) ON CONFLICT DO NOTHING");
            let is_new = transaction.execute(&sql, (uuid, role, &file.audio_sha256, &file.source))? == 1;
            let known: Option<String> = transaction.query_row("SELECT audio_sha256 FROM asset WHERE uuid = ?1", [uuid], |row| row.get(0))?;
            if known.is_some() && file.audio_sha256.is_some() && known != file.audio_sha256 {
                return Err(Error::Conflict(format!("{place}: another file with this UUID has other audio")));
            }
            // A take that was still being written when it was first seen has its checksum now.
            // So has an asset that was first known by its UUID alone, and its role.
            let sql = "UPDATE asset SET audio_sha256 = coalesce(audio_sha256, ?2), source_uuid = coalesce(source_uuid, ?3), role = iif(archived_at IS NULL AND ?4 = 'export', 'export', role) WHERE uuid = ?1";
            transaction.execute(sql, (uuid, &file.audio_sha256, &file.source, role))?;
            // Another asset at the same place: its file is gone from there, and so are its profile and its queue.
            transaction.execute("DELETE FROM asset_file WHERE path = ?1 AND asset_uuid <> ?2", (place, uuid))?;
            let is_new_place = !has_place(transaction, place)?;
            transaction.execute(&format!("INSERT INTO asset_file (path, asset_uuid, seen_at) VALUES (?1, ?2, {NOW}) ON CONFLICT (path) DO UPDATE SET seen_at = excluded.seen_at"), (place, uuid))?;
            // A file that has its checksum now, and had none before, was finished in between: its facts are new.
            let is_finished_now = known.is_none() && file.audio_sha256.is_some();
            let mut not_kept = Vec::new();
            let mut is_changed = keep_facts(transaction, uuid, &file, is_finished_now, &mut not_kept)?;
            // Only the first time that the source is known: what a person removed afterwards does not come back.
            if let (Some(source), None) = (&file.source, &known_source) {
                is_changed |= add_from_source(transaction, uuid, source, &mut not_kept)?;
            }
            // One rule for all that a file gives: a new asset starts at revision 0 with it, as nobody has seen the asset
            // without it. An asset that was there goes up by one, however many values are new.
            if is_changed && !is_new {
                changed(transaction, uuid)?;
            }
            crate::sidecar::queue_asset(transaction, uuid)?;
            let mut asset = asset(transaction, uuid)?;
            if !not_kept.is_empty() {
                asset["not_kept"] = json!(not_kept);
            }
            let told = Registered { is_new_asset: is_new, is_new_place, is_sealed_now: file.audio_sha256.is_some() && (is_new || is_finished_now), is_export: file.is_export(), make: file.recipe["make"].as_str().map(String::from) };
            Ok((asset, told))
        })
    }

    /// Gives the UUID (Universally Unique Identifier) of the asset whose file was registered at `path`. None: no file of
    /// that place is known. It writes nothing.
    pub fn asset_at(&self, path: &Path) -> Result<Option<String>> {
        let Some(place) = path.to_str() else { return Ok(None) };
        self.read(|transaction| Ok(transaction.query_row("SELECT asset_uuid FROM asset_file WHERE path = ?1", [place], |row| row.get(0)).optional()?))
    }

    /// Makes an export an archived asset. From then on nothing writes to its files. There is no way back.
    pub fn archive(&self, uuid: &str) -> Result<Value> {
        let uuid = uuid_of(uuid)?;
        self.write(|transaction| {
            role_of(transaction, &uuid)?;
            check_hold(transaction, &uuid)?;
            transaction.execute("DELETE FROM write_back WHERE path IN (SELECT path FROM asset_file WHERE asset_uuid = ?1)", [&uuid])?;
            transaction.execute("UPDATE asset_file SET profile = NULL WHERE asset_uuid = ?1", [&uuid])?;
            transaction.execute(&format!("UPDATE asset SET role = 'archived', archived_at = coalesce(archived_at, {NOW}), revision = revision + 1, changed_at = {NOW} WHERE uuid = ?1"), [&uuid])?;
            crate::sidecar::queue_asset(transaction, &uuid)?;
            asset(transaction, &uuid)
        })
    }

    /// Gives an asset with its files and all its values.
    pub fn asset(&self, uuid: &str) -> Result<Value> {
        let uuid = uuid_of(uuid)?;
        self.read(|transaction| asset(transaction, &uuid))
    }

    /// Gives the assets from the last changed one, without their values: `limit` of them after the first `offset`.
    pub fn assets(&self, offset: u32, limit: u32) -> Result<Value> {
        self.read(|transaction| {
            let mut statement = transaction.prepare("SELECT uuid, role, revision, changed_at FROM asset ORDER BY changed_at DESC, uuid LIMIT ?1 OFFSET ?2")?;
            let rows = statement.query_map((limit.min(MOST_ASSETS), offset), |row| Ok(json!({"uuid": row.get::<_, String>(0)?, "role": row.get::<_, String>(1)?, "revision": row.get::<_, i64>(2)?, "changed_at": row.get::<_, String>(3)?})))?;
            Ok(Value::Array(rows.collect::<rusqlite::Result<_>>()?))
        })
    }

    /// Gives the number of assets, and of files in each state of the write-back queue.
    pub fn counts(&self) -> Result<Value> {
        self.read(|transaction| {
            let assets: i64 = transaction.query_row("SELECT count(*) FROM asset", [], |row| row.get(0))?;
            let mut statement = transaction.prepare("SELECT state, count(*) FROM write_back GROUP BY state")?;
            let states: Map<String, Value> = statement.query_map([], |row| Ok((row.get(0)?, json!(row.get::<_, i64>(1)?))))?.collect::<rusqlite::Result<_>>()?;
            Ok(json!({"assets": assets, "write_back": states}))
        })
    }

    // ── the edits ────────────────────────────────────────────────────────────────────────────────────────────────────

    /// Adds a value to the asset. Gives the asset after it.
    pub fn add(&self, uuid: &str, data_type: &str, value: &Value, edit: &Edit) -> Result<Value> {
        let (uuid, data_type) = (uuid_of(uuid)?, data_type_of(data_type)?);
        self.write(|transaction| {
            check_edit(transaction, &uuid, data_type, edit)?;
            if !add(transaction, &uuid, data_type, value, edit)? {
                return refused(format!("the asset has this value already ({})", data_type.name));
            }
            changed(transaction, &uuid)?;
            asset(transaction, &uuid)
        })
    }

    /// Puts `value` in the place of the entry. It keeps its number and its position; its source is that of this edit.
    pub fn change(&self, uuid: &str, entry: i64, value: &Value, edit: &Edit) -> Result<Value> {
        let uuid = uuid_of(uuid)?;
        self.write(|transaction| {
            let (data_type, position) = entry_of(transaction, &uuid, entry)?;
            check_edit(transaction, &uuid, data_type, edit)?;
            let old = (data_type.load)(&EntryRow { connection: transaction, entry })?;
            let value = (data_type.check)(value)?;
            let tiers = check_tiers(data_type, Some(&old), Some(&value), edit)?;
            let origin = inheritance::origin_of(transaction, entry)?;
            crate::holds::check_removal(transaction, &uuid, data_type, entry)?;
            // The rows of the entry in every table go with it.
            transaction.execute("DELETE FROM entry WHERE entry_id = ?1", [entry])?;
            if has(transaction, &uuid, data_type, &value)? {
                return refused(format!("the asset has this value already ({})", data_type.name));
            }
            (data_type.check_beside)(&value, transaction, &uuid)?;
            save(transaction, &uuid, data_type, &value, &edit.source, (Some(entry), Some(position)))?;
            inheritance::after_change(transaction, &uuid, data_type, (entry, origin), &old, &value)?;
            history::record(transaction, &Change { uuid: &uuid, entry, data_type, tiers: &tiers, old: Some(&old), new: Some(&value) }, edit)?;
            changed(transaction, &uuid)?;
            asset(transaction, &uuid)
        })
    }

    /// Removes an entry of the asset.
    pub fn remove(&self, uuid: &str, entry: i64, edit: &Edit) -> Result<Value> {
        let uuid = uuid_of(uuid)?;
        self.write(|transaction| {
            let (data_type, _) = entry_of(transaction, &uuid, entry)?;
            check_edit(transaction, &uuid, data_type, edit)?;
            remove_entry(transaction, &uuid, data_type, entry, edit)?;
            changed(transaction, &uuid)?;
            asset(transaction, &uuid)
        })
    }
}

/// Gives the role of an asset, or `NotFound`.
pub(crate) fn role_of(transaction: &Transaction, uuid: &str) -> Result<String> {
    transaction.query_row("SELECT role FROM asset WHERE uuid = ?1", [uuid], |row| row.get(0)).optional()?.ok_or_else(|| Error::NotFound(format!("{uuid}: no such asset in the catalogue")))
}

/// Gives the data type and the position of an entry of this asset.
fn entry_of(transaction: &Transaction, uuid: &str, entry: i64) -> Result<(&'static DataType, i64)> {
    role_of(transaction, uuid)?;
    let found: Option<(String, i64)> = transaction.query_row("SELECT data_type, position FROM entry WHERE entry_id = ?1 AND asset_uuid = ?2", (entry, uuid), |row| Ok((row.get(0)?, row.get(1)?))).optional()?;
    let (name, position) = found.ok_or_else(|| Error::NotFound(format!("entry {entry}: the asset has no such entry")))?;
    Ok((data_type_of(&name)?, position))
}

/// The one place where a legal hold (WardBeckSystems/WBSps.ca-Site-building-tools#153, holds.rs) refuses a write. Everything that
/// writes to an asset asks it: the edits, an import, other facts of a file that is registered again, an archiving, a correction
/// from another asset, and the write-back just before it replaces a file.
///
/// Three things do not ask. The states and the holds themselves: else no hold could be lifted. What a file says of itself the
/// first time that it is registered: it changes nothing that is there, and a new export of a held recording must be known. And a
/// new review note or a new answer to one (notes.rs): it is only added, and people must be able to write down what they hear in a
/// held recording. The text and the state of a note that is there stay closed.
pub(crate) fn check_hold(connection: &Connection, uuid: &str) -> Result<()> {
    crate::holds::covering(connection, uuid, &[])?.check(uuid)
}

/// Checks that the edit may change each tier in which the two values differ. Gives these tiers, each with a field of it.
pub(crate) fn check_tiers(data_type: &DataType, old: Option<&Value>, new: Option<&Value>, edit: &Edit) -> Result<Vec<(Tier, String)>> {
    let tiers = changed_tiers(data_type.fields, data_type.tier, old, new);
    match tiers.iter().find(|(tier, _)| !edit.authority.may_edit(*tier)) {
        Some((tier, field)) => refused(format!("{}: {field}: the {} tier cannot be edited here", data_type.name, tier.name())),
        None => Ok(tiers),
    }
}

/// Checks that the edit may change something of this data type, and that it was made on the newest state of the asset. The
/// fields of the value have their own check, `check_tiers`.
pub(crate) fn check_edit(transaction: &Transaction, uuid: &str, data_type: &DataType, edit: &Edit) -> Result<()> {
    if !crate::holds::HISTORIES.contains(&data_type.name) {
        role_of(transaction, uuid)?;
        check_hold(transaction, uuid)?;
    }
    check_edit_of_held(transaction, uuid, data_type, edit)
}

/// `check_edit` without the question for a hold. For what only adds and changes nothing that is there: the states, the holds, and a
/// review note or an answer to one (notes.rs).
pub(crate) fn check_edit_of_held(transaction: &Transaction, uuid: &str, data_type: &DataType, edit: &Edit) -> Result<()> {
    role_of(transaction, uuid)?;
    // A privileged action is not enough: who may lift a hold is asked elsewhere, and the asset ledger must have a note of it.
    if crate::holds::HISTORIES.contains(&data_type.name) && !matches!(edit.authority, Authority::System) {
        return refused(format!("{}: only its own actions write this part of the rights tier", data_type.name));
    }
    if !data_type.every_field().iter().any(|(_, tier)| edit.authority.may_edit(*tier)) {
        return refused(format!("{}: the {} tier cannot be edited here", data_type.name, data_type.tier.name()));
    }
    // Anybody can write a tag into a file: it proves no right.
    if data_type.tier == Tier::Rights && edit.source.kind == "file" {
        return refused(format!("{}: never taken from a file", data_type.name));
    }
    if data_type.by_person_only && !edit.is_by_person() {
        return refused(format!("{}: only a person sets this value", data_type.name));
    }
    let newest: i64 = transaction.query_row("SELECT revision FROM asset WHERE uuid = ?1", [uuid], |row| row.get(0))?;
    match edit.revision {
        Some(read) if read != newest => Err(Error::Conflict(format!("somebody changed the asset: it is at revision {newest}, the edit was made on {read}"))),
        _ => Ok(()),
    }
}

/// Adds a value. False: the asset has it already, and nothing is written.
pub(crate) fn add(transaction: &Transaction, uuid: &str, data_type: &DataType, value: &Value, edit: &Edit) -> Result<bool> {
    let mut present: Vec<Value> = values(transaction, uuid, data_type)?.into_iter().map(|kept| kept.value).collect();
    present.extend((data_type.always)(uuid));
    add_beside(transaction, uuid, data_type, value, edit, &mut present)
}

/// Adds a value beside those in `present`, which are all that the asset has of this type, and puts it there. False: it is there already.
pub(crate) fn add_beside(transaction: &Transaction, uuid: &str, data_type: &DataType, value: &Value, edit: &Edit, present: &mut Vec<Value>) -> Result<bool> {
    let value = (data_type.check)(value)?;
    if present.contains(&value) {
        return Ok(false);
    }
    let tiers = check_tiers(data_type, None, Some(&value), edit)?;
    (data_type.check_beside)(&value, transaction, uuid)?;
    let entry = save(transaction, uuid, data_type, &value, &edit.source, (None, None))?;
    inheritance::make_local(transaction, uuid, data_type, &[&value])?;
    history::record(transaction, &Change { uuid, entry, data_type, tiers: &tiers, old: None, new: Some(&value) }, edit)?;
    present.push(value);
    Ok(true)
}

/// Removes an entry and records it.
pub(crate) fn remove_entry(transaction: &Transaction, uuid: &str, data_type: &DataType, entry: i64, edit: &Edit) -> Result<()> {
    crate::holds::check_removal(transaction, uuid, data_type, entry)?;
    let old = (data_type.load)(&EntryRow { connection: transaction, entry })?;
    let tiers = check_tiers(data_type, Some(&old), None, edit)?;
    transaction.execute("DELETE FROM entry WHERE entry_id = ?1", [entry])?;
    inheritance::make_local(transaction, uuid, data_type, &[&old])?;
    history::record(transaction, &Change { uuid, entry, data_type, tiers: &tiers, old: Some(&old), new: None }, edit)
}

/// Puts `value` in the place of every value of this type that the same kind of source gave before, and records it. False: the
/// asset has it already, and nothing is written. The first value of a file is no change, and has no record.
pub(crate) fn replace(transaction: &Transaction, uuid: &str, data_type: &DataType, value: &Value, edit: &Edit) -> Result<bool> {
    let value = (data_type.check)(value)?;
    let every = values(transaction, uuid, data_type)?;
    let (before, others): (Vec<Kept>, Vec<Kept>) = every.into_iter().partition(|kept| kept.source.kind == edit.source.kind);
    if matches!(&before[..], [kept] if kept.value == value) {
        return Ok(false);
    }
    if !before.is_empty() || edit.source.kind != "file" {
        check_hold(transaction, uuid)?;
    }
    let old = before.first().map(|kept| &kept.value);
    let tiers = check_tiers(data_type, old, Some(&value), edit)?;
    for kept in &before {
        transaction.execute("DELETE FROM entry WHERE entry_id = ?1", [kept.entry])?;
    }
    // Another source gave the same value: that one stays, and this one goes.
    if others.iter().any(|kept| kept.value == value) {
        return Ok(!before.is_empty());
    }
    (data_type.check_beside)(&value, transaction, uuid)?;
    let entry = save(transaction, uuid, data_type, &value, &edit.source, (None, None))?;
    if old.is_some() || edit.source.kind != "file" {
        history::record(transaction, &Change { uuid, entry, data_type, tiers: &tiers, old, new: Some(&value) }, edit)?;
    }
    Ok(true)
}

/// Keeps what the file says of each data type. False: all of it is known.
///
/// A value that differs from the one in the catalogue takes its place only when the file was finished since
/// (`is_finished_now`). In every other case it is told in `not_kept`: a finished recording never changes, so either the header
/// was edited or a privileged action corrected the catalogue.
fn keep_facts(transaction: &Transaction, uuid: &str, file: &WaveFile, is_finished_now: bool, not_kept: &mut Vec<String>) -> Result<bool> {
    let (facts, edit, mut is_changed) = (file.facts(uuid), Edit::by_system(Source::of("file")), false);
    for data_type in DATA_TYPES {
        let Some(value) = (data_type.from_file)(&facts) else { continue };
        let before = values(transaction, uuid, data_type)?;
        if before.iter().any(|kept| kept.value == value) {
            continue;
        }
        let may_replace = is_finished_now && before.iter().all(|kept| kept.source.kind == edit.source.kind);
        if !before.is_empty() && !may_replace {
            not_kept.push(format!("{}: the file says something else than the catalogue, which stays as it is; only a privileged action changes it", data_type.name));
            continue;
        }
        match replace(transaction, uuid, data_type, &value, &edit) {
            Ok(is_new) => is_changed |= is_new,
            Err(Error::Refused(reason)) => not_kept.push(reason),
            Err(error) => return Err(error),
        }
    }
    Ok(is_changed)
}

/// Keeps what the file of the asset says of its source. `not_kept` gets why a value was not kept. False: nothing is new.
fn add_from_source(transaction: &Transaction, uuid: &str, source: &str, not_kept: &mut Vec<String>) -> Result<bool> {
    let edit = Edit::by_system(Source::of("file"));
    let mut added = false;
    for data_type in DATA_TYPES {
        for value in (data_type.from_source)(source) {
            match check_edit_of_held(transaction, uuid, data_type, &edit).and_then(|()| add(transaction, uuid, data_type, &value, &edit)) {
                Ok(new) => added |= new,
                Err(Error::Refused(reason)) => not_kept.push(reason),
                Err(error) => return Err(error),
            }
        }
    }
    Ok(added)
}

/// Tells whether the asset has this value.
fn has(transaction: &Transaction, uuid: &str, data_type: &DataType, value: &Value) -> Result<bool> {
    Ok((data_type.always)(uuid).contains(value) || values(transaction, uuid, data_type)?.iter().any(|kept| kept.value == *value))
}

/// Writes a checked value, with the number and the position of an entry that was removed. None: a new number, and at the end.
/// Gives the number of its entry.
pub(crate) fn save(transaction: &Transaction, uuid: &str, data_type: &DataType, value: &Value, source: &Source, (entry, position): (Option<i64>, Option<i64>)) -> Result<i64> {
    let source = source.save(transaction)?;
    let sql = format!(
        "INSERT INTO entry (entry_id, asset_uuid, data_type, position, source_id, changed_at)
         VALUES (?1, ?2, ?3, coalesce(?4, (SELECT coalesce(max(position), 0) + 1 FROM entry WHERE asset_uuid = ?2 AND data_type = ?3)), ?5, {NOW})"
    );
    transaction.execute(&sql, (entry, uuid, data_type.name, position, source))?;
    let entry = transaction.last_insert_rowid();
    (data_type.save)(&EntryRow { connection: transaction, entry }, value)?;
    Ok(entry)
}

/// Marks the asset as changed and puts its exports into the write-back queue.
pub(crate) fn changed(transaction: &Transaction, uuid: &str) -> Result<()> {
    transaction.execute(&format!("UPDATE asset SET revision = revision + 1, changed_at = {NOW} WHERE uuid = ?1"), [uuid])?;
    write_back::queue_asset(transaction, uuid)
}

/// One kept value.
pub(crate) struct Kept {
    pub entry: i64,
    pub source: Source,
    changed_at: String,
    pub value: Value,
}

/// Gives the values of one data type of an asset, in their order.
pub(crate) fn values(connection: &Connection, uuid: &str, data_type: &DataType) -> Result<Vec<Kept>> {
    let mut statement = connection.prepare(
        "SELECT entry_id, kind, name, reference, changed_at FROM entry JOIN value_source USING (source_id) WHERE asset_uuid = ?1 AND data_type = ?2 ORDER BY position",
    )?;
    let rows = statement.query_map((uuid, data_type.name), |row| {
        Ok(Kept { entry: row.get(0)?, source: Source { kind: row.get(1)?, name: row.get(2)?, reference: row.get(3)? }, changed_at: row.get(4)?, value: Value::Null })
    })?;
    rows.map(|kept| {
        let mut kept = kept?;
        kept.value = (data_type.load)(&EntryRow { connection, entry: kept.entry })?;
        Ok(kept)
    })
    .collect()
}

/// Gives an asset as JSON (JavaScript Object Notation).
pub(crate) fn asset(transaction: &Transaction, uuid: &str) -> Result<Value> {
    role_of(transaction, uuid)?;
    let mut asset = transaction.query_row("SELECT role, revision, audio_sha256, source_uuid, registered_at, changed_at, archived_at FROM asset WHERE uuid = ?1", [uuid], |row| {
        let text = |column: usize| row.get::<_, Option<String>>(column);
        Ok(json!({"uuid": uuid, "role": text(0)?, "revision": row.get::<_, i64>(1)?, "audio_sha256": text(2)?, "derived_from": text(3)?, "registered_at": text(4)?, "changed_at": text(5)?, "archived_at": text(6)?}))
    })?;
    let mut statement = transaction.prepare("SELECT path, seen_at, profile, state, write_back.revision, message FROM asset_file LEFT JOIN write_back USING (path) WHERE asset_uuid = ?1 ORDER BY path")?;
    let files = statement.query_map([uuid], |row| {
        let state: Option<String> = row.get(3)?;
        let write_back = state.map(|state| Ok::<_, rusqlite::Error>(json!({"state": state, "revision": row.get::<_, i64>(4)?, "message": row.get::<_, Option<String>>(5)?}))).transpose()?;
        Ok(json!({"path": row.get::<_, String>(0)?, "seen_at": row.get::<_, String>(1)?, "profile": row.get::<_, Option<String>>(2)?, "write_back": write_back}))
    })?;
    asset["files"] = Value::Array(files.collect::<rusqlite::Result<_>>()?);
    let mut entries = Map::new();
    for data_type in DATA_TYPES {
        // What every asset has comes first, without a number: it cannot be edited.
        let mut list: Vec<Value> = (data_type.always)(uuid).into_iter().map(|value| json!({"entry_id": null, "value": value})).collect();
        for kept in values(transaction, uuid, data_type)? {
            let may_leave = (data_type.may_leave)(&kept.value);
            list.push(json!({"entry_id": kept.entry, "value": kept.value, "source": kept.source, "changed_at": kept.changed_at, "may_leave": may_leave}));
        }
        entries.insert(data_type.name.into(), Value::Array(list));
    }
    asset["entries"] = Value::Object(entries);
    asset["inheritance"] = inheritance::states(transaction, uuid)?;
    Ok(asset)
}
