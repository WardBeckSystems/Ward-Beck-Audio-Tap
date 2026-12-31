// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! GET /api/support.zip: one zip with the report, the end of the log and the settings files of each module, without
//! passwords and keys (redact.rs).
//!
//! Why: a tester sends one file, and the fault can be repeated from the same settings (Tap issue 112).
//!
//! In the zip:
//! - report.json: what GET /api/diagnostics gives.
//! - log/tap.log, log/tap.log.1: the end of the log file and of the one before it.
//! - settings/state/<module>.json: the state that each module keeps beside the log.
//! - settings/config/<name>.json: tap.json and the other files of the configuration folder.
//!
//! The saved consoles (consoles/), the chat record and the media are not settings; they are not in the zip.

use crate::redact::{self, Found};
use serde_json::Value;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// The most of one log file that goes into the zip. Why: the fault is at the end, and the zip must stay small to send.
const LOG_END_BYTES: u64 = 2 * 1024 * 1024;

/// The largest settings file that goes into the zip. Why: a damaged file must not fill the memory.
const LARGEST_SETTINGS_BYTES: u64 = 8 * 1024 * 1024;

/// Where the zip reads from. Why: the test gives its own folders.
pub(crate) struct Sources<'a> {
    pub report: Value,
    pub log_file: &'a Path,
    /// The log lines in memory, used when there is no log file.
    pub recent_lines: Vec<String>,
    pub state_folder: &'a Path,
    pub configuration_folder: &'a Path,
    /// The environment variables: a password given in one must not show in the log.
    pub environment: Vec<(String, String)>,
}

/// Gives the zip of this Tap. Why: the route of plugin.rs.
pub fn support_zip() -> Result<Vec<u8>, String> {
    let log_file = wbs_log::log_path();
    let configuration_file = wbs_common::profile::configuration_path();
    zip_of(Sources {
        report: crate::report(),
        log_file: &log_file,
        recent_lines: wbs_log::tail_since(0, 1500).1,
        state_folder: log_file.parent().unwrap_or(Path::new(".")),
        configuration_folder: configuration_file.parent().unwrap_or(Path::new(".")),
        environment: std::env::vars_os().filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?))).collect(),
    })
}

/// Makes the zip. The settings are read first, so that each secret in them is known before the log is read.
pub(crate) fn zip_of(sources: Sources) -> Result<Vec<u8>, String> {
    let mut found = Found::default();
    for (name, value) in &sources.environment {
        if name.starts_with("WBS_") && (redact::is_secret_name(name) || name.ends_with("_KEY")) {
            found.add(value);
        }
    }
    let mut settings = read_settings(sources.state_folder, "settings/state", &mut found);
    settings.extend(read_settings(sources.configuration_folder, "settings/config", &mut found));

    let mut logs: Vec<(String, String)> = Vec::new();
    for (file, name) in [(sources.log_file.to_path_buf(), "log/tap.log"), (sources.log_file.with_extension("log.1"), "log/tap.log.1")] {
        if let Some(text) = end_of(&file) {
            logs.push((name.into(), text));
        }
    }
    if logs.is_empty() {
        logs.push(("log/tap.log".into(), sources.recent_lines.join("\n")));
    }
    for (_, text) in &mut logs {
        *text = text.lines().map(|line| redact::redact_text(line, &mut found) + "\n").collect();
    }

    let mut report = sources.report;
    redact::redact_tree(&mut report, &[], &mut found);

    let mut entries: Vec<(String, String)> = Vec::new();
    found.remove_from_tree(&mut report);
    entries.push(("report.json".into(), serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?));
    entries.extend(logs.into_iter().map(|(name, text)| (name, found.remove_from(&text))));
    for (name, state) in settings {
        let text = match state {
            Ok(mut state) => {
                found.remove_from_tree(&mut state);
                serde_json::to_string_pretty(&state).map_err(|error| error.to_string())?
            }
            Err(why) => why,
        };
        entries.push((name, text));
    }

    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, text) in entries {
        zip.start_file(name, options).map_err(|error| error.to_string())?;
        zip.write_all(text.as_bytes()).map_err(|error| error.to_string())?;
    }
    Ok(zip.finish().map_err(|error| error.to_string())?.into_inner())
}

