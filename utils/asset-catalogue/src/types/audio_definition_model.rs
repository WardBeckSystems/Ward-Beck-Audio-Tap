// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Audio Definition Model, ADM (ITU-R BS.2076): the EBUCore element `format` with `audioFormatExtended`
//! (WardBeckSystems/WBSps.ca-Site-building-tools#179). The value is what an operator declares of the recording: the beds and
//! objects of the crate `wbs-audio-definition-model`.
//!
//! ```json
//! {"programme": {"name": "News", "language": "en"},
//!  "sources": [{"name": "Stage", "audio": {"bed": {"pack": "AP_00010002", "tracks": [1, 2]}}},
//!              {"name": "Host", "audio": {"object": {"track": 3, "position": {"azimuth": 0, "elevation": 0}}}, "role": "host"}]}
//! ```
//!
//! **In an EBUCore document** the model is written with track formats, the form that the schema knows, without the
//! performer and the role (their tags came with edition 3, which the schema does not know), and with the name
//! `NAME_IN_EBUCORE`. A document has no `chna` (channel allocation) chunk, so the number of each track identifier is the
//! number of its track. Only a model with that name is read back: in a model of another maker the identifiers do not say
//! which track is which, and nothing is guessed.
//!
//! **A performer is personal data.** The name is in a new file only when the person agreed (`agreed`).

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{descriptive, Field};
use crate::shared::LanguageText;
use crate::xml::{attribute_of, children_named, is_ebucore, text_of, Element};
use roxmltree::Node;
use wbs_audio_definition_model as model;

pub use model::Declaration as AudioDeclaration;

/// The audioFormatExtendedName of a declared model. Only an element with this name is read back.
pub const NAME_IN_EBUCORE: &str = "Declared beds and objects";

/// Facts that every declared track fits. Why: a declaration is checked and written without its recording; the new file
/// takes the facts of the recording itself.
const ANY_AUDIO: model::AudioFacts = model::AudioFacts { channel_count: u16::MAX, sample_rate: 48_000, bit_depth: 24 };
/// The attributes of a track that are those of a recording, which a declaration does not know.
const OF_THE_RECORDING: [&str; 2] = ["sampleRate", "bitDepth"];

const PERSON: &[Field] = &[descriptive("name"), descriptive("identifier"), descriptive("agreed")];
const POSITION: &[Field] = &[
    descriptive("azimuth"), descriptive("elevation"), descriptive("distance"), descriptive("right"), descriptive("front"), descriptive("up"),
];
const AUDIO: &[Field] = &[
    descriptive("bed").with(&[descriptive("pack"), descriptive("tracks")]),
    descriptive("object").with(&[descriptive("track"), descriptive("position").with(POSITION)]),
];

/// Gives the element of the document for an element of the model.
fn element_of(source: &model::Element) -> Element {
    let is_track = source.local_name() == "audioTrackUID";
    let attributes = source.attributes.iter().filter(|(name, _)| !(is_track && OF_THE_RECORDING.contains(&name.as_str())));
    let element = attributes.fold(Element::new(&format!("ebucore:{}", source.local_name())), |element, (name, value)| element.attribute(name, Some(value)));
    source.children.iter().fold(element, |element, child| match child {
        model::Node::Element(child) => element.child(element_of(child)),
        model::Node::Text(text) => element.text(text),
        _ => element,
    })
}

/// Gives the model of a declaration as the element of an EBUCore document. None: the declaration cannot be built, which
/// `check` refused before.
fn written(declaration: &AudioDeclaration) -> Option<Element> {
    let mut declaration = declaration.clone();
    declaration.track_formats = true;
    for source in &mut declaration.sources {
        source.performer = None;
        source.role = None;
    }
    let (built, _) = declaration.build(ANY_AUDIO).ok()?;
    let root = element_of(&built.to_element());
    Some(root.attribute("audioFormatExtendedName", Some(NAME_IN_EBUCORE)))
}

/// Gives the elements `name` of the model with the identifier that `reference` names.
fn named<'node, 'input: 'node>(extended: Node<'node, 'input>, name: &'static str, attribute: &str, reference: &str) -> Option<Node<'node, 'input>> {
    children_named(extended, name).find(|element| attribute_of(*element, attribute).as_deref() == Some(reference))
}

fn references<'node, 'input: 'node>(node: Node<'node, 'input>, name: &'static str) -> impl Iterator<Item = String> + 'node {
    children_named(node, name).filter_map(text_of)
}

/// Gives the track of the file and the channel that a track identifier of a document of this catalogue names.
fn track_of(extended: Node, reference: &str) -> Option<(u16, model::Identifier)> {
    let number = u16::from_str_radix(reference.strip_prefix("ATU_")?, 16).ok()?;
    let track = named(extended, "audioTrackUID", "UID", reference)?;
    let format = model::Identifier::read(&references(track, "audioTrackFormatIDRef").next()?).ok()?;
    Some((number, model::Identifier::linear(model::IdentifierKind::ChannelFormat, &format)))
}

/// Gives the place of an object from the first block of its channel.
fn position_of(extended: Node, channel: &model::Identifier) -> Option<model::Position> {
    let channel = named(extended, "audioChannelFormat", "audioChannelFormatID", &channel.to_string())?;
    let block = children_named(channel, "audioBlockFormat").next()?;
    let axis = |name: &str| children_named(block, "position").find(|position| position.attribute("coordinate") == Some(name)).and_then(text_of)?.parse::<f64>().ok();
    match (axis("azimuth"), axis("elevation"), axis("X"), axis("Y")) {
        (Some(azimuth), Some(elevation), ..) => Some(model::Position::Polar { azimuth, elevation, distance: axis("distance") }),
        (.., Some(right), Some(front)) => Some(model::Position::Cartesian { right, front, up: axis("Z") }),
        _ => None,
    }
}

