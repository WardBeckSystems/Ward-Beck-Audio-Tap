// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Reads the sidecar of a recording back into the catalogue (WardBeckSystems/WBSps.ca-Site-building-tools#163): when the catalogue
//! was lost, and when somebody changed the sidecar by hand.
//!
//! - **First the differences, then the import.** `compare_sidecar` writes nothing and gives every difference. `import_sidecar`
//!   needs the checksum of the sidecar that the person saw there.
//! - **A value in the catalogue is never replaced without being asked.** By itself an import fills only what is empty: a data
//!   type, or one kind of it (the main titles), of which the asset has nothing. For the others the person chooses.
//! - **The sidecar has to be of this recording**: its UUID (Universally Unique Identifier) and its checksum are compared with
//!   the header of the recording that it stands beside. The audio itself is not read; the ledger does that.
//! - **Nothing in it is trusted.** No path in it is ever opened. A document type is refused, so there are no entities, and
//!   the size, the number of elements and the depth have a limit. Rights are never taken from it.
//! - A person who was named in it is private again: a document does not say who agreed.

use crate::ebucore::{parse, read_back};
use crate::entry::{DataType, Tier};
use crate::error::{refused, Error, Result};
use crate::exchange::{checksums_in, compare, CHECKSUM_NAME};
use crate::fields::without_tier;
use crate::inheritance::marks;
use crate::sidecar::{checksum_of, is_known, make_known, queue_asset, read_bytes, read_recording, sidecar_of, ENDING};
use crate::store::{add, asset, changed, check_edit, remove_entry, values, Edit, Store};
use crate::types::DATA_TYPES;
use crate::xml::{is_ebucore, tell_others};
use roxmltree::{Document, Node};
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// The most elements inside each other. A document of this program has fewer than twenty.
const MOST_DEPTH: usize = 64;
/// The most folders inside each other that are looked into, as in SPROCKETS, and the most names in all of them.
const MOST_FOLDERS: usize = 8;
const MOST_NAMES: usize = 200_000;
/// The most recordings in one answer.
const MOST_LISTED: usize = 1000;

/// What to do with a data type of which the asset has other values already.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    /// The catalogue stays as it is.
    Keep,
    /// The values of the sidecar come beside those of the catalogue.
    Add,
    /// The values of the sidecar take the place of those of the catalogue. Private values stay, and so does a kind of
    /// which the sidecar has nothing.
    Replace,
}

/// What a person wants from a sidecar.
#[derive(Debug, Clone, Copy)]
pub struct SidecarImport<'text> {
    /// The recording. The sidecar is the one beside it.
    pub path: &'text Path,
    /// The checksum of the sidecar that the person saw in the comparison.
    pub sidecar_sha256: &'text str,
    /// The choice for each data type by its name. Not in it: `Keep`.
    pub choices: &'text BTreeMap<String, Choice>,
}

/// A sidecar and the recording that it was compared with.
struct Sidecar {
    path: PathBuf,
    asset: String,
    checksum: String,
    text: String,
}

/// One value of the catalogue.
struct Kept {
    entry: i64,
    source: Value,
    value: Value,
    /// The value as a sidecar would have it. None: it stays in the catalogue.
    outside: Option<Value>,
}

/// The values of one data type that have the same kind.
struct Group {
    data_type: &'static DataType,
    kind: String,
    sidecar: Vec<Value>,
    catalogue: Vec<Kept>,
    /// How many of the sidecar are the same in the catalogue. They are in neither list.
    same: usize,
    /// A person said that the asset is to have nothing here.
    is_declared: bool,
}

impl Group {
    fn to_json(&self) -> Value {
        let state = match (self.sidecar.is_empty(), self.catalogue.is_empty()) {
            (false, true) => "only_in_sidecar",
            (true, _) => "only_in_catalogue",
            (false, false) => "differs",
        };
        let kept: Vec<Value> = self.catalogue.iter().map(|kept| json!({"entry_id": kept.entry, "value": kept.value, "source": kept.source, "private": kept.outside.is_none()})).collect();
        json!({"data_type": self.data_type.name, "kind": self.kind, "state": state, "same": self.same, "sidecar": self.sidecar, "catalogue": kept})
    }

    /// Tells whether the catalogue says nothing here, so that an import takes nobody's place.
    fn is_free(&self) -> bool {
        self.catalogue.is_empty() && self.same == 0 && !self.is_declared
    }
}

