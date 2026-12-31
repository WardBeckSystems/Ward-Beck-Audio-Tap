// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A correction goes from one asset to everything that was made from it (WardBeckSystems/WBSps.ca-Site-building-tools#162).
//!
//! `preview` makes the plan and writes nothing. `propagate` makes the plan again in the transaction that writes, and does it
//! only when it is the one that the person saw. So all of it is done or nothing, and nothing that was not shown.
//!
//! - The walk goes over the relations of the family `Family::Lineage`, to each asset once: a loop ends.
//! - A version stack is no source and no copy: nothing goes from it to its members, and nothing into it.
//! - It goes on behind an asset that has a value of its own: that asset keeps it, and what was made from it is asked too.
//! - Only fields that are inherited or empty change (inheritance.rs). A field that comes from an asset nearer in the lineage, or
//!   from another source, stays.
//! - Only the catalogue is written here. The write-back queue then does the files that it always does: exports with an
//!   export profile, never an archived file.

use crate::affected::{walk, Reached, MOST_WALKED};
use crate::entry::{DataType, EntryRow, Tier};
use crate::error::{refused, Error, Result};
use crate::fields::{changed_tiers, Passing};
use crate::history::{self, Change};
use crate::inheritance::{kind_of, marks, set_mark, set_origin, without, Mark};
use crate::lineage::{edges, reach, Edge};
use crate::stacks::{is_stack, stacks_of};
use crate::store::{changed, check_edit, check_hold, check_tiers, data_type_of, save, uuid_of, values, Edit, Source, Store};
use crate::types::relations::{Family, Side};
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// The most assets in each list of one answer.
const MOST_LISTED: usize = 1000;

/// What to carry down, and how.
#[derive(Debug, Clone, Copy)]
pub struct Correction<'text> {
    /// The asset that has the right values.
    pub uuid: &'text str,
    pub data_type: &'text str,
    /// True: also the assets that were delivered. As delivered they stay as they are.
    pub with_delivered: bool,
}

/// One value of the origin that goes down.
struct Passed {
    entry: i64,
    source: Source,
    value: Value,
}

/// What one field has to be in the descendants.
struct Wanted {
    kind: &'static str,
    /// Empty: the origin has no such value any more.
    values: Vec<Passed>,
}

/// One entry that a descendant has.
struct Current {
    entry: i64,
    position: i64,
    /// The entry of the origin that it is a copy of.
    origin: Option<i64>,
    value: Value,
}

/// What happens to one entry of a descendant.
struct Step {
    entry: Option<i64>,
    position: Option<i64>,
    old: Option<Value>,
    /// The value after it, and the place of its original in the list of the origin. None: the entry goes.
    new: Option<(Value, usize)>,
}

impl Step {
    fn changes_the_value(&self) -> bool {
        self.old.as_ref() != self.new.as_ref().map(|(value, _)| value)
    }

    fn to_json(&self) -> Value {
        let action = match (&self.old, &self.new) {
            (None, _) => "add",
            (_, None) => "remove",
            _ => "change",
        };
        json!({"action": action, "entry_id": self.entry, "old": self.old, "new": self.new.as_ref().map(|(value, _)| value)})
    }
}

/// One field of a descendant that changes.
struct FieldPlan {
    kind: &'static str,
    steps: Vec<Step>,
    /// The asset that its values came from before.
    from: Option<String>,
}

/// One descendant that changes.
struct AssetPlan {
    uuid: String,
    fields: Vec<FieldPlan>,
    /// What the person sees of it.
    shown: Value,
}

/// The whole of what a correction does.
struct Plan {
    data_type: &'static DataType,
    origin: String,
    wanted: Vec<Wanted>,
    not_passed_on: Vec<Value>,
    assets: Vec<AssetPlan>,
    unchanged: Vec<Value>,
    complete: bool,
    /// The files that go into the write-back queue.
    files: usize,
    /// The checksum of all of it: the same text is the same plan.
    checksum: String,
}

