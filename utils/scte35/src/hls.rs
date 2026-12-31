// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The cue tags of HLS (HTTP (HyperText Transfer Protocol) Live Streaming) playlists.
//!
//! - `#EXT-X-DATERANGE` with SCTE35-OUT, SCTE35-IN or SCTE35-CMD: RFC (Request for Comments) 8216, section 4.3.2.7.
//! - `#EXT-X-CUE-OUT`, `#EXT-X-CUE-OUT-CONT` and `#EXT-X-CUE-IN`: no standard defines them. The forms here are those of
//!   the AWS (Amazon Web Services) Elemental guides and of Google Ad Manager. Both forms of each tag are read:
//!   `8.308/30` and `ElapsedTime=8.308,Duration=30,SCTE35=…`; `30.000` and `DURATION=30`.
//!
//! A tag is one line. [`CueTag::parse`] reads it and its `Display` form is the line to write.

use std::fmt;
use std::time::Duration;

use crate::text::{from_base64, from_hexadecimal, to_base64, to_hexadecimal};
use crate::{duration_from_ticks, Direction, SpliceCommand, SpliceDescriptor, SpliceInformationSection};

const DATE_RANGE: &str = "#EXT-X-DATERANGE";
const CUE_OUT: &str = "#EXT-X-CUE-OUT";
const CUE_OUT_CONTINUED: &str = "#EXT-X-CUE-OUT-CONT";
const CUE_IN: &str = "#EXT-X-CUE-IN";

/// One cue tag of a playlist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CueTag {
    DateRange(DateRange),
    /// The break starts here.
    CueOut { duration: Option<Duration> },
    /// The break goes on: a player that joins now knows how much is left.
    CueOutContinued {
        elapsed: Option<Duration>,
        duration: Option<Duration>,
        /// The bytes of the splice_info_section that started the break.
        section: Option<Vec<u8>>,
    },
    /// The break is over.
    CueIn,
}

/// One EXT-X-DATERANGE tag. The dates are ISO (International Organization for Standardization) 8601 texts, as sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DateRange {
    /// The name of the range in the playlist. The tags of one break have the same.
    pub identifier: String,
    pub class: Option<String>,
    /// The RFC requires it, but its own example (section 8.10) leaves it out of the second tag of a range. So it is
    /// optional here.
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub duration: Option<Duration>,
    pub planned_duration: Option<Duration>,
    /// The range ends where the next one of its class starts.
    pub end_on_next: bool,
    /// SCTE35-CMD: the bytes of a splice_info_section that is neither a splice out nor in.
    pub scte35_command: Option<Vec<u8>>,
    /// SCTE35-OUT: the bytes of the splice_info_section that starts the break.
    pub scte35_out: Option<Vec<u8>>,
    /// SCTE35-IN: the bytes of the splice_info_section that ends the break.
    pub scte35_in: Option<Vec<u8>>,
    /// Every other attribute, in order.
    pub other_attributes: Vec<(String, AttributeValue)>,
}

/// The value of an attribute that this crate does not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttributeValue {
    Quoted(String),
    Unquoted(String),
}

/// Why a cue tag could not be read or written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaylistError {
    /// The attribute list is not a list of `NAME=value`: the part that cannot be read.
    AttributeList(String),
    /// The attribute is there twice.
    Repeated(String),
    /// The value does not have the form of this attribute.
    Value(String),
    /// The range has no ID attribute.
    NoIdentifier,
    /// END-ON-NEXT needs a CLASS, and allows no DURATION and no END-DATE.
    EndOnNext,
}

impl fmt::Display for PlaylistError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlaylistError::AttributeList(part) => write!(formatter, "not an attribute list at {part:?}"),
            PlaylistError::Repeated(name) => write!(formatter, "the attribute {name} is there twice"),
            PlaylistError::Value(name) => write!(formatter, "the value of {name} is not in its form"),
            PlaylistError::NoIdentifier => write!(formatter, "the date range has no ID"),
            PlaylistError::EndOnNext => write!(formatter, "END-ON-NEXT needs a CLASS and allows no DURATION and no END-DATE"),
        }
    }
}

