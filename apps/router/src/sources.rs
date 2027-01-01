// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Studio aliases: up to 64 named sources, and the list of each studio that feeds them (XTM (Ward-Beck XTM console)
//! issue WardBeckSystems/XTM.WBSps.ca#443).
//!
//! A named source is a flow with a fixed address, `wbs-source-<n>`. A strip points to the source. What feeds the
//! source comes from the list of the studio in use: USE STUDIO B changes only the inputs of the sources, never a
//! strip, a level or a bus.
//!
//! Why a separate file: the lists, their checks and their file are plain data, with no audio and no lock, so the
//! tests try them alone. `source_routes.rs` writes their result into the route table of the router.
//!
//! The lists, in `sources.json` beside the log (in no snapshot, so RECALL never changes the studio):
//! ```text
//! {"sources": [{"number": 3, "name": "HOST", "show": "arena:hockey", "channels": 1}],
//!  "studios": [{"studio": 2, "name": "STUDIO B", "venue": "studio", "room": 2,
//!               "entries": [{"name": "HOST", "input": "wbs-rx9", "first_channel": 5, "gain_decibels": 3}]}],
//!  "in_use": {"": 1, "arena:hockey": 2}}
//! ```
//! - A source belongs to a show, or to the console (the show `""`). Its width is fixed: 1 or 2 channels.
//! - A list goes by name: HOST of two shows in one studio is one socket.
//! - `in_use` gives the studio of each show; a show without one uses the studio of the console.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// The most named sources. Why: each is a destination of the router, written each millisecond.
pub const SOURCES: usize = 64;
/// The most studios.
pub const STUDIOS: usize = 16;
/// The most letters of a name.
const NAME_LENGTH: usize = 32;
/// The lowest and the highest trim of an entry, in decibels.
const TRIM_LOWEST: f64 = -96.0;
const TRIM_HIGHEST: f64 = 20.0;
/// The highest first channel of an entry (from 1).
const FIRST_CHANNEL_HIGHEST: u64 = 64;

/// One named source.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// 1 … `SOURCES`: the number in `wbs-source-<number>`. It never changes.
    pub number: usize,
    pub name: String,
    /// The show that the source belongs to; `""` is the console.
    pub show: String,
    /// 1 or 2.
    pub channels: usize,
}

/// What one studio gives for one name.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    /// The flow that feeds the source in this studio.
    pub input: String,
    /// The first channel of the flow that the source takes, from 1 (microphone 5 of an eight-channel box).
    pub first_channel: usize,
    pub gain_decibels: f64,
}

/// One studio and its list.
#[derive(Clone, Debug, PartialEq)]
pub struct Studio {
    /// 1 … `STUDIOS`.
    pub studio: usize,
    pub name: String,
    /// The venue and the room that the studio names, for the show (`/api/shows`) and the rooms; empty and 0: none.
    pub venue: String,
    pub room: u64,
    pub entries: Vec<Entry>,
}

/// What one source takes now, or why it waits.
#[derive(Clone, Debug, PartialEq)]
pub struct Patch {
    pub number: usize,
    pub name: String,
    pub channels: usize,
    /// The flow that feeds the source; empty: the source waits, in silence.
    pub input: String,
    pub first_channel: usize,
    pub gain_decibels: f64,
    /// Why the source has no input; empty when it has one.
    pub why: String,
}

/// The lists.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lists {
    pub sources: Vec<Source>,
    pub studios: Vec<Studio>,
    /// The studio in use of each show (`""`: the console). A show that is not here uses the studio of the console.
    pub in_use: BTreeMap<String, usize>,
}

/// Gives a name as it is kept: no control character, trimmed, at most `NAME_LENGTH` letters. Empty is refused.
fn name_of(fields: &Map<String, Value>, key: &str) -> Result<String, String> {
    let given = fields.get(key).and_then(Value::as_str).ok_or(format!("{key}: a name"))?;
    let kept = given.chars().filter(|character| !character.is_control()).take(NAME_LENGTH).collect::<String>().trim().to_string();
    if kept.is_empty() {
        return Err(format!("{key}: a name"));
    }
    Ok(kept)
}

