// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The technical format: the EBUCore element `format` with `audioFormat` and `containerFormat` (EBU (European Broadcasting
//! Union) Tech 3293 §3.6, §3.9 and §3.19, WardBeckSystems/WBSps.ca-Site-building-tools#178).
//!
//! It is read from the headers of the file when that is registered (formats_file.rs), and is never typed by hand. A header
//! that does not say something leaves it absent.
//!
//! The audio definition model (#179) and the loudness (#180) are in the same element `format`. This type comes first in
//! types/mod.rs and makes that element; the other two put their part into it.

use crate::entry::{Entry, EntryRow, FileFacts, Tier};
use crate::fields::{technical, Field, TERM};
use crate::shared::{check_link, check_optional, check_text, LanguageText, Term};
use crate::xml::{attribute_of, children_named, is_ebucore, tell_others, text_of, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};
use std::str::FromStr;

#[path = "formats_file.rs"]
mod file;

/// The attributes that Term reads with the prefix `type`.
const TYPE_ATTRIBUTES: [&str; 7] = ["typeLabel", "typeDefinition", "typeLink", "typeSource", "typeNamespace", "typeLanguage", "typeThesaurus"];

/// A number of samples or frames, and how many of them a second has: the EBUCore editUnitNumber.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditUnits {
    pub units: i64,
    pub rate: i64,
}

/// The value of a technical attribute. Its form in JSON (JavaScript Object Notation) is its type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AttributeValue {
    Boolean(bool),
    Integer(i64),
    Number(f64),
    Text(String),
}

/// A technical value for which EBUCore has no element of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TechnicalAttribute {
    pub name: String,
    pub value: AttributeValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// The wrapper of the audio: the file format.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Container {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoding: Option<Term>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<TechnicalAttribute>,
}

/// The audio in the file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Audio {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoding: Option<Term>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_configuration: Option<Term>,
    /// Samples in a second.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sampling_rate: Option<i64>,
    /// The bits of one sample that carry sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_size: Option<i64>,
    /// `integer` or `float`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_type: Option<String>,
    /// Bits in a second.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bit_rate: Option<i64>,
    /// `constant`, `variable` or `none`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bit_rate_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channels: Option<i64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<TechnicalAttribute>,
}

/// An address of the resource, and what is there: `resource`, `thumbnail`, `landing page`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Locator {
    pub address: String,
    #[serde(rename = "type")]
    pub locator_type: Term,
}

/// The technical format of the asset's file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct TechnicalFormat {
    /// The identifier by which a publication (#187) names this format.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub format_type: Option<Term>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container: Option<Container>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<Audio>,
    /// The bytes of the file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub locators: Vec<Locator>,
    /// Where the first sample is on the timeline: since midnight, in a Broadcast WAVE file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<EditUnits>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<EditUnits>,
}

impl EditUnits {
    fn check(what: &str, units: &Option<EditUnits>) -> Result<(), String> {
        match units {
            Some(EditUnits { units, rate }) if *units < 0 || *rate < 1 => Err(format!("{what} is a number of units, 0 or more, and a rate of 1 or more")),
            _ => Ok(()),
        }
    }

    fn to_xml(self, name: &str) -> Element {
        Element::new(name).child(Element::new("ebucore:editUnitNumber").attribute("editRate", Some(self.rate)).text(&self.units.to_string()))
    }

    /// Reads the element `name` in `format`. Another form of time (a timecode, a duration as text) is told as not read.
    fn from_xml(format: Node, name: &'static str, not_read: &mut Vec<String>) -> Option<EditUnits> {
        let node = children_named(format, name).next()?;
        let units = children_named(node, "editUnitNumber").next();
        let has_factor = |units: &Node| units.attribute("factorNumerator").or(units.attribute("factorDenominator")).is_some();
        let read = units.filter(|units| !has_factor(units)).and_then(|units| Some(EditUnits { units: text_of(units)?.parse().ok()?, rate: attribute_of(units, "editRate")?.parse().ok()? }));
        if read.is_none() || children_named(format, name).count() > 1 {
            not_read.push(format!("format: {name}, other than one editUnitNumber with its editRate"));
        }
        read
    }
}

