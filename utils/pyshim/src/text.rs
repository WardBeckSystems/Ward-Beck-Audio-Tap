// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Python str.strip() / str.splitlines() / str.isspace(), as the pipeline and listen reports used them.
//!
//! Why a separate file: the text helpers are one job. The pipeline and the listen reports use them.

/// Tells if `character` is a space for Python str.isspace(). Why: python_strip uses it.
pub fn python_is_space(character: char) -> bool {
    character.is_whitespace() || ('\x1c'..='\x1f').contains(&character)
}

/// Gives Python str.strip(). Why: the report lines are stripped as in Python.
pub fn python_strip(text: &str) -> &str {
    text.trim_matches(python_is_space)
}

/// Gives Python str.splitlines() (no keepends). Why: the command output splits into lines as in Python.
pub fn python_splitlines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut characters = text.char_indices().peekable();
    while let Some((position, character)) = characters.next() {
        let line_break = matches!(character, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}');
        if line_break {
            out.push(&text[start..position]);
            let mut next = position + character.len_utf8();
            if character == '\r' {
                if let Some(&(newline_position, '\n')) = characters.peek() {
                    characters.next();
                    next = newline_position + 1;
                }
            }
            start = next;
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}
