// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The typed elements of the Audio Definition Model, as ITU-R BS.2076-3 section 5 lays them out.
//!
//! Each type is a view of its own XML (Extensible Markup Language) element. It reads and writes the parts that it knows, by the names of the
//! tables in section 5, and everything else stays in the element: loudness, interaction, alternative values, other
//! languages, and whatever a later edition or another maker adds. `element` gives it all.
//!
//! A part that is absent gives None or an empty list; so does one that cannot be read, and `check` (check.rs) tells which.

use crate::identifier::{Identifier, IdentifierKind};
use crate::time::Time;
use crate::xml::Element;
use serde::{Deserialize, Serialize};

/// Makes one typed element: its XML name, its identifier attribute with its kind, its name attribute (section 5 has one for
/// each but a track of the file and a block), and the order of its elements in the tables.
macro_rules! typed_element {
    ($(#[$note:meta])* $type:ident, $xml_name:literal, $identifier:literal, $kind:ident, $order:expr) => {
        $(#[$note])*
        #[derive(Clone, Debug, PartialEq)]
        pub struct $type {
            element: Element,
        }

        impl $type {
            pub const XML_NAME: &'static str = $xml_name;
            pub const IDENTIFIER_ATTRIBUTE: &'static str = $identifier;
            const ORDER: &'static [&'static str] = $order;

            fn with_identifier(identifier: &Identifier) -> $type {
                $type { element: Element::new($xml_name).with_attribute($identifier, &identifier.to_string()) }
            }

            /// Takes an element that was read.
            pub(crate) fn from_element(element: Element) -> $type {
                $type { element }
            }

            pub fn identifier(&self) -> Option<Identifier> {
                Identifier::read_kind(self.element.attribute($identifier)?, IdentifierKind::$kind).ok()
            }

            /// Gives the whole element, with the parts that this type does not know.
            pub fn element(&self) -> &Element {
                &self.element
            }

            pub fn element_to_change(&mut self) -> &mut Element {
                &mut self.element
            }

            /// Adds an element that this type does not know, at its place in the table when it is in it.
            pub fn insert(&mut self, element: Element) {
                self.element.insert(element, Self::ORDER);
            }
        }
    };
}

/// Adds the name to a typed element.
macro_rules! with_name {
    ($type:ident, $attribute:literal) => {
        impl $type {
            pub fn name(&self) -> Option<&str> {
                self.element.attribute($attribute)
            }

            pub fn set_name(&mut self, name: &str) {
                self.element.set_attribute($attribute, name);
            }
        }
    };
}

/// Adds the references to other elements: how they are read, and how one is added.
macro_rules! with_references {
    ($type:ident, $($read:ident, $add:ident, $xml_name:literal, $kind:ident;)+) => {
        impl $type {
            $(
                pub fn $read(&self) -> Vec<Identifier> {
                    self.element.named($xml_name).filter_map(|reference| Identifier::read_kind(&reference.text(), IdentifierKind::$kind).ok()).collect()
                }

                pub fn $add(&mut self, identifier: &Identifier) {
                    self.element.insert(Element::with_text($xml_name, &identifier.to_string()), Self::ORDER);
                }
            )+
        }
    };
}

/// Adds the type of audio (tables A1-6 and A1-21).
macro_rules! with_type {
    ($type:ident) => {
        impl $type {
            /// Gives the type of audio by its label, or by its name when it has no label.
            pub fn type_label(&self) -> Option<u16> {
                match self.element.attribute("typeLabel") {
                    Some(label) => u16::from_str_radix(label, 16).ok(),
                    None => TYPE_NAMES.iter().find(|(_, name)| Some(*name) == self.element.attribute("typeDefinition")).map(|(label, _)| *label),
                }
            }

            fn set_type(&mut self, type_label: u16) {
                self.element.set_attribute("typeLabel", &format!("{type_label:04x}"));
                if let Some((_, name)) = TYPE_NAMES.iter().find(|(label, _)| *label == type_label) {
                    self.element.set_attribute("typeDefinition", name);
                }
            }
        }
    };
}

/// Table A1-7.
const TYPE_NAMES: [(u16, &str); 5] = [(1, "DirectSpeakers"), (2, "Matrix"), (3, "Objects"), (4, "HOA"), (5, "Binaural")];

// ── The content ─────────────────────────────────────────────────────────────────────────────────────────────────────

typed_element!(
    /// A whole programme (section 5.8): the contents that are heard together.
    Programme, "audioProgramme", "audioProgrammeID", Programme,
    &["audioProgrammeLabel", "audioContentIDRef", "loudnessMetadata", "audioProgrammeReferenceScreen", "authoringInformation", "alternativeValueSetIDRef"]
);
with_name!(Programme, "audioProgrammeName");
with_references!(Programme, content_references, add_content_reference, "audioContentIDRef", Content;);

impl Programme {
    pub fn new(identifier: &Identifier, name: &str) -> Programme {
        let mut programme = Programme::with_identifier(identifier);
        programme.set_name(name);
        programme
    }

    pub fn language(&self) -> Option<&str> {
        self.element.attribute("audioProgrammeLanguage")
    }

    pub fn set_language(&mut self, language: &str) {
        self.element.set_attribute("audioProgrammeLanguage", language);
    }

    pub fn start(&self) -> Option<Time> {
        time_of(&self.element, "start")
    }

    pub fn end(&self) -> Option<Time> {
        time_of(&self.element, "end")
    }
}

typed_element!(
    /// One component of a programme, such as its music (section 5.7): its language, and whether it is dialogue.
    Content, "audioContent", "audioContentID", Content,
    &["audioContentLabel", "audioObjectIDRef", "loudnessMetadata", "dialogue", "alternativeValueSetIDRef"]
);
with_name!(Content, "audioContentName");
with_references!(Content, object_references, add_object_reference, "audioObjectIDRef", Object;);

impl Content {
    pub fn new(identifier: &Identifier, name: &str) -> Content {
        let mut content = Content::with_identifier(identifier);
        content.set_name(name);
        content
    }

    pub fn language(&self) -> Option<&str> {
        self.element.attribute("audioContentLanguage")
    }

    pub fn set_language(&mut self, language: &str) {
        self.element.set_attribute("audioContentLanguage", language);
    }

    /// Gives the dialogue flag with its kind. None: nobody declared it, or the kind is not in table A1-36.
    pub fn dialogue(&self) -> Option<ContentKind> {
        let dialogue = self.element.first("dialogue")?;
        let flag = dialogue.text().parse().ok()?;
        let kind = match dialogue.attribute(kind_attribute(flag)?) {
            Some(kind) => kind.trim().parse().ok()?,
            None => 0,
        };
        ContentKind::from_numbers(flag, kind)
    }

    pub fn set_dialogue(&mut self, content_kind: ContentKind) {
        let (flag, kind) = content_kind.numbers();
        let element = Element::with_text("dialogue", &flag.to_string());
        self.element.replace(element.with_attribute(kind_attribute(flag).unwrap_or_default(), &kind.to_string()), Self::ORDER);
    }
}

/// Whether a content is dialogue, and which kind it is: the dialogue flag of table A1-35 with the lists of table A1-36.
/// `NotDialogue`, `Dialogue` and `Mixed` are the flag alone, with the kind "undefined".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentKind {
    NotDialogue,
    Music,
    Effects,
    MusicAndEffects,
    Dialogue,
    StorylineDialogue,
    Voiceover,
    SpokenSubtitle,
    AudioDescription,
    Commentary,
    Emergency,
    Mixed,
    CompleteMain,
    MixedPart,
    HearingImpaired,
    CompleteMainWithAudioDescription,
}