/// Gives a whole number of `fields` in a range, or the error that names the range.
fn number_of(fields: &Map<String, Value>, key: &str, lowest: u64, highest: u64) -> Result<u64, String> {
    fields.get(key).and_then(Value::as_u64).filter(|number| (lowest..=highest).contains(number)).ok_or(format!("{key}: {lowest} … {highest}"))
}

/// Tells if a flow can feed a source: not a router output and not another source.
pub fn can_feed(flow: &str) -> bool {
    !flow.is_empty() && !flow.starts_with("wbs-router-") && !flow.starts_with("wbs-source-")
}

impl Lists {
    /// Reads the content of `sources.json`. A damaged file gives empty lists; a damaged part is left out.
    pub fn restored(saved: &Value) -> Lists {
        let mut lists = Lists::default();
        for entry in saved["sources"].as_array().into_iter().flatten() {
            let (Some(number), Some(name)) = (entry["number"].as_u64().map(|number| number as usize), entry["name"].as_str()) else { continue };
            if !(1..=SOURCES).contains(&number) || name.is_empty() || lists.sources.iter().any(|source| source.number == number) {
                continue;
            }
            let channels = if entry["channels"] == 2 { 2 } else { 1 };
            lists.sources.push(Source { number, name: name.to_string(), show: entry["show"].as_str().unwrap_or("").to_string(), channels });
        }
        for saved_studio in saved["studios"].as_array().into_iter().flatten() {
            let Some(studio) = saved_studio["studio"].as_u64().map(|number| number as usize).filter(|number| (1..=STUDIOS).contains(number)) else { continue };
            if lists.studios.iter().any(|known| known.studio == studio) {
                continue;
            }
            let entries = saved_studio["entries"].as_array().into_iter().flatten().filter_map(|entry| {
                let input = entry["input"].as_str().filter(|flow| can_feed(flow))?;
                Some(Entry {
                    name: entry["name"].as_str().filter(|name| !name.is_empty())?.to_string(),
                    input: input.to_string(),
                    first_channel: entry["first_channel"].as_u64().unwrap_or(1).clamp(1, FIRST_CHANNEL_HIGHEST) as usize,
                    gain_decibels: entry["gain_decibels"].as_f64().unwrap_or(0.0).clamp(TRIM_LOWEST, TRIM_HIGHEST),
                })
            });
            lists.studios.push(Studio {
                studio,
                name: saved_studio["name"].as_str().unwrap_or("").to_string(),
                venue: saved_studio["venue"].as_str().unwrap_or("").to_string(),
                room: saved_studio["room"].as_u64().unwrap_or(0),
                entries: entries.collect(),
            });
        }
        for (show, studio) in saved["in_use"].as_object().into_iter().flatten() {
            if let Some(studio) = studio.as_u64().map(|number| number as usize).filter(|number| lists.studios.iter().any(|known| known.studio == *number)) {
                lists.in_use.insert(show.clone(), studio);
            }
        }
        lists
    }

    /// Gives the content of the file.
    pub fn saved(&self) -> Value {
        let sources: Vec<Value> = self.sources.iter().map(|source| json!({"number": source.number, "name": source.name, "show": source.show, "channels": source.channels})).collect();
        let studios: Vec<Value> = self
            .studios
            .iter()
            .map(|studio| {
                let entries: Vec<Value> = studio.entries.iter().map(|entry| json!({"name": entry.name, "input": entry.input, "first_channel": entry.first_channel, "gain_decibels": entry.gain_decibels})).collect();
                json!({"studio": studio.studio, "name": studio.name, "venue": studio.venue, "room": studio.room, "entries": entries})
            })
            .collect();
        json!({"sources": sources, "studios": studios, "in_use": self.in_use})
    }

