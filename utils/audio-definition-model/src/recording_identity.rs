// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The identity of a recording in its iXML chunk, and the link of a new file to the one it was made from
//! (WardBeckSystems/WBSps.ca-Site-building-tools#138 and #139).
//!
//! The elements are the ones that SPROCKETS (M411) writes and reads: `FILE_UID`, a UUID (Universally Unique Identifier) of the file;
//! `HISTORY` with `PARENT_UID` and `PARENT_FILENAME`, the source; and in the vendor object `WARD_BECK` the `RECIPE` (what was done to
//! the source) and `AUDIO_SHA256`, the checksum of the audio alone. All but the last two are of the iXML specification.

use crate::xml::{read_document, write_document, Element, Node};

const ROOT: &str = "BWFXML";
const IDENTIFIER: &str = "FILE_UID";
const HISTORY: &str = "HISTORY";
const VENDOR: &str = "WARD_BECK";
const CHECKSUM: &str = "AUDIO_SHA256";
/// The number of characters of a checksum in hexadecimal digits.
const CHECKSUM_LENGTH: usize = 64;
/// The order of the elements that are added.
const ORDER: [&str; 3] = [IDENTIFIER, HISTORY, VENDOR];

/// What the source says of its audio.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum StoredChecksum {
    /// The file closed with this checksum.
    Value(String),
    /// The place of the checksum is there and empty: the recording was not finished.
    Unfinished,
    /// The file has no such place: another machine made it, or an older SPROCKETS.
    Absent,
}

/// The iXML chunk of a recording.
pub(crate) struct RecordingIdentity {
    nodes: Vec<Node>,
}

/// The link of a new file to its source.
pub(crate) struct Link<'text> {
    pub identifier: String,
    pub source_file_name: &'text str,
    pub recipe: &'text str,
    pub checksum: &'text str,
}

impl RecordingIdentity {
    /// Reads the content of the chunk. None: the file has none, and the new file gets one.
    pub fn read(bytes: Option<&[u8]>) -> Result<RecordingIdentity, String> {
        let nodes = match bytes {
            Some(bytes) => read_document(bytes).map_err(|error| format!("iXML: {error}"))?,
            None => vec![Node::Element(Element { children: vec![Node::Element(Element::with_text("IXML_VERSION", "1.61"))], ..Element::new(ROOT) })],
        };
        let identity = RecordingIdentity { nodes };
        if identity.root().is_none() { Err(format!("iXML: no element {ROOT}")) } else { Ok(identity) }
    }

    fn root(&self) -> Option<&Element> {
        self.nodes.iter().find_map(|node| match node {
            Node::Element(element) if element.name == ROOT => Some(element),
            _ => None,
        })
    }

    /// Gives the identifier of the file as it is written there. Other machines write other things than a UUID.
    pub fn identifier(&self) -> Option<String> {
        self.root()?.first(IDENTIFIER).map(Element::text).filter(|text| !text.is_empty())
    }

    pub fn stored_checksum(&self) -> StoredChecksum {
        match self.root().and_then(|root| root.first(VENDOR)).and_then(|vendor| vendor.first(CHECKSUM)).map(Element::text) {
            None => StoredChecksum::Absent,
            Some(text) if text.len() == CHECKSUM_LENGTH => StoredChecksum::Value(text.to_ascii_lowercase()),
            Some(_) => StoredChecksum::Unfinished,
        }
    }

    /// Gives the chunk of the new file: that of the source, with an identity of its own and the link to the source.
    /// Every other element stays: the track names, the timecode, and what other machines wrote.
    pub fn linked(&self, link: &Link) -> Vec<u8> {
        let source_identifier = self.identifier();
        let mut nodes = self.nodes.clone();
        let root = nodes.iter_mut().find_map(|node| match node {
            Node::Element(element) if element.name == ROOT => Some(element),
            _ => None,
        });
        if let Some(root) = root {
            root.replace(Element::with_text(IDENTIFIER, &link.identifier), &ORDER);
            let mut history = root.first(HISTORY).cloned().unwrap_or_else(|| Element::new(HISTORY));
            // The identifier of an earlier source would be a wrong link.
            history.remove("PARENT_UID");
            if let Some(source) = &source_identifier {
                history.replace(Element::with_text("PARENT_UID", source), &["PARENT_UID"]);
            }
            history.replace(Element::with_text("PARENT_FILENAME", link.source_file_name), &["PARENT_UID", "PARENT_FILENAME"]);
            root.replace(history, &ORDER);
            let mut vendor = root.first(VENDOR).cloned().unwrap_or_else(|| Element::new(VENDOR));
            vendor.replace(Element::with_text("RECIPE", link.recipe), &["RECIPE", CHECKSUM]);
            vendor.replace(Element::with_text(CHECKSUM, link.checksum), &["RECIPE", CHECKSUM]);
            root.replace(vendor, &ORDER);
        }
        write_document(&nodes).into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linked(source: Option<&str>) -> String {
        let identity = RecordingIdentity::read(source.map(str::as_bytes)).unwrap();
        String::from_utf8(identity.linked(&Link { identifier: "new".into(), source_file_name: "a & b.wav", recipe: "{}", checksum: "12" })).unwrap()
    }

    #[test]
    fn the_link_replaces_an_earlier_one_and_the_rest_stays() {
        let source = "<BWFXML><PROJECT>P</PROJECT><FILE_UID>one</FILE_UID><TRACK_LIST><TRACK><NAME>A &amp; B</NAME></TRACK></TRACK_LIST><HISTORY><ORIGINAL_FILENAME>first.wav</ORIGINAL_FILENAME><PARENT_UID>zero</PARENT_UID></HISTORY><WARD_BECK><RECIPE>old</RECIPE><AUDIO_SHA256>  </AUDIO_SHA256></WARD_BECK></BWFXML>\0\0";
        assert_eq!(RecordingIdentity::read(Some(source.as_bytes())).unwrap().stored_checksum(), StoredChecksum::Unfinished);
        let text = linked(Some(source));
        for part in ["<PROJECT>P</PROJECT><FILE_UID>new</FILE_UID><TRACK_LIST><TRACK><NAME>A &amp; B</NAME>", "<ORIGINAL_FILENAME>first.wav</ORIGINAL_FILENAME>", "<PARENT_UID>one</PARENT_UID>", "<PARENT_FILENAME>a &amp; b.wav</PARENT_FILENAME>", "<WARD_BECK><RECIPE>{}</RECIPE><AUDIO_SHA256>12</AUDIO_SHA256></WARD_BECK>"] {
            assert!(text.contains(part), "{part} in {text}");
        }
        assert!(!text.contains("zero") && !text.contains("old"));
    }

    #[test]
    fn a_file_without_an_identity_gets_one_and_no_invented_source() {
        let text = linked(None);
        assert!(text.contains("<FILE_UID>new</FILE_UID><HISTORY><PARENT_FILENAME>a &amp; b.wav</PARENT_FILENAME></HISTORY>"), "{text}");
        assert!(!text.contains("PARENT_UID"));
        assert!(RecordingIdentity::read(Some(b"<OTHER/>")).is_err());
    }
}
