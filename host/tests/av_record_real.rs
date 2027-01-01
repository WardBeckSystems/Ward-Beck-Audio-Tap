// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The A/V record key of SPROCKETS against a real OBS (Open Broadcaster Software) Studio (XTM.WBSps.ca#283): the whole
//! chain in this one process. The real SPROCKETS machine and the real X757 plugin are plugged into the plugin registry,
//! the key is pressed on the route `/api/sprockets`, and the two files are measured from the outside: the video with
//! `ffprobe` while it grows and after the stop, the Broadcast WAVE from its own header.
//!
//! Why here, in the host: the test needs two plugins (wbs-sprockets and wbs-x-encode), and a plugin must not depend on
//! another plugin (modular.rs); the host is the only crate that may name two. It reaches both through the routes of the
//! plugin registry, as the Tap's HTTP (HyperText Transfer Protocol) server does, and it talks to OBS itself over
//! obs-websocket for what the test alone needs (the white source).
//!
//! OBS takes no timecode, so the start of the video is measured from its pictures: the test switches a white source on
//! in OBS at a time it knows, and finds the first white picture in the file. That picture was drawn at that time (to one
//! picture and the time OBS took to answer), so the first picture of the file was drawn that many pictures earlier.
//!
//! What it does not measure: sound that OBS records itself against the Broadcast WAVE (the throwaway OBS has no sound).

#![cfg(all(feature = "wbs-sprockets", feature = "wbs-x-encode"))]

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tungstenite::Message;

/// A short obs-websocket version 5 session for the requests of this test: connect, Hello, Identify with the password,
/// the requests, close. It gives the responseData of each request, in order (as apps/x-encode/src/obs.rs does for the
/// plugin, whose own session is not a part of its public surface).
mod obs {
    use super::*;

    /// Gives `bytes` in base64 with padding. Why: the authentication of obs-websocket, with no crate for it here.
    fn base64(bytes: &[u8]) -> String {
        const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut text = String::new();
        for group in bytes.chunks(3) {
            let word = group.iter().enumerate().fold(0u32, |word, (place, byte)| word | u32::from(*byte) << (16 - 8 * place));
            for place in 0..4 {
                let letter = LETTERS[(word >> (18 - 6 * place)) as usize & 63] as char;
                text.push(if place <= group.len() { letter } else { '=' });
            }
        }
        text
    }

    /// Gives the authentication string: base64(sha256(base64(sha256(password + salt)) + challenge)).
    fn authentication(password: &str, salt: &str, challenge: &str) -> String {
        let secret = base64(&Sha256::digest(format!("{password}{salt}").as_bytes()));
        base64(&Sha256::digest(format!("{secret}{challenge}").as_bytes()))
    }

    /// Reads the next text message as JSON (JavaScript Object Notation), until `deadline`.
    fn read(websocket: &mut tungstenite::WebSocket<TcpStream>, deadline: Instant) -> Result<Value, String> {
        loop {
            if Instant::now() > deadline {
                return Err("OBS: no answer in time".into());
            }
            match websocket.read().map_err(|error| format!("OBS: {error}"))? {
                Message::Text(text) => return serde_json::from_str(text.as_str()).map_err(|error| format!("OBS: {error}")),
                Message::Close(_) => return Err("OBS closed".into()),
                _ => {}
            }
        }
    }

