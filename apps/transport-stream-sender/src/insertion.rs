// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A splice cue of our own, as a person or a program asks for it: the check of the request, and the section of SCTE
//! (Society of Cable Telecommunications Engineers) 35 made from it.
//!
//! Nothing here has a default that sends: the command, the event and the time must all be given, and a key that is not
//! known is refused. Why: a cue makes splicers down the line leave the programme.

use serde_json::{Map, Value};
use wbs_scte35::{
    add_to_time_adjustment, text, BreakDuration, Direction, SegmentationDescriptor, SegmentationDetails, SegmentationUpid, SpliceCommand, SpliceDescriptor,
    SpliceInformationSection, SpliceInsert, SpliceInsertDetails, SplicePoint, TIME_MASK,
};

/// The farthest splice that can be asked for: one hour.
const LONGEST_WAIT_MILLISECONDS: u64 = 3_600_000;
/// The longest break: one day.
const LONGEST_BREAK_MILLISECONDS: u64 = 86_400_000;

/// When the splice is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// This long after the moment that is now in the console, milliseconds.
    After(u64),
    /// At the nearest opportunity, or the cue has no time.
    Immediate,
}

/// A checked request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Insertion {
    pub when: When,
    contents: Contents,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Contents {
    /// The time of the command is set when it goes.
    Command(SpliceCommand, Vec<SpliceDescriptor>),
    /// A section made elsewhere, with the time that it splices at now.
    Section(Vec<u8>, Option<u64>),
}

/// Reads the fields of a request, and knows which keys were asked about.
struct Fields<'body> {
    body: &'body Map<String, Value>,
    what: &'static str,
}

impl<'body> Fields<'body> {
    /// Refuses a key that is not in `known`. Why: a wrong spelling must not send a different cue.
    fn new(body: &'body Map<String, Value>, what: &'static str, known: &[&str]) -> Result<Self, String> {
        match body.keys().find(|key| !known.contains(&key.as_str())) {
            Some(key) => Err(format!("{what}: {key:?} is not known here; it takes {}", known.join(", "))),
            None => Ok(Self { body, what }),
        }
    }

    fn whole(&self, key: &str, highest: u64) -> Result<Option<u64>, String> {
        match self.body.get(key).filter(|value| !value.is_null()) {
            None => Ok(None),
            Some(value) => value.as_u64().filter(|number| *number <= highest).map(Some).ok_or_else(|| format!("{}: {key}: a whole number, 0 … {highest}", self.what)),
        }
    }

    fn needed(&self, key: &str, highest: u64) -> Result<u64, String> {
        self.whole(key, highest)?.ok_or_else(|| format!("{}: give {key:?}", self.what))
    }

    fn flag(&self, key: &str) -> Result<bool, String> {
        match self.body.get(key).filter(|value| !value.is_null()) {
            None => Ok(false),
            Some(value) => value.as_bool().ok_or_else(|| format!("{}: {key}: true or false", self.what)),
        }
    }

    /// Reads `in_milliseconds` or `immediate`: exactly one of them.
    fn when(&self) -> Result<When, String> {
        match (self.whole("in_milliseconds", LONGEST_WAIT_MILLISECONDS)?, self.flag("immediate")?) {
            (Some(wait), false) => Ok(When::After(wait)),
            (None, true) => Ok(When::Immediate),
            _ => Err(format!("{}: give \"in_milliseconds\", or \"immediate\": true, and not both", self.what)),
        }
    }
}

impl Insertion {
    /// Checks a request.
    pub fn read(body: &Value) -> Result<Self, String> {
        let body = body.as_object().ok_or("a JSON object")?;
        if let Some(section) = body.get("section") {
            return Self::of_section(section, body);
        }
        match body.get("command").and_then(Value::as_str) {
            Some("splice_insert") => splice_insert(body),
            Some("time_signal") => time_signal(body),
            Some("splice_null") => {
                Fields::new(body, "splice_null", &["command"])?;
                Ok(Self { when: When::Immediate, contents: Contents::Command(SpliceCommand::SpliceNull, Vec::new()) })
            }
            _ => Err("give \"command\": splice_insert, time_signal or splice_null; or \"section\": base64 or 0x hexadecimal".into()),
        }
    }

