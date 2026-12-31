// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The values of the iXML chunk.

use wbs_ingest::Headers;

/// The most characters of a text of the file in a fault.
const MOST_SHOWN: usize = 40;

/// Gives the text of the element `path` (`SPEED/TIMECODE_RATE`). None: the file does not have it.
pub(crate) fn field<'headers>(headers: &'headers Headers, path: &str) -> Option<&'headers str> {
    let fields = &headers.ixml.as_ref()?.fields;
    fields.iter().find(|field| field.name.strip_prefix("BWFXML/") == Some(path)).map(|field| field.text.as_str())
}

/// Gives the whole number of the element `path`. A text that is no number is a fault.
pub(crate) fn number(headers: &Headers, path: &str, faults: &mut Vec<String>) -> Option<u64> {
    let text = field(headers, path)?;
    let number = text.parse().ok();
    if number.is_none() {
        faults.push(format!("the iXML value {path} is not a whole number: {}", shown(text)));
    }
    number
}

/// Gives the start of a text of the file, for a fault.
pub(crate) fn shown(text: &str) -> String {
    text.chars().take(MOST_SHOWN).collect()
}
