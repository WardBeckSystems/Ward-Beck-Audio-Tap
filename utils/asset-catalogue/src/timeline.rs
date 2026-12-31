// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A position on the timeline of an asset, for the data types that have one: events (#190), parts (#191), timed text (#192)
//! and equipment (#193) of WardBeckSystems/WBSps.ca-Site-building-tools.
//!
//! It is a number of samples from the start of the asset, with the sample rate that it counts in. EBU (European
//! Broadcasting Union) Tech 3293 §3.3 calls these edit units and prefers them. A timecode can stand beside it.
//!
//! An EBUCore time is one of the two, never both, and an event has no time at all. So an element that needs more goes
//! into a holder: a `part` with no name and no type, that has nothing but this element and its start.
//!
//! ```text
//! <part>                                      the holder with the timecode, when there is one
//!   <part>                                    the holder with the samples, for an event or for a duration
//!     <event/>
//!     <partStartTime><editUnitNumber editRate="48000">480000</editUnitNumber></partStartTime>
//!   </part>
//!   <partStartTime><timecode editRate="25">10:00:10:00</timecode></partStartTime>
//! </part>
//! ```

use crate::entry::EntryRow;
use crate::xml::{attribute_of, children_named, is_ebucore, text_of, Element};
use roxmltree::Node;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;

/// The sample rates in hertz that a position can count in. Why: a frame rate, such as 25, is not a sample rate.
const SAMPLE_RATES: RangeInclusive<u32> = 8_000..=768_000;
/// The elements that a holder can hold.
const HELD: [&str; 5] = ["event", "action", "textLine", "artefact", "part"];

/// A timecode of SMPTE (Society of Motion Picture and Television Engineers) ST 12-1: `10:00:10:00`, or `10:00:10;02` for
/// drop frame. What is not declared of it is absent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timecode {
    pub value: String,
    /// The frames that are counted in a second: 30 for 29.97 frames per second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit_rate: Option<u32>,
    /// The true rate is `edit_rate` × numerator ÷ denominator: 1000 and 1001 for 29.97.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub factor_numerator: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub factor_denominator: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop_frame: Option<bool>,
}

/// Gives the frame number of a timecode. None: it is not in the form that EBUCore has.
fn frame_of(timecode: &str) -> Option<u32> {
    let bytes = timecode.as_bytes();
    let two = |at: usize, limit: u8| bytes.get(at..at + 2).is_some_and(|digits| digits.iter().all(u8::is_ascii_digit) && (digits[0] - b'0') * 10 + digits[1] - b'0' < limit);
    let good = two(0, 24) && two(3, 60) && two(6, 60) && bytes[2] == b':' && bytes[5] == b':' && bytes.get(8).is_some_and(|separator| b".,:;".contains(separator));
    let frames = good.then(|| &timecode[9..])?;
    (frames.len() >= 2 && frames.bytes().all(|byte| byte.is_ascii_digit())).then(|| frames.parse().ok()).flatten()
}

impl Timecode {
    fn check(&self) -> Result<(), String> {
        let Some(frame) = frame_of(&self.value) else { return Err(format!("the timecode {:?} is not in the form 10:00:10:00", self.value)) };
        if [self.edit_rate, self.factor_numerator, self.factor_denominator].contains(&Some(0)) {
            return Err("a rate of the timecode is 0".into());
        }
        match self.edit_rate {
            Some(rate) if frame >= rate => Err(format!("the timecode {} has no frame {frame} at {rate} frames", self.value)),
            _ => Ok(()),
        }
    }

    fn to_xml(&self) -> Element {
        Element::new("ebucore:timecode")
            .attribute("editRate", self.edit_rate)
            .attribute("factorNumerator", self.factor_numerator)
            .attribute("factorDenominator", self.factor_denominator)
            .attribute("dropframe", self.drop_frame)
            .text(&self.value)
    }
}

/// A place on the timeline, or a range when it has a duration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Position {
    /// Samples from the start of the asset; the first one is 0.
    pub sample: i64,
    /// The sample rate of the asset, in hertz.
    pub sample_rate: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_samples: Option<i64>,
    /// The timecode of the source at `sample`, when it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timecode: Option<Timecode>,
}

/// Gives a time in samples.
fn samples(name: &str, count: i64, rate: u32) -> Element {
    Element::new(name).child(Element::new("ebucore:editUnitNumber").attribute("editRate", Some(rate)).text(&count.to_string()))
}

impl Position {
    pub fn check(&self) -> Result<(), String> {
        if !SAMPLE_RATES.contains(&self.sample_rate) {
            return Err(format!("sample_rate {} is not from {} to {} hertz", self.sample_rate, SAMPLE_RATES.start(), SAMPLE_RATES.end()));
        }
        if self.sample < 0 {
            return Err("sample is 0 or more".into());
        }
        if self.duration_samples.is_some_and(|duration| duration < 1 || self.sample.checked_add(duration).is_none()) {
            return Err("duration_samples is 1 or more, and the end is a number of samples".into());
        }
        self.timecode.as_ref().map_or(Ok(()), Timecode::check)
    }