/// Every difference between a sidecar and the catalogue.
struct Comparison {
    groups: Vec<Group>,
    /// What the sidecar has and no import takes, with the reason.
    not_read: Vec<String>,
}

/// Gives the kind of a value: of a title, `main`; of a relation, its name.
fn kind_of(value: &Value) -> String {
    value["kind"].as_str().or_else(|| value["relation"].as_str()).unwrap_or_default().to_string()
}

/// Gives a value of the catalogue as a sidecar has it. None: no sidecar has it.
fn outside(data_type: &DataType, value: &Value) -> Option<Value> {
    if !(data_type.may_leave)(value) {
        return None;
    }
    read_back(data_type, &without_tier(value, data_type.fields, data_type.tier, Tier::Rights)?)
}

/// Checks that no element is inside more than `MOST_DEPTH` others.
fn check_depth(document: &Document) -> Result<()> {
    let mut depths: Vec<usize> = Vec::new();
    // Every node comes after the one that it is in.
    for node in document.root().descendants() {
        let depth = node.parent().map_or(0, |parent| depths[parent.id().get_usize()] + 1);
        if depth > MOST_DEPTH {
            return refused(format!("the sidecar has more than {MOST_DEPTH} elements inside each other"));
        }
        depths.push(depth);
    }
    Ok(())
}

/// Gives `coreMetadata` of the document in `text`, when it is about this asset with this audio.
fn core_of<'node>(document: &'node Document, asset: &str, audio_sha256: &str) -> Result<Node<'node, 'node>> {
    check_depth(document)?;
    let main = document.root_element();
    let core = main.children().find(|child| is_ebucore(*child, "coreMetadata")).filter(|_| is_ebucore(main, "ebuCoreMain"));
    let core = core.ok_or_else(|| Error::Refused("the sidecar is not an EBUCore document".into()))?;
    let named = main.attribute("documentId").and_then(|name| name.strip_prefix("urn:uuid:")).and_then(|name| Uuid::parse_str(name).ok());
    match named.map(|uuid| uuid.to_string()) {
        Some(named) if named == asset => {}
        Some(named) => return refused(format!("the sidecar is of the recording {named} and stands beside {asset}")),
        None => return refused("the sidecar does not say which recording it is about"),
    }
    let checksums: Vec<String> = checksums_in(core).into_iter().filter(|(_, function)| function == CHECKSUM_NAME).map(|(value, _)| value).collect();
    match &checksums[..] {
        [] => refused("the sidecar has no checksum of the audio"),
        [one] if one == audio_sha256 => Ok(core),
        _ => refused("the sidecar is of other audio than the recording beside it"),
    }
}

/// Reads the sidecar beside the recording at `path`.
fn read_sidecar(path: &Path) -> Result<Sidecar> {
    let path = path.canonicalize().map_err(|error| Error::NotFound(format!("{}: {error}", path.display())))?;
    let file = read_recording(&path)?;
    let (Some(asset), Some(audio)) = (file.uuid, file.audio_sha256) else {
        return refused(format!("{}: the recording has no UUID or no checksum of its audio, so nothing can be compared with it", path.display()));
    };
    let bytes = read_bytes(&sidecar_of(&path))?.ok_or_else(|| Error::NotFound(format!("{}: no such sidecar", sidecar_of(&path).display())))?;
    let checksum = checksum_of(&bytes);
    let text = String::from_utf8(bytes).map_err(|_| Error::Refused("the sidecar is not Unicode text".into()))?;
    core_of(&parse_sidecar(&text)?, &asset, &audio)?;
    Ok(Sidecar { path, asset, checksum, text })
}

fn parse_sidecar(text: &str) -> Result<Document<'_>> {
    parse(text).map_err(|error| Error::Refused(format!("the sidecar cannot be read: {error}")))
}

/// Gives the values of one data type in the sidecar, without what no sidecar has.
fn read_values(data_type: &DataType, asset: &str, core: Node, not_read: &mut Vec<String>) -> Vec<Value> {
    let always = (data_type.always)(asset);
    let mut read = Vec::new();
    for value in (data_type.read_xml)(core, not_read) {
        match value {
            Err(error) => not_read.push(error.to_string()),
            Ok(value) if always.contains(&value) || read.contains(&value) => {}
            Ok(value) => {
                let left = without_tier(&value, data_type.fields, data_type.tier, Tier::Rights);
                if left.as_ref() != Some(&value) {
                    not_read.push(format!("{}: rights are never taken from a sidecar", data_type.name));
                }
                // Without its rights it can be a value that is not allowed.
                read.extend(left.and_then(|left| (data_type.check)(&left).ok()));
            }
        }
    }
    read
}