impl std::error::Error for PlaylistError {}

impl CueTag {
    /// Reads one line of a playlist. Gives `None` when it is not a cue tag.
    pub fn parse(line: &str) -> Result<Option<CueTag>, PlaylistError> {
        let line = line.trim_end();
        let (tag, value) = line.split_once(':').unwrap_or((line, ""));
        Ok(Some(match tag {
            DATE_RANGE => CueTag::DateRange(DateRange::parse(value)?),
            CUE_OUT => CueTag::CueOut { duration: parse_cue_out(value)? },
            CUE_OUT_CONTINUED => parse_cue_out_continued(value)?,
            CUE_IN => CueTag::CueIn,
            _ => return Ok(None),
        }))
    }
}

impl fmt::Display for CueTag {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CueTag::DateRange(range) => range.fmt(formatter),
            CueTag::CueOut { duration: None } => formatter.write_str(CUE_OUT),
            CueTag::CueOut { duration: Some(duration) } => write!(formatter, "{CUE_OUT}:{}", seconds(*duration)),
            CueTag::CueOutContinued { elapsed, duration, section } => write_cue_out_continued(formatter, *elapsed, *duration, section.as_deref()),
            CueTag::CueIn => formatter.write_str(CUE_IN),
        }
    }
}

fn parse_cue_out(value: &str) -> Result<Option<Duration>, PlaylistError> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if !value.contains('=') {
        return parse_seconds(CUE_OUT, value).map(Some);
    }
    let attributes = Attributes::parse(value)?;
    attributes.find("DURATION").map(|value| parse_seconds("DURATION", value.text())).transpose()
}

fn parse_cue_out_continued(value: &str) -> Result<CueTag, PlaylistError> {
    let value = value.trim();
    if value.contains('=') {
        let attributes = Attributes::parse(value)?;
        let time = |name: &str| attributes.find(name).map(|value| parse_seconds(name, value.text())).transpose();
        let section = attributes.find("SCTE35").map(|value| from_base64(value.text()).map_err(|_| PlaylistError::Value("SCTE35".into())));
        return Ok(CueTag::CueOutContinued { elapsed: time("ElapsedTime")?, duration: time("Duration")?, section: section.transpose()? });
    }
    let (elapsed, duration) = match value.split_once('/') {
        Some((elapsed, duration)) => (elapsed, Some(duration)),
        None => (value, None),
    };
    let time = |text: &str| parse_seconds(CUE_OUT_CONTINUED, text.trim());
    Ok(CueTag::CueOutContinued {
        elapsed: if value.is_empty() { None } else { Some(time(elapsed)?) },
        duration: duration.map(time).transpose()?,
        section: None,
    })
}

/// Writes `8.308/30.000` when that can say all, else the form with names.
fn write_cue_out_continued(
    formatter: &mut fmt::Formatter<'_>,
    elapsed: Option<Duration>,
    duration: Option<Duration>,
    section: Option<&[u8]>,
) -> fmt::Result {
    formatter.write_str(CUE_OUT_CONTINUED)?;
    match (elapsed, duration, section) {
        (None, None, None) => Ok(()),
        (Some(elapsed), None, None) => write!(formatter, ":{}", seconds(elapsed)),
        (Some(elapsed), Some(duration), None) => write!(formatter, ":{}/{}", seconds(elapsed), seconds(duration)),
        _ => {
            let parts = [
                elapsed.map(|elapsed| format!("ElapsedTime={}", seconds(elapsed))),
                duration.map(|duration| format!("Duration={}", seconds(duration))),
                section.map(|section| format!("SCTE35={}", to_base64(section))),
            ];
            write!(formatter, ":{}", parts.into_iter().flatten().collect::<Vec<_>>().join(","))
        }
    }
}

