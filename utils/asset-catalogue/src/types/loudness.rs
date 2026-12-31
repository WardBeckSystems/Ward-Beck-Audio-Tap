// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The loudness of the whole file: the EBUCore element `loudnessMetadata` (EBU (European Broadcasting Union) Tech 3293
//! §3.7, WardBeckSystems/WBSps.ca-Site-building-tools#180).
//!
//! It is a measurement and is never typed by hand. `Store::set_loudness` takes it from the report of
//! `wbs-audio-profile` (#146) in its JSON (JavaScript Object Notation) form, so this crate does not need that one.
//!
//! EBUCore has the place for loudness inside the audio definition model: `format`, `audioFormatExtended`,
//! `audioProgramme`, `loudnessMetadata`. The measurement gets an `audioFormatExtended` of its own, named `NAME_IN_EBUCORE`,
//! with the least that the schema asks for. Why not the programme of the model of the file (#179): how loud a programme
//! of objects is depends on how it is rendered, and this is the loudness of the samples in the file.

use crate::entry::{Entry, EntryRow, Tier};
use crate::error::{refused, Error, Result as StoreResult};
use crate::fields::{technical, Field};
use crate::shared::{check_optional, check_text, LanguageText};
use crate::store::{changed, data_type_of, replace, role_of, uuid_of, Edit, Source, Store};
use crate::xml::{attribute_of, children_named, is_ebucore, tell_others, text_of, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// The audioFormatExtendedName of a measurement. The data type of #179 leaves an element with this name alone.
pub const NAME_IN_EBUCORE: &str = "Loudness of the whole file";
/// The reason in a value that was read from a document without this reading.
const NOT_IN_DOCUMENT: &str = "the document does not have it";

/// One reading. It has the form of the readings in a report of `wbs-audio-profile`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reading {
    Measured { value: f64, unit: String },
    /// It was measured, and the file is digital silence. JSON has no such number.
    MinusInfinity { unit: String },
    /// This is not a zero: nobody knows the value.
    NotMeasured { reason: String },
}

/// The program that measured.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub name: String,
    pub version: String,
    /// The version of the measuring itself: a higher one can give other readings.
    pub engine: u32,
}

/// The loudness of the whole file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Loudness {
    pub integrated_loudness: Reading,
    pub loudness_range: Reading,
    pub true_peak: Reading,
    pub maximum_momentary: Reading,
    pub maximum_short_term: Reading,
    /// The standards that the measurement follows: `ITU-R BS.1770-4` (International Telecommunication Union).
    pub standards: Vec<String>,
    /// The recommendation whose limits the file passed: `EBU R 128`. None: it was not judged, or it did not pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommendation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<Tool>,
}

/// One of the readings: its name here and in the report, its element in the order of the schema, and its unit.
struct Measure {
    name: &'static str,
    element: &'static str,
    unit: &'static str,
}

const MEASURES: [Measure; 5] = [
    Measure { name: "integrated_loudness", element: "integratedLoudness", unit: "LUFS" },
    Measure { name: "loudness_range", element: "loudnessRange", unit: "LU" },
    Measure { name: "true_peak", element: "maxTruePeak", unit: "dBTP" },
    Measure { name: "maximum_momentary", element: "maxMomentary", unit: "LUFS" },
    Measure { name: "maximum_short_term", element: "maxShortTerm", unit: "LUFS" },
];

impl Reading {
    fn check(&self, measure: &Measure) -> Result<(), String> {
        match self {
            Reading::Measured { value, .. } if !value.is_finite() => Err(format!("{} is not a number", measure.name)),
            Reading::Measured { unit, .. } | Reading::MinusInfinity { unit } if unit != measure.unit => Err(format!("{} is in {}, not in {unit}", measure.name, measure.unit)),
            Reading::MinusInfinity { .. } if measure.name == "loudness_range" => Err("loudness_range is a difference, which cannot be minus infinity".into()),
            Reading::NotMeasured { reason } => check_text(&format!("the reason of {}", measure.name), reason),
            _ => Ok(()),
        }
    }

