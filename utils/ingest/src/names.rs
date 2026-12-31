// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! File names that are safe on every disk.

/// The longest name in bytes. Why: a disk takes 255, and ` (1000)`, `.json` and the like come behind it.
const LONGEST_NAME: usize = 200;
/// The longest ending that is kept when a name is cut.
const LONGEST_ENDING: usize = 10;
/// The names that Windows keeps for its devices.
const DEVICE_NAMES: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];

/// Tells whether a character can hide what a name is, or has a meaning in a path.
fn is_unsafe(character: char) -> bool {
    // The last three groups are invisible, or change the direction in which the name is shown.
    character.is_control() || matches!(character, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

fn is_device(stem: &str) -> bool {
    let stem = stem.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let numbered = |start: &str| stem.strip_prefix(start).is_some_and(|number| number.len() == 1 && number.bytes().all(|digit| digit.is_ascii_digit()));
    DEVICE_NAMES.contains(&stem.as_str()) || numbered("COM") || numbered("LPT")
}

/// Splits a name into its stem and its ending with the dot (`take`, `.wav`).
pub(crate) fn split_ending(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(at) if at > 0 && name.len() - at <= LONGEST_ENDING => name.split_at(at),
        _ => (name, ""),
    }
}

/// Gives a name that stays in its folder: one part, no hidden file, nothing that a disk or a terminal takes for more than
/// a letter. Letters of every language stay. A name with nothing left is `unnamed`.
pub fn safe_name(name: &str) -> String {
    let clean: String = name.chars().map(|character| if is_unsafe(character) { '_' } else { character }).collect();
    let clean = clean.trim_start_matches(['.', ' ']).trim_end_matches(['.', ' ']);
    let (stem, ending) = split_ending(clean);
    let mut length = stem.len().min(LONGEST_NAME - ending.len());
    while !stem.is_char_boundary(length) {
        length -= 1;
    }
    let stem = &stem[..length];
    let stem = if stem.is_empty() { "unnamed" } else { stem };
    format!("{}{stem}{ending}", if is_device(stem) { "_" } else { "" })
}