/// Each kind with its flag and its number.
const CONTENT_KINDS: [(ContentKind, u8, u8); 16] = [
    (ContentKind::NotDialogue, 0, 0),
    (ContentKind::Music, 0, 1),
    (ContentKind::Effects, 0, 2),
    (ContentKind::MusicAndEffects, 0, 3),
    (ContentKind::Dialogue, 1, 0),
    (ContentKind::StorylineDialogue, 1, 1),
    (ContentKind::Voiceover, 1, 2),
    (ContentKind::SpokenSubtitle, 1, 3),
    (ContentKind::AudioDescription, 1, 4),
    (ContentKind::Commentary, 1, 5),
    (ContentKind::Emergency, 1, 6),
    (ContentKind::Mixed, 2, 0),
    (ContentKind::CompleteMain, 2, 1),
    (ContentKind::MixedPart, 2, 2),
    (ContentKind::HearingImpaired, 2, 3),
    (ContentKind::CompleteMainWithAudioDescription, 2, 4),
];

impl ContentKind {
    /// Gives the kind of a dialogue flag and the number of its kind (tables A1-35 and A1-36). None: not in the tables.
    pub fn from_numbers(flag: u8, kind: u8) -> Option<ContentKind> {
        CONTENT_KINDS.iter().find(|(_, known_flag, known_kind)| (*known_flag, *known_kind) == (flag, kind)).map(|(content_kind, ..)| *content_kind)
    }