impl DateRange {
    /// Gives the date ranges of a cue, for the playlist. `section` is the bytes of the splice_info_section, and `date` the
    /// date and time of its splice in the programme (or of its arrival, when it has no splice time).
    ///
    /// `identifier` names each range from its event identifier (`None`: the command has none). The start and the end of a
    /// break have the same event identifier, so they get the same name; add a date or a number when event identifiers
    /// come back in one playlist.
    ///
    /// A splice out gets SCTE35-OUT, START-DATE and, when the cue tells the length, PLANNED-DURATION. A splice in gets
    /// SCTE35-IN and END-DATE; the caller can add the START-DATE and the DURATION of the break. Anything else gets
    /// SCTE35-CMD. A time_signal gives one range for each segmentation descriptor. A cancelled event gives none.
    pub fn of_section(
        section: &[u8],
        date: &str,
        identifier: impl Fn(Option<u32>) -> String,
    ) -> Result<Vec<DateRange>, crate::DecodeError> {
        let events = events(&SpliceInformationSection::decode(section)?);
        Ok(events.into_iter().map(|event| event.date_range(section, date, identifier(event.event_identifier))).collect())
    }

    fn parse(value: &str) -> Result<DateRange, PlaylistError> {
        let attributes = Attributes::parse(value)?;
        let mut range = DateRange::default();
        let mut has_identifier = false;
        for (name, value) in attributes.list {
            if !is_attribute_name(&name) {
                return Err(PlaylistError::AttributeList(name));
            }
            has_identifier |= name == "ID";
            range.set(name, value)?;
        }
        if !has_identifier {
            return Err(PlaylistError::NoIdentifier);
        }
        range.check()?;
        Ok(range)
    }

    /// Takes one attribute.
    fn set(&mut self, name: String, value: AttributeValue) -> Result<(), PlaylistError> {
        match name.as_str() {
            "ID" => self.identifier = value.quoted(&name)?,
            "CLASS" => self.class = Some(value.quoted(&name)?),
            "START-DATE" => self.start_date = Some(value.quoted(&name)?),
            "END-DATE" => self.end_date = Some(value.quoted(&name)?),
            "DURATION" => self.duration = Some(parse_seconds(&name, value.unquoted(&name)?)?),
            "PLANNED-DURATION" => self.planned_duration = Some(parse_seconds(&name, value.unquoted(&name)?)?),
            "END-ON-NEXT" if value == AttributeValue::Unquoted("YES".into()) => self.end_on_next = true,
            "END-ON-NEXT" => return Err(PlaylistError::Value(name)),
            "SCTE35-CMD" => self.scte35_command = Some(value.section(&name)?),
            "SCTE35-OUT" => self.scte35_out = Some(value.section(&name)?),
            "SCTE35-IN" => self.scte35_in = Some(value.section(&name)?),
            _ => self.other_attributes.push((name, value)),
        }
        Ok(())
    }

    /// Checks the range against the rules of the RFC and of an attribute list. A range that passes is written as a line
    /// that reads back the same.
    pub fn check(&self) -> Result<(), PlaylistError> {
        if self.end_on_next && (self.class.is_none() || self.duration.is_some() || self.end_date.is_some()) {
            return Err(PlaylistError::EndOnNext);
        }
        let texts = [("ID", Some(&self.identifier)), ("CLASS", self.class.as_ref()), ("START-DATE", self.start_date.as_ref()), ("END-DATE", self.end_date.as_ref())];
        if let Some((name, _)) = texts.iter().find(|(_, text)| text.is_some_and(|text| !fits_quotes(text))) {
            return Err(PlaylistError::Value((*name).into()));
        }
        for (position, (name, value)) in self.other_attributes.iter().enumerate() {
            if !is_attribute_name(name) || !value.is_writable() {
                return Err(PlaylistError::Value(name.clone()));
            }
            if DEFINED_ATTRIBUTES.contains(&name.as_str()) || self.other_attributes[..position].iter().any(|(earlier, _)| earlier == name) {
                return Err(PlaylistError::Repeated(name.clone()));
            }
        }
        Ok(())
    }
}

/// The attributes that have a field of their own.
const DEFINED_ATTRIBUTES: [&str; 10] =
    ["ID", "CLASS", "START-DATE", "END-DATE", "DURATION", "PLANNED-DURATION", "END-ON-NEXT", "SCTE35-CMD", "SCTE35-OUT", "SCTE35-IN"];

