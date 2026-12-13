// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The window titles: the walk from a stream's PID up to an X11 window (`xprop`, `_NET_WM_PID`, /proc/<pid>/stat).
//!
//! Why a separate file: the search for the window title is one job. `apps` in lib.rs uses `windows`, `ancestors` and
//! `pick_title` to name each app by its window.

use crate::run;

/// The words that mark a media window title. Why: `pick_title` prefers such a title.
const MEDIA_HINTS: &[&str] = &[
    "youtube", "spotify", "music", "netflix", "twitch", "soundcloud",
    "bandcamp", "vimeo", "podcast", "radio", "vlc", "player",
];
/// Finds each hexadecimal window ID, as `re.findall(r"0x[0-9a-f]+", s)`. Why: `windows` reads the root window list.
pub(crate) fn find_hex_ids(s: &str) -> Vec<String> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < b.len() {
        if b[i] == b'0' && b[i + 1] == b'x' {
            let mut j = i + 2;
            while j < b.len() && matches!(b[j], b'0'..=b'9' | b'a'..=b'f') {
                j += 1;
            }
            if j > i + 2 {
                out.push(s[i..j].to_string());
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Reads the PID, as `re.search(r"= (\d+)", s)`. Why: `windows` reads `_NET_WM_PID` of each window.
pub(crate) fn parse_wm_pid(s: &str) -> Option<i64> {
    let mut pos = 0;
    while let Some(i) = s[pos..].find("= ") {
        let start = pos + i + 2;
        let d: String = s[start..].chars().take_while(|c| c.is_ascii_digit()).collect();
        if !d.is_empty() {
            return d.parse().ok();
        }
        pos = pos + i + 1;
    }
    None
}

/// Reads the window title, as `re.search(r'= "(.*)"', s)`: the first `= "` with a later quote on the same line,
/// greedy. Why: `windows` reads `_NET_WM_NAME` of each window.
pub(crate) fn parse_wm_name(s: &str) -> Option<String> {
    let mut pos = 0;
    while let Some(i) = s[pos..].find("= \"") {
        let start = pos + i + 3;
        let rest = &s[start..];
        let line = &rest[..rest.find('\n').unwrap_or(rest.len())];
        if let Some(q) = line.rfind('"') {
            return Some(line[..q].to_string());
        }
        pos = pos + i + 1;
    }
    None
}

/// Gives (pid, title) for each top-level X11 window. Gives [] when there is no X11 display.
/// Why: the picker names an app by its window title.
pub(crate) fn windows() -> Vec<(i64, String)> {
    if std::env::var("DISPLAY").map(|d| d.is_empty()).unwrap_or(true) {
        return Vec::new();
    }
    let root = run(&["xprop", "-root", "_NET_CLIENT_LIST"], 2.0);
    let mut wins = Vec::new();
    for wid in find_hex_ids(&root) {
        let pid = parse_wm_pid(&run(&["xprop", "-id", &wid, "_NET_WM_PID"], 0.5));
        let name = parse_wm_name(&run(&["xprop", "-id", &wid, "_NET_WM_NAME"], 0.5));
        if let (Some(p), Some(n)) = (pid, name) {
            wins.push((p, n));
        }
    }
    wins
}

/// Reads the parent PID from the text of /proc/<pid>/stat. Why: `ancestors` walks up the process tree.
pub(crate) fn stat_ppid(stat: &str) -> Option<i64> {
    let (_, after) = stat.rsplit_once(')')?;
    after.split_whitespace().nth(1)?.parse().ok()
}

/// Gives the PID and its parents, max. 12 levels. Why: an audio stream often comes from a child of the window's
/// process.
pub(crate) fn ancestors(mut pid: i64) -> Vec<i64> {
    let mut chain = Vec::new();
    for _ in 0..12 {
        if pid <= 1 {
            break;
        }
        chain.push(pid);
        match std::fs::read_to_string(format!("/proc/{}/stat", pid)).ok().as_deref().and_then(stat_ppid) {
            Some(p) => pid = p,
            None => break,
        }
    }
    chain
}

/// Gives the first window title of the nearest ancestor. A title with a media hint wins. Gives "" when none is found.
/// Why: a browser has many windows; the media window is the one that plays.
pub(crate) fn pick_title(chain: &[i64], wins: &[(i64, String)]) -> String {
    for &anc in chain {
        let titles: Vec<&String> = wins.iter().filter(|(p, _)| *p == anc).map(|(_, t)| t).collect();
        if !titles.is_empty() {
            let media = titles.iter().find(|t| {
                let l = t.to_lowercase();
                MEDIA_HINTS.iter().any(|h| l.contains(h))
            });
            return media.unwrap_or(&titles[0]).to_string();
        }
    }
    String::new()
}