    /// Gives the dialogue flag (0: none, 1: only dialogue, 2: both) and the number of the kind.
    pub fn numbers(self) -> (u8, u8) {
        CONTENT_KINDS.iter().find(|(content_kind, ..)| *content_kind == self).map_or((2, 0), |(_, flag, kind)| (*flag, *kind))
    }
}

/// Gives the attribute that holds the kind when the dialogue flag is `flag` (table A1-35).
fn kind_attribute(flag: u8) -> Option<&'static str> {
    ["nonDialogueContentKind", "dialogueContentKind", "mixedContentKind"].get(usize::from(flag)).copied()
}

typed_element!(
    /// An object (section 5.6): it ties a content to a format and to the tracks of the file. A bed is an object too.
    Object, "audioObject", "audioObjectID", Object,
    &["audioPackFormatIDRef", "audioObjectIDRef", "audioObjectLabel", "audioComplementaryObjectGroupLabel", "audioComplementaryObjectIDRef",
      "audioTrackUIDRef", "audioObjectInteraction", "gain", "headLocked", "positionOffset", "mute", "alternativeValueSet"]
);
with_name!(Object, "audioObjectName");
with_references!(Object,
    pack_references, add_pack_reference, "audioPackFormatIDRef", PackFormat;
    object_references, add_object_reference, "audioObjectIDRef", Object;
    track_references, add_track_reference, "audioTrackUIDRef", TrackUnique;
);

impl Object {
    pub fn new(identifier: &Identifier, name: &str) -> Object {
        let mut object = Object::with_identifier(identifier);
        object.set_name(name);
        object
    }

    pub fn start(&self) -> Option<Time> {
        time_of(&self.element, "start")
    }

    pub fn duration(&self) -> Option<Time> {
        time_of(&self.element, "duration")
    }

    /// Sets the part of the programme in which the object is there. Without it, it is there from the start to the end.
    pub fn set_times(&mut self, start: Time, duration: Time) {
        self.element.set_attribute("start", &start.to_string());
        self.element.set_attribute("duration", &duration.to_string());
    }

    /// Gives the dialogue flag of the object (0: none, 1: only dialogue, 2: both). None: nobody declared it.
    pub fn dialogue_flag(&self) -> Option<u8> {
        self.element.attribute("dialogue")?.parse().ok().filter(|flag| *flag <= 2)
    }

    pub fn set_dialogue_flag(&mut self, content_kind: ContentKind) {
        self.element.set_attribute("dialogue", &content_kind.numbers().0.to_string());
    }

    pub fn importance(&self) -> Option<u8> {
        self.element.attribute("importance")?.parse().ok().filter(|importance| *importance <= 10)
    }
}

// ── The format ──────────────────────────────────────────────────────────────────────────────────────────────────────

typed_element!(
    /// A pack (section 5.5): the channels that belong together, such as those of 5.1.
    PackFormat, "audioPackFormat", "audioPackFormatID", PackFormat,
    &["audioChannelFormatIDRef", "audioPackFormatIDRef", "absoluteDistance"]
);
with_name!(PackFormat, "audioPackFormatName");
with_type!(PackFormat);
with_references!(PackFormat,
    channel_references, add_channel_reference, "audioChannelFormatIDRef", ChannelFormat;
    pack_references, add_pack_reference, "audioPackFormatIDRef", PackFormat;
);

impl PackFormat {
    pub fn new(identifier: &Identifier, name: &str) -> PackFormat {
        let mut pack = PackFormat::with_identifier(identifier);
        pack.set_name(name);
        pack.set_type(identifier.type_label().unwrap_or_default());
        pack
    }
}

typed_element!(
    /// A channel (section 5.3): one sequence of samples, with one or more blocks that say where it is.
    ChannelFormat, "audioChannelFormat", "audioChannelFormatID", ChannelFormat,
    &["audioBlockFormat", "frequency"]
);
with_name!(ChannelFormat, "audioChannelFormatName");
with_type!(ChannelFormat);

