// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Follows the review notes along the lineage (WardBeckSystems/WBSps.ca-Site-building-tools#157): a note on a recording shows at the
//! right sample of every file that was made from it.
//!
//! - The relations of the catalogue say what a file was made from. **Which part** of it is in the file, the file says itself: the
//!   recipe in its header. Without a recipe that is known here, the note is shown with no place and with the reason. A place is
//!   never guessed.
//! - Places are counted in seconds as whole fractions, so nothing is lost over many steps and between sample rates. Only the last
//!   one becomes a sample. `certainty` is `exact`, or `nearest` when the place falls between two samples of the file.
//! - A note in a part that was cut away is left out, and counted. Of a note over a range, the part that is left is shown.
//!
//! | `make` of the recipe | What is in the file |
//! |---|---|
//! | `export` | the source from `first_sample` to `end_sample` |
//! | `flac`, `repair`, `adm` | the source from its start |
//! | any, with `clip` | the pieces of the virtual clip `clip`, a record of `utils/virtual-clips` |

use crate::entry::{Entry, EntryRow};
use crate::error::{Error, Result};
use crate::lineage::{edges, MOST_STEPS};
use crate::markers::{self, Marker};
use crate::stacks::stacks_of;
use crate::store::{role_of, uuid_of, Store};
use crate::types::relations::{Family, Side};
use crate::types::text_lines::{State, TextLine, REVIEW_NOTE};
use crate::wave::WaveFile;
use rusqlite::{OptionalExtension, Transaction};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::rc::Rc;
use wbs_virtual_clips::{Clip, SourceKind};

/// The most assets that are looked at for one answer.
const MOST_WALKED: usize = 1000;
/// The most places that are compared with a piece of a file, for one answer. Why: a few small files that each hold the next one many
/// times would give a note millions of places, and the catalogue waits meanwhile.
const MOST_COMPARED: usize = 2_000_000;

/// A time from the start of an asset, in seconds, as a fraction in its lowest terms. None from its functions: a number that is
/// too large to count.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Seconds {
    above: i128,
    below: i128,
}

impl Seconds {
    fn new(above: i128, below: i128) -> Seconds {
        let (mut divisor, mut rest) = (above.abs(), below);
        while rest != 0 {
            (divisor, rest) = (rest, divisor % rest);
        }
        Seconds { above: above / divisor.max(1), below: below / divisor.max(1) }
    }

    fn of(sample: i128, rate: u32) -> Seconds {
        Seconds::new(sample, i128::from(rate.max(1)))
    }

    fn plus(self, other: Seconds) -> Option<Seconds> {
        let above = self.above.checked_mul(other.below)?.checked_add(other.above.checked_mul(self.below)?)?;
        Some(Seconds::new(above, self.below.checked_mul(other.below)?))
    }

    fn minus(self, other: Seconds) -> Option<Seconds> {
        self.plus(Seconds { above: -other.above, ..other })
    }

    fn is_before(self, other: Seconds) -> Option<bool> {
        Some(self.minus(other)?.above < 0)
    }

    /// Gives the nearest sample, and whether it is exactly there.
    fn sample(self, rate: u32) -> Option<(i128, bool)> {
        let samples = self.above.checked_mul(i128::from(rate))?;
        let (whole, rest) = (samples.div_euclid(self.below), samples.rem_euclid(self.below));
        Some((whole + i128::from(rest >= self.below - rest), rest == 0))
    }

    /// Gives the first sample that is not before this time.
    fn sample_from(self, rate: u32) -> Option<i128> {
        let samples = self.above.checked_mul(i128::from(rate))?;
        Some(samples.div_euclid(self.below) + i128::from(samples.rem_euclid(self.below) != 0))
    }
}

/// A part of a source that is in the file that was made from it.
#[derive(Debug, Clone, Copy)]
struct Stretch {
    first: Seconds,
    /// None: to the end of the source.
    end: Option<Seconds>,
    /// Where it starts in the file.
    place: Seconds,
}

/// Which parts of a source are in a file, or why that is not known.
type Step = std::result::Result<Vec<Stretch>, String>;

/// Where a note is.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    first: Seconds,
    /// None: the note is at one point.
    end: Option<Seconds>,
    /// The end of the part that it is in.
    limit: Option<Seconds>,
    /// A part of the note was cut away.
    is_cut: bool,
}

