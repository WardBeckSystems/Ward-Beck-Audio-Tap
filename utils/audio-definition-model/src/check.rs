// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The check of a model with its `chna` (channel allocation) chunk: what makes it wrong, and what is only strange.
//!
//! The rules are those of ITU-R BS.2076-3 (sections 5 and 6) and ITU-R BS.2088-2 (section 8). This is not a check of a profile such as
//! EBU (European Broadcasting Union) Tech 3393. A file with findings can still be read; only a new file must have no error.

use crate::channel_allocation::{ChannelAllocation, TrackEntry};
use crate::common_definitions;
use crate::document::AudioFormatExtended;
use crate::elements::{Object, PackFormat, TrackUnique};
use crate::identifier::{Identifier, IdentifierKind};
use crate::time::Time;
use crate::xml::{is_permitted, Element, Node};
use std::collections::{HashMap, HashSet};
use std::fmt;

/// How bad a finding is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// The model breaks a rule: a reader can refuse it or play it wrongly.
    Error,
    Warning,
}

/// One thing that is wrong or strange.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub severity: Severity,
    pub message: String,
}

impl fmt::Display for Finding {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(formatter, "{}", self.message)
    }
}

/// The attribute that holds the identifier of each element, and the kind of that identifier.
fn identifier_attribute(element: &Element) -> Option<(&'static str, IdentifierKind)> {
    Some(match element.local_name() {
        "audioProgramme" => ("audioProgrammeID", IdentifierKind::Programme),
        "audioContent" => ("audioContentID", IdentifierKind::Content),
        "audioObject" => ("audioObjectID", IdentifierKind::Object),
        "alternativeValueSet" => ("alternativeValueSetID", IdentifierKind::AlternativeValueSet),
        "audioPackFormat" => ("audioPackFormatID", IdentifierKind::PackFormat),
        "audioChannelFormat" => ("audioChannelFormatID", IdentifierKind::ChannelFormat),
        "audioBlockFormat" => ("audioBlockFormatID", IdentifierKind::BlockFormat),
        "audioStreamFormat" => ("audioStreamFormatID", IdentifierKind::StreamFormat),
        "audioTrackFormat" => ("audioTrackFormatID", IdentifierKind::TrackFormat),
        "audioTrackUID" => ("UID", IdentifierKind::TrackUnique),
        _ => return None,
    })
}

/// The attributes that hold a time (section 5.13).
const TIME_ATTRIBUTES: [&str; 4] = ["start", "end", "duration", "rtime"];

struct Checker<'model> {
    model: &'model AudioFormatExtended,
    findings: Vec<Finding>,
    known: HashSet<Identifier>,
    tracks: HashMap<Identifier, &'model TrackUnique>,
    packs: HashMap<Identifier, &'model PackFormat>,
}