/// Tells whether an asset was delivered: somebody else has it as it was. The one sign that the catalogue has is a publication.
fn is_delivered(connection: &Connection, uuid: &str) -> Result<bool> {
    Ok(connection.prepare("SELECT EXISTS (SELECT 1 FROM entry WHERE asset_uuid = ?1 AND data_type = 'publication_history')")?.query_row([uuid], |row| row.get(0))?)
}

/// Tells whether the edge goes to something that was made from this asset. A version stack (#158) is a record of its own, whatever
/// was declared of it.
fn goes_down(connection: &Connection, edge: &Edge) -> Result<bool> {
    Ok(edge.meaning.family == Some(Family::Lineage) && edge.side() == Side::Below && !is_stack(connection, &edge.other)?)
}

/// Gives what each kind has to be in the descendants, in the order of the data type. `not_passed_on` gets what the origin has and does not pass on, with why.
fn wanted(connection: &Connection, origin: &str, data_type: &DataType, not_passed_on: &mut Vec<Value>) -> Result<Vec<Wanted>> {
    let marks = marks(connection, origin, data_type)?;
    let mut wanted: Vec<Wanted> = Vec::new();
    let kinds = data_type.inherited.unwrap_or_default();
    for kind in if kinds.is_empty() { &[""] } else { kinds } {
        match marks.get(*kind) {
            Some(Mark::Inherited(from)) => not_passed_on.push(json!({"kind": kind, "reason": "inherited", "from": from})),
            Some(Mark::Local) | None => wanted.push(Wanted { kind, values: Vec::new() }),
        }
    }
    for kept in values(connection, origin, data_type)? {
        let Some(field) = wanted.iter_mut().find(|field| field.kind == kind_of(&kept.value)) else { continue };
        if let Some(binding) = data_type.fields.iter().find(|field| field.passing == Passing::BindsToItsFile && !kept.value[field.name].is_null()) {
            not_passed_on.push(json!({"kind": kind_of(&kept.value), "entry_id": kept.entry, "reason": "of_this_file", "field": binding.name}));
            continue;
        }
        let value = without(data_type, &kept.value, &[Passing::OwnStays, Passing::NeverCopied]);
        field.values.push(Passed { entry: kept.entry, source: kept.source, value });
    }
    Ok(wanted)
}

/// Gives the entries of a descendant, by their kind.
fn current(connection: &Connection, uuid: &str, data_type: &DataType) -> Result<BTreeMap<String, Vec<Current>>> {
    let mut statement = connection.prepare("SELECT entry_id, position, origin_entry FROM entry LEFT JOIN inherited_entry USING (entry_id) WHERE asset_uuid = ?1 AND data_type = ?2 ORDER BY position")?;
    let rows = statement.query_map((uuid, data_type.name), |row| Ok(Current { entry: row.get(0)?, position: row.get(1)?, origin: row.get(2)?, value: Value::Null }))?;
    let mut current: BTreeMap<String, Vec<Current>> = BTreeMap::new();
    for row in rows {
        let mut entry = row?;
        entry.value = (data_type.load)(&EntryRow { connection, entry: entry.entry })?;
        current.entry(kind_of(&entry.value).to_string()).or_default().push(entry);
    }
    Ok(current)
}