impl TechnicalAttribute {
    /// Gives the place of the type in the order of the schema, and its element.
    fn element(&self) -> (usize, &'static str) {
        match self.value {
            AttributeValue::Text(_) => (0, "ebucore:technicalAttributeString"),
            AttributeValue::Integer(_) => (1, "ebucore:technicalAttributeLong"),
            AttributeValue::Boolean(_) => (2, "ebucore:technicalAttributeBoolean"),
            AttributeValue::Number(_) => (3, "ebucore:technicalAttributeFloat"),
        }
    }

    fn check_list(what: &str, attributes: &[TechnicalAttribute]) -> Result<(), String> {
        for attribute in attributes {
            check_text(&format!("the name of an attribute of {what}"), &attribute.name)?;
            check_optional(&format!("the unit of {}", attribute.name), &attribute.unit)?;
            match &attribute.value {
                AttributeValue::Text(text) => check_text(&attribute.name, text)?,
                AttributeValue::Boolean(_) if attribute.unit.is_some() => return Err(format!("{}: true or false has no unit", attribute.name)),
                _ => {}
            }
        }
        // The schema has one order. With another one, the document would give a value that is not the same any more.
        if attributes.windows(2).any(|pair| pair[0].element().0 > pair[1].element().0) {
            return Err(format!("the attributes of {what} are in the order: text, whole numbers, true or false, other numbers"));
        }
        Ok(())
    }

    fn to_xml(&self) -> Element {
        let text = match &self.value {
            AttributeValue::Boolean(value) => value.to_string(),
            AttributeValue::Integer(value) => value.to_string(),
            AttributeValue::Number(value) => value.to_string(),
            AttributeValue::Text(value) => value.clone(),
        };
        Element::new(self.element().1).attribute("typeLabel", Some(&self.name)).attribute("unit", self.unit.as_ref()).text(&text)
    }

    /// Reads the technical attributes in `node`. One of a type that is not kept here is told.
    fn all_from_xml(node: Node, not_read: &mut Vec<String>) -> Vec<TechnicalAttribute> {
        let mut attributes = Vec::new();
        for child in node.children().filter(|child| child.tag_name().name().starts_with("technicalAttribute")) {
            let (kind, text) = (&child.tag_name().name()["technicalAttribute".len()..], text_of(child).unwrap_or_default());
            let value = match kind {
                "String" => Some(AttributeValue::Text(text)),
                "Boolean" => Some(AttributeValue::Boolean(matches!(text.as_str(), "true" | "1"))),
                "Float" => text.parse().ok().filter(|number: &f64| number.is_finite()).map(AttributeValue::Number),
                "Rational" | "Uri" | "Timecode" => None,
                _ => text.parse().ok().map(AttributeValue::Integer),
            };
            match (attribute_of(child, "typeLabel"), value) {
                (Some(name), Some(value)) => attributes.push(TechnicalAttribute { name, value, unit: attribute_of(child, "unit") }),
                (name, _) => not_read.push(format!("format: technicalAttribute{kind} {}", name.unwrap_or_default())),
            }
            tell_others(child, "format: technicalAttribute", &["typeLabel", "unit"], not_read);
        }
        attributes
    }
}

impl Container {
    fn check(&self) -> Result<(), String> {
        check_optional("the name of the container", &self.name)?;
        Term::check("the encoding of the container", &self.encoding)?;
        TechnicalAttribute::check_list("the container", &self.attributes)
    }