impl fmt::Display for DateRange {
    /// Gives an error when [`DateRange::check`] does. Why: a quotation mark or a line feed in a text would make a
    /// different tag. So check a range that is not read from a playlist before you write it.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.check().map_err(|_| fmt::Error)?;
        write!(formatter, "{DATE_RANGE}:ID=\"{}\"", self.identifier)?;
        for (name, text) in [("CLASS", &self.class), ("START-DATE", &self.start_date), ("END-DATE", &self.end_date)] {
            if let Some(text) = text {
                write!(formatter, ",{name}=\"{text}\"")?;
            }
        }
        for (name, duration) in [("DURATION", self.duration), ("PLANNED-DURATION", self.planned_duration)] {
            if let Some(duration) = duration {
                write!(formatter, ",{name}={}", seconds(duration))?;
            }
        }
        for (name, value) in &self.other_attributes {
            match value {
                AttributeValue::Quoted(text) => write!(formatter, ",{name}=\"{text}\"")?,
                AttributeValue::Unquoted(text) => write!(formatter, ",{name}={text}")?,
            }
        }
        if self.end_on_next {
            formatter.write_str(",END-ON-NEXT=YES")?;
        }
        for (name, section) in [("SCTE35-CMD", &self.scte35_command), ("SCTE35-OUT", &self.scte35_out), ("SCTE35-IN", &self.scte35_in)] {
            if let Some(section) = section {
                write!(formatter, ",{name}={}", to_hexadecimal(section))?;
            }
        }
        Ok(())
    }
}

/// One event of a cue, for its date range.
struct Event {
    event_identifier: Option<u32>,
    direction: Option<Direction>,
    /// In ticks of the 90 kHz clock.
    duration: Option<u64>,
}

impl Event {
    fn date_range(&self, section: &[u8], date: &str, identifier: String) -> DateRange {
        let date = Some(date.to_string());
        let section = Some(section.to_vec());
        let range = DateRange { identifier, ..DateRange::default() };
        match self.direction {
            Some(Direction::Out) => {
                DateRange { start_date: date, planned_duration: self.duration.map(duration_from_ticks), scte35_out: section, ..range }
            }
            Some(Direction::In) => DateRange { end_date: date, scte35_in: section, ..range },
            None => DateRange { start_date: date, scte35_command: section, ..range },
        }
    }
}

/// Gives the events of a cue that a playlist shows.
fn events(section: &SpliceInformationSection) -> Vec<Event> {
    let other = Event { event_identifier: None, direction: None, duration: None };
    let Some(body) = section.clear_body() else { return vec![other] };
    match &body.command {
        SpliceCommand::SpliceInsert(insert) => insert
            .details
            .iter()
            .map(|details| Event {
                event_identifier: Some(insert.event_identifier),
                direction: Some(details.direction),
                duration: details.break_duration.map(|break_duration| break_duration.duration),
            })
            .collect(),
        SpliceCommand::TimeSignal { .. } => segmentation_events(&body.descriptors).unwrap_or_else(|| vec![other]),
        _ => vec![other],
    }
}

/// Gives one event for each segmentation that is not cancelled, or `None` when there is no segmentation descriptor.
fn segmentation_events(descriptors: &[SpliceDescriptor]) -> Option<Vec<Event>> {
    let mut segmentations = descriptors
        .iter()
        .filter_map(|descriptor| match descriptor {
            SpliceDescriptor::Segmentation(segmentation) => Some(segmentation),
            _ => None,
        })
        .peekable();
    segmentations.peek()?;
    let events = segmentations.filter_map(|segmentation| {
        let details = segmentation.details.as_ref()?;
        Some(Event { event_identifier: Some(segmentation.event_identifier), direction: segmentation.direction(), duration: details.duration })
    });
    Some(events.collect())
}

/// An attribute list: `NAME=value,NAME="value"`.
struct Attributes {
    list: Vec<(String, AttributeValue)>,
}