impl Place {
    /// Gives this place in the file that has these parts of the source. A part that is heard twice gives two.
    fn through(self, stretches: &[Stretch]) -> Option<Vec<Place>> {
        let mut places = Vec::new();
        for stretch in stretches {
            let starts_before = self.first.is_before(stretch.first)?;
            let is_after = match stretch.end {
                Some(end) => !self.first.is_before(end)?,
                None => false,
            };
            let first = if starts_before { stretch.first } else { self.first };
            let (end, ends_after) = match (self.end, stretch.end) {
                (Some(own), Some(end)) if end.is_before(own)? => (Some(end), true),
                (own, _) => (own, false),
            };
            let is_there = match end {
                Some(end) => first.is_before(end)?,
                None => !starts_before,
            };
            if is_after || !is_there {
                continue;
            }
            let moved = |time: Seconds| time.minus(stretch.first)?.plus(stretch.place);
            let optional = |time: Option<Seconds>| time.map_or(Some(None), |time| moved(time).map(Some));
            places.push(Place { first: moved(first)?, end: optional(end)?, limit: optional(stretch.end)?, is_cut: self.is_cut || starts_before || ends_after });
        }
        Some(places)
    }

    fn json(self, rate: u32) -> Option<Value> {
        let (mut first, is_exact) = self.first.sample(rate)?;
        let last = match self.limit {
            Some(limit) => limit.sample_from(rate)?,
            None => i128::MAX,
        };
        // The nearest sample of a place just before a cut can be the one after it.
        first = first.min(last - 1).max(0);
        let mut place = json!({"sample": i64::try_from(first).ok()?, "sample_rate": rate});
        let mut is_all_exact = is_exact;
        if let Some(end) = self.end {
            let (end, is_exact) = end.sample(rate)?;
            place["duration_samples"] = json!(i64::try_from((end.min(last) - first).max(1)).ok()?);
            is_all_exact &= is_exact;
        }
        place["certainty"] = json!(if is_all_exact { "exact" } else { "nearest" });
        if self.is_cut {
            place["cut"] = json!(true);
        }
        Some(place)
    }
}

/// What the file of an asset says of itself.
#[derive(Default)]
struct Origin {
    recipe: Value,
    source: Option<String>,
    sample_rate: Option<u32>,
    clip: Option<Clip>,
    /// False: no file of the asset can be read.
    is_read: bool,
}

/// One note as it was found.
struct Found {
    steps: usize,
    revision: i64,
    asset: String,
    entry: i64,
    note: TextLine,
    places: Vec<Value>,
    /// Why a place is not known.
    reason: Option<String>,
}

impl Found {
    fn json(&self) -> Value {
        let reason = self.reason.as_ref().filter(|_| self.places.is_empty());
        json!({"asset": self.asset, "steps": self.steps, "entry_id": self.entry, "revision": self.revision, "note": self.note, "places": self.places, "reason": reason})
    }
}

/// Gives the review notes of an asset with the number and the revision of each, in the order in which they were made.
pub(crate) fn own_notes(transaction: &Transaction, uuid: &str) -> Result<Vec<(i64, i64, TextLine)>> {
    // By the type first: an asset can have thousands of captions.
    let sql = "SELECT entry_id, line_revision FROM entry JOIN text_line USING (entry_id) JOIN entry_term USING (entry_id)
               WHERE asset_uuid = ?1 AND data_type = 'text_lines' AND field = 'type' AND lower(trim(label)) = ?2 ORDER BY position";
    let mut statement = transaction.prepare(sql)?;
    let numbers = statement.query_map([uuid, REVIEW_NOTE], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<Vec<(i64, i64)>>>()?;
    numbers.into_iter().map(|(entry, revision)| Ok((entry, revision, TextLine::load(&EntryRow { connection: transaction, entry })?))).collect()
}

/// The walk from a file up to everything that it was made from.
struct Walk<'walk> {
    transaction: &'walk Transaction<'walk>,
    origins: HashMap<String, Rc<Origin>>,
    found: Vec<Found>,
    /// The entries that a cut took away.
    cut: BTreeSet<i64>,
    /// What could not be followed, with the reason.
    not_followed: BTreeSet<String>,
    walked: usize,
    /// How many places can still be compared with a piece of a file.
    left: usize,
}

