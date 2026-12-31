// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests, with files made here, in the folder of the test program (wbs_log gives each test program one of its own).

use crate::keeper::{After, Keeper};
use crate::pause::{take_reason, Processors, Watch};
use crate::plugin::{keeper, plug};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};
use uuid::Uuid;
use wbs_asset_ledger::ChangedList;
use wbs_audio_profile::{read_profile, Step};
use wbs_plugin::reply::Reply;

/// A folder with recordings, the state and the profiles of one Tap. It goes away with its test.
struct Place(PathBuf);

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Place {
    fn new(name: &str) -> Place {
        let folder = wbs_log::test_folder().unwrap().join(name);
        std::fs::create_dir_all(folder.join("bin")).unwrap();
        Place(folder)
    }

    fn take(&self, name: &str) -> PathBuf {
        self.0.join("bin").join(name)
    }

    fn profiles(&self) -> PathBuf {
        self.0.join("audio-profiles")
    }

    /// Starts a Tap whose first start was at `now`, when it has no queue yet.
    fn start(&self, now: SystemTime) -> (Keeper, ChangedList) {
        (Keeper::new(&self.0.join("audio-profile-queue.json"), &self.profiles(), now), ChangedList::default())
    }

    fn look(&self, tap: &mut (Keeper, ChangedList)) {
        tap.0.look(&mut tap.1, vec![self.0.join("bin")]);
    }
}

fn long_ago() -> SystemTime {
    SystemTime::now() - Duration::from_secs(86_400)
}

fn later() -> SystemTime {
    SystemTime::now() + Duration::from_secs(86_400)
}

/// Works until nothing waits. Gives the number of measurements that read audio.
fn work(tap: &(Keeper, ChangedList)) -> usize {
    let mut measured = 0;
    loop {
        let mut is_read = false;
        let after = tap.0.measure_next(&mut || {
            is_read = true;
            Step::GoOn
        });
        measured += usize::from(is_read);
        if after != After::Next {
            assert_eq!(after, After::Nothing);
            return measured;
        }
    }
}

fn status(tap: &(Keeper, ChangedList)) -> Value {
    tap.0.queue().status()
}

fn failures(tap: &(Keeper, ChangedList)) -> Vec<String> {
    tap.0.queue().lists()["failed"].as_array().unwrap().iter().map(|failed| failed["reason"].as_str().unwrap().to_string()).collect()
}

fn asset(number: u128) -> Uuid {
    Uuid::from_u128(0x019b7212_0000_7000_8000_000000000000 + number)
}

/// The audio of `seconds` of a tone in stereo, 24 bits, 48 kilohertz.
fn tone(seconds: usize, level: f64) -> Vec<u8> {
    let sample = |frame: usize| ((frame as f64 * std::f64::consts::TAU / 48.0).sin() * level * 8_388_607.0) as i32;
    (0..seconds * 48_000).flat_map(|frame| [sample(frame); 2]).flat_map(|sample| sample.to_le_bytes().into_iter().take(3)).collect()
}