    fn to_xml(&self) -> Element {
        let mut element = Element::new("ebucore:containerFormat").attribute("containerFormatName", self.name.as_ref());
        if self.encoding.is_some() {
            element.push(Term::to_xml(&self.encoding, "format", Element::new("ebucore:containerEncoding")));
        }
        self.attributes.iter().fold(element, |element, attribute| element.child(attribute.to_xml()))
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Container {
        let attributes = TechnicalAttribute::all_from_xml(node, not_read);
        tell_others(node, "format: containerFormat", &[&with_attributes(&["containerEncoding"], node)[..], &["containerFormatName"][..]].concat(), not_read);
        Container { name: attribute_of(node, "containerFormatName"), encoding: children_named(node, "containerEncoding").next().and_then(|encoding| Term::from_xml(encoding, "format")), attributes }
    }
}

/// Gives `names` and the names of the technical attributes in `node`, which are told by themselves.
fn with_attributes<'input>(names: &[&'input str], node: Node<'_, 'input>) -> Vec<&'input str> {
    names.iter().copied().chain(node.children().map(|child| child.tag_name().name()).filter(|name| name.starts_with("technicalAttribute"))).collect()
}

/// Gives the text of the first child `name` as a value of its type. Text that is not one is told.
fn child_value<Kind: FromStr>(node: Node, name: &'static str, not_read: &mut Vec<String>) -> Option<Kind> {
    let text = children_named(node, name).next().and_then(text_of)?;
    let value = text.parse().ok();
    if value.is_none() {
        not_read.push(format!("format: {name} {text:?}"));
    }
    value
}

impl Audio {
    fn check(&self) -> Result<(), String> {
        check_optional("the name of the audio format", &self.name)?;
        Term::check("the encoding of the audio", &self.encoding)?;
        Term::check("the track configuration", &self.track_configuration)?;
        for (what, value) in [("sampling_rate", self.sampling_rate), ("sample_size", self.sample_size), ("bit_rate", self.bit_rate), ("channels", self.channels)] {
            if value.is_some_and(|value| value < 1) {
                return Err(format!("{what} is 1 or more, or absent"));
            }
        }
        for (what, value, words) in [("sample_type", &self.sample_type, &["integer", "float"][..]), ("bit_rate_mode", &self.bit_rate_mode, &["constant", "variable", "none"])] {
            if value.as_ref().is_some_and(|value| !words.contains(&value.as_str())) {
                return Err(format!("{what} is one of {}", words.join(", ")));
            }
        }
        TechnicalAttribute::check_list("the audio", &self.attributes)
    }

    fn to_xml(&self) -> Element {
        let mut element = Element::new("ebucore:audioFormat").attribute("audioFormatName", self.name.as_ref());
        for (name, term) in [("ebucore:audioEncoding", &self.encoding), ("ebucore:audioTrackConfiguration", &self.track_configuration)] {
            if term.is_some() {
                element.push(Term::to_xml(term, "type", Element::new(name)));
            }
        }
        // The order of the schema.
        let number = |value: Option<i64>| value.map(|value| value.to_string());
        for (name, value) in [
            ("ebucore:samplingRate", number(self.sampling_rate)), ("ebucore:sampleSize", number(self.sample_size)), ("ebucore:sampleType", self.sample_type.clone()),
            ("ebucore:bitRate", number(self.bit_rate)), ("ebucore:bitRateMode", self.bit_rate_mode.clone()), ("ebucore:channels", number(self.channels)),
        ] {
            if let Some(value) = value {
                element.push(Element::new(name).text(&value));
            }
        }
        self.attributes.iter().fold(element, |element, attribute| element.child(attribute.to_xml()))
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Audio {
        let attributes = TechnicalAttribute::all_from_xml(node, not_read);
        let children = ["audioEncoding", "audioTrackConfiguration", "samplingRate", "sampleSize", "sampleType", "bitRate", "bitRateMode", "channels"];
        tell_others(node, "format: audioFormat", &[&with_attributes(&children, node)[..], &["audioFormatName"][..]].concat(), not_read);
        let term = |name: &'static str| children_named(node, name).next().and_then(|child| Term::from_xml(child, "type"));
        Audio {
            name: attribute_of(node, "audioFormatName"),
            encoding: term("audioEncoding"),
            track_configuration: term("audioTrackConfiguration"),
            sampling_rate: child_value(node, "samplingRate", not_read),
            sample_size: child_value(node, "sampleSize", not_read),
            sample_type: child_value(node, "sampleType", not_read),
            bit_rate: child_value(node, "bitRate", not_read),
            bit_rate_mode: child_value(node, "bitRateMode", not_read),
            channels: child_value(node, "channels", not_read),
            attributes,
        }
    }
}

/// Gives the first child `name` and tells the others: this type keeps one.
fn only_child<'node, 'input: 'node>(node: Node<'node, 'input>, name: &'static str, not_read: &mut Vec<String>) -> Option<Node<'node, 'input>> {
    let mut found = children_named(node, name);
    let first = found.next();
    not_read.extend(found.map(|_| format!("format: another {name}")));
    first
}