    /// Gives the studio in use of a show: its own, else the studio of the console; 0 when there is none.
    pub fn studio_of(&self, show: &str) -> usize {
        self.in_use.get(show).or_else(|| self.in_use.get("")).copied().unwrap_or(0)
    }

    /// Gives what each source takes with the studios in use, in the order of the numbers.
    pub fn patches(&self) -> Vec<Patch> {
        let mut patches: Vec<Patch> = self.sources.iter().map(|source| self.patch_of(source, self.studio_of(&source.show))).collect();
        patches.sort_by_key(|patch| patch.number);
        patches
    }

    /// Gives what one source takes in one studio.
    fn patch_of(&self, source: &Source, studio: usize) -> Patch {
        let waiting = |why: String| Patch { number: source.number, name: source.name.clone(), channels: source.channels, input: String::new(), first_channel: 1, gain_decibels: 0.0, why };
        let Some(list) = self.studios.iter().find(|known| known.studio == studio) else { return waiting("no studio is in use".into()) };
        match list.entries.iter().find(|entry| entry.name == source.name) {
            Some(entry) => Patch { input: entry.input.clone(), first_channel: entry.first_channel, gain_decibels: entry.gain_decibels, ..waiting(String::new()) },
            None => waiting(format!("{} has no {}", if list.name.is_empty() { format!("STUDIO {studio}") } else { list.name.clone() }, source.name)),
        }
    }

    /// Applies one action of POST /api/sources. A refused action changes nothing.
    pub fn apply(&mut self, fields: &Map<String, Value>) -> Result<(), String> {
        match fields.get("action").and_then(Value::as_str).unwrap_or("") {
            "source" => self.set_source(fields),
            "studio" => self.set_studio(fields),
            "entry" => self.set_entry(fields),
            "use" => self.set_in_use(fields),
            "remove" => self.remove(fields),
            _ => Err("action: source, studio, entry, use or remove".into()),
        }
    }

    /// `{"action": "source", "name", "show"?, "channels"?}` makes a source at the lowest free number. With a
    /// `number` it renames that source, and the entries of its old name with it (copied when another source still
    /// has the old name).
    fn set_source(&mut self, fields: &Map<String, Value>) -> Result<(), String> {
        let name = name_of(fields, "name")?;
        let channels = match fields.get("channels") {
            Some(_) => Some(number_of(fields, "channels", 1, 2)? as usize),
            None => None,
        };
        if fields.contains_key("number") {
            let number = number_of(fields, "number", 1, SOURCES as u64)? as usize;
            let place = self.sources.iter().position(|source| source.number == number).ok_or(format!("number: source {number} is not declared"))?;
            let show = fields.get("show").and_then(Value::as_str).map_or(self.sources[place].show.clone(), str::to_string);
            if self.sources.iter().any(|source| source.number != number && source.name == name && source.show == show) {
                return Err(format!("{name}: this show has a source of that name"));
            }
            let before = std::mem::replace(&mut self.sources[place].name, name.clone());
            self.sources[place].show = show;
            if let Some(channels) = channels {
                self.sources[place].channels = channels;
            }
            if before != name {
                self.rename_entries(&before, &name);
            }
            return Ok(());
        }
        let show = fields.get("show").and_then(Value::as_str).unwrap_or("").to_string();
        if self.sources.iter().any(|source| source.name == name && source.show == show) {
            return Err(format!("{name}: this show has a source of that name"));
        }
        let number = (1..=SOURCES).find(|candidate| !self.sources.iter().any(|source| source.number == *candidate)).ok_or(format!("at most {SOURCES} sources"))?;
        self.sources.push(Source { number, name, show, channels: channels.unwrap_or(1) });
        Ok(())
    }

