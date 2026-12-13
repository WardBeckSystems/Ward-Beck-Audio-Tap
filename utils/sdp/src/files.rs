// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A live folder of `.sdp` files: one file a heard session, written when it is heard or changes, gone when the session
//! is deleted or times out (idea from jonasohland/sap-receiver; user, 2026-12-12: "the SDP writer for VLC is great").
//!
//! Why: VLC, ffplay and GStreamer open an `.sdp` file and play the stream. A folder that follows the network is a
//! list of every stream, ready to open.
//!
//! Names: `<session name>--<tag>.sdp`. The tag is the session's own key (SAP: origin and message id hash), so a
//! renamed session replaces its old file and two sessions of one name do not collide. Only files with the `--<tag>.sdp`
//! form are touched: anything else in the folder is left alone.

use std::path::{Path, PathBuf};

/// Gives the tag of a session key: letters, digits, '.' and '-' kept, anything else '-'.
///
/// Why: a key ("sap:10.0.0.9#beef") must make a file name, and the same name every time.
pub fn tag(key: &str) -> String {
    key.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '-' }).collect()
}

/// Gives a session name fit for a file name: no path or control characters, at most 60 characters.
fn clean(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).take(60).collect();
    let s = s.trim().trim_matches('.').to_string();
    if s.is_empty() { "stream".into() } else { s }
}

/// The files of `tag` in `dir`.
fn of(dir: &Path, tag: &str) -> Vec<PathBuf> {
    let end = format!("--{tag}.sdp");
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(&end))).collect())
        .unwrap_or_default()
}

/// Writes the session's `.sdp` (CRLF line ends), unless the same text is there already; an old file of the same tag
/// under another name goes. Gives the file's path.
///
/// Why: a session is announced every 30 s; the file changes only when the session does.
pub fn write(dir: &Path, tag: &str, name: &str, sdp: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("{}--{tag}.sdp", clean(name)));
    for old in of(dir, tag) {
        if old != path {
            let _ = std::fs::remove_file(old);
        }
    }
    let text: String = sdp.lines().map(|l| l.trim_end_matches('\r')).collect::<Vec<_>>().join("\r\n") + "\r\n";
    if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
        std::fs::write(&path, text)?;
    }
    Ok(path)
}

/// Removes the session's `.sdp`. Why: a deleted or timed-out session must leave the folder.
pub fn remove(dir: &Path, tag: &str) {
    for p in of(dir, tag) {
        let _ = std::fs::remove_file(p);
    }
}

/// Removes every `.sdp` of the `--<tag>.sdp` form whose tag starts with `prefix` (a listener's start: last run's
/// sessions are not known to be alive). Why: the folder must hold only what is heard now.
pub fn clear(dir: &Path, prefix: &str) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for p in rd.flatten().map(|e| e.path()) {
        let Some(n) = p.file_name().and_then(|n| n.to_str()) else { continue };
        if n.ends_with(".sdp") && n.rsplit_once("--").is_some_and(|(_, t)| t.starts_with(prefix)) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::RAV;

    #[test]
    fn written_renamed_removed() {
        let dir = std::env::temp_dir().join(format!("wbs-sdp-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let t = tag("sap:10.0.0.9#beef");
        assert_eq!(t, "sap-10.0.0.9-beef");
        let p = write(&dir, &t, "Stage A", RAV).unwrap();
        assert_eq!(p.file_name().unwrap(), "Stage A--sap-10.0.0.9-beef.sdp");
        assert!(std::fs::read_to_string(&p).unwrap().starts_with("v=0\r\n"));
        // renamed: the old file goes
        let q = write(&dir, &t, "Stage B/2", RAV).unwrap();
        assert!(!p.exists() && q.exists());
        assert_eq!(q.file_name().unwrap(), "Stage B_2--sap-10.0.0.9-beef.sdp");
        // someone else's file stays
        std::fs::write(dir.join("mine.sdp"), "v=0").unwrap();
        remove(&dir, &t);
        assert!(!q.exists());
        write(&dir, &t, "C", RAV).unwrap();
        clear(&dir, "sap-");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "only mine.sdp left");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