    // ── the document ─────────────────────────────────────────────────────────────────────────────────────────────────

    /// Gives the start in samples as an element with this name: `ebucore:timestamp`.
    pub fn start(&self, name: &str) -> Element {
        samples(name, self.sample, self.sample_rate)
    }

    /// Adds the start, and the duration when there is one, at the end of a `part`.
    pub fn add_range(&self, part: Element) -> Element {
        let part = part.child(self.start("ebucore:partStartTime"));
        match self.duration_samples {
            Some(duration) => part.child(samples("ebucore:partDuration", duration, self.sample_rate)),
            None => part,
        }
    }

    /// Puts an element that has its own start into a holder for the duration and one for the timecode, when there are any.
    pub fn hold(&self, element: Element) -> Element {
        if self.duration_samples.is_some() { self.hold_range(element) } else { self.hold_timecode(element) }
    }

    /// Puts an element that has no start of its own into a holder with the start in samples.
    pub fn hold_range(&self, element: Element) -> Element {
        self.hold_timecode(self.add_range(Element::new("ebucore:part").child(element)))
    }

    /// Puts an element into a holder with the timecode, when there is one.
    pub fn hold_timecode(&self, element: Element) -> Element {
        let Some(timecode) = &self.timecode else { return element };
        Element::new("ebucore:part").child(element).child(Element::new("ebucore:partStartTime").child(timecode.to_xml()))
    }

    /// Reads the position of an element that `find` gave: from its own start and duration, and from the holders around it.
    /// None: it has no position.
    pub fn read(node: Node, own_start: Option<Node>, own_duration: Option<i64>, not_read: &mut Vec<String>) -> Result<Option<Position>, String> {
        let (mut place, mut duration_samples, mut timecode) = (None, own_duration, None);
        match own_start.map(Time::read).transpose()? {
            Some(Time::Samples(sample, rate)) => place = Some((sample, rate)),
            Some(Time::Timecode(own)) => timecode = Some(own),
            None => {}
        }
        let mut inner = node;
        while let Some(holder) = inner.parent_element().and_then(Holder::of).filter(|holder| holder.held == inner) {
            match holder.start {
                Time::Timecode(around) => timecode = timecode.or(Some(around)),
                Time::Samples(sample, rate) if place.is_none_or(|place| place == (sample, rate)) => {
                    place = Some((sample, rate));
                    duration_samples = duration_samples.or(holder.duration);
                }
                Time::Samples(..) => not_read.push(format!("{}: the start of the part around it is not kept", node.tag_name().name())),
            }
            inner = holder.node;
        }
        match (place, timecode) {
            (Some((sample, sample_rate)), timecode) => Ok(Some(Position { sample, sample_rate, duration_samples, timecode })),
            (None, Some(timecode)) => Err(format!("{}: only the timecode {} is there, and not the sample", node.tag_name().name(), timecode.value)),
            (None, None) => Ok(None),
        }
    }

    // ── the database ─────────────────────────────────────────────────────────────────────────────────────────────────

    /// Keeps the position in the row of `table`, which has these columns and is there already.
    pub fn save(position: &Option<Position>, row: &EntryRow, table: &'static str) -> rusqlite::Result<()> {
        let Some(position) = position else { return Ok(()) };
        let timecode = position.timecode.as_ref();
        let sql = format!(
            "UPDATE {table} SET sample = ?2, sample_rate = ?3, duration_samples = ?4, timecode = ?5, timecode_edit_rate = ?6, timecode_factor_numerator = ?7, timecode_factor_denominator = ?8, timecode_drop_frame = ?9
             WHERE entry_id = ?1"
        );
        let of_timecode = |field: fn(&Timecode) -> Option<u32>| timecode.and_then(field);
        let (rate, numerator, denominator) = (of_timecode(|timecode| timecode.edit_rate), of_timecode(|timecode| timecode.factor_numerator), of_timecode(|timecode| timecode.factor_denominator));
        row.connection.execute(&sql, (row.entry, position.sample, position.sample_rate, position.duration_samples, timecode.map(|timecode| &timecode.value), rate, numerator, denominator, timecode.and_then(|timecode| timecode.drop_frame)))?;
        Ok(())
    }

    pub fn load(row: &EntryRow, table: &'static str) -> rusqlite::Result<Option<Position>> {
        let sql = format!(
            "SELECT sample, sample_rate, duration_samples, timecode, timecode_edit_rate, timecode_factor_numerator, timecode_factor_denominator, timecode_drop_frame
             FROM {table} WHERE entry_id = ?1 AND sample IS NOT NULL"
        );
        let read = |columns: &rusqlite::Row| {
            let timecode = match columns.get(3)? {
                Some(value) => Some(Timecode { value, edit_rate: columns.get(4)?, factor_numerator: columns.get(5)?, factor_denominator: columns.get(6)?, drop_frame: columns.get(7)? }),
                None => None,
            };
            Ok(Position { sample: columns.get(0)?, sample_rate: columns.get(1)?, duration_samples: columns.get(2)?, timecode })
        };
        row.connection.query_row(&sql, [row.entry], read).optional()
    }
}