impl Checker<'_> {
    fn error(&mut self, message: String) {
        self.findings.push(Finding { severity: Severity::Error, message });
    }

    fn warning(&mut self, message: String) {
        self.findings.push(Finding { severity: Severity::Warning, message });
    }

    /// Checks the identifier, the name and the times of `element` and of the elements in it, and remembers the identifiers.
    fn element(&mut self, element: &Element) {
        if let Some((attribute, kind)) = identifier_attribute(element) {
            self.own_identifier(element, attribute, kind);
            for time in TIME_ATTRIBUTES.iter().filter_map(|time| element.attribute(time)) {
                if let Err(error) = Time::read(time) {
                    self.error(format!("{}: {error}", element.local_name()));
                }
            }
        }
        self.characters(element);
        for child in element.elements() {
            self.element(child);
        }
    }

    fn own_identifier(&mut self, element: &Element, attribute: &str, kind: IdentifierKind) {
        let name = element.local_name();
        let Some(text) = element.attribute(attribute) else { return self.error(format!("{name} has no {attribute}")) };
        match Identifier::read_kind(text, kind) {
            Err(error) => self.error(format!("{name}: {error}")),
            Ok(identifier) if identifier.is_zero() => self.error(format!("{name}: {identifier} is reserved and names nothing")),
            Ok(identifier) => {
                if !self.known.insert(identifier.clone()) {
                    self.error(format!("{identifier} is there more than one time"));
                }
            }
        }
        let has_name = !matches!(kind, IdentifierKind::TrackUnique | IdentifierKind::BlockFormat | IdentifierKind::AlternativeValueSet);
        if has_name && element.attribute(&format!("{name}Name")).is_none() {
            self.error(format!("{text} has no name"));
        }
    }

    fn characters(&mut self, element: &Element) {
        let texts = element.children.iter().filter_map(|child| if let Node::Text(text) = child { Some(text) } else { None });
        if element.attributes.iter().map(|(_, value)| value).chain(texts).any(|text| !text.chars().all(is_permitted)) {
            self.error(format!("{} has a character that XML cannot hold", element.local_name()));
        }
    }

    /// Checks that each reference in `element` names something that is there, or a common definition.
    fn references(&mut self, element: &Element) {
        let owner = identifier_attribute(element).and_then(|(attribute, _)| element.attribute(attribute)).unwrap_or(element.local_name()).to_string();
        for reference in element.elements().filter(|child| child.local_name().ends_with("IDRef")) {
            match Identifier::read(&reference.text()) {
                Err(error) => self.error(format!("{owner}: {}: {error}", reference.local_name())),
                Ok(identifier) => {
                    let is_silence = identifier.kind() == IdentifierKind::TrackUnique && identifier.is_zero();
                    if !is_silence && !identifier.is_common_definition() && !self.known.contains(&identifier) {
                        self.error(format!("{owner} names {identifier}, which is not there"));
                    }
                }
            }
        }
    }

    /// Checks the dialogue flag of each content.
    fn dialogue(&mut self) {
        for content in self.model.contents() {
            if content.dialogue().is_none() && content.element().first("dialogue").is_some() {
                self.error(format!("{}: its dialogue flag or its kind is not in ITU-R BS.2076 tables A1-35 and A1-36", content.name().unwrap_or_default()));
            }
        }
    }

    /// Checks that no object is inside itself (section 5.6.7). It takes away each object that holds no other one; what
    /// stays is a circle, or holds one.
    fn circles(&mut self) {
        let inside: HashMap<Identifier, Vec<Identifier>> = self.model.objects().filter_map(|object| Some((object.identifier()?, object.object_references()))).collect();
        let mut left_inside: HashMap<&Identifier, usize> = inside.iter().map(|(object, others)| (object, others.iter().filter(|other| inside.contains_key(other)).count())).collect();
        let mut holders: HashMap<&Identifier, Vec<&Identifier>> = HashMap::new();
        for (object, others) in &inside {
            others.iter().for_each(|other| holders.entry(other).or_default().push(object));
        }
        let mut free: Vec<&Identifier> = left_inside.iter().filter(|(_, count)| **count == 0).map(|(object, _)| *object).collect();
        let mut taken_away = 0;
        while let Some(object) = free.pop() {
            taken_away += 1;
            for holder in holders.get(object).into_iter().flatten() {
                let count = left_inside.get_mut(holder).expect("every holder is an object");
                *count -= 1;
                if *count == 0 {
                    free.push(holder);
                }
            }
        }
        if taken_away < inside.len() {
            self.error("objects are inside each other in a circle".into());
        }
    }

    /// Checks that an object with one common pack has a track for each of its channels.
    fn track_count(&mut self, object: &Object) {
        let (packs, tracks) = (object.pack_references(), object.track_references().len());
        let [pack] = packs.as_slice() else { return };
        let common = common_definitions::pack(pack).map(|pack| pack.channels.len());
        let own = || self.packs.get(pack).filter(|pack| pack.pack_references().is_empty()).map(|pack| pack.channel_references().len());
        if let Some(channels) = common.or_else(own).filter(|channels| *channels != tracks) {
            self.warning(format!("{} has {tracks} tracks, and its pack {pack} has {channels} channels", object.name().unwrap_or_default()));
        }
    }

    /// Checks one track of the `chna` chunk against the model.
    fn entry(&mut self, entry: &TrackEntry, channel_count: u16) {
        let name = &entry.identifier;
        if entry.track > channel_count {
            self.error(format!("{name} is track {}, and the file has {channel_count}", entry.track));
        }
        for format in std::iter::once(&entry.format).chain(&entry.pack) {
            if !format.is_zero() && !format.is_common_definition() && !self.known.contains(format) {
                self.error(format!("{name} names {format}, which is not there"));
            }
        }
        if let Some(track) = self.tracks.get(name) {
            if let Some(message) = difference(track, entry) {
                self.error(message);
            }
        }
    }

    fn allocation(&mut self, allocation: &ChannelAllocation, channel_count: u16) {
        let mut in_chunk = HashSet::new();
        for entry in &allocation.entries {
            if !in_chunk.insert(&entry.identifier) || entry.identifier.is_zero() {
                self.error(format!("{} is in chna more than one time, or is the one of silence", entry.identifier));
            }
            self.entry(entry, channel_count);
        }
        let used = self.model.objects().flat_map(Object::track_references).filter(|track| !track.is_zero());
        let missing: Vec<Identifier> = used.filter(|track| !in_chunk.contains(track)).collect();
        for track in missing {
            self.error(format!("an object uses {track}, which is not in chna"));
        }
    }
}

