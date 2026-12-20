// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The window titles: the walk from a stream's process id up to an X11 (X Window System) window (`xprop`, `_NET_WM_PID`, the file /proc/<process id>/stat).
//!
//! Why a separate file: the search for the window title is one job. `apps` in lib.rs uses `windows`, `ancestors` and
//! `pick_title` to name each app by its window.

use crate::run;

/// The words that mark a media window title. Why: `pick_title` prefers such a title.
const MEDIA_HINTS: &[&str] = &[
    "youtube", "spotify", "music", "netflix", "twitch", "soundcloud",
    "bandcamp", "vimeo", "podcast", "radio", "vlc", "player",
];
/// Finds each hexadecimal window ID, as the Python `re.findall(r"0x[0-9a-f]+", text)`. Why: `windows` reads the root window list.
pub(crate) fn find_hexadecimal_ids(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut identifiers = Vec::new();
    let mut index = 0;
    while index + 1 < bytes.len() {
        if bytes[index] == b'0' && bytes[index + 1] == b'x' {
            let mut end = index + 2;
            while end < bytes.len() && matches!(bytes[end], b'0'..=b'9' | b'a'..=b'f') {
                end += 1;
            }
            if end > index + 2 {
                identifiers.push(text[index..end].to_string());
                index = end;
                continue;
            }
        }
        index += 1;
    }
    identifiers
}

/// Reads the process id, as the Python `re.search(r"= (\d+)", text)`. Why: `windows` reads `_NET_WM_PID` of each window.
pub(crate) fn parse_window_process_id(text: &str) -> Option<i64> {
    let mut search_from = 0;
    while let Some(found) = text[search_from..].find("= ") {
        let start = search_from + found + 2;
        let digits: String = text[start..].chars().take_while(|character| character.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return digits.parse().ok();
        }
        search_from = search_from + found + 1;
    }
    None
}

/// Reads the window title, as the Python `re.search(r'= "(.*)"', text)`: the first `= "` with a later quote on the same line,
/// greedy. Why: `windows` reads `_NET_WM_NAME` of each window.
pub(crate) fn parse_wm_name(text: &str) -> Option<String> {
    let mut search_from = 0;
    while let Some(found) = text[search_from..].find("= \"") {
        let start = search_from + found + 3;
        let rest = &text[start..];
        let line = &rest[..rest.find('\n').unwrap_or(rest.len())];
        if let Some(quote) = line.rfind('"') {
            return Some(line[..quote].to_string());
        }
        search_from = search_from + found + 1;
    }
    None
}

/// Gives (process id, title) for each top-level X11 window. Gives [] when there is no X11 display.
/// Why: the picker names an app by its window title.
pub(crate) fn windows() -> Vec<(i64, String)> {
    if std::env::var("DISPLAY").map(|display| display.is_empty()).unwrap_or(true) {
        return Vec::new();
    }
    let root = run(&["xprop", "-root", "_NET_CLIENT_LIST"], 2.0);
    let mut window_titles = Vec::new();
    for window_id in find_hexadecimal_ids(&root) {
        let process_id = parse_window_process_id(&run(&["xprop", "-id", &window_id, "_NET_WM_PID"], 0.5));
        let name = parse_wm_name(&run(&["xprop", "-id", &window_id, "_NET_WM_NAME"], 0.5));
        if let (Some(process_id_found), Some(name)) = (process_id, name) {
            window_titles.push((process_id_found, name));
        }
    }
    window_titles
}

/// Reads the parent process id from the text of /proc/<process id>/stat. Why: `ancestors` walks up the process tree.
pub(crate) fn parent_process_id_of_status(status_text: &str) -> Option<i64> {
    let (_, after) = status_text.rsplit_once(')')?;
    after.split_whitespace().nth(1)?.parse().ok()
}

/// Gives the process id and its parents, at most 12 levels. Why: an audio stream often comes from a child of the window's
/// process.
pub(crate) fn ancestors(mut process_id: i64) -> Vec<i64> {
    let mut chain = Vec::new();
    for _ in 0..12 {
        if process_id <= 1 {
            break;
        }
        chain.push(process_id);
        match std::fs::read_to_string(format!("/proc/{}/stat", process_id)).ok().as_deref().and_then(parent_process_id_of_status) {
            Some(parent) => process_id = parent,
            None => break,
        }
    }
    chain
}

/// Gives the first window title of the nearest ancestor. A title with a media hint wins. Gives "" when none is found.
/// Why: a browser has many windows; the media window is the one that plays.
pub(crate) fn pick_title(chain: &[i64], window_titles: &[(i64, String)]) -> String {
    for &ancestor in chain {
        let titles: Vec<&String> = window_titles.iter().filter(|(process_id, _)| *process_id == ancestor).map(|(_, title)| title).collect();
        if !titles.is_empty() {
            let media = titles.iter().find(|title| {
                let lowercase = title.to_lowercase();
                MEDIA_HINTS.iter().any(|hint| lowercase.contains(hint))
            });
            return media.unwrap_or(&titles[0]).to_string();
        }
    }
    String::new()
}