/// A time in a document.
#[derive(Debug, PartialEq)]
pub enum Time {
    /// A number of samples and the rate that it counts in.
    Samples(i64, u32),
    Timecode(Timecode),
}

/// Reads an attribute that is a number.
fn number<Number: std::str::FromStr>(node: Node, name: &str) -> Result<Option<Number>, String> {
    attribute_of(node, name).map(|text| text.parse().map_err(|_| format!("{name} {text:?} is not a number that is kept"))).transpose()
}

impl Time {
    /// Reads an element of the EBUCore type timeType or durationType. A time in seconds is refused: to turn it into samples
    /// would be a guess.
    pub fn read(node: Node) -> Result<Time, String> {
        let name = node.tag_name().name();
        if let Some(units) = children_named(node, "editUnitNumber").next() {
            let count = text_of(units).and_then(|text| text.parse().ok()).ok_or_else(|| format!("{name}: the number of samples is not a number"))?;
            let factors = (number::<u32>(units, "factorNumerator")?.unwrap_or(1), number::<u32>(units, "factorDenominator")?.unwrap_or(1));
            return match number(units, "editRate")? {
                Some(rate) if SAMPLE_RATES.contains(&rate) && factors.0 == factors.1 => Ok(Time::Samples(count, rate)),
                _ => Err(format!("{name}: the edit units are not samples at a whole rate from {} to {} hertz", SAMPLE_RATES.start(), SAMPLE_RATES.end())),
            };
        }
        let Some(timecode) = children_named(node, "timecode").next() else { return Err(format!("{name}: the time is not in samples")) };
        let drop_frame = attribute_of(timecode, "dropframe").map(|flag| flag == "true" || flag == "1");
        let value = text_of(timecode).ok_or_else(|| format!("{name}: the timecode is empty"))?;
        Ok(Time::Timecode(Timecode { value, edit_rate: number(timecode, "editRate")?, factor_numerator: number(timecode, "factorNumerator")?, factor_denominator: number(timecode, "factorDenominator")?, drop_frame }))
    }
}

/// Reads the duration of a `part` that starts at `start`: from its duration, or from its end.
pub fn duration_of(part: Node, start: &Time) -> Result<Option<i64>, String> {
    let (duration, end) = (children_named(part, "partDuration").next(), children_named(part, "partEndTime").next());
    let Some(node) = duration.or(end) else { return Ok(None) };
    match (Time::read(node)?, start) {
        (Time::Samples(count, rate), Time::Samples(_, start_rate)) if rate == *start_rate && duration.is_some() => Ok(Some(count)),
        (Time::Samples(count, rate), Time::Samples(first, start_rate)) if rate == *start_rate => Ok(Some(count.saturating_sub(*first))),
        _ => Err(format!("{}: the time is not in samples at the rate of the start", node.tag_name().name())),
    }
}

/// A `part` that only gives a position to the one element in it.
struct Holder<'node, 'input> {
    node: Node<'node, 'input>,
    held: Node<'node, 'input>,
    start: Time,
    duration: Option<i64>,
}

impl<'node, 'input> Holder<'node, 'input> {
    /// None: `node` is something else, such as a part with a name.
    fn of(node: Node<'node, 'input>) -> Option<Holder<'node, 'input>> {
        if !is_ebucore(node, "part") || node.attributes().next().is_some() {
            return None;
        }
        let is_time = |child: &Node| ["partStartTime", "partDuration", "partEndTime"].contains(&child.tag_name().name());
        let (times, held): (Vec<Node>, Vec<Node>) = node.children().filter(Node::is_element).partition(is_time);
        let [held] = held[..] else { return None };
        let start = Time::read(times.into_iter().find(|time| time.tag_name().name() == "partStartTime")?).ok()?;
        let duration = duration_of(node, &start).ok()?;
        // A part inside a part at a sample is a chapter in a chapter, and no holder.
        let holds = HELD.iter().any(|name| is_ebucore(held, name)) && (held.tag_name().name() != "part" || matches!(start, Time::Timecode(_)) || Holder::of(held).is_some());
        holds.then_some(Holder { node, held, start, duration })
    }
}

/// Gives the elements with these names in `coreMetadata`, alone or in their holders.
pub fn find<'node, 'input>(core: Node<'node, 'input>, names: &[&str]) -> Vec<Node<'node, 'input>> {
    let inside = |mut node: Node<'node, 'input>| {
        while let Some(holder) = Holder::of(node) {
            node = holder.held;
        }
        node
    };
    core.children().filter(Node::is_element).map(inside).filter(|node| names.iter().any(|name| is_ebucore(*node, name))).collect()
}

#[cfg(test)]
#[path = "timeline_tests.rs"]
mod tests;