/// Tells how the format or the pack of a track in the model differs from the one in `chna`.
fn difference(track: &TrackUnique, entry: &TrackEntry) -> Option<String> {
    let formats: Vec<Identifier> = track.track_references().into_iter().chain(track.channel_references()).collect();
    let packs = track.pack_references();
    let differs = |references: &[Identifier], other: &Identifier| !references.is_empty() && !references.contains(other);
    let is_different = differs(&formats, &entry.format) || entry.pack.as_ref().is_some_and(|pack| differs(&packs, pack));
    is_different.then(|| format!("{} has another format or pack in chna than in the model", entry.identifier))
}

/// Checks `model`, and `allocation` against it when the file has that chunk. `channel_count` is the number of channels of
/// the audio.
pub fn check(model: &AudioFormatExtended, allocation: Option<(&ChannelAllocation, u16)>) -> Vec<Finding> {
    let tracks = model.tracks().filter_map(|track| Some((track.identifier()?, track))).collect();
    let packs = model.pack_formats().filter_map(|pack| Some((pack.identifier()?, pack))).collect();
    let mut checker = Checker { model, findings: Vec::new(), known: HashSet::new(), tracks, packs };
    let elements = model.typed_elements();
    elements.iter().for_each(|element| checker.element(element));
    // The chunk can hold a track that the model does not describe.
    checker.known.extend(allocation.iter().flat_map(|(allocation, _)| &allocation.entries).map(|entry| entry.identifier.clone()));
    elements.iter().for_each(|element| checker.references(element));
    checker.dialogue();
    checker.circles();
    model.objects().for_each(|object| checker.track_count(object));
    match allocation {
        Some((allocation, channel_count)) => checker.allocation(allocation, channel_count),
        None => checker.warning("there is no chna chunk, so no track of the file is known".into()),
    }
    checker.findings
}

