// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The A/V record key of SPROCKETS against a real OBS (Open Broadcaster Software) Studio (XTM.WBSps.ca#283): the whole
//! chain in this one process. The real SPROCKETS machine and the real X757 plugin are plugged into the plugin registry,
//! the key is pressed on the route `/api/sprockets`, and the two files are measured from the outside: the video with
//! `ffprobe` while it grows and after the stop, the Broadcast WAVE from its own header.
//!
//! Why a separate file: it needs a second crate (wbs-sprockets) and outside programs, and it is long.
//!
//! OBS takes no timecode, so the start of the video is measured from its pictures: the test switches a white source on
//! in OBS at a time it knows, and finds the first white picture in the file. That picture was drawn at that time (to one
//! picture and the time OBS took to answer), so the first picture of the file was drawn that many pictures earlier.
//!
//! What it does not measure: sound that OBS records itself against the Broadcast WAVE (the throwaway OBS has no sound).

use super::{one, real};
use crate::{obs, record, state};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The samples in one second of SPROCKETS.
const RATE: f64 = wbs_sprockets::RATE as f64;
/// The samples in one day: the bext TimeReference counts from midnight.
const DAY: u64 = 86_400 * wbs_sprockets::RATE as u64;
/// How far the length of the video may be from the length of the sound, in seconds. Why 0.5: OBS starts its encoder
/// after it answers the start, and it writes the pictures it still holds after the stop; measured 2026-12-31 with OBS
/// 32.2.0 on a loaded machine (see the test).
const LENGTHS_AGREE: f64 = 0.5;
/// The source the test switches on in OBS, and the scene it is put in.
const FLASH: &str = "WBS FLASH";