/// Gives every difference between the sidecar and the catalogue. An asset that is not there has no values.
fn compare_with(connection: &Transaction, sidecar: &Sidecar) -> Result<Comparison> {
    let document = parse_sidecar(&sidecar.text)?;
    let core = document.root_element().children().find(|child| is_ebucore(*child, "coreMetadata")).ok_or_else(|| Error::Refused("the sidecar is not an EBUCore document".into()))?;
    let known: Vec<&'static str> = DATA_TYPES.iter().flat_map(|data_type| data_type.elements.iter().copied()).collect();
    let (mut groups, mut not_read) = (Vec::new(), Vec::new());
    tell_others(core, "the sidecar", &known, &mut not_read);
    if revision_of(connection, &sidecar.asset)?.is_some() {
        compare(connection, &sidecar.asset, core, &mut not_read)?;
    }
    for data_type in DATA_TYPES {
        groups.extend(groups_of(connection, &sidecar.asset, data_type, read_values(data_type, &sidecar.asset, core, &mut not_read))?);
    }
    Ok(Comparison { groups, not_read })
}

/// Puts the values of one data type into groups, and takes out what is on both sides.
fn groups_of(connection: &Connection, asset: &str, data_type: &'static DataType, sidecar: Vec<Value>) -> Result<Vec<Group>> {
    let marks = marks(connection, asset, data_type)?;
    let mut groups: Vec<Group> = Vec::new();
    let mut group = |kind: String| {
        let place = groups.iter().position(|group| group.kind == kind).unwrap_or_else(|| {
            let is_declared = marks.contains_key(&kind);
            groups.push(Group { data_type, kind, sidecar: Vec::new(), catalogue: Vec::new(), same: 0, is_declared });
            groups.len() - 1
        });
        place
    };
    let places: Vec<(usize, Value)> = sidecar.into_iter().map(|value| (group(kind_of(&value)), value)).collect();
    let kept: Vec<(usize, Kept)> = values(connection, asset, data_type)?
        .into_iter()
        .map(|kept| (group(kind_of(&kept.value)), Kept { entry: kept.entry, source: json!(kept.source), outside: outside(data_type, &kept.value), value: kept.value }))
        .collect();
    places.into_iter().for_each(|(place, value)| groups[place].sidecar.push(value));
    for (place, kept) in kept {
        let group = &mut groups[place];
        match group.sidecar.iter().position(|value| Some(value) == kept.outside.as_ref()) {
            Some(same) => {
                group.sidecar.remove(same);
                group.same += 1;
            }
            None => group.catalogue.push(kept),
        }
    }
    groups.retain(|group| !group.sidecar.is_empty() || !group.catalogue.is_empty());
    Ok(groups)
}

/// Gives the revision of an asset. None: it is not in the catalogue.
fn revision_of(connection: &Connection, asset: &str) -> Result<Option<i64>> {
    Ok(connection.query_row("SELECT revision FROM asset WHERE uuid = ?1", [asset], |row| row.get(0)).optional()?)
}

/// Gives the comparison for a person.
fn told(connection: &Transaction, sidecar: &Sidecar, comparison: &Comparison) -> Result<Value> {
    let revision = revision_of(connection, &sidecar.asset)?;
    Ok(json!({
        "path": sidecar.path, "sidecar": sidecar_of(&sidecar.path), "sidecar_sha256": sidecar.checksum, "uuid": sidecar.asset,
        "in_catalogue": revision.is_some(), "revision": revision, "is_of_this_catalogue": is_known(connection, &sidecar.asset, &sidecar.checksum)?,
        "differences": comparison.groups.iter().map(Group::to_json).collect::<Vec<_>>(), "not_read": comparison.not_read,
    }))
}