const ATTRIBUTE: &[Field] = &[technical("name"), technical("value"), technical("unit")];
const EDIT_UNITS: &[Field] = &[technical("units"), technical("rate")];
const AUDIO: &[Field] = &[
    technical("name"), technical("encoding").with(TERM), technical("track_configuration").with(TERM), technical("sampling_rate"), technical("sample_size"),
    technical("sample_type"), technical("bit_rate"), technical("bit_rate_mode"), technical("channels"), technical("attributes").with(ATTRIBUTE),
];

impl Entry for TechnicalFormat {
    const NAME: &'static str = "formats";
    const TIER: Tier = Tier::Technical;
    const FIELDS: &'static [Field] = &[
        technical("format_id"), technical("name"), technical("type").with(TERM),
        technical("container").with(&[technical("name"), technical("encoding").with(TERM), technical("attributes").with(ATTRIBUTE)]),
        technical("audio").with(AUDIO), technical("file_size"), technical("mime_type"),
        technical("locators").with(&[technical("address"), technical("type").with(TERM)]), technical("start").with(EDIT_UNITS),
        technical("duration").with(EDIT_UNITS),
    ];
    const ELEMENTS: &'static [&'static str] = &["format"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/formats/1.sql")];

    fn check(&self) -> Result<(), String> {
        if *self == TechnicalFormat::default() {
            return Err("the format says nothing".into());
        }
        check_link("the identifier of the format", &self.format_id)?;
        check_optional("the name of the format", &self.name)?;
        check_optional("the MIME (Multipurpose Internet Mail Extensions) type", &self.mime_type)?;
        Term::check("the type of the format", &self.format_type)?;
        self.container.as_ref().map_or(Ok(()), Container::check)?;
        self.audio.as_ref().map_or(Ok(()), Audio::check)?;
        if self.file_size.is_some_and(|size| size < 0) {
            return Err("file_size is 0 or more".into());
        }
        for locator in &self.locators {
            check_link("the locator", &Some(locator.address.clone()))?;
            Term::check("the type of the locator", &Some(locator.locator_type.clone()))?;
        }
        EditUnits::check("the start", &self.start)?;
        EditUnits::check("the duration", &self.duration)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        let (container, audio) = (self.container.clone().unwrap_or_default(), self.audio.clone().unwrap_or_default());
        let (units, rate) = (|time: Option<EditUnits>| time.map(|time| time.units), |time: Option<EditUnits>| time.map(|time| time.rate));
        row.connection.execute(
            "INSERT INTO technical_format VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
            rusqlite::params![
                row.entry, self.format_id, self.name, self.file_size, self.mime_type, units(self.start), rate(self.start), units(self.duration), rate(self.duration),
                self.container.is_some(), container.name, self.audio.is_some(), audio.name, audio.sampling_rate, audio.sample_size, audio.sample_type, audio.bit_rate, audio.bit_rate_mode, audio.channels
            ],
        )?;
        for (field, term) in [("type", &self.format_type), ("container_encoding", &container.encoding), ("audio_encoding", &audio.encoding), ("track_configuration", &audio.track_configuration)] {
            row.save_term(field, term)?;
        }
        save_attributes(row, "container", &container.attributes)?;
        save_attributes(row, "audio", &audio.attributes)?;
        for (position, locator) in (0i64..).zip(&self.locators) {
            row.connection.execute("INSERT INTO technical_format_locator VALUES (?1, ?2, ?3)", (row.entry, position, &locator.address))?;
            row.save_term(&format!("locator {position}"), &Some(locator.locator_type.clone()))?;
        }
        Ok(())
    }

    fn load(row: &EntryRow) -> rusqlite::Result<TechnicalFormat> {
        let (container_encoding, container_attributes) = (row.load_term("container_encoding")?, load_attributes(row, "container")?);
        let (audio_encoding, track_configuration, audio_attributes) = (row.load_term("audio_encoding")?, row.load_term("track_configuration")?, load_attributes(row, "audio")?);
        let (format_type, locators) = (row.load_term("type")?, load_locators(row)?);
        row.connection.query_row("SELECT * FROM technical_format WHERE entry_id = ?1", [row.entry], |columns| {
            let units = |units: &str, rate: &str| Ok::<_, rusqlite::Error>(columns.get::<_, Option<i64>>(units)?.zip(columns.get(rate)?).map(|(units, rate)| EditUnits { units, rate }));
            let container = Container { name: columns.get("container_name")?, encoding: container_encoding, attributes: container_attributes };
            let audio = Audio {
                name: columns.get("audio_name")?,
                encoding: audio_encoding,
                track_configuration,
                sampling_rate: columns.get("sampling_rate")?,
                sample_size: columns.get("sample_size")?,
                sample_type: columns.get("sample_type")?,
                bit_rate: columns.get("bit_rate")?,
                bit_rate_mode: columns.get("bit_rate_mode")?,
                channels: columns.get("channels")?,
                attributes: audio_attributes,
            };
            Ok(TechnicalFormat {
                format_id: columns.get("format_id")?,
                name: columns.get("name")?,
                format_type,
                container: columns.get::<_, bool>("has_container")?.then_some(container),
                audio: columns.get::<_, bool>("has_audio")?.then_some(audio),
                file_size: columns.get("file_size")?,
                mime_type: columns.get("mime_type")?,
                locators,
                start: units("start_units", "start_rate")?,
                duration: units("duration_units", "duration_rate")?,
            })
        })
    }

    /// Only names that somebody gave. Why: every recording is a WAVE file, and a search for that word would find them all.
    fn search_lines(&self) -> Vec<LanguageText> {
        self.name.iter().chain(self.locators.iter().map(|locator| &locator.address)).map(|text| LanguageText::plain(text)).collect()
    }

    fn to_xml(&self) -> Element {
        let mut element = Term::to_xml(&self.format_type, "type", Element::new("ebucore:format").attribute("formatId", self.format_id.as_ref()).attribute("formatName", self.name.as_ref()));
        element = self.audio.iter().fold(element, |element, audio| element.child(audio.to_xml()));
        element = self.container.iter().fold(element, |element, container| element.child(container.to_xml()));
        element = self.start.iter().fold(element, |element, start| element.child(start.to_xml("ebucore:start")));
        element = self.duration.iter().fold(element, |element, duration| element.child(duration.to_xml("ebucore:duration")));
        if let Some(size) = self.file_size {
            element.push(Element::new("ebucore:fileSize").attribute("unit", Some("byte")).text(&size.to_string()));
        }
        if self.mime_type.is_some() {
            element.push(Element::new("ebucore:mimeType").attribute("typeLabel", self.mime_type.as_ref()));
        }
        self.locators.iter().fold(element, |element, locator| element.child(Term::to_xml(&Some(locator.locator_type.clone()), "type", Element::new("ebucore:locator")).text(&locator.address)))
    }

    /// Gives each `format` that has something of this type. One with only the audio definition model or the loudness has not.
    fn find<'node, 'input>(core: Node<'node, 'input>) -> Vec<Node<'node, 'input>> {
        let is_ours = |format: &Node| format.attributes().len() > 0 || format.children().any(|child| child.is_element() && !["audioFormatExtended", "hash"].contains(&child.tag_name().name()));
        core.children().filter(|child| is_ebucore(*child, "format")).filter(is_ours).collect()
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<TechnicalFormat, String> {
        let mut locators = Vec::new();
        for locator in children_named(node, "locator") {
            match (text_of(locator), Term::from_xml(locator, "type")) {
                (Some(address), Some(locator_type)) => locators.push(Locator { address, locator_type }),
                (address, _) => not_read.push(format!("format: locator {}, without its type or its address", address.unwrap_or_default())),
            }
        }
        // The checksum belongs to the asset (ebucore.rs), and audioFormatExtended to #179 and #180.
        let children = ["audioFormat", "containerFormat", "fileSize", "mimeType", "locator", "start", "duration", "audioFormatExtended", "hash"];
        tell_others(node, "format", &[&children[..], &["formatId", "formatName"][..], &TYPE_ATTRIBUTES].concat(), not_read);
        let mime_type = only_child(node, "mimeType", not_read).and_then(|mime_type| attribute_of(mime_type, "typeLabel"));
        Ok(TechnicalFormat {
            format_id: attribute_of(node, "formatId"),
            name: attribute_of(node, "formatName"),
            format_type: Term::from_xml(node, "type"),
            container: only_child(node, "containerFormat", not_read).map(|container| Container::from_xml(container, not_read)),
            audio: only_child(node, "audioFormat", not_read).map(|audio| Audio::from_xml(audio, not_read)),
            file_size: child_value(node, "fileSize", not_read),
            mime_type,
            locators,
            start: EditUnits::from_xml(node, "start", not_read),
            duration: EditUnits::from_xml(node, "duration", not_read),
        })
    }

    fn from_file(facts: &FileFacts) -> Option<TechnicalFormat> {
        file::read(facts)
    }
}

fn save_attributes(row: &EntryRow, part: &str, attributes: &[TechnicalAttribute]) -> rusqlite::Result<()> {
    for (position, attribute) in (0i64..).zip(attributes) {
        row.connection.execute("INSERT INTO technical_format_attribute VALUES (?1, ?2, ?3, ?4, ?5, ?6)", (row.entry, part, position, &attribute.name, serde_json::json!(attribute.value).to_string(), &attribute.unit))?;
    }
    Ok(())
}

fn load_attributes(row: &EntryRow, part: &str) -> rusqlite::Result<Vec<TechnicalAttribute>> {
    let mut statement = row.connection.prepare("SELECT name, value, unit FROM technical_format_attribute WHERE entry_id = ?1 AND part = ?2 ORDER BY position")?;
    let attributes = statement.query_map((row.entry, part), |columns| {
        let value: String = columns.get(1)?;
        let value = serde_json::from_str(&value).map_err(|error| rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, error.into()))?;
        Ok(TechnicalAttribute { name: columns.get(0)?, value, unit: columns.get(2)? })
    })?;
    attributes.collect()
}

fn load_locators(row: &EntryRow) -> rusqlite::Result<Vec<Locator>> {
    let mut statement = row.connection.prepare("SELECT position, address FROM technical_format_locator WHERE entry_id = ?1 ORDER BY position")?;
    let rows = statement.query_map([row.entry], |columns| Ok((columns.get::<_, i64>(0)?, columns.get(1)?)))?;
    rows.map(|found| {
        let (position, address) = found?;
        Ok(Locator { address, locator_type: row.load_term(&format!("locator {position}"))?.unwrap_or_default() })
    })
    .collect()
}

#[cfg(test)]
#[path = "formats_tests.rs"]
mod tests;