impl ChannelFormat {
    pub fn new(identifier: &Identifier, name: &str) -> ChannelFormat {
        let mut channel = ChannelFormat::with_identifier(identifier);
        channel.set_name(name);
        channel.set_type(identifier.type_label().unwrap_or_default());
        channel
    }

    /// Gives the blocks. Each one is a copy: change a block through `element_to_change`.
    pub fn blocks(&self) -> Vec<BlockFormat> {
        self.element.named(BlockFormat::XML_NAME).cloned().map(BlockFormat::from_element).collect()
    }

    pub fn add_block(&mut self, block: BlockFormat) {
        self.element.insert(block.element, Self::ORDER);
    }
}

typed_element!(
    /// A block (section 5.4): a part of the time of a channel, and its place in that time.
    BlockFormat, "audioBlockFormat", "audioBlockFormatID", BlockFormat,
    &["speakerLabel", "cartesian", "position"]
);

/// A place of a sound (tables A1-17 and A1-18).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Position {
    /// Degrees to the left (azimuth) and up (elevation). `distance`: 0 … 1; absent, it is 1.
    Polar {
        azimuth: f64,
        elevation: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        distance: Option<f64>,
    },
    /// A place in a cube from -1 to 1: right, front and up. `up` absent: 0.
    Cartesian {
        right: f64,
        front: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        up: Option<f64>,
    },
}

impl Position {
    /// Gives the names of the axes in XML with their values.
    fn axes(&self) -> [(&'static str, Option<f64>); 3] {
        match *self {
            Position::Polar { azimuth, elevation, distance } => [("azimuth", Some(azimuth)), ("elevation", Some(elevation)), ("distance", distance)],
            Position::Cartesian { right, front, up } => [("X", Some(right)), ("Y", Some(front)), ("Z", up)],
        }
    }

    /// Tells why the position is outside the ranges of the tables.
    pub fn check(&self) -> Result<(), String> {
        let limits = |axis: &str| match axis {
            "azimuth" => -180.0..=180.0,
            "elevation" => -90.0..=90.0,
            "distance" => 0.0..=1.0,
            _ => -1.0..=1.0,
        };
        let wrong = self.axes().into_iter().find(|(axis, value)| value.is_some_and(|value| !limits(axis).contains(&value)));
        wrong.map_or(Ok(()), |(axis, _)| Err(format!("{axis} is {} … {}", limits(axis).start(), limits(axis).end())))
    }
}

impl BlockFormat {
    pub fn new(identifier: &Identifier, position: &Position) -> BlockFormat {
        let mut block = BlockFormat::with_identifier(identifier);
        if matches!(position, Position::Cartesian { .. }) {
            block.insert(Element::with_text("cartesian", "1"));
        }
        for (axis, value) in position.axes() {
            if let Some(value) = value {
                block.insert(Element::with_text("position", &format!("{value:?}")).with_attribute("coordinate", axis));
            }
        }
        block
    }

    /// Gives the start, from the start of the object.
    pub fn start(&self) -> Option<Time> {
        time_of(&self.element, "rtime")
    }

    pub fn duration(&self) -> Option<Time> {
        time_of(&self.element, "duration")
    }

    pub fn loudspeaker_labels(&self) -> Vec<String> {
        self.element.named("speakerLabel").map(Element::text).collect()
    }