impl Attributes {
    fn parse(text: &str) -> Result<Self, PlaylistError> {
        let mut list: Vec<(String, AttributeValue)> = Vec::new();
        let mut rest = Some(text);
        while let Some(text) = rest {
            let wrong = || PlaylistError::AttributeList(text.to_string());
            let (name, after) = text.split_once('=').ok_or_else(wrong)?;
            let name = name.trim();
            if name.is_empty() || name.contains(['"', ',']) {
                return Err(wrong());
            }
            let (value, after) = match after.strip_prefix('"') {
                Some(quoted) => {
                    let (value, after) = quoted.split_once('"').ok_or_else(wrong)?;
                    (AttributeValue::Quoted(value.to_string()), after)
                }
                None => {
                    let (value, after) = after.split_at(after.find(',').unwrap_or(after.len()));
                    (AttributeValue::Unquoted(value.trim().to_string()), after)
                }
            };
            if list.iter().any(|(earlier, _)| earlier == name) {
                return Err(PlaylistError::Repeated(name.to_string()));
            }
            list.push((name.to_string(), value));
            rest = match after.trim_start() {
                "" => None,
                after => Some(after.strip_prefix(',').ok_or_else(wrong)?),
            };
        }
        Ok(Attributes { list })
    }

    /// Finds an attribute by its name in any case. Why: the names of the CUE-OUT tags have no standard.
    fn find(&self, name: &str) -> Option<&AttributeValue> {
        self.list.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, value)| value)
    }
}

impl AttributeValue {
    fn text(&self) -> &str {
        match self {
            AttributeValue::Quoted(text) | AttributeValue::Unquoted(text) => text,
        }
    }

    fn quoted(self, name: &str) -> Result<String, PlaylistError> {
        match self {
            AttributeValue::Quoted(text) => Ok(text),
            AttributeValue::Unquoted(_) => Err(PlaylistError::Value(name.into())),
        }
    }

    fn unquoted(&self, name: &str) -> Result<&str, PlaylistError> {
        match self {
            AttributeValue::Unquoted(text) => Ok(text),
            AttributeValue::Quoted(_) => Err(PlaylistError::Value(name.into())),
        }
    }

    /// Reads a hexadecimal-sequence: the bytes of a section.
    fn section(&self, name: &str) -> Result<Vec<u8>, PlaylistError> {
        let text = self.unquoted(name)?;
        let has_prefix = text.starts_with("0x") || text.starts_with("0X");
        from_hexadecimal(text).ok().filter(|_| has_prefix).ok_or_else(|| PlaylistError::Value(name.into()))
    }

    fn is_writable(&self) -> bool {
        match self {
            AttributeValue::Quoted(text) => fits_quotes(text),
            AttributeValue::Unquoted(text) => !text.is_empty() && !text.contains(|character: char| character.is_whitespace() || "\",".contains(character)),
        }
    }
}

/// Tells if a text can stand between quotation marks.
fn fits_quotes(text: &str) -> bool {
    !text.contains(['"', '\n', '\r'])
}

/// Tells if a name has only the letters that an AttributeName can have.
fn is_attribute_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'-')
}

/// Writes seconds with at least three decimals, and more only when they say something.
fn seconds(duration: Duration) -> String {
    let text = format!("{}.{:09}", duration.as_secs(), duration.subsec_nanos());
    let least = text.len() - 6;
    let used = text.trim_end_matches('0').len();
    text[..used.max(least)].to_string()
}

/// Reads decimal seconds. Digits after the nanoseconds are left out.
fn parse_seconds(name: &str, text: &str) -> Result<Duration, PlaylistError> {
    let wrong = || PlaylistError::Value(name.to_string());
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    let is_number = |digits: &str| digits.bytes().all(|byte| byte.is_ascii_digit());
    if (whole.is_empty() && part.is_empty()) || !is_number(whole) || !is_number(part) {
        return Err(wrong());
    }
    let whole = if whole.is_empty() { 0 } else { whole.parse().map_err(|_| wrong())? };
    let nanoseconds = part.bytes().chain(std::iter::repeat(b'0')).take(9).fold(0, |value, digit| value * 10 + u32::from(digit - b'0'));
    Ok(Duration::new(whole, nanoseconds))
}