    /// A section that was made elsewhere. Its times belong to a different clock, so a cue with a time needs
    /// `in_milliseconds`.
    fn of_section(section: &Value, body: &Map<String, Value>) -> Result<Self, String> {
        let fields = Fields::new(body, "section", &["section", "in_milliseconds"])?;
        let words = section.as_str().ok_or("section: base64 or 0x hexadecimal")?.trim();
        let bytes = if words.starts_with("0x") || words.starts_with("0X") { text::from_hexadecimal(words) } else { text::from_base64(words) }.map_err(|error| format!("section: {error}"))?;
        let decoded = SpliceInformationSection::decode(&bytes).map_err(|error| format!("section: {error}"))?;
        if decoded.clear_body().is_none() {
            return Err("section: it is encrypted, so its time cannot be set".into());
        }
        let splice_time = decoded.splice_time();
        let when = match (fields.whole("in_milliseconds", LONGEST_WAIT_MILLISECONDS)?, splice_time) {
            (Some(wait), Some(_)) => When::After(wait),
            (None, None) => When::Immediate,
            (Some(_), None) => return Err("section: this cue has no time, so leave \"in_milliseconds\" out".into()),
            (None, Some(_)) => return Err("section: this cue has a time: give \"in_milliseconds\"".into()),
        };
        Ok(Self { when, contents: Contents::Section(bytes, splice_time) })
    }

    /// Is this the start of a break? Why: such a cue needs at least 4 seconds before its splice.
    pub fn leaves_the_programme(&self) -> bool {
        let (command, descriptors) = match &self.contents {
            Contents::Command(command, descriptors) => (command.clone(), descriptors.clone()),
            Contents::Section(bytes, _) => match SpliceInformationSection::decode(bytes).ok().and_then(|section| section.clear_body().cloned()) {
                Some(body) => (body.command, body.descriptors),
                None => return false,
            },
        };
        let insert_leaves = matches!(&command, SpliceCommand::SpliceInsert(insert) if insert.details.as_ref().is_some_and(|details| details.direction == Direction::Out));
        insert_leaves || descriptors.iter().any(|descriptor| matches!(descriptor, SpliceDescriptor::Segmentation(segment) if segment.direction() == Some(Direction::Out)))
    }

    /// Makes the section, to splice at `splice_time` (90 kilohertz ticks of the stream that is sent).
    pub fn section(&self, splice_time: u64) -> Result<Vec<u8>, String> {
        let splice_time = splice_time & TIME_MASK;
        match &self.contents {
            Contents::Section(bytes, None) => Ok(bytes.clone()),
            Contents::Section(bytes, Some(own)) => add_to_time_adjustment(bytes, splice_time.wrapping_sub(*own) & TIME_MASK).map_err(|error| error.to_string()),
            Contents::Command(command, descriptors) => {
                let mut command = command.clone();
                match &mut command {
                    SpliceCommand::TimeSignal { presentation_time: Some(time) } => *time = splice_time,
                    SpliceCommand::SpliceInsert(SpliceInsert { details: Some(SpliceInsertDetails { point: SplicePoint::Program { presentation_time }, .. }), .. }) => *presentation_time = Some(splice_time),
                    _ => {}
                }
                SpliceInformationSection::new(command, descriptors.clone()).encode().map_err(|error| error.to_string())
            }
        }
    }
}