/// Finds for each wanted value the entry that it takes the place of: its copy, else an entry of no known origin with the same
/// value, else the next one of no known origin. Why: the note of the file stays with it.
fn pair(data_type: &DataType, wanted: &[Passed], current: &[Current]) -> Vec<Option<usize>> {
    let bare = |value: &Value| without(data_type, value, &[Passing::OwnStays, Passing::NeverCopied]).to_string();
    // Each entry is looked up and not searched for: an imported document can have thousands of values.
    let mut copies: HashMap<i64, VecDeque<usize>> = HashMap::new();
    let mut alike: HashMap<String, VecDeque<usize>> = HashMap::new();
    for (place, entry) in current.iter().enumerate() {
        match entry.origin {
            Some(origin) => copies.entry(origin).or_default().push_back(place),
            None => alike.entry(bare(&entry.value)).or_default().push_back(place),
        }
    }
    let mut pairs: Vec<Option<usize>> = wanted.iter().map(|passed| copies.get_mut(&passed.entry).and_then(VecDeque::pop_front)).collect();
    for (pair, passed) in pairs.iter_mut().zip(wanted).filter(|(pair, _)| pair.is_none()) {
        *pair = alike.get_mut(&bare(&passed.value)).and_then(VecDeque::pop_front);
    }
    let mut left: Vec<usize> = alike.into_values().flatten().collect();
    left.sort_unstable();
    let mut left = left.into_iter();
    for pair in pairs.iter_mut().filter(|pair| pair.is_none()) {
        *pair = left.next();
    }
    pairs
}

/// Gives what happens to each entry of one field: nothing for one that is right already.
fn steps(data_type: &DataType, wanted: &[Passed], current: &[Current]) -> Result<Vec<Step>> {
    let pairs = pair(data_type, wanted, current);
    let taken: HashSet<usize> = pairs.iter().flatten().copied().collect();
    let gone = current.iter().enumerate().filter(|(place, _)| !taken.contains(place));
    let mut steps: Vec<Step> = gone.map(|(_, entry)| Step { entry: Some(entry.entry), position: None, old: Some(entry.value.clone()), new: None }).collect();
    for (place, passed) in wanted.iter().enumerate() {
        let before = pairs[place].map(|entry| &current[entry]);
        let mut value = passed.value.clone();
        for field in data_type.fields.iter().filter(|field| field.passing == Passing::OwnStays) {
            if let Some(own) = before.and_then(|entry| entry.value.get(field.name)) {
                value[field.name] = own.clone();
            }
        }
        // The form that the catalogue gives: with every truth value that a copy does not have.
        let value = (data_type.check)(&value)?;
        // The values keep the order of the origin.
        let position = current.get(place).map(|entry| entry.position);
        if before.is_none_or(|entry| entry.value != value || Some(entry.position) != position) {
            steps.push(Step { entry: before.map(|entry| entry.entry), position, old: before.map(|entry| entry.value.clone()), new: Some((value, place)) });
        }
    }
    Ok(steps)
}

/// The things that are the same for every descendant.
struct Walk<'walk> {
    data_type: &'static DataType,
    origin: &'walk str,
    /// What the origin was made from: a value that comes from there is further away than one of the origin.
    ancestors: HashSet<String>,
    wanted: &'walk [Wanted],
    with_delivered: bool,
}