    /// Gives the text of the element. None: it was not measured, and then there is no element.
    fn text(&self) -> Option<String> {
        match self {
            Reading::Measured { value, .. } => Some(value.to_string()),
            Reading::MinusInfinity { .. } => Some("-INF".into()),
            Reading::NotMeasured { .. } => None,
        }
    }

    fn of_text(text: &str, unit: &str) -> Option<Reading> {
        match text {
            "-INF" => Some(Reading::MinusInfinity { unit: unit.into() }),
            _ => text.parse().ok().filter(|value: &f64| value.is_finite()).map(|value| Reading::Measured { value, unit: unit.into() }),
        }
    }
}

impl Tool {
    /// Gives the tool as the text of audioFormatExtendedDefinition.
    fn text(&self) -> String {
        format!("Measured by {} {}, engine {}", self.name, self.version, self.engine)
    }

    fn of_text(text: &str) -> Option<Tool> {
        let (tool, engine) = text.strip_prefix("Measured by ")?.rsplit_once(", engine ")?;
        let (name, version) = tool.rsplit_once(' ')?;
        Some(Tool { name: name.into(), version: version.into(), engine: engine.parse().ok()? })
    }
}

impl Loudness {
    /// Gives the readings in the order of `MEASURES`.
    fn readings(&self) -> [&Reading; 5] {
        [&self.integrated_loudness, &self.loudness_range, &self.true_peak, &self.maximum_momentary, &self.maximum_short_term]
    }

    fn of_readings(readings: [Reading; 5], standards: Vec<String>, recommendation: Option<String>, tool: Option<Tool>) -> Loudness {
        let [integrated_loudness, loudness_range, true_peak, maximum_momentary, maximum_short_term] = readings;
        Loudness { integrated_loudness, loudness_range, true_peak, maximum_momentary, maximum_short_term, standards, recommendation, tool }
    }

    /// Takes the loudness from a report of `wbs-audio-profile`. A reading that the report does not have is not measured.
    pub fn from_profile(profile: &Value) -> Result<Loudness, String> {
        let mut readings = Vec::new();
        for measure in &MEASURES {
            readings.push(match profile["measures"].get(measure.name) {
                Some(reading) => Reading::deserialize(reading).map_err(|error| format!("{}: {error}", measure.name))?,
                None => Reading::NotMeasured { reason: "the report does not have it".into() },
            });
        }
        let readings = readings.try_into().map_err(|_| "the report has other readings")?;
        let standards = Vec::deserialize(&profile["standards"]).map_err(|error| format!("standards: {error}"))?;
        let tool = Tool::deserialize(&profile["tool"]).map_err(|error| format!("tool: {error}"))?;
        // A target that the file did not pass is not written: in a document it would read as a file that conforms.
        let judgement = Some(&profile["judgement"]).filter(|judgement| judgement["outcome"] == "pass");
        let recommendation = judgement.and_then(|judgement| judgement["target"].as_str()).map(str::to_string);
        Ok(Loudness::of_readings(readings, standards, recommendation, Some(tool)))
    }

    /// Gives an identifier of the audio definition model that only this value has in a document: `APR_F3A1`.
    fn identifier(&self, prefix: &str) -> String {
        let checksum = Sha256::digest(json!(self).to_string());
        // The models of files count from 1001 up, so the numbers from F000 are free.
        format!("{prefix}_F{:01X}{:02X}", checksum[0] % 16, checksum[1])
    }
}

/// Every form of `Reading`.
const READING: &[Field] = &[technical("state"), technical("value"), technical("unit"), technical("reason")];