fn checksum_of(audio: &[u8]) -> String {
    Sha256::digest(audio).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The start of a WAVE file whose audio has `length` bytes. Above 4 gigabytes it is an RF64 file.
fn header(length: u64) -> Vec<u8> {
    let mut bytes = if length > u64::from(u32::MAX) {
        let mut long = b"RF64\xFF\xFF\xFF\xFFWAVEds64\x1C\0\0\0".to_vec();
        long.extend((length + 72).to_le_bytes());
        long.extend(length.to_le_bytes());
        long.extend((length / 6).to_le_bytes());
        long.extend([0; 4]);
        long
    } else {
        let mut short = b"RIFF".to_vec();
        short.extend((length as u32 + 36).to_le_bytes());
        short.extend(b"WAVE");
        short
    };
    bytes.extend(b"fmt \x10\0\0\0\x01\0\x02\0\x80\xbb\0\0\0\x65\x04\0\x06\0\x18\0data");
    bytes.extend(u32::try_from(length).unwrap_or(u32::MAX).to_le_bytes());
    bytes
}

fn write_sidecar(path: &Path, asset: Uuid, audio_sha256: Option<&str>) {
    std::fs::write(format!("{}.json", path.display()), json!({"asset": {"uuid": asset, "audio_sha256": audio_sha256}}).to_string()).unwrap();
}

/// Writes a finished recording, as SPROCKETS and IMPORT leave it. Gives the checksum of its audio.
fn finish(path: &Path, asset: Uuid, audio: &[u8]) -> String {
    let checksum = checksum_of(audio);
    std::fs::write(path, [header(audio.len() as u64), audio.to_vec()].concat()).unwrap();
    write_sidecar(path, asset, Some(&checksum));
    checksum
}

#[test]
fn a_finished_recording_is_measured_one_time_and_not_changed() {
    let place = Place::new("finished");
    let mut tap = place.start(long_ago());
    let path = place.take("take.wav");
    let audio = tone(4, 0.1);
    // While it is recorded it has no checksum.
    std::fs::write(&path, [header(0), audio[..6000].to_vec()].concat()).unwrap();
    write_sidecar(&path, asset(1), None);
    place.look(&mut tap);
    assert_eq!((work(&tap), &status(&tap)["unfinished"]), (0, &json!(1)));

    let checksum = finish(&path, asset(1), &audio);
    let before = (std::fs::read(&path).unwrap(), path.metadata().unwrap().modified().unwrap());
    place.look(&mut tap);
    assert_eq!((&status(&tap)["state"], &status(&tap)["waiting"]), (&json!("waiting"), &json!(1)));
    assert_eq!(work(&tap), 1);
    assert_eq!((&status(&tap)["state"], &status(&tap)["measured"]), (&json!("idle"), &json!(1)));
    assert!((std::fs::read(&path).unwrap(), path.metadata().unwrap().modified().unwrap()) == before, "the recording is not changed");
    // What MATCH of the recording player reads: about -20 LUFS (Loudness Units relative to Full Scale) for this tone in both channels.
    let levels = read_profile(&place.profiles(), &checksum).unwrap().unwrap().stereo_levels(&checksum).unwrap();
    assert!((levels.loudness + 20.0).abs() < 0.2 && (levels.true_peak + 20.0).abs() < 0.1, "{levels:?}");

    // A new name, a copy and a restart: the audio is the same.
    std::fs::rename(&path, place.take("renamed.wav")).unwrap();
    std::fs::rename(place.take("take.wav.json"), place.take("renamed.wav.json")).unwrap();
    finish(&place.take("copy.wav"), asset(1), &audio);
    place.look(&mut tap);
    assert_eq!((work(&tap), &status(&tap)["measured"]), (0, &json!(2)));
    let mut tap = place.start(later());
    place.look(&mut tap);
    assert_eq!((work(&tap), &status(&tap)["measured"]), (0, &json!(2)));
    // Another take with the same name.
    finish(&place.take("renamed.wav"), asset(2), &tone(4, 0.2));
    place.look(&mut tap);
    assert_eq!((work(&tap), &status(&tap)["measured"]), (1, &json!(2)));
}

/// Sets the time of the last change of a recording and of its sidecar: when it was finished.
fn finished_at(path: &Path, time: SystemTime) {
    for file in [path.to_path_buf(), PathBuf::from(format!("{}.json", path.display()))] {
        std::fs::File::options().append(true).open(file).unwrap().set_modified(time).unwrap();
    }
}

/// The host learns here that a file is closed. The catalogue and the proxies are told of it one time, the oldest first, and again
/// when a part could not take it.
#[test]
fn the_catalogue_and_the_proxies_are_told_of_each_finished_recording() {
    use crate::finished::Told;
    let place = Place::new("told");
    let mut tap = place.start(long_ago());
    let told = std::sync::Mutex::new(Vec::<String>::new());
    let name = |recording: &crate::queue::Recording| recording.path.file_name().unwrap().to_string_lossy().into_owned();
    let take_all = |tap: &(Keeper, ChangedList)| {
        tap.0.tell_finished(&|recording| {
            told.lock().unwrap().push(name(recording));
            Told::Done
        });
        std::mem::take(&mut *told.lock().unwrap())
    };
    // A take that is still recorded is told to nobody.
    let growing = place.take("growing.wav");
    std::fs::write(&growing, [header(0), tone(1, 0.1)].concat()).unwrap();
    write_sidecar(&growing, asset(30), None);
    place.look(&mut tap);
    assert_eq!((take_all(&tap), &status(&tap)["to_tell"]), (vec![], &json!(0)));
    // Two finished ones, the older first, whatever their names.
    let now = SystemTime::now();
    for (file, number, seconds_ago) in [("b older.wav", 31, 100), ("a newer.wav", 32, 50)] {
        finish(&place.take(file), asset(number), &tone(1, 0.1));
        finished_at(&place.take(file), now - Duration::from_secs(seconds_ago));
    }
    place.look(&mut tap);
    assert_eq!(status(&tap)["to_tell"], json!(2));
    // The catalogue cannot answer now: nothing is lost, and the order stays.
    tap.0.tell_finished(&|_| Told::Later);
    assert_eq!(status(&tap)["to_tell"], json!(2));
    assert_eq!(take_all(&tap), ["b older.wav", "a newer.wav"]);
    assert_eq!((take_all(&tap), &status(&tap)["to_tell"]), (vec![], &json!(0)), "one time");
    // The take is finished now.
    finish(&growing, asset(30), &tone(1, 0.1));
    place.look(&mut tap);
    assert_eq!(take_all(&tap), ["growing.wav"]);
    // After a restart only the newest one is told again, which changes nothing in the catalogue.
    let mut tap = place.start(later());
    place.look(&mut tap);
    assert_eq!(take_all(&tap), ["growing.wav"]);
    // A Tap whose first start is later than the recordings tells of none: they are old, and a person registers them.
    let other = Place::new("told-old");
    finish(&other.take("old.wav"), asset(33), &tone(1, 0.1));
    let mut tap = other.start(later());
    other.look(&mut tap);
    assert_eq!((take_all(&tap), &status(&tap)["old"]), (vec![], &json!(1)));
}

#[test]
fn a_restart_goes_on_with_what_waited() {
    let place = Place::new("restart");
    let mut tap = place.start(long_ago());
    let (first, second) = (place.take("a.wav"), place.take("b.wav"));
    let checksums = [finish(&first, asset(1), &tone(4, 0.1)), finish(&second, asset(2), &tone(4, 0.2))];
    place.look(&mut tap);
    // The Tap ends inside the first measurement.
    let mut steps = 0;
    tap.0.measure_next(&mut || {
        steps += 1;
        if steps < 3 { Step::GoOn } else { Step::Stop }
    });
    assert!(steps == 3 && !place.profiles().exists());
    let tap = place.start(later());
    assert_eq!((status(&tap)["waiting"].clone(), work(&tap)), (json!(2), 2));
    assert!(checksums.iter().all(|checksum| read_profile(&place.profiles(), checksum).unwrap().is_some()));
}

#[test]
fn a_damaged_queue_is_put_aside() {
    let place = Place::new("damaged-queue");
    let file = place.0.join("audio-profile-queue.json");
    std::fs::write(&file, "{\"waiting\": [").unwrap();
    let tap = place.start(SystemTime::now());
    assert!(tap.0.queue().error.as_ref().unwrap().contains("damaged"));
    assert!(std::fs::read_to_string(&file).unwrap().contains("automatic_since"));
    assert_eq!(std::fs::read_dir(&place.0).unwrap().filter(|entry| entry.as_ref().unwrap().file_name().to_str().unwrap().contains("damaged-")).count(), 1);
}

#[test]
fn old_recordings_wait_until_somebody_asks() {
    let place = Place::new("old");
    for number in 1..=3 {
        finish(&place.take(&format!("{number}.wav")), asset(number), &tone(1, 0.1 * number as f64));
    }
    let foreign = place.take("foreign.wav");
    std::fs::write(&foreign, [header(288_000), tone(1, 0.05)].concat()).unwrap();
    let mut tap = place.start(later());
    place.look(&mut tap);
    assert_eq!((work(&tap), &status(&tap)["old"], &status(&tap)["unfinished"]), (0, &json!(3), &json!(1)));
    assert_eq!(tap.0.queue().ask_for(|recording| recording.asset == Some(asset(2))), Some(json!({"queued": 1, "measured": 0})));
    assert_eq!(tap.0.queue().files_of(asset(2)).unwrap()["files"][0]["state"], "waiting");
    assert_eq!((work(&tap), &status(&tap)["old"]), (1, &json!(2)));
    assert_eq!(tap.0.queue().ask_for(|recording| recording.asset == Some(asset(2))), Some(json!({"queued": 0, "measured": 1})));
    assert_eq!(tap.0.queue().ask_for(|recording| recording.asset == Some(asset(9))), None);
    assert_eq!(tap.0.queue().ask_for_old(), json!({"queued": 2}));
    assert_eq!(tap.0.queue().stop(), json!({"removed": 2}));
    assert_eq!(tap.0.queue().ask_for_old(), json!({"queued": 2}));
    assert_eq!((work(&tap), &status(&tap)["old"]), (2, &json!(0)));
    // A file of another machine has no checksum. It is measured when somebody asks, and not again after a restart.
    tap.0.queue().ask_for(|recording| recording.path == foreign);
    assert_eq!((work(&tap), &status(&tap)["measured"]), (1, &json!(4)));
    let mut tap = place.start(later());
    place.look(&mut tap);
    assert_eq!(tap.0.queue().ask_for(|recording| recording.path == foreign), Some(json!({"queued": 0, "measured": 1})));
}

#[test]
fn damaged_and_silent_files() {
    let place = Place::new("damaged");
    let mut tap = place.start(long_ago());
    let silent = finish(&place.take("silent.wav"), asset(1), &vec![0; 288_000]);
    let audio = tone(2, 0.1);
    let short = place.take("short.wav");
    finish(&short, asset(2), &audio);
    std::fs::File::options().write(true).open(&short).unwrap().set_len(300_000).unwrap();
    let changed = place.take("changed.wav");
    finish(&changed, asset(3), &audio);
    let mut file = std::fs::File::options().write(true).open(&changed).unwrap();
    file.seek(SeekFrom::Start(10_000)).unwrap();
    file.write_all(b"flipped").unwrap();
    let nothing = place.take("nothing.wav");
    std::fs::write(&nothing, "no audio at all").unwrap();
    write_sidecar(&nothing, asset(4), Some(&"0".repeat(64)));
    std::fs::write(place.take("torn.wav.json"), "{").unwrap();
    std::fs::write(place.take("torn.wav"), "").unwrap();
    place.look(&mut tap);
    assert_eq!(work(&tap), 4);
    // Silence is measured, and MATCH is told that it has no loudness.
    assert!(read_profile(&place.profiles(), &silent).unwrap().unwrap().stereo_levels(&silent).is_err());
    let reasons = failures(&tap);
    assert_eq!(reasons.len(), 3, "{reasons:?}");
    for reason in ["another checksum; ", "another checksum", "not a WAVE file"] {
        assert!(reasons.iter().any(|told| told.contains(reason)), "{reason}: {reasons:?}");
    }
    assert_eq!(std::fs::read_dir(place.profiles()).unwrap().count(), 1, "no profile under a wrong checksum");
    assert_eq!((&status(&tap)["failed"], &status(&tap)["unread"]), (&json!(3), &json!(1)));

    // A failure is not tried again by itself, also not after a restart; when the file changes or somebody asks, it is.
    let mut tap = place.start(later());
    place.look(&mut tap);
    assert_eq!((work(&tap), failures(&tap).len()), (0, 3));
    tap.0.queue().ask_for(|recording| recording.path == nothing);
    assert_eq!((work(&tap), failures(&tap).len()), (1, 3));
    drop(tap);
    let mut state: Value = serde_json::from_slice(&std::fs::read(place.0.join("audio-profile-queue.json")).unwrap()).unwrap();
    state["automatic_since"] = json!(0);
    std::fs::write(place.0.join("audio-profile-queue.json"), state.to_string()).unwrap();
    let mut tap = place.start(later());
    finish(&short, asset(2), &audio);
    place.look(&mut tap);
    assert_eq!((work(&tap), failures(&tap).len()), (1, 2));
}

#[test]
fn a_profile_that_cannot_be_stored_waits_and_is_told() {
    let place = Place::new("full");
    let mut tap = place.start(long_ago());
    finish(&place.take("take.wav"), asset(1), &tone(1, 0.1));
    std::fs::write(place.profiles(), "a file in the place of the folder").unwrap();
    place.look(&mut tap);
    assert_eq!(tap.0.measure_next(&mut || Step::GoOn), After::Trouble);
    assert_eq!((&status(&tap)["waiting"], &status(&tap)["failed"], status(&tap)["error"].is_string()), (&json!(1), &json!(0), true));
    std::fs::remove_file(place.profiles()).unwrap();
    assert_eq!((work(&tap), &status(&tap)["error"]), (1, &Value::Null));
}

#[test]
fn a_file_that_is_finished_while_it_is_read_is_measured_as_it_is_then() {
    let place = Place::new("written");
    let mut tap = place.start(long_ago());
    let path = place.take("take.wav");
    std::fs::write(&path, [header(576_000), tone(2, 0.1)].concat()).unwrap();
    place.look(&mut tap);
    tap.0.queue().ask_for(|recording| recording.path == path);
    let Place(folder) = &place;
    let (keeper, list) = &mut tap;
    let mut checksum = None;
    let after = keeper.measure_next(&mut || {
        if checksum.is_none() {
            checksum = Some(finish(&path, asset(1), &tone(3, 0.1)));
            keeper.look(list, vec![folder.join("bin")]);
        }
        Step::GoOn
    });
    assert_eq!((after, failures(&tap).len(), work(&tap)), (After::Next, 0, 1));
    assert!(read_profile(&place.profiles(), &checksum.unwrap()).unwrap().is_some());
}

#[test]
fn a_take_and_a_busy_computer_hold_it_back() {
    assert_eq!(take_reason(&json!({"state": "off", "av": {"running": false}})), None);
    assert_eq!(take_reason(&json!({"state": "wait", "av": {"running": false}})), None);
    assert!(take_reason(&json!({"state": "roll", "av": {"running": false}})).unwrap().contains("SPROCKETS"));
    assert!(take_reason(&json!({"state": "off", "av": {"running": true}})).unwrap().contains("picture"));
    let before = Processors::parse("cpu  100 50 100 700 50 0 0 0 0 0\ncpu0 1 2 3").unwrap();
    // 60 of 100 parts are other work, 30 are work at a low priority, 10 are rest.
    let now = Processors::parse("cpu  150 80 105 705 55 2 3 0 0 0").unwrap();
    assert!((now.share_since(before) - 0.6).abs() < 1e-9);
    assert_eq!(Processors::parse("intr 5"), None);
}

/// SPROCKETS in the place of the real one.
struct Sprockets;

static IS_ROLLING: AtomicBool = AtomicBool::new(true);

impl wbs_plugin::Plugin for Sprockets {
    fn name(&self) -> &'static str {
        "sprockets"
    }

    fn get(&self, path: &str, _query: &str) -> Option<wbs_plugin::RouteResult> {
        let state = if IS_ROLLING.load(Ordering::Relaxed) { "roll" } else { "off" };
        (path == "/api/sprockets").then(|| Ok(wbs_plugin::json_reply(&json!({"state": state, "av": {"running": false}}))))
    }
}