impl Walk<'_> {
    /// Gives why the asset as a whole stays as it is. None: its fields decide.
    fn why_not(&self, connection: &Connection, uuid: &str) -> Result<Option<Value>> {
        let is_there: bool = connection.prepare("SELECT EXISTS (SELECT 1 FROM asset WHERE uuid = ?1)")?.query_row([uuid], |row| row.get(0))?;
        if !is_there {
            return Ok(Some(json!({"reason": "not_in_catalogue"})));
        }
        match check_hold(connection, uuid) {
            Err(Error::Refused(why)) => return Ok(Some(json!({"reason": "held", "why": why}))),
            result => result?,
        }
        Ok((!self.with_delivered && is_delivered(connection, uuid)?).then(|| json!({"reason": "delivered"})))
    }

    /// Gives what happens to one field, or why it stays as it is. None: the correction has nothing for it.
    fn field(&self, kind: &'static str, wanted: &[Passed], mark: Option<&Mark>, current: &[Current]) -> Result<Option<std::result::Result<FieldPlan, Value>>> {
        let from = match mark {
            Some(Mark::Local) => return Ok(Some(Err(json!({"kind": kind, "reason": "declared_local"})))),
            None if !current.is_empty() => return Ok(Some(Err(json!({"kind": kind, "reason": "local"})))),
            Some(Mark::Inherited(Some(from))) if from != self.origin && !self.ancestors.contains(from) => {
                return Ok(Some(Err(json!({"kind": kind, "reason": "inherited_from_another", "from": from}))));
            }
            Some(Mark::Inherited(from)) => from.clone(),
            None => None,
        };
        // An origin without a value takes back only what it gave.
        if wanted.is_empty() && from.as_deref() != Some(self.origin) {
            return Ok(None);
        }
        let steps = steps(self.data_type, wanted, current)?;
        if steps.is_empty() && from.as_deref() == Some(self.origin) {
            return Ok(Some(Err(json!({"kind": kind, "reason": "same"}))));
        }
        Ok(Some(Ok(FieldPlan { kind, steps, from })))
    }

    /// Adds what happens to one descendant to the plan.
    fn add(&self, connection: &Connection, reached: &[Reached], place: usize, plan: &mut Plan) -> Result<()> {
        let asset = &reached[place];
        let through = asset.through.map(|(place, relation)| json!({"asset": reached[place].uuid, "relation": relation}));
        let mut stays = |mut why: Value| {
            why["uuid"] = json!(asset.uuid);
            why["steps"] = json!(asset.steps);
            why["through"] = through.clone().unwrap_or_default();
            plan.unchanged.push(why);
        };
        if let Some(why) = self.why_not(connection, &asset.uuid)? {
            stays(why);
            return Ok(());
        }
        let (marks, mut current) = (marks(connection, &asset.uuid, self.data_type)?, current(connection, &asset.uuid, self.data_type)?);
        let mut fields = Vec::new();
        for Wanted { kind, values: wanted } in self.wanted {
            let current = current.remove(*kind).unwrap_or_default();
            // A field that is local and that the origin does not have either is no news.
            if wanted.is_empty() && !matches!(marks.get(*kind), Some(Mark::Inherited(_))) {
                continue;
            }
            match self.field(kind, wanted, marks.get(*kind), &current)? {
                Some(Ok(field)) => fields.push(field),
                Some(Err(why)) => stays(why),
                None => {}
            }
        }
        if !fields.is_empty() {
            let mut shown = shown(connection, asset, &fields)?;
            shown["through"] = through.unwrap_or_default();
            plan.files += shown["files"].as_array().map_or(0, Vec::len);
            plan.assets.push(AssetPlan { uuid: asset.uuid.clone(), fields, shown });
        }
        Ok(())
    }
}