/// Takes one group into the catalogue. Gives how many values were added and removed.
fn take(transaction: &Transaction, asset: &str, group: &Group, choice: Choice, edit: &Edit, not_taken: &mut Vec<String>) -> Result<(usize, usize)> {
    let has_nothing_to_do = match choice {
        Choice::Keep => group.sidecar.is_empty() || !group.is_free(),
        Choice::Add => group.sidecar.is_empty(),
        // What the catalogue has more of this kind goes, but only when the sidecar has the kind at all.
        Choice::Replace => group.sidecar.is_empty() && group.same == 0,
    };
    if has_nothing_to_do {
        return Ok((0, 0));
    }
    // What a person asked for is done as a whole or not at all. What only fills an empty place can be left out and told.
    let is_asked = choice != Choice::Keep;
    match check_edit(transaction, asset, group.data_type, edit) {
        Err(Error::Refused(reason)) if !is_asked => {
            not_taken.push(reason);
            return Ok((0, 0));
        }
        result => result?,
    }
    let mut removed = 0;
    if choice == Choice::Replace {
        for kept in group.catalogue.iter().filter(|kept| kept.outside.is_some()) {
            remove_entry(transaction, asset, group.data_type, kept.entry, edit)?;
            removed += 1;
        }
    }
    let mut added = 0;
    for value in &group.sidecar {
        match add(transaction, asset, group.data_type, value, edit) {
            Err(Error::Refused(reason)) if !is_asked => not_taken.push(reason),
            result => added += usize::from(result?),
        }
    }
    Ok((added, removed))
}