/// The start or the end of a break, or the end of an event that was told before.
fn splice_insert(body: &Map<String, Value>) -> Result<Insertion, String> {
    let known = ["command", "event_identifier", "direction", "in_milliseconds", "immediate", "break_milliseconds", "auto_return", "unique_program_identifier", "available_number", "availables_expected", "cancel"];
    let fields = Fields::new(body, "splice_insert", &known)?;
    let event_identifier = fields.needed("event_identifier", u32::MAX.into())? as u32;
    if fields.flag("cancel")? {
        Fields::new(body, "splice_insert with cancel", &["command", "event_identifier", "cancel"])?;
        let command = SpliceCommand::SpliceInsert(SpliceInsert { event_identifier, details: None });
        return Ok(Insertion { when: When::Immediate, contents: Contents::Command(command, Vec::new()) });
    }
    let direction = match body.get("direction").and_then(Value::as_str) {
        Some("out") => Direction::Out,
        Some("in") => Direction::In,
        _ => return Err("splice_insert: give \"direction\": \"out\" (into a break) or \"in\" (back to the programme)".into()),
    };
    let when = fields.when()?;
    let auto_return = fields.flag("auto_return")?;
    let break_duration = fields.whole("break_milliseconds", LONGEST_BREAK_MILLISECONDS)?.map(|length| BreakDuration { auto_return, duration: length * 90 });
    if auto_return && break_duration.is_none() {
        return Err("splice_insert: auto_return needs \"break_milliseconds\"".into());
    }
    let details = SpliceInsertDetails {
        direction,
        event_identifier_compliance_flag: true,
        point: if when == When::Immediate { SplicePoint::ProgramImmediate } else { SplicePoint::Program { presentation_time: Some(0) } },
        break_duration,
        unique_program_identifier: fields.whole("unique_program_identifier", u16::MAX.into())?.unwrap_or(0) as u16,
        available_number: fields.whole("available_number", u8::MAX.into())?.unwrap_or(0) as u8,
        availables_expected: fields.whole("availables_expected", u8::MAX.into())?.unwrap_or(0) as u8,
    };
    Ok(Insertion { when, contents: Contents::Command(SpliceCommand::SpliceInsert(SpliceInsert { event_identifier, details: Some(details) }), Vec::new()) })
}

/// A time with a segment that starts or ends there.
fn time_signal(body: &Map<String, Value>) -> Result<Insertion, String> {
    let fields = Fields::new(body, "time_signal", &["command", "in_milliseconds", "immediate", "segmentation"])?;
    let when = fields.when()?;
    let segment = body.get("segmentation").and_then(Value::as_object).ok_or("time_signal: give \"segmentation\": an object, because a time alone tells nothing")?;
    let command = SpliceCommand::TimeSignal { presentation_time: (when != When::Immediate).then_some(0) };
    Ok(Insertion { when, contents: Contents::Command(command, vec![SpliceDescriptor::Segmentation(segmentation(segment)?)]) })
}

