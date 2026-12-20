// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A live folder of `.sdp` files (SDP (Session Description Protocol)): one file a heard session, written when it is
//! heard or changes, gone when the session is deleted or times out (idea from jonasohland/sap-receiver; user,
//! 2026-12-12: "the SDP writer for VLC is great").
//!
//! Why: VLC (VideoLAN Client), ffplay and GStreamer open an `.sdp` file and play the stream. A folder that follows the network is a
//! list of every stream, ready to open.
//!
//! Names: `<session name>--<tag>.sdp`. The tag is the session's own key (SAP (Session Announcement Protocol): origin and message
//! id hash), so a
//! renamed session replaces its old file and two sessions of one name do not collide. Only files with the `--<tag>.sdp`
//! form are touched: anything else in the folder is left alone.

use std::path::{Path, PathBuf};

/// Gives the tag of a session key: letters, digits, '.' and '-' kept, anything else '-'.
///
/// Why: a key ("sap:10.0.0.9#beef") must make a file name, and the same name every time.
pub fn tag(key: &str) -> String {
    key.chars().map(|character| if character.is_ascii_alphanumeric() || character == '.' || character == '-' { character } else { '-' }).collect()
}

/// Gives a session name fit for a file name: no path or control characters, at most 60 characters.
fn clean(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|character| if character.is_control() || "/\\:*?\"<>|".contains(character) { '_' } else { character })
        .take(60)
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').to_string();
    if cleaned.is_empty() { "stream".into() } else { cleaned }
}

/// The files of `tag` in `folder`.
fn of(folder: &Path, tag: &str) -> Vec<PathBuf> {
    let end = format!("--{tag}.sdp");
    std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.file_name().and_then(|file_name| file_name.to_str()).is_some_and(|file_name| file_name.ends_with(&end)))
                .collect()
        })
        .unwrap_or_default()
}

/// Writes the session's `.sdp` (CRLF (Carriage Return Line Feed) line ends), unless the same text is there already; an old file of the same tag
/// under another name goes. Gives the file's path.
///
/// Why: a session is announced every 30 seconds; the file changes only when the session does.
pub fn write(folder: &Path, tag: &str, name: &str, sdp: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let path = folder.join(format!("{}--{tag}.sdp", clean(name)));
    for old in of(folder, tag) {
        if old != path {
            let _ = std::fs::remove_file(old);
        }
    }
    let text: String = sdp.lines().map(|line| line.trim_end_matches('\r')).collect::<Vec<_>>().join("\r\n") + "\r\n";
    if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
        std::fs::write(&path, text)?;
    }
    Ok(path)
}

/// Removes the session's `.sdp`. Why: a deleted or timed-out session must leave the folder.
pub fn remove(folder: &Path, tag: &str) {
    for path in of(folder, tag) {
        let _ = std::fs::remove_file(path);
    }
}

/// Removes every `.sdp` of the `--<tag>.sdp` form whose tag starts with `prefix` (a listener's start: last run's
/// sessions are not known to be alive). Why: the folder must hold only what is heard now.
pub fn clear(folder: &Path, prefix: &str) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for path in entries.flatten().map(|entry| entry.path()) {
        let Some(file_name) = path.file_name().and_then(|file_name| file_name.to_str()) else { continue };
        if file_name.ends_with(".sdp") && file_name.rsplit_once("--").is_some_and(|(_, file_tag)| file_tag.starts_with(prefix)) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::RAVENNA_SDP;

    #[test]
    fn written_renamed_removed() {
        let folder = std::env::temp_dir().join(format!("wbs-sdp-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let session_tag = tag("sap:10.0.0.9#beef");
        assert_eq!(session_tag, "sap-10.0.0.9-beef");
        let first_path = write(&folder, &session_tag, "Stage A", RAVENNA_SDP).unwrap();
        assert_eq!(first_path.file_name().unwrap(), "Stage A--sap-10.0.0.9-beef.sdp");
        assert!(std::fs::read_to_string(&first_path).unwrap().starts_with("v=0\r\n"));
        // renamed: the old file goes
        let renamed_path = write(&folder, &session_tag, "Stage B/2", RAVENNA_SDP).unwrap();
        assert!(!first_path.exists() && renamed_path.exists());
        assert_eq!(renamed_path.file_name().unwrap(), "Stage B_2--sap-10.0.0.9-beef.sdp");
        // someone else's file stays
        std::fs::write(folder.join("mine.sdp"), "v=0").unwrap();
        remove(&folder, &session_tag);
        assert!(!renamed_path.exists());
        write(&folder, &session_tag, "C", RAVENNA_SDP).unwrap();
        clear(&folder, "sap-");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1, "only mine.sdp left");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