/// Gives what a person sees of an asset that changes. `files`: those that the write-back queue then writes.
fn shown(connection: &Connection, asset: &Reached, fields: &[FieldPlan]) -> Result<Value> {
    let (role, revision): (String, i64) = connection.prepare("SELECT role, revision FROM asset WHERE uuid = ?1")?.query_row([&asset.uuid], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let mut files = Vec::new();
    if role == "export" && has_steps(fields) {
        let mut statement = connection.prepare("SELECT path, profile FROM asset_file WHERE asset_uuid = ?1 AND profile IS NOT NULL ORDER BY path")?;
        for file in statement.query_map([&asset.uuid], |row| Ok(json!({"path": row.get::<_, String>(0)?, "profile": row.get::<_, String>(1)?})))? {
            files.push(file?);
        }
    }
    let is_source = |edge: &Edge| edge.meaning.family == Some(Family::Lineage) && edge.side() == Side::Above;
    let mut sources: Vec<String> = edges(connection, &asset.uuid)?.into_iter().filter(is_source).map(|edge| edge.other).collect();
    let stacks = stacks_of(connection, &asset.uuid)?;
    sources.retain(|source| !stacks.contains(source));
    let fields: Vec<Value> = fields.iter().map(|field| json!({"kind": field.kind, "from": field.from, "changes": field.steps.iter().map(Step::to_json).collect::<Vec<_>>()})).collect();
    Ok(json!({"uuid": asset.uuid, "steps": asset.steps, "role": role, "revision": revision, "fields": fields, "files": files, "made_from": sources}))
}

/// Tells whether a value changes, and not only where it comes from.
fn has_steps(fields: &[FieldPlan]) -> bool {
    fields.iter().any(|field| !field.steps.is_empty())
}

/// Makes the plan. It reads only.
fn plan(connection: &Connection, correction: Correction, most: usize) -> Result<Plan> {
    let (origin, data_type) = (uuid_of(correction.uuid)?, data_type_of(correction.data_type)?);
    if data_type.inherited.is_none() {
        return refused(format!("{}: it belongs to its own file and is never inherited", data_type.name));
    }
    let revision: Option<i64> = connection.query_row("SELECT revision FROM asset WHERE uuid = ?1", [&origin], |row| row.get(0)).optional()?;
    let revision = revision.ok_or_else(|| Error::NotFound(format!("{origin}: no such asset in the catalogue")))?;
    // Its members are not made from it, and its title is that of the work.
    if is_stack(connection, &origin)? {
        return refused("it is a version stack: its values are its own, and no member gets them");
    }
    let mut not_passed_on = Vec::new();
    let wanted = wanted(connection, &origin, data_type, &mut not_passed_on)?;
    let ancestors = reach(connection, &origin, Family::Lineage, Side::Above, most)?.into_iter().map(|step| step.uuid).collect();
    let (reached, complete) = walk(connection, vec![origin.clone()], most, |edge| goes_down(connection, edge))?;
    let mut plan = Plan { data_type, origin: origin.clone(), wanted: Vec::new(), not_passed_on, assets: Vec::new(), unchanged: Vec::new(), complete, files: 0, checksum: String::new() };
    let one = Walk { data_type, origin: &origin, ancestors, wanted: &wanted, with_delivered: correction.with_delivered };
    for place in 1..reached.len() {
        one.add(connection, &reached, place, &mut plan)?;
    }
    let mut checksum = Sha256::new();
    let first = json!([origin, revision, data_type.name, correction.with_delivered, complete, plan.not_passed_on]);
    for part in [&first].into_iter().chain(plan.assets.iter().map(|asset| &asset.shown)).chain(&plan.unchanged) {
        checksum.update(part.to_string());
        checksum.update("\n");
    }
    plan.checksum = checksum.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    plan.wanted = wanted;
    Ok(plan)
}

/// Does the plan for one asset.
fn apply(transaction: &Transaction, plan: &Plan, asset: &AssetPlan, edit: &Edit) -> Result<()> {
    let data_type = plan.data_type;
    check_edit(transaction, &asset.uuid, data_type, edit)?;
    for field in &asset.fields {
        let wanted = plan.wanted.iter().find(|wanted| wanted.kind == field.kind).map_or(&[][..], |wanted| &wanted.values);
        for entry in field.steps.iter().filter_map(|step| step.entry) {
            transaction.execute("DELETE FROM entry WHERE entry_id = ?1", [entry])?;
        }
        for step in &field.steps {
            let (old, new) = (step.old.as_ref(), step.new.as_ref().map(|(value, _)| value));
            let tiers = check_tiers(data_type, old, new, edit)?;
            let mut entry = step.entry.unwrap_or_default();
            if let Some((value, place)) = &step.new {
                (data_type.check_beside)(value, transaction, &asset.uuid)?;
                entry = save(transaction, &asset.uuid, data_type, value, &wanted[*place].source, (step.entry, step.position))?;
                set_origin(transaction, entry, wanted[*place].entry)?;
            }
            if step.changes_the_value() {
                history::record(transaction, &Change { uuid: &asset.uuid, entry, data_type, tiers: &tiers, old, new }, edit)?;
            }
        }
        if !wanted.is_empty() {
            // An entry that was right already is a copy from now on too.
            let current = current(transaction, &asset.uuid, data_type)?.remove(field.kind).unwrap_or_default();
            wanted.iter().zip(&current).try_for_each(|(passed, entry)| set_origin(transaction, entry.entry, passed.entry))?;
        }
        let mark = (!wanted.is_empty()).then(|| Mark::Inherited(Some(plan.origin.clone())));
        set_mark(transaction, &asset.uuid, data_type, field.kind, mark.as_ref())?;
    }
    if has_steps(&asset.fields) { changed(transaction, &asset.uuid) } else { Ok(()) }
}

impl Store {
    /// Gives what `propagate` would do, and changes nothing: `{plan, uuid, data_type, complete, needs, not_passed_on, count, files,
    /// changes, unchanged_count, unchanged}`.
    ///
    /// - `plan` is the checksum of all of it. `propagate` asks for it.
    /// - `changes`: `{uuid, steps, through, role, revision, made_from, files, fields: [{kind, from, changes: [{action, entry_id, old, new}]}]}`.
    ///   A field with no `changes` has the right values already, and is inherited from here on.
    /// - `unchanged`: `{uuid, steps, through, kind?, reason}`. The reasons: `local`, `declared_local`, `inherited_from_another`, `delivered`,
    ///   `held`, `not_in_catalogue`, `same`.
    /// - Both lists have `limit` items after the first `offset`, at most `MOST_LISTED`. The counts and `plan` are of all of them.
    /// - `complete`: false when there are more than `MOST_WALKED` descendants. `propagate` then refuses.
    pub fn preview(&self, correction: Correction, offset: usize, limit: usize) -> Result<Value> {
        self.preview_within(correction, offset, limit, MOST_WALKED)
    }

    pub(crate) fn preview_within(&self, correction: Correction, offset: usize, limit: usize, most: usize) -> Result<Value> {
        if limit == 0 {
            return refused("limit is 1 or more");
        }
        let plan = self.read(|transaction| plan(transaction, correction, most))?;
        let limit = limit.min(MOST_LISTED);
        let mut needs: Vec<Tier> = plan.assets.iter().flat_map(|asset| &asset.fields).flat_map(|field| &field.steps).flat_map(|step| changed_tiers(plan.data_type.fields, plan.data_type.tier, step.old.as_ref(), step.new.as_ref().map(|(value, _)| value))).map(|(tier, _)| tier).collect();
        needs.sort_unstable();
        needs.dedup();
        let changes: Vec<&Value> = plan.assets.iter().skip(offset).take(limit).map(|asset| &asset.shown).collect();
        let unchanged: Vec<&Value> = plan.unchanged.iter().skip(offset).take(limit).collect();
        Ok(json!({
            "plan": plan.checksum, "uuid": plan.origin, "data_type": plan.data_type.name, "complete": plan.complete, "needs": needs, "not_passed_on": plan.not_passed_on,
            "count": plan.assets.len(), "files": plan.files, "changes": changes, "unchanged_count": plan.unchanged.len(), "unchanged": unchanged
        }))
    }

    /// Carries the values of the asset down to what was made from it, as the preview with the checksum `seen` says. It is a
    /// `Conflict` when anything in the plan is no longer so. Gives `{uuid, data_type, changed, files}`.
    pub fn propagate(&self, correction: Correction, seen: &str, edit: &Edit) -> Result<Value> {
        self.propagate_within(correction, seen, edit, MOST_WALKED)
    }

    pub(crate) fn propagate_within(&self, correction: Correction, seen: &str, edit: &Edit, most: usize) -> Result<Value> {
        self.write(|transaction| {
            let plan = plan(transaction, correction, most)?;
            if !plan.complete {
                return refused(format!("more than {most} assets were made from it: a correction of only some of them is not made"));
            }
            if plan.checksum != seen {
                return Err(Error::Conflict("something changed since the preview, or it was another one: look at the preview again".into()));
            }
            plan.assets.iter().try_for_each(|asset| apply(transaction, &plan, asset, edit))?;
            Ok(json!({"uuid": plan.origin, "data_type": plan.data_type.name, "changed": plan.assets.len(), "files": plan.files}))
        })
    }
}