    /// Gives the exact position. Its bounds and the lock to an edge of the screen stay in `element`.
    pub fn position(&self) -> Option<Position> {
        let axis = |name: &str| {
            let exact = self.element.named("position").find(|position| position.attribute("coordinate") == Some(name) && position.attribute("bound").is_none())?;
            exact.text().parse::<f64>().ok()
        };
        if self.element.first("cartesian").is_some_and(|flag| flag.text() == "1") {
            Some(Position::Cartesian { right: axis("X")?, front: axis("Y")?, up: axis("Z") })
        } else {
            Some(Position::Polar { azimuth: axis("azimuth")?, elevation: axis("elevation")?, distance: axis("distance") })
        }
    }
}

typed_element!(
    /// A stream (section 5.2): the tracks that are decoded together. PCM (Pulse-Code Modulation) audio does not need one.
    StreamFormat, "audioStreamFormat", "audioStreamFormatID", StreamFormat,
    &["audioChannelFormatIDRef", "audioPackFormatIDRef", "audioTrackFormatIDRef"]
);
with_name!(StreamFormat, "audioStreamFormatName");
with_references!(StreamFormat,
    channel_references, add_channel_reference, "audioChannelFormatIDRef", ChannelFormat;
    pack_references, add_pack_reference, "audioPackFormatIDRef", PackFormat;
    track_references, add_track_reference, "audioTrackFormatIDRef", TrackFormat;
);

typed_element!(
    /// The format of a track (section 5.1). PCM audio does not need one.
    TrackFormat, "audioTrackFormat", "audioTrackFormatID", TrackFormat,
    &["audioStreamFormatIDRef"]
);
with_name!(TrackFormat, "audioTrackFormatName");
with_references!(TrackFormat, stream_references, add_stream_reference, "audioStreamFormatIDRef", StreamFormat;);

impl StreamFormat {
    /// Gives a stream of PCM audio, as section 5.2.3 writes it.
    pub fn new_linear(identifier: &Identifier, name: &str) -> StreamFormat {
        let mut stream = StreamFormat::with_identifier(identifier);
        stream.set_name(name);
        set_linear(&mut stream.element);
        stream
    }
}

impl TrackFormat {
    /// Gives a track of PCM audio, as section 5.1.3 writes it.
    pub fn new_linear(identifier: &Identifier, name: &str) -> TrackFormat {
        let mut track = TrackFormat::with_identifier(identifier);
        track.set_name(name);
        set_linear(&mut track.element);
        track
    }
}

fn set_linear(element: &mut Element) {
    element.set_attribute("formatLabel", "0001");
    element.set_attribute("formatDefinition", "PCM");
}

typed_element!(
    /// A track of the file (section 5.9), as an object uses it. One track can have more than one, at different times.
    TrackUnique, "audioTrackUID", "UID", TrackUnique,
    &["audioMXFLookUp", "audioTrackFormatIDRef", "audioChannelFormatIDRef", "audioPackFormatIDRef"]
);
with_references!(TrackUnique,
    track_references, add_track_reference, "audioTrackFormatIDRef", TrackFormat;
    channel_references, add_channel_reference, "audioChannelFormatIDRef", ChannelFormat;
    pack_references, add_pack_reference, "audioPackFormatIDRef", PackFormat;
);

impl TrackUnique {
    pub fn new(identifier: &Identifier, sample_rate: u32, bit_depth: u16) -> TrackUnique {
        let mut track = TrackUnique::with_identifier(identifier);
        track.element.set_attribute("sampleRate", &sample_rate.to_string());
        track.element.set_attribute("bitDepth", &bit_depth.to_string());
        track
    }

    pub fn sample_rate(&self) -> Option<u32> {
        self.element.attribute("sampleRate")?.parse().ok()
    }

    pub fn bit_depth(&self) -> Option<u16> {
        self.element.attribute("bitDepth")?.parse().ok()
    }
}

fn time_of(element: &Element, attribute: &str) -> Option<Time> {
    Time::read(element.attribute(attribute)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_content_is_written_and_read() {
        let mut content = Content::new(&Identifier::numbered(IdentifierKind::Content, 0x1001), "Speech");
        assert_eq!(content.dialogue(), None, "nobody declared it");
        for (content_kind, flag, _) in CONTENT_KINDS {
            content.set_dialogue(content_kind);
            assert_eq!(content.dialogue(), Some(content_kind));
            assert_eq!(content.element().named("dialogue").count(), 1);
            assert_eq!(content.element().first("dialogue").unwrap().text(), flag.to_string());
        }
    }

    #[test]
    fn a_position_is_written_and_read() {
        let identifier = Identifier::block(3, 0x1001, 1);
        for position in [Position::Polar { azimuth: -22.5, elevation: 5.0, distance: None }, Position::Polar { azimuth: 0.0, elevation: 0.0, distance: Some(0.9) }, Position::Cartesian { right: -0.2, front: 1.0, up: None }] {
            assert_eq!(BlockFormat::new(&identifier, &position).position(), Some(position));
            assert!(position.check().is_ok());
        }
        assert!(Position::Polar { azimuth: 181.0, elevation: 0.0, distance: None }.check().is_err());
        assert!(Position::Cartesian { right: f64::NAN, front: 0.0, up: None }.check().is_err());
    }
}