impl Entry for Loudness {
    const NAME: &'static str = "loudness";
    const TIER: Tier = Tier::Technical;
    const FIELDS: &'static [Field] = &[
        technical("integrated_loudness").with(READING), technical("loudness_range").with(READING),
        technical("true_peak").with(READING), technical("maximum_momentary").with(READING),
        technical("maximum_short_term").with(READING), technical("standards"), technical("recommendation"),
        technical("tool").with(&[technical("name"), technical("version"), technical("engine")]),
    ];
    const ELEMENTS: &'static [&'static str] = &["format"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/loudness/1.sql")];

    fn check(&self) -> Result<(), String> {
        for (reading, measure) in self.readings().into_iter().zip(&MEASURES) {
            reading.check(measure)?;
        }
        for standard in &self.standards {
            check_text("a standard", standard)?;
            if standard.contains(", ") || standard.trim() != standard {
                return Err(format!("standards is a list with one name in each place: {standard:?}"));
            }
        }
        check_optional("the recommendation", &self.recommendation)?;
        let Some(tool) = &self.tool else { return Ok(()) };
        check_text("the name of the tool", &tool.name)?;
        check_text("the version of the tool", &tool.version)?;
        if tool.version.contains(char::is_whitespace) {
            return Err("the version of the tool has no spaces".into());
        }
        Ok(())
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        let tool = self.tool.as_ref();
        let values = (row.entry, json!(self.standards).to_string(), &self.recommendation, tool.map(|tool| &tool.name), tool.map(|tool| &tool.version), tool.map(|tool| tool.engine));
        row.connection.execute("INSERT INTO loudness VALUES (?1, ?2, ?3, ?4, ?5, ?6)", values)?;
        for (reading, measure) in self.readings().into_iter().zip(&MEASURES) {
            let (state, value, reason) = match reading {
                Reading::Measured { value, .. } => ("measured", Some(*value), None),
                Reading::MinusInfinity { .. } => ("minus_infinity", None, None),
                Reading::NotMeasured { reason } => ("not_measured", None, Some(reason)),
            };
            row.connection.execute("INSERT INTO loudness_reading VALUES (?1, ?2, ?3, ?4, ?5)", (row.entry, measure.name, state, value, reason))?;
        }
        Ok(())
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Loudness> {
        let read = |measure: &Measure| {
            row.connection.query_row("SELECT value, reason, state = 'measured' FROM loudness_reading WHERE entry_id = ?1 AND measure = ?2", (row.entry, measure.name), |columns| {
                let unit = measure.unit.to_string();
                Ok(match (columns.get(1)?, columns.get(2)?) {
                    (Some(reason), _) => Reading::NotMeasured { reason },
                    (None, true) => Reading::Measured { value: columns.get(0)?, unit },
                    (None, false) => Reading::MinusInfinity { unit },
                })
            })
        };
        let [first, second, third, fourth, fifth] = &MEASURES;
        let readings = [read(first)?, read(second)?, read(third)?, read(fourth)?, read(fifth)?];
        row.connection.query_row("SELECT standards, recommendation, tool_name, tool_version, tool_engine FROM loudness WHERE entry_id = ?1", [row.entry], |columns| {
            let standards = serde_json::from_str(&columns.get::<_, String>(0)?).map_err(|error| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, error.into()))?;
            let tool = match (columns.get(2)?, columns.get(3)?, columns.get(4)?) {
                (Some(name), Some(version), Some(engine)) => Some(Tool { name, version, engine }),
                _ => None,
            };
            Ok(Loudness::of_readings(readings, standards, columns.get(1)?, tool))
        })
    }

    /// Nothing: a person does not look for a number as a word.
    fn search_lines(&self) -> Vec<LanguageText> {
        Vec::new()
    }

    fn to_xml(&self) -> Element {
        let method = Some(self.standards.join(", ")).filter(|method| !method.is_empty());
        let mut loudness = Element::new("ebucore:loudnessMetadata").attribute("loudnessMethod", method).attribute("loudnessRecType", self.recommendation.as_ref());
        for (reading, measure) in self.readings().into_iter().zip(&MEASURES) {
            if let Some(text) = reading.text() {
                loudness.push(Element::new(&format!("ebucore:{}", measure.element)).text(&text));
            }
        }
        // The schema asks for a programme with a content, and for a content with an object.
        let [programme, content, object] = ["APR", "ACO", "AO"].map(|prefix| self.identifier(prefix));
        Element::new("ebucore:audioFormatExtended")
            .attribute("audioFormatExtendedName", Some(NAME_IN_EBUCORE))
            .attribute("audioFormatExtendedDefinition", self.tool.as_ref().map(Tool::text))
            .child(Element::new("ebucore:audioProgramme").attribute("audioProgrammeID", Some(&programme)).child(Element::new("ebucore:audioContentIDRef").text(&content)).child(loudness))
            .child(Element::new("ebucore:audioContent").attribute("audioContentID", Some(&content)).child(Element::new("ebucore:audioObjectIDRef").text(&object)))
            .child(Element::new("ebucore:audioObject").attribute("audioObjectID", Some(&object)))
    }

    fn place(core: &mut Element, element: Element) {
        core.child_named("ebucore:format").push(element);
    }

    /// Gives each audioFormatExtended whose programme has a loudness, also that of another program.
    fn find<'node, 'input>(core: Node<'node, 'input>) -> Vec<Node<'node, 'input>> {
        let formats = core.children().filter(|child| is_ebucore(*child, "format"));
        let has_loudness = |extended: &Node| children_named(*extended, "audioProgramme").any(|programme| children_named(programme, "loudnessMetadata").next().is_some());
        formats.flat_map(|format| children_named(format, "audioFormatExtended")).filter(has_loudness).collect()
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<Loudness, String> {
        let mut found = children_named(node, "audioProgramme").flat_map(|programme| children_named(programme, "loudnessMetadata"));
        let loudness = found.next().ok_or("no loudnessMetadata")?;
        not_read.extend(found.map(|_| "loudness: that of another programme".to_string()));
        let elements = MEASURES.map(|measure| measure.element);
        tell_others(loudness, "loudness", &[&elements[..], &["loudnessMethod", "loudnessRecType"][..]].concat(), not_read);
        let readings = MEASURES.map(|measure| {
            let text = children_named(loudness, measure.element).next().and_then(text_of);
            let reading = text.as_ref().and_then(|text| Reading::of_text(text, measure.unit));
            if let (Some(text), None) = (&text, &reading) {
                not_read.push(format!("loudness: {} {text:?}", measure.element));
            }
            reading.unwrap_or(Reading::NotMeasured { reason: NOT_IN_DOCUMENT.into() })
        });
        let standards = attribute_of(loudness, "loudnessMethod").map(|method| method.split(", ").map(str::to_string).collect()).unwrap_or_default();
        let tool = attribute_of(node, "audioFormatExtendedDefinition").and_then(|text| Tool::of_text(&text));
        Ok(Loudness::of_readings(readings, standards, attribute_of(loudness, "loudnessRecType"), tool))
    }
}

impl Store {
    /// Keeps the loudness in a report of `wbs-audio-profile`, in the place of an older measurement. The report must be of
    /// the audio of this asset: both have the checksum of the audio alone. Gives the asset after it.
    pub fn set_loudness(&self, uuid: &str, profile: &Value) -> StoreResult<Value> {
        let uuid = uuid_of(uuid)?;
        let loudness = Loudness::from_profile(profile).map_err(|reason| Error::Refused(format!("loudness: {reason}")))?;
        let reference = loudness.tool.as_ref().map(|tool| format!("{} {}", tool.name, tool.version));
        let edit = Edit::by_system(Source { reference, ..Source::of("measurement") });
        self.write(|transaction| {
            role_of(transaction, &uuid)?;
            let known: Option<String> = transaction.query_row("SELECT audio_sha256 FROM asset WHERE uuid = ?1", [&uuid], |row| row.get(0))?;
            match known {
                None => return refused("loudness: the asset has no checksum of its audio, so nobody can tell that the report is of it"),
                Some(known) if profile["audio_sha256"].as_str() != Some(known.as_str()) => return refused("loudness: the report is of other audio"),
                Some(_) => {}
            }
            if replace(transaction, &uuid, data_type_of(Loudness::NAME)?, &json!(loudness), &edit)? {
                changed(transaction, &uuid)?;
            }
            Ok(())
        })?;
        self.asset(&uuid)
    }
}

#[cfg(test)]
#[path = "loudness_tests.rs"]
mod tests;
