// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The iXML chunk: every element as text, and the fields that a recording is found by.
//!
//! Why a reader of its own: the chunk is hostile input. This one does not know document types or entities of the file's
//! own, so nothing in it can grow, and each count has a limit. It reads a broken text up to the break.

use crate::headers::NamedText;
use crate::text::limited;
use serde::{Deserialize, Serialize};

/// The most elements with a text, the most tracks, the most elements inside each other, and the longest name of one.
const MOST_FIELDS: usize = 5000;
const MOST_TRACKS: usize = 1024;
const MOST_DEPTH: usize = 32;
const LONGEST_NAME: usize = 100;

/// What the iXML chunk says.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ixml {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub take: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tape: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// `FILE_UID` as it stands. A recorder of another maker can have any text here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_identifier: Option<String>,
    /// The checksum with which SPROCKETS sealed the audio. Empty: it never closed the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timecode_rate: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<Track>,
    /// Each element that has a text, by its path: `BWFXML/SPEED/TIMECODE_RATE`.
    pub fields: Vec<NamedText>,
}

/// One track.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interleave: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
}

/// An element that has not ended yet.
struct Open<'text> {
    name: &'text str,
    text: String,
    has_children: bool,
}

/// Goes through the text.
struct Reader<'text> {
    rest: &'text str,
    open: Vec<Open<'text>>,
    ixml: Ixml,
}

/// Reads the chunk. The second value says what is wrong with it.
pub(crate) fn parse(bytes: &[u8]) -> (Ixml, Option<String>) {
    let text = String::from_utf8_lossy(bytes);
    let mut reader = Reader { rest: text.trim_start_matches('\u{feff}').trim_end_matches('\0'), open: Vec::new(), ixml: Ixml::default() };
    let mut trouble = reader.read().err();
    if trouble.is_none() && !reader.open.is_empty() {
        trouble = Some("it ends inside an element".into());
    }
    if trouble.is_none() && matches!(text, std::borrow::Cow::Owned(_)) {
        trouble = Some("it is not UTF-8 text".into());
    }
    (reader.ixml, trouble)
}

impl<'text> Reader<'text> {
    fn read(&mut self) -> Result<(), String> {
        while let Some(at) = self.rest.find('<') {
            let text = unescape(&self.rest[..at]);
            self.add_text(&text);
            self.rest = &self.rest[at..];
            self.tag()?;
        }
        Ok(())
    }

    /// Reads what starts with `<`.
    fn tag(&mut self) -> Result<(), String> {
        if self.rest.starts_with("<!--") {
            return self.skip("-->").map(|_| ());
        }
        if self.rest.starts_with("<![CDATA[") {
            let content = self.skip("]]>")?;
            self.add_text(&content["<![CDATA[".len()..]);
            return Ok(());
        }
        if self.rest.starts_with("<?") {
            return self.skip("?>").map(|_| ());
        }
        if self.rest.starts_with("<!") {
            return Err("it has a document type, which is not read".into());
        }
        let content = &self.skip(">")?[1..];
        match content.strip_prefix('/') {
            Some(name) => self.end(name.trim()),
            None => self.start(content),
        }
    }

    /// Goes past the next `end` and gives what stands before it.
    fn skip(&mut self, end: &str) -> Result<&'text str, String> {
        let (content, rest) = self.rest.split_once(end).ok_or("it ends inside a tag")?;
        self.rest = rest;
        Ok(content)
    }

    fn add_text(&mut self, text: &str) {
        if let Some(open) = self.open.last_mut() {
            open.text.push_str(text);
        }
    }

    fn start(&mut self, content: &'text str) -> Result<(), String> {
        let name = content.split(|character: char| character.is_whitespace() || character == '/').next().unwrap_or_default();
        if name.is_empty() || name.len() > LONGEST_NAME {
            return Err("an element has no usable name".into());
        }
        if let Some(parent) = self.open.last_mut() {
            parent.has_children = true;
        }
        if content.ends_with('/') {
            return Ok(());
        }
        if self.open.len() == MOST_DEPTH {
            return Err(format!("more than {MOST_DEPTH} elements stand inside each other"));
        }
        if name == "TRACK" && self.ixml.tracks.len() == MOST_TRACKS {
            return Err(format!("only the first {MOST_TRACKS} tracks are read"));
        }
        if name == "TRACK" {
            self.ixml.tracks.push(Track::default());
        }
        self.open.push(Open { name, text: String::new(), has_children: false });
        Ok(())
    }

    fn end(&mut self, name: &str) -> Result<(), String> {
        let ended = self.open.pop().filter(|open| open.name == name).ok_or("an element ends that did not start")?;
        let text = limited(&ended.text);
        if ended.has_children || (text.is_empty() && ended.name != crate::record::CHECKSUM_ELEMENT) {
            return Ok(());
        }
        if self.ixml.fields.len() == MOST_FIELDS {
            return Err(format!("only the first {MOST_FIELDS} elements are read"));
        }
        let path = self.open.iter().map(|open| open.name).chain([ended.name]).collect::<Vec<_>>().join("/");
        self.keep(&path, &text);
        if !text.is_empty() {
            self.ixml.fields.push(NamedText { name: path, text });
        }
        Ok(())
    }

    /// Puts a text in the field of its own. The first one counts.
    fn keep(&mut self, path: &str, text: &str) {
        let ixml = &mut self.ixml;
        let track = ixml.tracks.last_mut();
        let field = match (path.strip_prefix("BWFXML/").unwrap_or(path), track) {
            ("PROJECT", _) => &mut ixml.project,
            ("SCENE", _) => &mut ixml.scene,
            ("TAKE", _) => &mut ixml.take,
            ("TAPE", _) => &mut ixml.tape,
            ("NOTE", _) => &mut ixml.note,
            ("FILE_UID", _) => &mut ixml.file_identifier,
            ("WARD_BECK/AUDIO_SHA256", _) => &mut ixml.audio_sha256,
            ("SPEED/TIMECODE_RATE", _) => &mut ixml.timecode_rate,
            ("TRACK_LIST/TRACK/CHANNEL_INDEX", Some(track)) => &mut track.channel,
            ("TRACK_LIST/TRACK/INTERLEAVE_INDEX", Some(track)) => &mut track.interleave,
            ("TRACK_LIST/TRACK/NAME", Some(track)) => &mut track.name,
            ("TRACK_LIST/TRACK/FUNCTION", Some(track)) => &mut track.function,
            _ => return,
        };
        field.get_or_insert_with(|| text.to_string());
    }
}

/// Gives the text of XML (Extensible Markup Language) back. An entity that XML itself does not have stays as it is.
fn unescape(text: &str) -> String {
    let mut parts = text.split('&');
    let mut plain = parts.next().unwrap_or_default().to_string();
    for part in parts {
        match part.split_once(';').and_then(|(name, rest)| Some((entity(name)?, rest))) {
            Some((character, rest)) => {
                plain.push(character);
                plain.push_str(rest);
            }
            None => {
                plain.push('&');
                plain.push_str(part);
            }
        }
    }
    plain
}

fn entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let number = name.strip_prefix('#')?;
            let value = number.strip_prefix(['x', 'X']).map_or_else(|| number.parse().ok(), |digits| u32::from_str_radix(digits, 16).ok());
            char::from_u32(value?)
        }
    }
}
