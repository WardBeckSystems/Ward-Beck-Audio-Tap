// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What an operator declares of a recording, and the model that is made of it: beds and simple objects with a name, a
//! performer, a role, a language and a dialogue flag (WardBeckSystems/WBSps.ca-Site-building-tools#196, steps 1 and 2).
//!
//! Declared, never guessed: what is absent here is absent in the file. Only a name and the place of the sound are required,
//! because the model cannot do without them.
//!
//! Where each part goes (ITU-R BS.2076-3):
//! - name: `audioContentName` and `audioObjectName`; language: `audioContentLanguage`;
//! - dialogue flag and kind: `dialogue` of the content (section 5.7.3), and the flag on the object (section 5.6.1), where an absent
//!   flag would mean "both";
//! - performer and role: the model has no element for them, so they are tags on the object with the classes `performer`,
//!   `performer identifier` and `role` (section 5.11). Tags came with edition 3;
//! - a bed: a common pack of ITU-R BS.2094, by reference; an object: a pack and a channel of its own with one block that has no
//!   times, so it stays in its place (section 5.4.1);
//! - PCM (Pulse-Code Modulation) tracks name their channel, without a stream or a track format (section 5.9), unless
//!   `track_formats` asks for the older way.

use crate::channel_allocation::{ChannelAllocation, TrackEntry};
use crate::common_definitions::{self, OBJECTS};
use crate::document::AudioFormatExtended;
use crate::elements::{BlockFormat, ChannelFormat, Content, ContentKind, Object, PackFormat, Position, Programme, StreamFormat, TrackFormat, TrackUnique};
use crate::identifier::{Identifier, IdentifierKind, FIRST_OWN_NUMBER};
use crate::xml::{is_permitted, Element};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The first number of the elements in a new file.
const FIRST_NUMBER: u16 = FIRST_OWN_NUMBER + 1;

/// A person. A record of its own, so that the same one can be used where a person signs or is credited.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Person {
    pub name: String,
    /// An identifier of the person in another list, such as an ISNI (International Standard Name Identifier).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    /// The person agreed to be named in files. False: nobody declared that (see `without_names_not_agreed`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agreed: bool,
}

/// The programme that all the sources are part of.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgrammeDeclaration {
    pub name: String,
    /// The language of the programme: 2 or 3 letters of ISO (International Organization for Standardization) 639.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

/// Where the audio of a source is, and how it is heard. Tracks count from 1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SourceAudio {
    /// Channels for loudspeakers in a common layout, such as `AP_00010003` for 5.1.
    Bed {
        pack: String,
        /// The track of each channel, in the order of the layout (common_definitions.rs).
        tracks: Vec<u16>,
    },
    /// One track at one place.
    Object { track: u16, position: Position },
}

/// One source: a bed or an object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceDeclaration {
    pub name: String,
    pub audio: SourceAudio,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub performer: Option<Person>,
    /// What the source is in the production, in free words, such as "host".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// 2 or 3 letters of ISO 639.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialogue: Option<ContentKind>,
}

/// All that is declared of one recording.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Declaration {
    /// None: the file gets no programme, only contents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub programme: Option<ProgrammeDeclaration>,
    pub sources: Vec<SourceDeclaration>,
    /// Name the track format of each track in the place of its channel format, as before edition 2. ITU-R BS.2076-3 section 5.1
    /// says to leave track formats out for PCM, and EBU (European Broadcasting Union) Tech 3393 does not allow them in a new
    /// file; but some older readers know nothing else.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub track_formats: bool,
}

/// The audio that a declaration is about.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioFacts {
    pub channel_count: u16,
    pub sample_rate: u32,
    pub bit_depth: u16,
}

fn check_text(what: &str, text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        Err(format!("{what} is empty; leave it out when it is not known"))
    } else if text.chars().all(is_permitted) {
        Ok(())
    } else {
        Err(format!("{what} has a character that XML (Extensible Markup Language) cannot hold"))
    }
}

fn check_language(language: Option<&String>) -> Result<(), String> {
    let is_code = |code: &String| (2..=3).contains(&code.len()) && code.bytes().all(|letter| letter.is_ascii_lowercase());
    match language {
        Some(code) if !is_code(code) => Err(format!("\"{code}\" is not a language code of 2 or 3 small letters (ISO 639)")),
        _ => Ok(()),
    }
}