    /// Gives the entries of the name `before` the name `after`: moved, or copied while another source has `before`.
    /// A studio that has an entry `after` already keeps it.
    fn rename_entries(&mut self, before: &str, after: &str) {
        let still_used = self.sources.iter().any(|source| source.name == before);
        for studio in &mut self.studios {
            let Some(place) = studio.entries.iter().position(|entry| entry.name == before) else { continue };
            if studio.entries.iter().any(|entry| entry.name == after) {
                if !still_used {
                    studio.entries.remove(place);
                }
                continue;
            }
            if still_used {
                let copy = Entry { name: after.to_string(), ..studio.entries[place].clone() };
                studio.entries.push(copy);
            } else {
                studio.entries[place].name = after.to_string();
            }
        }
    }

    /// `{"action": "studio", "studio": 2, "name", "venue"?, "room"?}` makes a studio or names it again.
    fn set_studio(&mut self, fields: &Map<String, Value>) -> Result<(), String> {
        let number = number_of(fields, "studio", 1, STUDIOS as u64)? as usize;
        let name = name_of(fields, "name")?;
        let venue = fields.get("venue").and_then(Value::as_str);
        let room = fields.get("room").and_then(Value::as_u64);
        match self.studios.iter_mut().find(|known| known.studio == number) {
            Some(known) => {
                known.name = name;
                if let Some(venue) = venue {
                    known.venue = venue.chars().filter(|character| !character.is_control()).take(NAME_LENGTH).collect();
                }
                known.room = room.unwrap_or(known.room);
            }
            None => {
                let venue = venue.unwrap_or("").chars().filter(|character| !character.is_control()).take(NAME_LENGTH).collect();
                self.studios.push(Studio { studio: number, name, venue, room: room.unwrap_or(0), entries: Vec::new() });
                self.studios.sort_by_key(|known| known.studio);
            }
        }
        Ok(())
    }

    /// `{"action": "entry", "studio": 2, "name": "HOST", "input": "wbs-rx9", "first_channel"?: 5, "gain_decibels"?}`
    /// says what the studio gives for a name. An empty `input` takes the entry away.
    fn set_entry(&mut self, fields: &Map<String, Value>) -> Result<(), String> {
        let number = number_of(fields, "studio", 1, STUDIOS as u64)? as usize;
        let name = name_of(fields, "name")?;
        if !self.sources.iter().any(|source| source.name == name) {
            return Err(format!("{name}: no source has that name"));
        }
        let input = fields.get("input").and_then(Value::as_str).ok_or("input: a flow id, or \"\" for none")?.to_string();
        if !input.is_empty() && !can_feed(&input) {
            return Err(format!("{input}: not an input of a source (a router output or another source cannot feed a source)"));
        }
        let first_channel = match fields.get("first_channel") {
            Some(_) => number_of(fields, "first_channel", 1, FIRST_CHANNEL_HIGHEST)? as usize,
            None => 1,
        };
        let gain_decibels = match fields.get("gain_decibels") {
            Some(value) => value.as_f64().filter(|decibels| (TRIM_LOWEST..=TRIM_HIGHEST).contains(decibels)).ok_or(format!("gain_decibels: {TRIM_LOWEST} … {TRIM_HIGHEST}"))?,
            None => 0.0,
        };
        let studio = self.studios.iter_mut().find(|known| known.studio == number).ok_or(format!("studio: studio {number} is not declared"))?;
        studio.entries.retain(|entry| entry.name != name);
        if !input.is_empty() {
            studio.entries.push(Entry { name, input, first_channel, gain_decibels });
        }
        Ok(())
    }