impl<'walk> Walk<'walk> {
    fn new(transaction: &'walk Transaction) -> Walk<'walk> {
        Walk { transaction, origins: HashMap::new(), found: Vec::new(), cut: BTreeSet::new(), not_followed: BTreeSet::new(), walked: 0, left: MOST_COMPARED }
    }

    /// Reads the header of the first file of the asset that is there.
    fn origin(&mut self, uuid: &str) -> Result<Rc<Origin>> {
        if let Some(origin) = self.origins.get(uuid) {
            return Ok(origin.clone());
        }
        let mut statement = self.transaction.prepare("SELECT path FROM asset_file WHERE asset_uuid = ?1 ORDER BY path")?;
        let paths = statement.query_map([uuid], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let file = paths.iter().filter_map(|path| WaveFile::read(Path::new(path)).ok()).find(|file| file.uuid.as_deref() == Some(uuid));
        let origin = file.map_or_else(Origin::default, |file| {
            let sample_rate = file.sample_rate();
            let clip = Clip::read(&file.recipe["clip"].to_string()).ok();
            Origin { clip, sample_rate, recipe: file.recipe, source: file.source, is_read: true }
        });
        let origin = Rc::new(origin);
        self.origins.insert(uuid.into(), origin.clone());
        Ok(origin)
    }

    /// Gives the sample rate of an asset: from its technical format, from its file, or from its source when the recipe changes no
    /// sample. `with_notes`: else from its own notes, which count in it. None: nothing says it.
    fn sample_rate(&mut self, uuid: &str, with_notes: bool) -> Result<Option<u32>> {
        const OF_FORMAT: &str = "SELECT sampling_rate FROM technical_format JOIN entry USING (entry_id) WHERE asset_uuid = ?1 AND sampling_rate > 0 ORDER BY position LIMIT 1";
        const OF_NOTES: &str = "SELECT sample_rate FROM text_line JOIN entry USING (entry_id) WHERE asset_uuid = ?1 AND sample_rate > 0 ORDER BY position LIMIT 1";
        let mut asset = uuid.to_string();
        for _ in 0..MOST_WALKED {
            let ask = |sql: &str| self.transaction.query_row(sql, [&asset], |row| row.get::<_, u32>(0)).optional();
            let (of_format, of_notes) = (ask(OF_FORMAT)?, if with_notes { ask(OF_NOTES)? } else { None });
            let origin = self.origin(&asset)?;
            if let Some(rate) = of_format.or(origin.sample_rate).or(of_notes) {
                return Ok(Some(rate));
            }
            match &origin.source {
                Some(source) if keeps_every_sample(&origin.recipe) => asset = source.clone(),
                _ => return Ok(None),
            }
        }
        Ok(None)
    }

    /// Gives which parts of `parent` are in the file of `child`.
    fn step(&mut self, child: &str, parent: &str) -> Result<Step> {
        let origin = self.origin(child)?;
        if !origin.is_read {
            return Ok(Err(format!("no file of {child} can be read, so nothing says which part of {parent} is in it")));
        }
        if let Some(clip) = &origin.clip {
            let stretches = of_clip(clip, parent);
            return Ok(if stretches.is_empty() { Err(format!("the virtual clip in {child} does not name {parent}")) } else { Ok(stretches) });
        }
        if origin.source.as_deref() != Some(parent) {
            return Ok(Err(format!("the file of {child} does not say which part of {parent} is in it")));
        }
        if keeps_every_sample(&origin.recipe) {
            return Ok(Ok(vec![Stretch { first: Seconds::of(0, 1), end: None, place: Seconds::of(0, 1) }]));
        }
        let (first, end) = (origin.recipe["first_sample"].as_u64(), origin.recipe["end_sample"].as_u64());
        let (Some("export"), Some(first), Some(end)) = (origin.recipe["make"].as_str(), first, end) else {
            return Ok(Err(format!("the recipe in the file of {child} does not say which part of {parent} is in it")));
        };
        let Some(rate) = self.sample_rate(parent, true)? else { return Ok(Err(format!("the sample rate of {parent} is not known"))) };
        Ok(Ok(vec![Stretch { first: Seconds::of(first.into(), rate), end: Some(Seconds::of(end.into(), rate)), place: Seconds::of(0, 1) }]))
    }

    /// Gives what an asset was made from: by the relations, and by the virtual clip in its file.
    fn parents(&mut self, uuid: &str) -> Result<BTreeSet<String>> {
        let edges = edges(self.transaction, uuid)?;
        let mut parents: BTreeSet<String> = edges.into_iter().filter(|edge| edge.meaning.family == Some(Family::Lineage) && edge.side() == Side::Above).map(|edge| edge.other).collect();
        // A version stack (#158) has no audio: no file was made from it.
        for stack in stacks_of(self.transaction, uuid)? {
            parents.remove(&stack);
        }
        if let Some(clip) = &self.origin(uuid)?.clip {
            parents.extend(self.sources_of(clip));
        }
        Ok(parents)
    }

    /// Gives the recordings that a clip names. A clip inside it has a record of its own, which is not here.
    fn sources_of(&mut self, clip: &Clip) -> BTreeSet<String> {
        let (recordings, clips): (Vec<_>, Vec<_>) = clip.pieces.iter().map(|piece| &piece.source).partition(|source| source.kind == SourceKind::Asset);
        self.not_followed.extend(clips.iter().map(|source| format!("the virtual clip {} inside another one: its record is not here", source.uuid)));
        recordings.iter().map(|source| source.uuid.to_string()).collect()
    }

    /// Adds the notes of `uuid`, and then those of everything that it was made from. `way`: the steps from the file that was
    /// asked for up to this asset. `line`: the assets on that way.
    fn climb(&mut self, uuid: &str, rate: Option<u32>, way: &mut Vec<Step>, line: &mut Vec<String>) -> Result<()> {
        if self.walked == MOST_WALKED {
            self.not_followed.insert(format!("only the first {MOST_WALKED} assets were looked at"));
            return Ok(());
        }
        self.walked += 1;
        line.push(uuid.into());
        for (entry, revision, note) in own_notes(self.transaction, uuid)? {
            self.place(Found { steps: way.len(), revision, asset: uuid.into(), entry, note, places: Vec::new(), reason: None }, rate, way);
        }
        for parent in self.parents(uuid)? {
            if line.contains(&parent) {
                self.not_followed.insert(format!("{parent} was made from itself"));
                continue;
            }
            let step = self.step(uuid, &parent)?;
            way.push(step);
            self.climb(&parent, rate, way, line)?;
            way.pop();
        }
        line.pop();
        Ok(())
    }

    /// Finds the places of a note over the way, and adds it. A note that two ways lead to is one note with the places of both.
    fn place(&mut self, mut found: Found, rate: Option<u32>, way: &[Step]) {
        let position = &found.note.position;
        let time = |sample: i64| Seconds::of(sample.into(), position.sample_rate);
        let start = Place { first: time(position.sample), end: position.duration_samples.map(|duration| time(position.sample + duration)), limit: None, is_cut: false };
        // With no rate of the asset, its own notes still count in theirs.
        let rate = rate.or(way.is_empty().then_some(position.sample_rate));
        let left = &mut self.left;
        let places = way.iter().rev().try_fold(vec![start], |places, step| {
            let stretches = step.as_ref().map_err(String::clone)?;
            *left = left.checked_sub(places.len().saturating_mul(stretches.len())).ok_or("there are too many pieces between its file and this one")?;
            let moved = places.into_iter().map(|place| place.through(stretches)).collect::<Option<Vec<_>>>();
            moved.map(|places| places.concat()).ok_or_else(|| "the numbers of its samples are too large".to_string())
        });
        let places = places.and_then(|places| {
            let rate = rate.ok_or("the sample rate of this file is not known")?;
            places.into_iter().map(|place| place.json(rate)).collect::<Option<Vec<_>>>().ok_or_else(|| "the numbers of its samples are too large".to_string())
        });
        match places {
            Ok(places) if places.is_empty() => {
                self.cut.insert(found.entry);
                return;
            }
            Ok(places) => found.places = places,
            Err(reason) => found.reason = Some(reason),
        }
        match self.found.iter_mut().find(|known| known.entry == found.entry) {
            // Each of its places is compared with all that are known.
            Some(known) if known.places.len().saturating_mul(found.places.len()) > self.left => {
                self.not_followed.insert(format!("a note of {} has too many places", known.asset));
            }
            Some(known) => {
                self.left -= known.places.len() * found.places.len();
                known.places.extend(found.places.into_iter().filter(|place| !known.places.contains(place)).collect::<Vec<_>>());
                known.steps = known.steps.min(found.steps);
            }
            None => self.found.push(found),
        }
    }

    /// Gives the notes in the order of their places. Those with no place come last.
    fn sort(&mut self) {
        let first = |found: &Found| found.places.iter().filter_map(|place| place["sample"].as_i64()).min().unwrap_or(i64::MAX);
        self.found.iter_mut().for_each(|found| found.places.sort_by_key(|place| place["sample"].as_i64()));
        self.found.sort_by_key(|found| (first(found), found.entry));
        let found: BTreeSet<i64> = self.found.iter().map(|found| found.entry).collect();
        self.cut.retain(|entry| !found.contains(entry));
    }

    fn json(mut self, uuid: &str, rate: Option<u32>) -> Value {
        self.sort();
        let notes: Vec<Value> = self.found.iter().map(Found::json).collect();
        json!({"uuid": uuid, "sample_rate": rate, "notes": notes, "cut_away": self.cut.len(), "not_followed": self.not_followed})
    }
}

/// Gives the sample rate of an asset when its format or its file says it.
pub(crate) fn declared_rate(transaction: &Transaction, uuid: &str) -> Result<Option<u32>> {
    Walk::new(transaction).sample_rate(uuid, false)
}

/// Tells whether a recipe makes a file with the samples of its source, from the first one on.
fn keeps_every_sample(recipe: &Value) -> bool {
    ["flac", "repair", "adm"].iter().any(|make| recipe["make"] == *make)
}

/// Gives the parts of the recording `uuid` in a virtual clip.
fn of_clip(clip: &Clip, uuid: &str) -> Vec<Stretch> {
    // `Clip::read` has checked it.
    let starts = clip.starts().map(|(starts, _)| starts).unwrap_or_default();
    let pieces = clip.pieces.iter().zip(starts).filter(|(piece, _)| piece.source.kind == SourceKind::Asset && piece.source.uuid.to_string() == uuid);
    pieces
        .map(|(piece, start)| {
            let time = |sample: u64| Seconds::of(sample.into(), piece.source.sample_rate);
            Stretch { first: time(piece.first_sample), end: Some(time(piece.last_sample + 1)), place: Seconds::of(start.into(), clip.sample_rate) }
        })
        .collect()
}

/// Walks from an asset up its lineage.
fn walk<'walk>(transaction: &'walk Transaction, uuid: &str) -> Result<(Walk<'walk>, Option<u32>)> {
    let mut walk = Walk::new(transaction);
    let rate = walk.sample_rate(uuid, true)?;
    walk.climb(uuid, rate, &mut Vec::new(), &mut Vec::new())?;
    Ok((walk, rate))
}

/// Gives the markers for the file of an asset as chunks: its review notes and those of its sources, but for the ones that are done
/// and the ones whose place is not known. The names of the writers are not in them.
pub(crate) fn markers(transaction: &Transaction, uuid: &str) -> Result<Vec<u8>> {
    let (mut walk, rate) = walk(transaction, uuid)?;
    walk.sort();
    let mut markers = Vec::new();
    for found in walk.found.iter().filter(|found| found.note.state != Some(State::Done)) {
        for place in found.places.iter().filter(|place| place["sample_rate"].as_u64() == rate.map(u64::from)) {
            let count = |name: &str| place[name].as_u64().unwrap_or_default();
            markers.push(Marker { sample: count("sample"), duration: count("duration_samples"), label: found.note.text.clone() });
        }
    }
    markers.sort_by_key(|marker| marker.sample);
    Ok(markers::chunks(&markers))
}

/// Puts every export that was made from the asset into the write-back queue, because the notes in them have changed.
pub(crate) fn queue_descendants(transaction: &Transaction, uuid: &str) -> Result<()> {
    for step in crate::lineage::reach(transaction, uuid, Family::Lineage, Side::Below, MOST_STEPS)? {
        crate::write_back::queue_asset(transaction, &step.uuid)?;
    }
    Ok(())
}

impl Store {
    /// Gives the review notes of an asset, and those of everything that it was made from at their places in it:
    /// `{uuid, sample_rate, notes: [{asset, steps, entry_id, revision, note, places: [{sample, sample_rate, duration_samples?, certainty,
    /// cut?}], reason}], cut_away, not_followed}`.
    ///
    /// - `asset` has the note; `steps` is 0 for a note on the asset itself.
    /// - `reason`: why the note has no place. The note is still there, because it can be about something that is heard.
    /// - `cut_away`: how many notes are about a part that is not in the file.
    pub fn notes(&self, uuid: &str) -> Result<Value> {
        let uuid = uuid_of(uuid)?;
        self.read(|transaction| {
            role_of(transaction, &uuid)?;
            let (walk, rate) = walk(transaction, &uuid)?;
            Ok(walk.json(&uuid, rate))
        })
    }

    /// Gives the same for a virtual clip that is not a file yet, from its record (`utils/virtual-clips`).
    pub fn notes_of_clip(&self, record: &Value) -> Result<Value> {
        let clip = Clip::read(&record.to_string()).map_err(|refusal| Error::Refused(refusal.to_string()))?;
        self.read(|transaction| {
            let mut walk = Walk::new(transaction);
            let name = clip.uuid.to_string();
            for source in walk.sources_of(&clip) {
                let mut way = vec![Ok(of_clip(&clip, &source))];
                walk.climb(&source, Some(clip.sample_rate), &mut way, &mut vec![name.clone()])?;
            }
            Ok(walk.json(&name, Some(clip.sample_rate)))
        })
    }
}

#[cfg(test)]
#[path = "follow_tests.rs"]
mod tests;