/// Waits until `is_so`, at most 30 seconds.
fn wait_until(what: &str, is_so: impl Fn() -> bool) {
    let started = std::time::Instant::now();
    while !is_so() {
        assert!(started.elapsed() < Duration::from_secs(30), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The thread as the Tap runs it, with the folders from the settings of SPROCKETS. Only the looks come faster.
#[test]
fn the_thread_finds_a_take_waits_for_the_end_of_another_one_and_measures() {
    wbs_plugin::register(&Sprockets);
    let place = Place::new("thread");
    std::fs::write(wbs_log::log_path().with_file_name("sprockets.json"), json!({"folder": place.take("")}).to_string()).unwrap();
    let keeper: &'static Keeper = Box::leak(Box::new(place.start(long_ago()).0));
    std::thread::spawn(|| keeper.run(Duration::from_millis(100), Watch::new(|| None)));
    let first = finish(&place.take("first.wav"), asset(1), &tone(2, 0.1));
    wait_until("it waits for the take", || keeper.queue().status()["state"] == "paused");
    // A file that is finished while the first one waits is seen.
    let second = finish(&place.take("second.wav"), asset(2), &tone(2, 0.2));
    wait_until("the second file is seen", || keeper.queue().status()["waiting"] == 1);
    assert!(keeper.queue().status()["paused"].as_str().unwrap().contains("records a take") && !place.profiles().exists());
    IS_ROLLING.store(false, Ordering::Relaxed);
    wait_until("both are measured", || keeper.queue().status()["measured"] == 2);
    assert!([first, second].iter().all(|checksum| read_profile(&place.profiles(), checksum).unwrap().is_some()));
    assert_eq!(keeper.queue().status()["state"], "idle");
}

/// Sends a request to the plugin. Gives the status and the answer.
fn send(method: &str, text: &str) -> (u16, Value) {
    static PLUGGED: std::sync::Once = std::sync::Once::new();
    PLUGGED.call_once(plug);
    let path = "/api/audio-profiles";
    let result = if method == "GET" { wbs_plugin::route_get(path, text) } else { wbs_plugin::route_post(path, text) };
    match result.unwrap().unwrap() {
        Reply::Json(status, body) => (status, serde_json::from_slice(&body).unwrap()),
        _ => panic!("not JSON"),
    }
}

#[test]
fn the_routes() {
    let place = Place::new("routes");
    let path = place.take("take.wav");
    finish(&path, asset(1), &tone(1, 0.1));
    let old = SystemTime::now() - Duration::from_secs(86_400);
    for name in ["take.wav", "take.wav.json"] {
        std::fs::File::options().write(true).open(place.take(name)).unwrap().set_modified(old).unwrap();
    }
    assert_eq!(send("GET", "").1["state"], "idle");
    keeper().look(&mut ChangedList::default(), vec![place.0.join("bin")]);
    let (_, answer) = send("GET", "");
    assert!(answer["old"] == 1 && !answer.to_string().contains("take.wav"), "the numbers have no paths: {answer}");
    assert_eq!(send("GET", &format!("uuid={}", asset(1))).1, json!({"files": [{"path": path, "state": "old", "reason": null}]}));
    assert_eq!(send("POST", &json!({"action": "measure", "path": path}).to_string()), (200, json!({"queued": 1, "measured": 0})));
    assert_eq!(send("GET", "list=1").1["waiting"], json!([{"path": path, "uuid": asset(1), "asked": true}]));
    assert_eq!(send("POST", r#"{"action": "stop"}"#), (200, json!({"removed": 1})));
    assert_eq!(send("POST", r#"{"action": "measure_old"}"#), (200, json!({"queued": 1})));
    for (body, expected) in [
        (json!({"action": "measure", "path": "/etc/passwd"}), 404),
        (json!({"action": "measure", "uuid": asset(5)}), 404),
        (json!({"action": "measure"}), 400),
        (json!({"action": "measure", "uuid": asset(1), "path": path}), 400),
        (json!({"action": "delete"}), 400),
        (json!({}), 400),
    ] {
        assert_eq!(send("POST", &body.to_string()).0, expected, "{body}");
    }
    assert_eq!((send("GET", "uuid=x").0, send("GET", &format!("uuid={}", asset(5))).0), (400, 404));
}

/// About 4.4 gigabytes of audio, most of it a hole in the file. `cargo test --release -p wbs-audio-profiles -- --ignored`
#[test]
#[ignore = "it reads 4.4 gigabytes: run it with --release"]
fn a_recording_above_4_gigabytes() {
    let place = Place::new("long");
    let mut tap = place.start(long_ago());
    let path = place.take("long.wav");
    let length = 4_400_000_000 / 6 * 6;
    let end = tone(2, 0.1);
    let mut file = std::fs::File::create(&path).unwrap();
    file.write_all(&header(length)).unwrap();
    file.seek(SeekFrom::Current((length - end.len() as u64) as i64)).unwrap();
    file.write_all(&end).unwrap();
    let mut checksum = Sha256::new();
    let hole = vec![0; 1 << 20];
    let mut left = length - end.len() as u64;
    while left > 0 {
        let count = left.min(hole.len() as u64);
        checksum.update(&hole[..count as usize]);
        left -= count;
    }
    checksum.update(&end);
    let checksum: String = checksum.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    write_sidecar(&path, asset(1), Some(&checksum));
    place.look(&mut tap);
    assert_eq!((work(&tap), failures(&tap)), (1, Vec::<String>::new()));
    let profile = read_profile(&place.profiles(), &checksum).unwrap().unwrap();
    assert!(profile.damage.is_empty() && profile.file.frame_count == length / 6, "{:?}", profile.damage);
    // The sound is behind the first 4 gigabytes.
    assert!((profile.stereo_levels(&checksum).unwrap().true_peak + 20.0).abs() < 0.1);
}