/// Gives the recordings under `folder` that have a sidecar, in the order of their names. It follows no link.
fn recordings_in(folder: &Path) -> Result<Vec<PathBuf>> {
    let fail = |folder: &Path, error: std::io::Error| Error::Storage(format!("{}: {error}", folder.display()));
    let (mut found, mut count) = (Vec::new(), 0);
    let mut folders = vec![(folder.canonicalize().map_err(|error| Error::NotFound(format!("{}: {error}", folder.display())))?, 0)];
    while let Some((folder, depth)) = folders.pop() {
        for entry in std::fs::read_dir(&folder).map_err(|error| fail(&folder, error))? {
            let entry = entry.map_err(|error| fail(&folder, error))?;
            count += 1;
            if count > MOST_NAMES {
                return refused(format!("more than {MOST_NAMES} names in the folder: take a smaller one"));
            }
            let kind = entry.file_type().map_err(|error| fail(&folder, error))?;
            if kind.is_dir() && depth < MOST_FOLDERS {
                folders.push((entry.path(), depth + 1));
            } else if let Some(name) = entry.file_name().to_str().and_then(|name| name.strip_suffix(ENDING)).filter(|name| !name.is_empty() && kind.is_file()) {
                found.push(folder.join(name));
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Gives a failure that is of one file. The others end the work.
fn of_one_file(error: Error) -> Result<String> {
    match error {
        Error::Busy | Error::Damaged(_) | Error::Newer(_) => Err(error),
        error => Ok(error.to_string()),
    }
}

impl Store {
    /// Compares the sidecar beside the recording at `path` with the catalogue, and changes nothing: `{path, sidecar,
    /// sidecar_sha256, uuid, in_catalogue, revision, is_of_this_catalogue, differences, not_read}`.
    ///
    /// `differences`: `{data_type, kind, state, same, sidecar: [value], catalogue: [{entry_id, value, source, private}]}`, with the
    /// state `only_in_sidecar`, `only_in_catalogue` or `differs`. `private`: no sidecar has that value.
    pub fn compare_sidecar(&self, path: &Path) -> Result<Value> {
        let sidecar = read_sidecar(path)?;
        self.read(|transaction| told(transaction, &sidecar, &compare_with(transaction, &sidecar)?))
    }

    /// Takes the values of a sidecar into the catalogue, and registers its recording when that is not there. What the asset has
    /// already stays, unless there is a choice for it. Gives `{added, removed, not_taken, left, asset}`: `left` is the
    /// comparison after it.
    ///
    /// When the catalogue then has all that is in the sidecar, it may write the sidecar again. Else the sidecar stays as it is
    /// until a person accepts that (`accept_sidecar`).
    pub fn import_sidecar(&self, import: SidecarImport, edit: &Edit) -> Result<Value> {
        let sidecar = read_sidecar(import.path)?;
        if sidecar.checksum != import.sidecar_sha256 {
            return Err(Error::Conflict("the sidecar is not the one that was compared: compare it again".into()));
        }
        if let Some(name) = import.choices.keys().find(|name| !DATA_TYPES.iter().any(|data_type| data_type.name == name.as_str())) {
            return refused(format!("no data type {name}"));
        }
        if self.read(|transaction| revision_of(transaction, &sidecar.asset))?.is_none() {
            self.register_file(&sidecar.path)?;
        }
        self.write(|transaction| {
            let newest = revision_of(transaction, &sidecar.asset)?;
            if edit.revision.is_some() && edit.revision != newest {
                return Err(Error::Conflict("somebody changed the asset since the sidecar was compared: compare it again".into()));
            }
            let mut not_taken = Vec::new();
            let (mut added, mut removed) = (0, 0);
            for group in &compare_with(transaction, &sidecar)?.groups {
                let choice = import.choices.get(group.data_type.name).copied().unwrap_or(Choice::Keep);
                let (more, fewer) = take(transaction, &sidecar.asset, group, choice, edit, &mut not_taken)?;
                (added, removed) = (added + more, removed + fewer);
            }
            let left = compare_with(transaction, &sidecar)?;
            if left.not_read.is_empty() && left.groups.iter().all(|group| group.sidecar.is_empty()) {
                make_known(transaction, &sidecar.asset, &sidecar.checksum)?;
            }
            if added + removed > 0 {
                changed(transaction, &sidecar.asset)?;
            }
            queue_asset(transaction, &sidecar.asset)?;
            Ok(json!({"added": added, "removed": removed, "not_taken": not_taken, "left": told(transaction, &sidecar, &left)?, "asset": asset(transaction, &sidecar.asset)?}))
        })
    }

    /// Fills the catalogue from the sidecars in a folder, `limit` recordings after the first `offset`: each as `import_sidecar`
    /// with no choice, in a transaction of its own. A sidecar that this catalogue wrote has nothing new, and is left out. Gives
    /// `{count, recordings: [{path, added, not_taken, left, reason}]}`: `left` is the number of values that only the sidecar has, and
    /// `reason` why a sidecar was not read.
    pub fn fill_from_sidecars(&self, folder: &Path, offset: usize, limit: usize, edit: &Edit) -> Result<Value> {
        let every = recordings_in(folder)?;
        let mut recordings = Vec::new();
        for path in every.iter().skip(offset).take(limit.min(MOST_LISTED)) {
            recordings.push(match self.fill_one(path, edit) {
                Ok(answer) => json!({"path": path, "added": answer["added"], "not_taken": answer["not_taken"], "left": answer["left"], "reason": null}),
                Err(error) => json!({"path": path, "added": 0, "not_taken": [], "left": null, "reason": of_one_file(error)?}),
            });
        }
        Ok(json!({"count": every.len(), "recordings": recordings}))
    }

    fn fill_one(&self, path: &Path, edit: &Edit) -> Result<Value> {
        let sidecar = read_sidecar(path)?;
        if self.read(|transaction| is_known(transaction, &sidecar.asset, &sidecar.checksum))? {
            return Ok(json!({"added": 0, "not_taken": [], "left": 0}));
        }
        let mut answer = self.import_sidecar(SidecarImport { path, sidecar_sha256: &sidecar.checksum, choices: &BTreeMap::new() }, edit)?;
        let left: usize = answer["left"]["differences"].as_array().into_iter().flatten().filter_map(|group| group["sidecar"].as_array().map(Vec::len)).sum();
        answer["left"] = json!(left);
        Ok(answer)
    }

    /// Lets the catalogue write over the sidecar with this checksum, although it has something that the catalogue has not.
    /// The sidecar has to be of this recording; any other file is moved away by hand.
    pub fn accept_sidecar(&self, path: &Path, sidecar_sha256: &str) -> Result<()> {
        let sidecar = read_sidecar(path)?;
        if sidecar.checksum != sidecar_sha256 {
            return Err(Error::Conflict("the sidecar is not the one that was compared: compare it again".into()));
        }
        self.write(|transaction| {
            crate::store::role_of(transaction, &sidecar.asset)?;
            make_known(transaction, &sidecar.asset, &sidecar.checksum)?;
            queue_asset(transaction, &sidecar.asset)
        })
    }
}

#[cfg(test)]
#[path = "sidecar_import_tests.rs"]
mod tests;