    /// `{"action": "use", "show": "arena:hockey", "studio": 2}` sets the studio in use of a show (`""`, or no
    /// `show`: the console). Studio 0 gives the show the studio of the console again.
    fn set_in_use(&mut self, fields: &Map<String, Value>) -> Result<(), String> {
        let show = fields.get("show").and_then(Value::as_str).unwrap_or("").to_string();
        let studio = number_of(fields, "studio", 0, STUDIOS as u64)? as usize;
        if studio == 0 {
            self.in_use.remove(&show);
            return Ok(());
        }
        if !self.studios.iter().any(|known| known.studio == studio) {
            return Err(format!("studio: studio {studio} is not declared"));
        }
        self.in_use.insert(show, studio);
        Ok(())
    }

    /// `{"action": "remove", "number": 3}` takes a source away (its entries too, when no other source has its name);
    /// `{"action": "remove", "studio": 2}` takes a studio away, and the shows that used it use the console's.
    fn remove(&mut self, fields: &Map<String, Value>) -> Result<(), String> {
        if fields.contains_key("number") {
            let number = number_of(fields, "number", 1, SOURCES as u64)? as usize;
            let place = self.sources.iter().position(|source| source.number == number).ok_or(format!("number: source {number} is not declared"))?;
            let gone = self.sources.remove(place);
            if !self.sources.iter().any(|source| source.name == gone.name) {
                for studio in &mut self.studios {
                    studio.entries.retain(|entry| entry.name != gone.name);
                }
            }
            return Ok(());
        }
        let studio = number_of(fields, "studio", 1, STUDIOS as u64)? as usize;
        let place = self.studios.iter().position(|known| known.studio == studio).ok_or(format!("studio: studio {studio} is not declared"))?;
        self.studios.remove(place);
        self.in_use.retain(|_, used| *used != studio);
        Ok(())
    }