impl SourceDeclaration {
    /// Gives the tracks of the source, with the channel that each one feeds in a bed.
    fn tracks(&self) -> Result<Vec<(u16, Option<Identifier>)>, String> {
        let SourceAudio::Bed { pack, tracks } = &self.audio else {
            let SourceAudio::Object { track, .. } = self.audio else { return Ok(Vec::new()) };
            return Ok(vec![(track, None)]);
        };
        let layout = Identifier::read(pack).ok().and_then(|pack| common_definitions::pack(&pack)).ok_or_else(|| format!("{pack} is not a common pack of ITU-R BS.2094"))?;
        if layout.channels.len() != tracks.len() {
            return Err(format!("{} has {} channels, and {} tracks are given", layout.name, layout.channels.len(), tracks.len()));
        }
        Ok(tracks.iter().copied().zip(layout.channels.into_iter().map(Some)).collect())
    }

    fn check(&self) -> Result<(), String> {
        check_text("the name", &self.name)?;
        check_language(self.language.as_ref())?;
        let person = self.performer.iter().flat_map(|person| [("the name of the performer", Some(&person.name)), ("the identifier of the performer", person.identifier.as_ref())]);
        for (what, text) in person.chain([("the role", self.role.as_ref())]) {
            text.map_or(Ok(()), |text| check_text(what, text))?;
        }
        if let SourceAudio::Object { position, .. } = &self.audio {
            position.check()?;
        }
        Ok(())
    }

    /// Gives the tags of the source, by their class.
    fn tags(&self) -> Vec<(&'static str, &str)> {
        let performer = self.performer.as_ref();
        let texts = [("performer", performer.map(|person| &person.name)), ("performer identifier", performer.and_then(|person| person.identifier.as_ref())), ("role", self.role.as_ref())];
        texts.into_iter().filter_map(|(class, text)| Some((class, text?.as_str()))).collect()
    }
}

/// The model while it is made.
struct Builder {
    model: AudioFormatExtended,
    allocation: ChannelAllocation,
    facts: AudioFacts,
    used: BTreeSet<u16>,
    tag_list: Element,
    track_formats: bool,
}

impl Builder {
    /// Takes track `track` of the file for a source.
    fn take_track(&mut self, track: u16) -> Result<(), String> {
        if track == 0 || track > self.facts.channel_count {
            return Err(format!("track {track} is not in the file, which has 1 … {}", self.facts.channel_count));
        }
        if self.used.insert(track) { Ok(()) } else { Err(format!("track {track} is given more than one time")) }
    }

    /// Adds the track of the file to the object and to the `chna` (channel allocation) chunk.
    fn add_track(&mut self, object: &mut Object, track: u16, channel: Identifier, pack: &Identifier) {
        // The number of a track of the file is the number of its identifier, so that a document without the `chna` chunk
        // still says which track is which (the asset catalogue reads its own documents back by it).
        let identifier = Identifier::track_unique(u32::from(track));
        let mut unique = TrackUnique::new(&identifier, self.facts.sample_rate, self.facts.bit_depth);
        let format = if self.track_formats { Identifier::linear(IdentifierKind::TrackFormat, &channel) } else { channel };
        if self.track_formats {
            unique.add_track_reference(&format);
        } else {
            unique.add_channel_reference(&format);
        }
        unique.add_pack_reference(pack);
        self.model.add_track(unique);
        object.add_track_reference(&identifier);
        self.allocation.entries.push(TrackEntry { track, identifier, format, pack: Some(pack.clone()) });
    }

    /// Adds a pack and a channel with number `number` for an object at `position`. Gives their identifiers.
    fn add_place(&mut self, number: u16, name: &str, position: &Position) -> (Identifier, Identifier) {
        let pack_identifier = Identifier::typed(IdentifierKind::PackFormat, OBJECTS, number);
        let channel_identifier = Identifier::typed(IdentifierKind::ChannelFormat, OBJECTS, number);
        let mut pack = PackFormat::new(&pack_identifier, name);
        pack.add_channel_reference(&channel_identifier);
        let mut channel = ChannelFormat::new(&channel_identifier, name);
        channel.add_block(BlockFormat::new(&Identifier::block(OBJECTS, number, 1), position));
        self.model.add_pack_format(pack);
        self.model.add_channel_format(channel);
        if self.track_formats {
            self.add_track_format(name, &channel_identifier);
        }
        (pack_identifier, channel_identifier)
    }

    /// Adds the stream and the track format of an own channel. Those of the common channels are common definitions too.
    fn add_track_format(&mut self, name: &str, channel: &Identifier) {
        let (stream_identifier, track_identifier) = (Identifier::linear(IdentifierKind::StreamFormat, channel), Identifier::linear(IdentifierKind::TrackFormat, channel));
        let mut stream = StreamFormat::new_linear(&stream_identifier, name);
        stream.add_channel_reference(channel);
        stream.add_track_reference(&track_identifier);
        let mut track = TrackFormat::new_linear(&track_identifier, name);
        track.add_stream_reference(&stream_identifier);
        self.model.add_stream_format(stream);
        self.model.add_track_format(track);
    }