/// Gives where the audio of an object is: a bed of a common pack, or one track at one place.
fn audio_of(extended: Node, object: Node) -> Option<model::SourceAudio> {
    let pack = references(object, "audioPackFormatIDRef").next()?;
    let tracks: Vec<(u16, model::Identifier)> = references(object, "audioTrackUIDRef").map(|reference| track_of(extended, &reference)).collect::<Option<_>>()?;
    if let Some(layout) = model::Identifier::read(&pack).ok().and_then(|pack| model::common_definitions::pack(&pack)) {
        let in_order = layout.channels.iter().map(|channel| tracks.iter().find(|(_, own)| own == channel).map(|(track, _)| *track));
        return Some(model::SourceAudio::Bed { pack, tracks: in_order.collect::<Option<_>>()? });
    }
    let (track, channel) = tracks.first()?;
    Some(model::SourceAudio::Object { track: *track, position: position_of(extended, channel)? })
}

/// Reads the source that the content `content` of the model describes.
fn source_of(extended: Node, content: Node) -> Option<model::SourceDeclaration> {
    let object = named(extended, "audioObject", "audioObjectID", &references(content, "audioObjectIDRef").next()?)?;
    let dialogue = children_named(content, "dialogue").next().and_then(|dialogue| {
        let kind = dialogue.attributes().next().and_then(|attribute| attribute.value().parse().ok()).unwrap_or(0);
        model::ContentKind::from_numbers(text_of(dialogue)?.parse().ok()?, kind)
    });
    Some(model::SourceDeclaration {
        name: attribute_of(content, "audioContentName")?,
        audio: audio_of(extended, object)?,
        performer: None,
        role: None,
        language: attribute_of(content, "audioContentLanguage"),
        dialogue,
    })
}

impl Entry for AudioDeclaration {
    const NAME: &'static str = "audio_definition_model";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[
        descriptive("programme").with(&[descriptive("name"), descriptive("language")]),
        descriptive("sources").with(&[descriptive("name"), descriptive("audio").with(AUDIO), descriptive("performer").with(PERSON), descriptive("role"), descriptive("language"), descriptive("dialogue")]),
        descriptive("track_formats"),
    ];
    const ELEMENTS: &'static [&'static str] = &["format"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/audio_definition_model/1.sql")];
    /// Declared, never guessed: no measurement says what a track is.
    const BY_PERSON_ONLY: bool = true;

    fn check(&self) -> Result<(), String> {
        self.build(ANY_AUDIO).map(drop)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        let text = serde_json::to_string(self).map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
        row.connection.execute("INSERT INTO audio_definition_model VALUES (?1, ?2)", (row.entry, text))?;
        Ok(())
    }

    fn load(row: &EntryRow) -> rusqlite::Result<AudioDeclaration> {
        row.connection.query_row("SELECT declaration FROM audio_definition_model WHERE entry_id = ?1", [row.entry], |columns| {
            serde_json::from_str(&columns.get::<_, String>(0)?).map_err(|error| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error)))
        })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let programme = self.programme.iter().map(|programme| programme.name.as_str());
        let sources = self.sources.iter().flat_map(|source| [Some(source.name.as_str()), source.role.as_deref(), source.performer.as_ref().map(|person| person.name.as_str())]);
        programme.chain(sources.flatten()).map(LanguageText::plain).collect()
    }

    fn to_xml(&self) -> Element {
        written(self).unwrap_or_else(|| Element::new("ebucore:audioFormatExtended"))
    }

    fn place(core: &mut Element, element: Element) {
        core.child_named("ebucore:format").push(element);
    }

    /// Gives each audioFormatExtended but those of a loudness, which the data type `loudness` reads.
    fn find<'node, 'input>(core: Node<'node, 'input>) -> Vec<Node<'node, 'input>> {
        let formats = core.children().filter(|child| is_ebucore(*child, "format"));
        let has_loudness = |extended: &Node| children_named(*extended, "audioProgramme").any(|programme| children_named(programme, "loudnessMetadata").next().is_some());
        formats.flat_map(|format| children_named(format, "audioFormatExtended")).filter(|extended| !has_loudness(extended)).collect()
    }

    fn from_xml(node: Node, _not_read: &mut Vec<String>) -> Result<AudioDeclaration, String> {
        if attribute_of(node, "audioFormatExtendedName").as_deref() != Some(NAME_IN_EBUCORE) {
            return Err("this catalogue did not write the model, so its identifiers do not say which track is which".into());
        }
        let sources = children_named(node, "audioContent").map(|content| source_of(node, content).ok_or("a content without its object, pack, tracks or place")).collect::<Result<_, _>>()?;
        let programme = children_named(node, "audioProgramme").next().and_then(|programme| {
            Some(model::ProgrammeDeclaration { name: attribute_of(programme, "audioProgrammeName")?, language: attribute_of(programme, "audioProgrammeLanguage") })
        });
        Ok(AudioDeclaration { programme, sources, track_formats: false })
    }
}

#[cfg(test)]
#[path = "audio_definition_model_tests.rs"]
mod tests;