    /// Runs `requests` (type, data) in one session at `url` and gives the responseData of each one, in order.
    pub fn session(url: &str, password: &str, requests: &[(&str, Value)]) -> Result<Vec<Value>, String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let host_and_port = url.trim_start_matches("ws://").split('/').next().unwrap_or("");
        let address = host_and_port.to_socket_addrs().map_err(|error| format!("OBS {url}: {error}"))?.next().ok_or_else(|| format!("OBS {url}: no address"))?;
        let stream = TcpStream::connect_timeout(&address, Duration::from_millis(400)).map_err(|error| format!("OBS {url} not reachable: {error}"))?;
        stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
        stream.set_write_timeout(Some(Duration::from_secs(2))).ok();
        let (mut websocket, _) = tungstenite::client(url, stream).map_err(|error| format!("OBS {url}: {error}"))?;
        let hello = read(&mut websocket, deadline)?;
        let mut identify = json!({"rpcVersion": 1, "eventSubscriptions": 0});
        if let Some(asked) = hello["d"]["authentication"].as_object() {
            identify["authentication"] = json!(authentication(password, asked["salt"].as_str().unwrap_or(""), asked["challenge"].as_str().unwrap_or("")));
        }
        websocket.send(Message::text(json!({"op": 1, "d": identify}).to_string())).map_err(|error| format!("OBS: {error}"))?;
        if read(&mut websocket, deadline)?["op"] != 2 {
            return Err("OBS refused the identify (the password?)".into());
        }
        let mut answers = Vec::new();
        for (index, (kind, data)) in requests.iter().enumerate() {
            let id = format!("wbs-test-{index}");
            let mut request = json!({"requestType": kind, "requestId": id});
            if !data.is_null() {
                request["requestData"] = data.clone();
            }
            websocket.send(Message::text(json!({"op": 6, "d": request}).to_string())).map_err(|error| format!("OBS: {error}"))?;
            loop {
                let message = read(&mut websocket, deadline)?;
                if message["op"] == 7 && message["d"]["requestId"] == id.as_str() {
                    if message["d"]["requestStatus"]["result"] != true {
                        let _ = websocket.close(None);
                        return Err(format!("OBS {kind}: {}", message["d"]["requestStatus"]));
                    }
                    answers.push(message["d"]["responseData"].clone());
                    break;
                }
            }
        }
        let _ = websocket.close(None);
        Ok(answers)
    }

    /// The two texts that the session is built on, with no OBS: base64 (the test values of RFC 4648) and the order of
    /// the two digests of the authentication.
    #[test]
    fn the_authentication_is_the_one_of_the_protocol() {
        let encoded = [base64(b""), base64(b"f"), base64(b"fo"), base64(b"foo"), base64(b"foob"), base64(b"fooba"), base64(b"foobar")];
        assert_eq!(encoded, ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYg==", "Zm9vYmE=", "Zm9vYmFy"]);
        let secret = base64(&Sha256::digest(b"passwordsalt"));
        assert_eq!(authentication("password", "salt", "challenge"), base64(&Sha256::digest(format!("{secret}challenge").as_bytes())));
        assert_eq!(authentication("password", "salt", "challenge").len(), 44);
    }
}

/// Gives the value of an environment variable that the real test needs.
fn real(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}"))
}

/// Gives GET /api/x-record, the status of the X757 RECORD DESTINATION. The plugin keeps a read for one second.
fn video_status() -> Value {
    route("/api/x-record", None)
}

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

/// The A/V record key against a real OBS (run 2026-12-31 with OBS 32.2.0 on a private display). WBS_REAL_OBS is the
/// address of its WebSocket server (ws://127.0.0.1:<port>) and WBS_REAL_OBS_PASSWORD its password. The OBS must be on
/// this computer (its file is read) and record MKV or another format that can be read while it grows. Never the OBS
/// of a show: the throwaway one is `apps/x-encode/tests/throwaway-obs.sh <folder> [port] [password]`. The test needs
/// `ffprobe` and `ffmpeg`, takes half a minute, and must run alone (it sets the environment of the process):
/// `cargo test -p ward-beck-audio-tap --test av_record_real -- --ignored --exact the_key_records_sound_and_picture_together --nocapture`.
/// WBS_REAL_KEEP=1 keeps the Broadcast WAVE and its metadata (the folder is printed).
#[test]
#[ignore = "needs a throwaway OBS on this computer (it records) and ffprobe"]
fn the_key_records_sound_and_picture_together() {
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

    // 1. the two real plugins, as the Tap plugs them. The X757 reads its far ends from the environment at its first use:
    // the gateway and the monitor at a port where nothing answers, OBS at the throwaway one.
    for name in ["WBS_MXL_SRT_GATEWAY_URL", "WBS_MXL_WEBRTC_MONITOR_URL", "WBS_MXL_WEBRTC_MONITOR_NMOS_URL"] {
        std::env::set_var(name, "http://127.0.0.1:9");
    }
    std::env::set_var("WBS_OBS_WEBSOCKET_URL", &url);
    std::env::set_var("WBS_OBS_PASSWORD", &password);
    wbs_x_encode::plug();
    wbs_sprockets::plug();
    let _ = obs::session(&url, &password, &[("StopRecord", Value::Null)]);
    wait_until("OBS answers and does not record", Duration::from_secs(20), || {
        let video = video_status();
        video["link"]["online"] == true && video["recording"] == false
    });
    let video = video_status();
    let pictures_a_second = video["video_fps"].as_f64().unwrap_or(0.0);
    println!("OBS: format {}, {pictures_a_second} pictures a second, readable while it grows: {}", video["format"], video["readable_while_recording"]);
    assert!(video["readable_while_recording"] == true && pictures_a_second > 0.0, "{video}");
    let picture_seconds = 1.0 / pictures_a_second;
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
        route("/api/sprockets", None)["av"]["phase"] == "recording" && video_status()["recording"] == true && route("/api/sprockets", None)["av"]["audio_file"].as_str().is_some_and(|file| !file.is_empty())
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
    wait_until("OBS closed its file", Duration::from_secs(20), || video_status()["recording"] == false);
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
