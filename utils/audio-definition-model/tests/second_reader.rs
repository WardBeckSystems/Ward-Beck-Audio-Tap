// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The EBU (European Broadcasting Union) ADM renderer reads the files of this crate, and plays each track on its loudspeaker.
//!
//! It needs that renderer in isolated environments of Python, so it runs only when asked. The released version, 2.1.0, does
//! not know a channel format in `chna`, so a file of the usual form needs the version in its repository:
//! `python3 -m venv new && new/bin/pip install git+https://github.com/ebu/ebu_adm_renderer "setuptools<80"`,
//! `python3 -m venv old && old/bin/pip install ear==2.1.0 "setuptools<80"`, then
//! `WBS_ADM_PYTHON=new/bin/python WBS_ADM_OLD_PYTHON=old/bin/python cargo test -p wbs-audio-definition-model --test second_reader -- --ignored`.
//! With `WBS_ADM_KEEP=<folder>` the files stay there, for another reader.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};
use wbs_audio_definition_model::{add_to_recording, lay_out, Declaration};

const FRAME_COUNT: usize = 4800;
const CHANNEL_COUNT: u16 = 10;

/// The level of track `track` (from 1): each one has another, so that a track on a wrong loudspeaker is seen.
fn level(track: u16) -> f64 {
    f64::from(track) / 20.0
}

/// Writes a recording of ten tracks, each with a constant value.
fn recording(path: &Path) {
    let frame: Vec<u8> = (1..=CHANNEL_COUNT).flat_map(|track| ((level(track) * 8_388_608.0) as i32).to_le_bytes()[..3].to_vec()).collect();
    let audio = frame.repeat(FRAME_COUNT);
    let frame_size = CHANNEL_COUNT * 3;
    let format = [&1u16.to_le_bytes()[..], &CHANNEL_COUNT.to_le_bytes(), &48_000u32.to_le_bytes(), &(48_000 * u32::from(frame_size)).to_le_bytes(), &frame_size.to_le_bytes(), &24u16.to_le_bytes()].concat();
    let layout = lay_out(&[(*b"fmt ", format.len() as u64), (*b"data", audio.len() as u64)]);
    std::fs::write(path, [&layout.start[..], &layout.headers[0], &format, &layout.headers[1], &audio].concat()).unwrap();
    // A file with no checksum must be some seconds old.
    let hour = Duration::from_secs(3600);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(SystemTime::now() - hour).unwrap();
}

/// Makes `<name> adm.wav` with `sources`, and gives its path.
fn make(folder: &Path, name: &str, sources: &Value, track_formats: bool) -> PathBuf {
    let source = folder.join(format!("{name}.wav"));
    recording(&source);
    let declaration: Declaration = serde_json::from_value(json!({"programme": {"name": "Émission"}, "sources": sources, "track_formats": track_formats})).unwrap();
    add_to_recording(&source, &declaration).unwrap().path
}

/// Gives what the renderer found, or its error.
fn read_with_renderer(python: &str, path: &Path) -> Result<Value, String> {
    let python = std::env::var_os(python).unwrap_or_else(|| panic!("{python} names a Python with the package ear"));
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/second_reader.py");
    let output = Command::new(python).arg("-I").arg(script).arg(path).arg(path.with_extension("rendered.wav")).arg("0+5+0").output().unwrap();
    if output.status.success() { Ok(serde_json::from_slice(&output.stdout).unwrap()) } else { Err(String::from_utf8_lossy(&output.stderr).into_owned()) }
}

/// A 5.1 bed whose tracks are not in the order of the layout.
fn bed() -> Value {
    json!([{"name": "Mix", "audio": {"bed": {"pack": "AP_00010003", "tracks": [6, 5, 4, 3, 2, 1]}}, "dialogue": "complete_main", "language": "en"}])
}

fn bed_is_read(path: &Path, python: &str) {
    let found = read_with_renderer(python, path).unwrap();
    assert_eq!(found["programmes"], json!(["Émission"]));
    assert_eq!(found["frames"], json!(FRAME_COUNT));
    assert_eq!(found["objects"][0]["tracks"], json!([6, 5, 4, 3, 2, 1]));
    assert_eq!((&found["objects"][0]["language"], &found["objects"][0]["dialogue"]), (&json!("en"), &json!(2)));
    let channels = ["FrontLeft", "FrontRight", "FrontCentre", "LowFrequencyEffects", "SurroundLeft", "SurroundRight"];
    assert_eq!(found["objects"][0]["channels"], json!(channels));
    assert_eq!(found["rendered"], json!([6, 5, 4, 3, 2, 1].map(level)), "each track on its loudspeaker");
}

/// A stereo bed with two objects: one on the left surround loudspeaker, one in the middle by its Cartesian place.
fn objects() -> Value {
    json!([
        {"name": "Stage", "audio": {"bed": {"pack": "AP_00010002", "tracks": [1, 2]}}, "dialogue": "music"},
        {"name": "Host", "audio": {"object": {"track": 8, "position": {"azimuth": 110, "elevation": 0}}}, "dialogue": "commentary", "language": "fr"},
        {"name": "Guest", "audio": {"object": {"track": 7, "position": {"right": 0, "front": 1}}}}
    ])
}

fn objects_are_read(path: &Path, python: &str) {
    let found = read_with_renderer(python, path).unwrap();
    assert_eq!(found["objects"].as_array().unwrap().len(), 3);
    assert_eq!(found["objects"][1]["packs"], json!(["Host"]));
    assert_eq!(found["objects"][2]["dialogue"], Value::Null, "nobody declared it");
    assert_eq!(found["rendered"], json!([level(1), level(2), level(7), 0.0, level(8), 0.0]));
}

#[test]
#[ignore = "needs the EBU renderer, see the top of this file"]
fn the_ebu_renderer_reads_our_files() {
    let keep = std::env::var_os("WBS_ADM_KEEP").map(PathBuf::from);
    let folder = keep.clone().unwrap_or_else(std::env::temp_dir).join(format!("wbs-second-reader-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();

    // The new renderer reads both forms, and the released one the older form.
    for (name, python, track_formats) in [("new", "WBS_ADM_PYTHON", false), ("new-older-form", "WBS_ADM_PYTHON", true), ("old", "WBS_ADM_OLD_PYTHON", true)] {
        bed_is_read(&make(&folder, &format!("bed-{name}"), &bed(), track_formats), python);
        objects_are_read(&make(&folder, &format!("objects-{name}"), &objects(), track_formats), python);
    }
    // What the renderer cannot read. When one of these fails, a newer one can.
    let refused = |python: &str, path: &Path, reason: &str| {
        let error = read_with_renderer(python, path).unwrap_err();
        assert!(error.contains(reason), "{error}");
    };
    refused("WBS_ADM_OLD_PYTHON", &make(&folder, "bed-refused", &bed(), false), "Unknown element requested AC_00010001_00");
    // Performers and roles need edition 3.
    let performer = json!([{"name": "Host", "audio": {"object": {"track": 1, "position": {"azimuth": 0, "elevation": 0}}}, "performer": {"name": "A. Person"}, "role": "host"}]);
    refused("WBS_ADM_PYTHON", &make(&folder, "performer", &performer, false), "ADM version 'ITU-R_BS.2076-3' is not supported");
    if keep.is_none() {
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