/// Removes the private folder at the end, also after a failed assertion; `WBS_REAL_KEEP` keeps it.
struct Removed(PathBuf);
impl Drop for Removed {
    fn drop(&mut self) {
        if std::env::var_os("WBS_REAL_KEEP").is_none() {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// Calls a route of the plugin registry, as the Tap's HTTP (HyperText Transfer Protocol) server does, and gives the answer.
fn route(path: &str, body: Option<&Value>) -> Value {
    let answer = match body {
        Some(body) => wbs_plugin::route_post(path, &body.to_string()),
        None => wbs_plugin::route_get(path, ""),
    };
    match answer {
        Some(Ok(wbs_plugin::Reply::Json(200, bytes))) => serde_json::from_slice(&bytes).expect("the answer is JSON"),
        Some(Ok(wbs_plugin::Reply::Json(code, bytes))) => panic!("{path} {body:?}: {code} {}", String::from_utf8_lossy(&bytes)),
        Some(Err(error)) => panic!("{path} {body:?}: {error}"),
        _ => panic!("{path}: no such route"),
    }
}

/// Waits for `ready`, looking each 50 milliseconds, at most `longest`.
fn wait_until(what: &str, longest: Duration, mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < longest, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Runs `ffprobe` on `file` and gives what it printed; None when it could not read the file.
fn probe(file: &Path, arguments: &[&str]) -> Option<String> {
    let output = Command::new("ffprobe").args(["-v", "error"]).args(arguments).args(["-of", "csv=p=0"]).arg(file).output().expect("ffprobe is installed");
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Gives the pictures that `ffprobe` reads in the video file now.
fn pictures_in(file: &Path) -> Option<u64> {
    probe(file, &["-select_streams", "v:0", "-count_packets", "-show_entries", "stream=nb_read_packets"])?.split(',').next()?.trim().parse().ok()
}

/// Gives the length that `ffprobe` reads in a file now, in seconds.
fn seconds_in(file: &Path) -> Option<f64> {
    probe(file, &["-show_entries", "format=duration"])?.trim().parse().ok()
}

/// Gives the place of the first white picture in the video file (0 is the first picture), read with `ffmpeg`.
fn first_white_picture(file: &Path) -> Option<usize> {
    let filter = "signalstats,metadata=mode=print:key=lavfi.signalstats.YAVG:file=-";
    let output = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(file).args(["-an", "-vf", filter, "-f", "null", "-"]).output().expect("ffmpeg is installed");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let levels = text.lines().filter_map(|line| line.strip_prefix("lavfi.signalstats.YAVG=")).filter_map(|level| level.trim().parse::<f64>().ok());
    levels.collect::<Vec<f64>>().iter().position(|level| *level > 128.0)
}

/// Makes the white source of the test in the scene on air, switched off, and gives (scene, the item's number).
fn flash_source(url: &str, password: &str) -> (String, Value) {
    let scene = obs::session(url, password, &[("GetCurrentProgramScene", Value::Null)]).unwrap()[0]["currentProgramSceneName"].as_str().expect("a scene on air").to_string();
    let white = json!({"sceneName": scene, "inputName": FLASH, "inputKind": "color_source_v3", "inputSettings": {"color": 4_294_967_295u32, "width": 4096, "height": 4096}, "sceneItemEnabled": false});
    // A source left by an earlier run is used again.
    let _ = obs::session(url, password, &[("CreateInput", white)]);
    let item = obs::session(url, password, &[("GetSceneItemId", json!({"sceneName": scene, "sourceName": FLASH}))]).expect("the white source is in the scene")[0]["sceneItemId"].clone();
    obs::session(url, password, &[("SetSceneItemEnabled", json!({"sceneName": scene, "sceneItemId": item, "sceneItemEnabled": false}))]).unwrap();
    (scene, item)
}

/// What the header of a Broadcast WAVE file says.
#[derive(Debug)]
struct Wave {
    /// The bext TimeReference: the first sample, counted from midnight.
    time_reference: u64,
    /// The samples of each track.
    samples: u64,
}

/// Reads the bext TimeReference and the length out of a Broadcast WAVE file, with no library.
fn wave_of(file: &Path) -> Wave {
    let bytes = std::fs::read(file).expect("the audio file");
    assert!(&bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE", "{}: a short take is a plain RIFF/WAVE file", file.display());
    let (mut place, mut time_reference, mut block, mut samples) = (12, None, 0u64, None);
    while place + 8 <= bytes.len() {
        let size = u32::from_le_bytes(bytes[place + 4..place + 8].try_into().unwrap()) as usize;
        let data = place + 8;
        match &bytes[place..place + 4] {
            b"bext" => time_reference = Some(u64::from_le_bytes(bytes[data + 338..data + 346].try_into().unwrap())),
            b"fmt " => block = u64::from(u16::from_le_bytes(bytes[data + 12..data + 14].try_into().unwrap())),
            b"data" => {
                samples = Some(size as u64 / block.max(1));
                break;
            }
            _ => {}
        }
        place = data + size + size % 2;
    }
    Wave { time_reference: time_reference.expect("a bext chunk"), samples: samples.expect("a data chunk") }
}

/// Gives the seconds from the moment that sample `sample` of the clock of SPROCKETS (samples since 1970) fell to `moment`.
fn seconds_after(sample: u64, moment: SystemTime) -> f64 {
    moment.duration_since(UNIX_EPOCH).unwrap().as_secs_f64() - sample as f64 / RATE
}

/// Gives the files in the folder OBS records to.
fn files_in(folder: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.is_file()).collect()
}

/// Stops the recording of OBS at the end, also after a failed assertion. Why: a throwaway OBS left recording fills its disk.
struct Stopped(String, String);
impl Drop for Stopped {
    fn drop(&mut self) {
        let _ = obs::session(&self.0, &self.1, &[("StopRecord", Value::Null)]);
    }
}

/// The A/V record key against a real OBS (run 2026-12-31 with OBS 32.2.0 on a private display). WBS_REAL_OBS and
/// WBS_REAL_OBS_PASSWORD as `real_obs`; the OBS must be on this computer (its file is read) and record MKV or another
/// format that can be read while it grows. It needs `ffprobe` and `ffmpeg`, takes half a minute, and must run alone (it sets the
/// environment of the process): `cargo test -p wbs-x-encode -- --ignored --exact tests::real_record::the_key_records_sound_and_picture_together --nocapture`.
/// WBS_REAL_KEEP=1 keeps the Broadcast WAVE and its metadata (the folder is printed).
#[test]
#[ignore = "needs a throwaway OBS on this computer (it records) and ffprobe"]
fn the_key_records_sound_and_picture_together() {
    let _guard = one();
    let (url, password) = (real("WBS_REAL_OBS"), real("WBS_REAL_OBS_PASSWORD"));
    let folder = std::env::temp_dir().join(format!("wbs-av-record-{}", std::process::id()));
    let _removed = Removed(folder.clone());
    let shared_memory = folder.join("shared-memory");
    std::fs::create_dir_all(&shared_memory).unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(&shared_memory, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    // Nothing of the installed Tap is read or written: the settings, the log and the flows are in the private folder.
    for (name, value) in [("HOME", &folder), ("XDG_STATE_HOME", &folder), ("XDG_CONFIG_HOME", &folder), ("WBS_SHM_BASE", &shared_memory)] {
        std::env::set_var(name, value);
    }
    std::env::set_var("WBS_LOG_FILE", folder.join("tap.log"));

    // 1. the two real plugins, as the Tap plugs them
    state::reset("http://127.0.0.1:9", "http://127.0.0.1:9", "http://127.0.0.1:9", &url);
    state::lock().obs_password = password.clone();
    record::plug();
    wbs_sprockets::plug();
    let _ = obs::session(&url, &password, &[("StopRecord", Value::Null)]);
    wait_until("OBS answers and does not record", Duration::from_secs(20), || {
        state::stale();
        let video = record::status();
        video.link.online && !video.recording
    });
    let video = record::status();
    println!("OBS: format {}, {} pictures a second, readable while it grows: {}", video.format, video.video_frames_per_second, video.readable_while_recording);
    assert!(video.readable_while_recording && video.video_frames_per_second > 0.0, "{video:?}");
    let picture_seconds = 1.0 / video.video_frames_per_second;
    let obs_folder = PathBuf::from(obs::session(&url, &password, &[("GetRecordDirectory", Value::Null)]).unwrap()[0]["recordDirectory"].as_str().expect("OBS says where it records"));
    let before = files_in(&obs_folder);
    let (scene, flash) = flash_source(&url, &password);
    let _stopped = Stopped(url.clone(), password.clone());

    // 2. the machine runs (it starts 3 s after the plug), one armed track, its files in the private folder
    let bin = folder.join("bin");
    for change in [json!({"follow_mix": false}), json!({"folder": bin}), json!({"fps": "25"}), json!({"track": {"n": 1, "arm": true}})] {
        route("/api/sprockets", Some(&change));
    }
    let first = route("/api/sprockets", None)["sod"].clone();
    wait_until("the clock of SPROCKETS runs", Duration::from_secs(20), || route("/api/sprockets", None)["sod"] != first);

    // 3. the A/V record key
    route("/api/sprockets", Some(&json!({"av": true})));
    let pressed = SystemTime::now();
    let start = route("/api/sprockets", None)["av"]["start_sample"].as_u64().expect("a take");
    let lead = -seconds_after(start, pressed);
    println!("A/V REC: the frame boundary is {lead:.3} s after the key");
    assert!((0.0..2.0).contains(&lead), "the clock of SPROCKETS is the clock of this computer: {lead}");
    wait_until("both record", Duration::from_secs(20), || {
        state::stale();
        route("/api/sprockets", None)["av"]["phase"] == "recording" && record::status().recording && route("/api/sprockets", None)["av"]["audio_file"].as_str().is_some_and(|file| !file.is_empty())
    });
    let new_file = || files_in(&obs_folder).into_iter().find(|file| !before.contains(file));
    wait_until("OBS made a file", Duration::from_secs(20), || new_file().is_some());
    let video_file = new_file().unwrap();
    let made = seconds_after(start, std::fs::metadata(&video_file).unwrap().created().expect("the time the file was made"));
    let audio_file = PathBuf::from(route("/api/sprockets", None)["av"]["audio_file"].as_str().unwrap());
    println!("video file {} made {:+.3} s from the boundary (OBS makes it with its first pictures); audio file {}", video_file.display(), made, audio_file.display());

    // The white source goes on at a time this test knows: between the two readings of the clock.
    std::thread::sleep(Duration::from_secs(2));
    let asked = seconds_after(start, SystemTime::now());
    obs::session(&url, &password, &[("SetSceneItemEnabled", json!({"sceneName": scene, "sceneItemId": flash, "sceneItemEnabled": true}))]).unwrap();
    let answered = seconds_after(start, SystemTime::now());

    // 4. both files are read while they grow
    let mut grown: Vec<(u64, Option<f64>)> = Vec::new();
    for look in 1..=3 {
        std::thread::sleep(Duration::from_secs(4));
        let pictures = pictures_in(&video_file).expect("ffprobe reads the growing video file");
        let since = seconds_after(start, SystemTime::now());
        let sound = seconds_in(&audio_file);
        println!("look {look}, {since:.2} s after the boundary: ffprobe reads {pictures} pictures ({:.2} s) in the video, {sound:?} s in the Broadcast WAVE", pictures as f64 * picture_seconds);
        assert!(pictures as f64 * picture_seconds <= since + picture_seconds, "more pictures than time");
        grown.push((pictures, sound));
    }
    assert!(grown[0].0 > 0 && grown[1].0 > grown[0].0 && grown[2].0 > grown[1].0, "the video file grows and is readable: {grown:?}");
    let alarms = route("/api/sprockets", None)["av"]["alarms"].clone();
    println!("alarms while recording: {alarms}");

    // 5. stop, then both files whole
    route("/api/sprockets", Some(&json!({"av": false})));
    wait_until("the take is done", Duration::from_secs(20), || route("/api/sprockets", None)["av"]["running"] == false);
    wait_until("OBS closed its file", Duration::from_secs(20), || {
        state::stale();
        !record::status().recording
    });
    wait_until("the audio file is closed", Duration::from_secs(20), || route("/api/sprockets", None)["files"].as_array().is_some_and(|files| files.iter().all(|file| file["open"] != true)));
    let take = route("/api/sprockets", None)["av"].clone();
    println!("the take: {take}");
    let stop = take["stop_sample"].as_u64().expect("a stop boundary");
    let metadata: Value = serde_json::from_slice(&std::fs::read(format!("{}.av.json", audio_file.display())).expect("the metadata beside the audio file")).unwrap();
    assert_eq!((metadata["schema"].as_str(), metadata["start_sample"].as_u64(), metadata["video_file"].as_str()), (Some("wbs-sprockets-av/1"), Some(start), video_file.to_str()), "{metadata}");

    let wave = wave_of(&audio_file);
    println!("Broadcast WAVE: {wave:?}; the take is {} samples from {} of the day", stop - start, start % DAY);
    assert_eq!((wave.time_reference, wave.samples), (start % DAY, stop - start), "the sound starts and stops on the frame boundaries, to the sample");
    let sound_seconds = wave.samples as f64 / RATE;
    let pictures = pictures_in(&video_file).expect("ffprobe reads the closed video file");
    let (picture_length, container_length) = (pictures as f64 * picture_seconds, seconds_in(&video_file));
    let difference = picture_length - sound_seconds;
    println!("lengths: sound {sound_seconds:.3} s, picture {picture_length:.3} s ({pictures} pictures; the container says {container_length:?} s): the picture is {difference:+.3} s ({:+.1} pictures)", difference / picture_seconds);
    println!("metadata: offset_ms {} (the start OBS answered, from the boundary), alarms {}", metadata["offset_ms"], metadata["alarms"]);
    // The first white picture was drawn between `asked` and one picture after `answered`; the first picture of the
    // file that many pictures earlier.
    let white = first_white_picture(&video_file).expect("the white source is in the video file");
    let (earliest, latest) = (asked - white as f64 * picture_seconds, answered + picture_seconds - white as f64 * picture_seconds);
    let said = metadata["offset_ms"].as_f64().expect("the offset the take says") / 1000.0;
    println!("start: white went on {asked:.3} … {answered:.3} s after the boundary and is picture {white}: the first picture was drawn {earliest:+.3} … {latest:+.3} s from the boundary; the take says {said:+.3} s");
    println!("start: the picture is {:+.1} … {:+.1} pictures from the sound", earliest / picture_seconds, latest / picture_seconds);
    assert!(earliest - picture_seconds <= said && said <= latest + picture_seconds, "the start the take says ({said:+.3} s) is the start measured ({earliest:+.3} … {latest:+.3} s), to one picture");
    assert!(difference.abs() <= LENGTHS_AGREE, "sound {sound_seconds} s, picture {picture_length} s");
    let unexpected: Vec<&Value> = metadata["alarms"].as_array().unwrap().iter().filter(|alarm| !alarm.as_str().unwrap_or("").starts_with("timecodes differ: video started")).collect();
    assert!(unexpected.is_empty(), "{unexpected:?}");
    if std::env::var_os("WBS_REAL_KEEP").is_some() {
        println!("kept: {}", folder.display());
    }
}