/// Gives the first error of `check`, for a file that must have none.
pub fn check_strictly(model: &AudioFormatExtended, allocation: &ChannelAllocation, channel_count: u16) -> Result<(), String> {
    check(model, Some((allocation, channel_count))).into_iter().find(|finding| finding.severity == Severity::Error).map_or(Ok(()), |finding| Err(finding.message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Document;

    fn errors(content: &str, allocation: Option<&ChannelAllocation>) -> Vec<String> {
        let document = Document::read(format!("<audioFormatExtended>{content}</audioFormatExtended>").as_bytes()).unwrap();
        let findings = check(document.model().unwrap(), allocation.map(|allocation| (allocation, 2)));
        findings.into_iter().filter(|finding| finding.severity == Severity::Error).map(|finding| finding.message).collect()
    }

    #[test]
    fn each_broken_rule_is_told() {
        for (content, reason) in [
            ("<audioObject audioObjectName=\"A\"/>", "no audioObjectID"),
            ("<audioObject audioObjectID=\"AO_1001\"/>", "no name"),
            ("<audioObject audioObjectID=\"AO_1\" audioObjectName=\"A\"/>", "not an identifier"),
            ("<audioObject audioObjectID=\"AO_0000\" audioObjectName=\"A\"/>", "reserved"),
            ("<audioObject audioObjectID=\"AO_100a\" audioObjectName=\"A\"/><audioObject audioObjectID=\"AO_100A\" audioObjectName=\"B\"/>", "more than one time"),
            ("<audioObject audioObjectID=\"AO_1001\" audioObjectName=\"A\" start=\"soon\"/>", "not a time"),
            ("<audioObject audioObjectID=\"AO_1001\" audioObjectName=\"A\"><audioPackFormatIDRef>AP_00031001</audioPackFormatIDRef></audioObject>", "AP_00031001, which is not there"),
            ("<audioObject audioObjectID=\"AO_1001\" audioObjectName=\"A\"><audioObjectIDRef>AO_1002</audioObjectIDRef></audioObject><audioObject audioObjectID=\"AO_1002\" audioObjectName=\"B\"><audioObjectIDRef>AO_1001</audioObjectIDRef></audioObject>", "circle"),
            ("<audioContent audioContentID=\"ACO_1001\" audioContentName=\"A\"><dialogue>3</dialogue></audioContent>", "dialogue"),
            ("<audioContent audioContentID=\"ACO_1001\" audioContentName=\"&#1;\"/>", "character"),
        ] {
            let found = errors(content, None);
            assert!(found.iter().any(|message| message.contains(reason)), "{content}: {found:?}");
        }
        assert_eq!(errors("<audioObject audioObjectID=\"AO_1001\" audioObjectName=\"A\"><audioPackFormatIDRef>AP_00010002</audioPackFormatIDRef><audioTrackUIDRef>ATU_00000000</audioTrackUIDRef></audioObject>", None), Vec::<String>::new());
    }

    #[test]
    fn the_chunk_and_the_model_must_agree() {
        let entry = |track: u16, format: &str| ChannelAllocation { entries: vec![TrackEntry { track, identifier: Identifier::track_unique(1), format: Identifier::read(format).unwrap(), pack: None }], unused_entries: 0 };
        let track = "<audioTrackUID UID=\"ATU_00000001\"><audioChannelFormatIDRef>AC_00010001</audioChannelFormatIDRef></audioTrackUID>";
        assert_eq!(errors(track, Some(&entry(2, "AC_00010001"))), Vec::<String>::new());
        assert!(errors(track, Some(&entry(3, "AC_00010001")))[0].contains("the file has 2"));
        assert!(errors(track, Some(&entry(1, "AC_00010002")))[0].contains("another format"));
        assert!(errors(track, Some(&entry(1, "AC_00031001")))[0].contains("not there"));
        let object = "<audioObject audioObjectID=\"AO_1001\" audioObjectName=\"A\"><audioTrackUIDRef>ATU_00000002</audioTrackUIDRef></audioObject><audioTrackUID UID=\"ATU_00000002\"/>";
        assert!(errors(object, Some(&entry(1, "AC_00010001")))[0].contains("not in chna"));
        let twice = ChannelAllocation { entries: vec![entry(1, "AC_00010001").entries.remove(0), entry(2, "AC_00010002").entries.remove(0)], unused_entries: 0 };
        assert!(errors("", Some(&twice)).iter().any(|message| message.contains("more than one time")));
    }
}