    /// Gives what USE of `studio` for `show` would do: how many sources change their input, and the names of the
    /// sources that would wait (no entry, or `present` says that the flow is not there).
    ///
    /// Why: the first press of USE shows `STUDIO B: 6 change, GUEST 2 waiting`; the second acts.
    pub fn result_of(&self, show: &str, studio: usize, present: &dyn Fn(&str) -> bool) -> Value {
        let mut after = self.clone();
        if studio == 0 {
            after.in_use.remove(show);
        } else {
            after.in_use.insert(show.to_string(), studio);
        }
        let (now, then) = (self.patches(), after.patches());
        let changed = now.iter().zip(&then).filter(|(before, next)| (&before.input, before.first_channel, before.gain_decibels) != (&next.input, next.first_channel, next.gain_decibels)).count();
        // only the sources that this USE reaches: the show's own, and with the console's studio each show without one
        let reached = |patch: &&Patch| self.sources.iter().any(|source| source.number == patch.number && (source.show == show || (show.is_empty() && !self.in_use.contains_key(&source.show))));
        let waiting: Vec<&str> = then.iter().filter(reached).filter(|patch| patch.input.is_empty() || !present(&patch.input)).map(|patch| patch.name.as_str()).collect();
        json!({"changed": changed, "waiting": waiting})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    /// Two studios with HOST and GUEST, and the console in studio 1.
    fn two_studios() -> Lists {
        let mut lists = Lists::default();
        for action in [
            json!({"action": "source", "name": "HOST", "show": "arena:hockey", "channels": 1}),
            json!({"action": "source", "name": "GUEST", "show": "arena:hockey", "channels": 2}),
            json!({"action": "studio", "studio": 1, "name": "STUDIO A", "venue": "studio", "room": 1}),
            json!({"action": "studio", "studio": 2, "name": "STUDIO B", "venue": "studio", "room": 2}),
            json!({"action": "entry", "studio": 1, "name": "HOST", "input": "wbs-rx1"}),
            json!({"action": "entry", "studio": 1, "name": "GUEST", "input": "wbs-rx2"}),
            json!({"action": "entry", "studio": 2, "name": "HOST", "input": "wbs-rx9", "first_channel": 5, "gain_decibels": 3}),
            json!({"action": "use", "studio": 1}),
        ] {
            lists.apply(&fields(action)).unwrap();
        }
        lists
    }

    /// USE changes only what feeds the sources: the numbers, the names and the widths stay.
    #[test]
    fn use_changes_only_what_feeds_the_sources() {
        let mut lists = two_studios();
        let before = lists.patches();
        assert_eq!((before[0].number, before[0].input.as_str(), before[0].first_channel), (1, "wbs-rx1", 1));
        assert_eq!((before[1].number, before[1].input.as_str(), before[1].channels), (2, "wbs-rx2", 2));
        // the first press: what would change, and who would wait
        let result = lists.result_of("arena:hockey", 2, &|flow| flow != "wbs-absent");
        assert_eq!(result, json!({"changed": 2, "waiting": ["GUEST"]}));
        assert_eq!(lists.patches(), before, "a preview changes nothing");
        lists.apply(&fields(json!({"action": "use", "show": "arena:hockey", "studio": 2}))).unwrap();
        let after = lists.patches();
        assert_eq!((after[0].input.as_str(), after[0].first_channel, after[0].gain_decibels, after[0].why.as_str()), ("wbs-rx9", 5, 3.0, ""));
        assert_eq!((after[1].input.as_str(), after[1].why.as_str()), ("", "STUDIO B has no GUEST"), "no entry: the source waits in silence");
        assert_eq!((after[0].number, after[0].channels, after[1].number, after[1].channels), (1, 1, 2, 2));
        // an entry of the studio in use patches at once
        lists.apply(&fields(json!({"action": "entry", "studio": 2, "name": "GUEST", "input": "wbs-rx10"}))).unwrap();
        assert_eq!(lists.patches()[1].input, "wbs-rx10");
        // studio 0: the show uses the studio of the console again
        lists.apply(&fields(json!({"action": "use", "show": "arena:hockey", "studio": 0}))).unwrap();
        assert_eq!(lists.patches(), before);
        // a flow that is not there counts as waiting in the preview
        assert_eq!(lists.result_of("", 2, &|flow| flow != "wbs-rx9")["waiting"], json!(["HOST"]));
    }

    /// A rename moves the entries; they are copied while another show still uses the old name.
    #[test]
    fn a_rename_takes_its_entries() {
        let mut lists = two_studios();
        lists.apply(&fields(json!({"action": "source", "name": "HOST", "show": "arena:curling"}))).unwrap();
        assert_eq!(lists.sources[2].number, 3);
        lists.apply(&fields(json!({"action": "source", "number": 1, "name": "ANCHOR"}))).unwrap();
        assert_eq!(lists.patches()[0].input, "wbs-rx1", "the renamed source keeps its input");
        assert_eq!(lists.patches()[2].input, "wbs-rx1", "HOST of the other show keeps the entry: it was copied");
        lists.apply(&fields(json!({"action": "source", "number": 3, "name": "SKIP"}))).unwrap();
        assert!(lists.studios.iter().all(|studio| studio.entries.iter().all(|entry| entry.name != "HOST")), "nobody has HOST: its entries moved");
        assert_eq!(lists.patches()[2].input, "wbs-rx1");
        // two sources of one show cannot have one name; the same name in two shows is one socket
        assert!(lists.apply(&fields(json!({"action": "source", "number": 2, "name": "ANCHOR"}))).is_err());
        assert!(lists.apply(&fields(json!({"action": "source", "name": "ANCHOR", "show": "arena:hockey"}))).is_err());
        assert_eq!(lists.patches()[1].name, "GUEST", "a refused rename changes nothing");
    }

    /// The checks: the limits, the inputs that cannot feed a source, and the removals.
    #[test]
    fn the_checks_refuse_and_change_nothing() {
        let mut lists = two_studios();
        let before = lists.clone();
        for refused in [
            json!({"action": "entry", "studio": 1, "name": "HOST", "input": "wbs-router-out-1"}),
            json!({"action": "entry", "studio": 1, "name": "HOST", "input": "wbs-source-2"}),
            json!({"action": "entry", "studio": 1, "name": "NOBODY", "input": "wbs-rx1"}),
            json!({"action": "entry", "studio": 9, "name": "HOST", "input": "wbs-rx1"}),
            json!({"action": "entry", "studio": 1, "name": "HOST", "input": "wbs-rx1", "first_channel": 0}),
            json!({"action": "entry", "studio": 1, "name": "HOST", "input": "wbs-rx1", "gain_decibels": 21}),
            json!({"action": "source", "name": "WIDE", "channels": 3}),
            json!({"action": "source", "name": "  "}),
            json!({"action": "studio", "studio": 17, "name": "TOO MANY"}),
            json!({"action": "use", "studio": 5}),
            json!({"action": "remove", "number": 40}),
            json!({"action": "patch"}),
        ] {
            assert!(lists.apply(&fields(refused.clone())).is_err(), "{refused}");
            assert_eq!(lists, before, "{refused}");
        }
        // at most 64 sources
        let mut full = Lists::default();
        for number in 1..=SOURCES {
            full.apply(&fields(json!({"action": "source", "name": format!("MIC {number}")}))).unwrap();
        }
        assert!(full.apply(&fields(json!({"action": "source", "name": "ONE MORE"}))).unwrap_err().contains("at most 64"));
        // a removed source frees its number and its entries; a removed studio leaves the shows on the console's
        lists.apply(&fields(json!({"action": "use", "show": "arena:hockey", "studio": 2}))).unwrap();
        lists.apply(&fields(json!({"action": "remove", "studio": 2}))).unwrap();
        assert_eq!(lists.studio_of("arena:hockey"), 1);
        lists.apply(&fields(json!({"action": "remove", "number": 1}))).unwrap();
        assert!(lists.studios[0].entries.iter().all(|entry| entry.name != "HOST"));
        lists.apply(&fields(json!({"action": "source", "name": "NEW"}))).unwrap();
        assert_eq!(lists.sources.last().map(|source| source.number), Some(1), "the lowest free number");
        assert_eq!(lists.patches()[0].why, "STUDIO A has no NEW");
    }

    /// The file: what is saved comes back; a damaged file gives empty lists, and a damaged part is left out.
    #[test]
    fn the_file_comes_back_and_a_damaged_one_is_empty() {
        let lists = two_studios();
        assert_eq!(Lists::restored(&lists.saved()), lists);
        assert_eq!(Lists::restored(&json!("damaged")), Lists::default());
        assert_eq!(Lists::restored(&json!({"sources": 7, "studios": {"a": 1}, "in_use": []})), Lists::default());
        let partly = Lists::restored(&json!({
            "sources": [{"number": 0, "name": "LOW"}, {"number": 3, "name": "HOST", "channels": 9}, {"number": 3, "name": "TWICE"}, {"number": 65, "name": "HIGH"}],
            "studios": [{"studio": 2, "name": "B", "entries": [{"name": "HOST", "input": "wbs-router-out-1"}, {"name": "HOST", "input": "wbs-rx9", "first_channel": 900, "gain_decibels": 99}]}, {"studio": 40}],
            "in_use": {"": 2, "arena:hockey": 7}
        }));
        assert_eq!(partly.sources, vec![Source { number: 3, name: "HOST".into(), show: String::new(), channels: 1 }]);
        assert_eq!(partly.studios[0].entries, vec![Entry { name: "HOST".into(), input: "wbs-rx9".into(), first_channel: 64, gain_decibels: 20.0 }]);
        assert_eq!(partly.in_use, BTreeMap::from([(String::new(), 2)]), "a studio that is not there is not in use");
        // with no studio in use each source waits, and says why
        assert_eq!(Lists { in_use: BTreeMap::new(), ..two_studios() }.patches()[0].why, "no studio is in use");
    }
}