    /// Adds the performer and the role as tags on the object.
    fn add_tags(&mut self, source: &SourceDeclaration, object: &Identifier) {
        let mut group = Element::new("tagGroup");
        let order = ["tag", "audioObjectIDRef"];
        for (class, text) in source.tags() {
            group.insert(Element::with_text("tag", text).with_attribute("class", class), &order);
        }
        if !group.children.is_empty() {
            group.insert(Element::with_text("audioObjectIDRef", &object.to_string()), &order);
            self.tag_list.insert(group, &[]);
        }
    }

    /// Adds one source with number `number`. Gives its content, for the programme.
    fn add_source(&mut self, source: &SourceDeclaration, number: u16) -> Result<Identifier, String> {
        source.check()?;
        let tracks = source.tracks()?;
        tracks.iter().try_for_each(|(track, _)| self.take_track(*track))?;
        let content_identifier = Identifier::numbered(IdentifierKind::Content, number);
        let object_identifier = Identifier::numbered(IdentifierKind::Object, number);
        let mut content = Content::new(&content_identifier, &source.name);
        content.add_object_reference(&object_identifier);
        let mut object = Object::new(&object_identifier, &source.name);
        if let Some(language) = &source.language {
            content.set_language(language);
        }
        if let Some(content_kind) = source.dialogue {
            content.set_dialogue(content_kind);
            object.set_dialogue_flag(content_kind);
        }
        let (pack, own_channel) = match &source.audio {
            SourceAudio::Bed { pack, .. } => (Identifier::read(pack)?, None),
            SourceAudio::Object { position, .. } => {
                let (pack, channel) = self.add_place(number, &source.name, position);
                (pack, Some(channel))
            }
        };
        object.add_pack_reference(&pack);
        for (track, channel) in tracks {
            let channel = channel.or_else(|| own_channel.clone()).ok_or("a track without a channel")?;
            self.add_track(&mut object, track, channel, &pack);
        }
        self.add_tags(source, &object_identifier);
        self.model.add_content(content);
        self.model.add_object(object);
        Ok(content_identifier)
    }
}

impl Declaration {
    /// Makes the model and the `chna` chunk for a file whose audio has `facts`.
    pub fn build(&self, facts: AudioFacts) -> Result<(AudioFormatExtended, ChannelAllocation), String> {
        if self.sources.is_empty() {
            return Err("no source is declared".into());
        }
        if self.sources.len() > usize::from(u16::MAX - FIRST_NUMBER) {
            return Err("too many sources".into());
        }
        let mut builder = Builder { model: AudioFormatExtended::default(), allocation: ChannelAllocation::default(), facts, used: BTreeSet::new(), tag_list: Element::new("tagList"), track_formats: self.track_formats };
        let mut contents = Vec::new();
        for (number, source) in (FIRST_NUMBER..).zip(&self.sources) {
            contents.push(builder.add_source(source, number).map_err(|error| format!("source \"{}\": {error}", source.name))?);
        }
        if let Some(declared) = &self.programme {
            check_text("the name of the programme", &declared.name)?;
            check_language(declared.language.as_ref())?;
            let mut programme = Programme::new(&Identifier::numbered(IdentifierKind::Programme, FIRST_NUMBER), &declared.name);
            if let Some(language) = &declared.language {
                programme.set_language(language);
            }
            contents.iter().for_each(|content| programme.add_content_reference(content));
            builder.model.add_programme(programme);
        }
        if !builder.tag_list.children.is_empty() {
            builder.model.add_other(builder.tag_list);
        }
        Ok((builder.model, builder.allocation))
    }

    /// Gives the declaration without the performers who did not agree to be named. Why: a name is personal data, and a
    /// program that keeps it gives only this to a new file (WardBeckSystems/WBSps.ca-Site-building-tools#173).
    pub fn without_names_not_agreed(&self) -> Declaration {
        let mut declaration = self.clone();
        for source in &mut declaration.sources {
            source.performer = source.performer.take().filter(|person| person.agreed);
        }
        declaration
    }

    /// Gives the tracks of the file that no source uses. They get no entry in the model: nobody said what they are.
    pub fn undeclared_tracks(&self, channel_count: u16) -> Vec<u16> {
        let used = |track: &u16| self.sources.iter().any(|source| match &source.audio {
            SourceAudio::Bed { tracks, .. } => tracks.contains(track),
            SourceAudio::Object { track: own, .. } => own == track,
        });
        (1..=channel_count).filter(|track| !used(track)).collect()
    }
}