/// Reads each .json file of a folder and takes its secrets out. A file that cannot be read as JSON (JavaScript Object
/// Notation) gives the reason, not its text: the secrets in it cannot be found.
fn read_settings(folder: &Path, place: &str, found: &mut Found) -> Vec<(String, Result<Value, String>)> {
    let Ok(listing) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut names: Vec<String> = listing.flatten().filter(|entry| entry.path().is_file()).filter_map(|entry| entry.file_name().into_string().ok()).filter(|name| name.ends_with(".json")).collect();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let path = folder.join(&name);
            let size = std::fs::metadata(&path).map(|metadata| metadata.len()).unwrap_or(0);
            let state = if size > LARGEST_SETTINGS_BYTES {
                Err(format!("left out: {size} bytes"))
            } else {
                std::fs::read_to_string(&path)
                    .map_err(|error| format!("left out: {error}"))
                    .and_then(|text| serde_json::from_str::<Value>(&text).map_err(|error| format!("left out: not JSON (line {}, column {})", error.line(), error.column())))
            };
            // snmp.json keeps the community of an SNMP (Simple Network Management Protocol) version 2c source as "user".
            let more_names: &[&str] = if name == "snmp.json" { &["user"] } else { &[] };
            let state = state.map(|mut state| {
                redact::redact_tree(&mut state, more_names, found);
                state
            });
            (format!("{place}/{name}"), state)
        })
        .collect()
}

/// Gives the last part of a file, from the start of a line; None when there is no file.
/// Why: a cut line could show the end of a password without the name that marks it.
fn end_of(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    let cut = length.saturating_sub(LOG_END_BYTES);
    file.seek(SeekFrom::Start(cut)).ok()?;
    let mut bytes = Vec::new();
    file.take(LOG_END_BYTES).read_to_end(&mut bytes).ok()?;
    let first_line = if cut == 0 { 0 } else { bytes.iter().position(|byte| *byte == b'\n').map_or(bytes.len(), |position| position + 1) };
    Some(String::from_utf8_lossy(&bytes[first_line..]).into_owned())
}

/// The unit test of the zip.
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Checks that the zip holds the report, the log and the settings, and that no password or key is in any of them.
    #[test]
    fn the_zip_has_no_password_or_key() {
        let folder = std::env::temp_dir().join(format!("wbs-support-test-{}", std::process::id()));
        let (state, configuration) = (folder.join("state"), folder.join("configuration"));
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&configuration).unwrap();
        let write = |path: std::path::PathBuf, text: &str| std::fs::write(path, text).unwrap();
        write(state.join("x-encode.json"), r#"{"obs":"ws://studio","obs_password":"SECRET-obs","passphrase":"SECRET-srt-passphrase"}"#);
        write(state.join("codec.json"), r#"{"links":[{"tx":{"host":"radio.example","password":"SECRET-source"},"rx":{"url":"https://me:SECRET-login@radio.example/a?key=SECRET-query"}}]}"#);
        write(state.join("snmp.json"), r#"{"community":"SECRET-community","sources":[{"name":"router","user":"SECRET-user-community","password":"SECRET-version-three"}]}"#);
        write(state.join("vmix.json"), r#"{"link":{"base":"mixer.example","token":"SECRET-token"}}"#);
        write(state.join("broken.json"), r#"{"password":"SECRET-broken""#);
        write(configuration.join("tap.json"), r#"{"profile":"full","api_key":"SECRET-api-key"}"#);
        let log_file = state.join("tap.log");
        write(log_file.clone(), "connect SECRET-source\nsrtsink passphrase=SECRET-only-in-the-log\nstarted with SECRET-environment\n");
        write(state.join("tap.log.1"), "old line SECRET-token\n");

        let bytes = zip_of(Sources {
            report: json!({"tap": {"version": "1"}, "recent_problems": ["refused SECRET-obs"]}),
            log_file: &log_file,
            recent_lines: Vec::new(),
            state_folder: &state,
            configuration_folder: &configuration,
            environment: vec![("WBS_API_TOKEN".into(), "SECRET-environment".into())],
        })
        .unwrap();
        std::fs::remove_dir_all(&folder).ok();

        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut texts = std::collections::BTreeMap::new();
        for position in 0..archive.len() {
            let mut entry = archive.by_index(position).unwrap();
            let mut text = String::new();
            entry.read_to_string(&mut text).unwrap();
            assert!(!text.contains("SECRET"), "{}: {text}", entry.name());
            texts.insert(entry.name().to_string(), text);
        }
        let names: Vec<&str> = texts.keys().map(String::as_str).collect();
        assert_eq!(
            names,
            ["log/tap.log", "log/tap.log.1", "report.json", "settings/config/tap.json", "settings/state/broken.json", "settings/state/codec.json", "settings/state/snmp.json", "settings/state/vmix.json", "settings/state/x-encode.json"]
        );
        assert!(texts["settings/state/codec.json"].contains("radio.example"), "what is not secret stays");
        assert!(texts["settings/config/tap.json"].contains("\"full\""));
        assert!(texts["log/tap.log"].contains("srtsink"));
        assert!(texts["report.json"].contains("\"version\""));
    }
}