fn segmentation(body: &Map<String, Value>) -> Result<SegmentationDescriptor, String> {
    let known = ["event_identifier", "type_identifier", "duration_milliseconds", "identifier_type", "identifier", "segment_number", "segments_expected"];
    let fields = Fields::new(body, "segmentation", &known)?;
    let bytes = match body.get("identifier").filter(|value| !value.is_null()) {
        None => Vec::new(),
        Some(value) => text::from_hexadecimal(value.as_str().unwrap_or("?")).map_err(|error| format!("segmentation: identifier: hexadecimal: {error}"))?,
    };
    let upid = SegmentationUpid { upid_type: fields.whole("identifier_type", u8::MAX.into())?.unwrap_or(0) as u8, bytes };
    if !upid.has_valid_length() {
        return Err(format!("segmentation: {} bytes is not the length of an identifier of type {:#04x}", upid.bytes.len(), upid.upid_type));
    }
    let details = SegmentationDetails {
        components: None,
        duration: fields.whole("duration_milliseconds", LONGEST_BREAK_MILLISECONDS)?.map(|length| length * 90),
        delivery_restrictions: None,
        upid,
        type_identifier: fields.needed("type_identifier", u8::MAX.into())? as u8,
        segment_number: fields.whole("segment_number", u8::MAX.into())?.unwrap_or(0) as u8,
        segments_expected: fields.whole("segments_expected", u8::MAX.into())?.unwrap_or(0) as u8,
        sub_segments: None,
        additional_bytes: Vec::new(),
    };
    Ok(SegmentationDescriptor { event_identifier: fields.needed("event_identifier", u32::MAX.into())? as u32, event_identifier_compliance_flag: true, details: Some(details) })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn nothing_is_taken_that_is_not_said_in_full() {
        for body in [
            json!({}),
            json!([]),
            json!({"command": "splice_insert"}),
            json!({"command": "splice_insert", "event_identifier": 1, "direction": "out"}),
            json!({"command": "splice_insert", "event_identifier": 1, "in_milliseconds": 5000}),
            json!({"command": "splice_insert", "direction": "out", "in_milliseconds": 5000}),
            json!({"command": "splice_insert", "event_identifier": 1, "direction": "out", "in_milliseconds": 5000, "immediate": true}),
            json!({"command": "splice_insert", "event_identifier": 1, "direction": "out", "in_miliseconds": 5000, "immediate": true}),
            json!({"command": "splice_insert", "event_identifier": 1, "direction": "out", "in_milliseconds": 5000, "auto_return": true}),
            json!({"command": "splice_insert", "event_identifier": 1, "direction": "out", "in_milliseconds": -1}),
            json!({"command": "splice_insert", "event_identifier": 1, "cancel": true, "direction": "out"}),
            json!({"command": "time_signal", "in_milliseconds": 5000}),
            json!({"command": "time_signal", "in_milliseconds": 5000, "segmentation": {"event_identifier": 1}}),
            json!({"command": "time_signal", "in_milliseconds": 5000, "segmentation": {"event_identifier": 1, "type_identifier": 48, "identifier_type": 8, "identifier": "0011"}}),
            json!({"section": "0xFC00"}),
        ] {
            assert!(Insertion::read(&body).is_err(), "{body}");
        }
    }

    #[test]
    fn a_break_is_made_with_its_time_past_the_wrap() {
        let request = Insertion::read(&json!({"command": "splice_insert", "event_identifier": 7, "direction": "out", "in_milliseconds": 5000, "break_milliseconds": 30000, "auto_return": true})).unwrap();
        assert!(request.leaves_the_programme() && request.when == When::After(5000));
        let section = SpliceInformationSection::decode(&request.section(TIME_MASK + 1 + 900).unwrap()).unwrap();
        assert_eq!((section.splice_time(), section.time_adjustment), (Some(900), 0));
        let back = Insertion::read(&json!({"command": "splice_insert", "event_identifier": 7, "direction": "in", "immediate": true})).unwrap();
        assert!(!back.leaves_the_programme());
        assert_eq!(SpliceInformationSection::decode(&back.section(5).unwrap()).unwrap().splice_time(), None);
        let cancel = Insertion::read(&json!({"command": "splice_insert", "event_identifier": 7, "cancel": true})).unwrap();
        assert!(cancel.section(5).is_ok());
    }

    #[test]
    fn a_section_made_elsewhere_is_moved_to_the_time_asked_for() {
        let own = Insertion::read(&json!({"command": "time_signal", "in_milliseconds": 0, "segmentation": {"event_identifier": 3, "type_identifier": 0x34}})).unwrap();
        let bytes = own.section(8_000_000_000).unwrap();
        assert!(Insertion::read(&json!({"section": text::to_base64(&bytes)})).is_err(), "it has a time");
        let request = Insertion::read(&json!({"section": text::to_base64(&bytes), "in_milliseconds": 4000})).unwrap();
        assert!(request.leaves_the_programme());
        let moved = SpliceInformationSection::decode(&request.section(1234).unwrap()).unwrap();
        assert_eq!(moved.splice_time(), Some(1234));
        let none = Insertion::read(&json!({"command": "splice_null"})).unwrap().section(9).unwrap();
        assert!(Insertion::read(&json!({"section": text::to_hexadecimal(&none)})).is_ok());
    }
}
