// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The players of finished recordings through their route, with the route of SPROCKETS that finds the recordings, files that
//! its writer made, and real flows. It starts no Tap.
//!
//! Why here: a plugin does not depend on another one, and the host has them all. The players are one for each program, so
//! the first test has everything that needs them. The files in other forms, slow disks and changed files are in the tests
//! of utils/recording-player.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use wbs_mxl::{media_now, MxlFlow};
use wbs_pass_proof::{watch, Counting, Found};
use wbs_plugin::reply::Reply;
use wbs_recording_player::{Bank, Output, Request, Settings};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const ROUTE: &str = "/api/recording-player";

fn read(reply: Option<wbs_plugin::RouteResult>) -> (u16, Value) {
    let Some(Ok(Reply::Json(status, body))) = reply else { panic!("no JSON (JavaScript Object Notation) answer") };
    (status, serde_json::from_slice(&body).unwrap())
}

fn post(body: Value) -> (u16, Value) {
    read(wbs_plugin::route_post(ROUTE, &body.to_string()))
}

#[track_caller]
fn done(body: Value) -> Value {
    let (status, answer) = post(body);
    assert_eq!(status, 200, "{answer}");
    answer
}

/// Each sample of the take is another number.
fn whole(position: u64) -> i32 {
    position as i32 * 4 - (1 << 22)
}

fn bytes_of(positions: std::ops::Range<u64>) -> Vec<u8> {
    positions.flat_map(|position| { let [first, second, third, _] = whole(position).to_le_bytes(); [first, second, third] }).collect()
}

/// What the player gives for `position` of the take.
fn sample(position: u64) -> f32 {
    (f64::from(whole(position)) / 8_388_608.0) as f32
}

/// The bin of SPROCKETS in a home that is a new folder. Every test asks for it first: nothing may look at the recordings,
/// the settings or the rings of the user.
fn bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let home = std::env::temp_dir().join(format!("wbs-recording-route-{}", std::process::id()));
        for name in ["HOME", "USERPROFILE", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "WBS_SHM_BASE", "WBS_AUDIO_PROFILE_DIR"] {
            std::env::set_var(name, home.join(name));
        }
        std::env::set_var("USER", "nobody-of-this-test");
        let bin = home.join("HOME").join("Recordings").join("WBS Sprockets");
        std::fs::create_dir_all(&bin).unwrap();
        bin
    })
}

/// Puts a file with the header of SPROCKETS in the bin, as the source for its writer.
fn write_source(identifier: uuid::Uuid, audio: &[u8]) -> (PathBuf, wbs_sprockets::WaveHeader) {
    let header = wbs_sprockets::broadcast_wave_header(&["ONE".into()], 48_000 * 3600, "2026-12-31", "01:00:00:00", "100", &identifier);
    let mut file = header.bytes.clone();
    file[header.size_at as usize..][..4].copy_from_slice(&(audio.len() as u32).to_le_bytes());
    let checksum: String = Sha256::digest(audio).iter().map(|byte| format!("{byte:02x}")).collect();
    file[header.checksum_at as usize..][..64].copy_from_slice(checksum.as_bytes());
    file.extend(audio);
    let path = bin().join(format!("source {identifier}.wav"));
    std::fs::write(&path, file).unwrap();
    (path, header)
}

/// Lets the writer of SPROCKETS make a file from another one, by its route.
fn make(request: Value) -> Value {
    let (status, made) = read(wbs_plugin::route_post("/api/sprockets/asset", &request.to_string()));
    assert_eq!(status, 200, "{made}");
    made
}

/// Runs the players in real time. Each pass is watched.
///
/// `clock` is the sample until which they ran. It goes on in steps of 100 milliseconds at most: a busy computer that holds
/// this test up is then no stall of the audio thread, which the players would count and leave a gap for. The rings are not
/// locked to the real clock for the same reason.
fn play_for(worker: &mut wbs_recording_player_app::FlowWorker, clock: &mut u64, milliseconds: u64) {
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(milliseconds) || *clock + 4_800 < media_now(48_000) {
        *clock = media_now(48_000).min(*clock + 4_800);
        let found = watch(|| {
            worker.pass_at(*clock);
        });
        assert_eq!(found, Found::NOTHING, "a pass with real flows");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The last `count` samples of the first channel that were written.
fn tail(flow: &MxlFlow, count: usize) -> Vec<f32> {
    let start = (flow.write_head() + flow.buffer_length - count) % flow.buffer_length;
    flow.read_planar(start, count).swap_remove(0)
}

fn sounding(samples: &[f32]) -> &[f32] {
    let first = samples.iter().position(|sample| *sample != 0.0).expect("there is sound");
    &samples[first..=samples.iter().rposition(|sample| *sample != 0.0).unwrap()]
}

#[test]
fn a_recording_is_played_to_its_flow_by_its_identifier() {
    let home = bin().ancestors().nth(3).unwrap();
    wbs_recording_player_app::plug();
    let unknown = uuid::Uuid::from_u128(99).to_string();
    let (status, answer) = post(json!({"action": "load", "player": 1, "uuid": unknown}));
    assert_eq!((status, answer["error"].as_str().unwrap().contains("SPROCKETS, which finds the recordings, does not answer")), (409, true), "{answer}");
    // SPROCKETS is registered, not started: it has its routes and no audio thread.
    wbs_sprockets::plug();
    let source = uuid::Uuid::from_u128(1);
    write_source(source, &bytes_of(0..200_000));
    let export = |first: u64| make(json!({"uuid": source.to_string(), "make": "export", "first_sample": first}))["uuid"].as_str().unwrap().to_string();
    let (take, later) = (export(0), export(30_000));
    let flac = make(json!({"uuid": take, "make": "flac"}))["files"][0]["uuid"].clone();

    let mut worker = wbs_recording_player_app::worker().unwrap();
    assert!(wbs_recording_player_app::worker().is_none(), "there is one");
    wbs_recording_player_app::bank().start_reading().unwrap();
    assert!(wbs_mxl::engine().shared_memory_base_folder().starts_with(home.to_str().unwrap()), "never the rings of a running Tap");
    for flow in worker.flows() {
        flow.birth();
        flow.set_clock_locked(false);
    }

    // What is refused, and how.
    for (body, status, reason) in [
        (json!({"action": "load", "player": 1, "uuid": unknown}), 404, "no file with this identifier"),
        (json!({"action": "load", "player": 9, "uuid": take}), 404, "no player 9"),
        (json!({"action": "load", "player": 1, "uuid": take, "tracks": [2]}), 409, "no track 2"),
        (json!({"action": "load", "player": 1, "uuid": flac}), 409, "FLAC"),
        (json!({"action": "load", "player": 1}), 400, "name a recording"),
        (json!({"action": "load", "player": 1, "uuid": take, "speed": 2}), 400, "speed"),
        (json!({"action": "load", "player": 1, "clip": {"schema": "wbs-virtual-clip/9"}}), 400, "newer"),
        (json!({"action": "loop", "players": [1], "first_sample": 3}), 400, "first_sample and last_sample"),
        (json!({"action": "play", "players": [1]}), 409, "player 1 is empty"),
        (json!({"action": "fly"}), 400, "fly"),
    ] {
        let (found, answer) = post(body.clone());
        assert!(found == status && answer["error"].as_str().unwrap().contains(reason), "{body}: {found} {answer}");
    }

    let mut clock = media_now(48_000);
    done(json!({"action": "load", "player": 1, "uuid": take, "first_sample": 1_000, "check_audio": true}));
    let clip = json!({"schema": "wbs-virtual-clip/1", "uuid": uuid::Uuid::from_u128(7).to_string(), "sample_rate": 48_000, "pieces": [
        {"source": {"kind": "asset", "uuid": take, "sample_rate": 48_000}, "first_sample": 1_000, "last_sample": 80_999, "tracks": [1]}]});
    done(json!({"action": "load", "player": 2, "clip": clip}));
    done(json!({"action": "compare", "players": [1, 2]}));
    let answer = done(json!({"action": "match", "on": true}));
    assert_eq!((&answer["players"][0]["match"]["state"], &answer["players"][0]["match"]["reason"]), (&json!("not measured"), &json!("the recording was not measured yet")));
    assert_eq!((&answer["players"][0]["flow"], &answer["compare_flow"]), (&json!("wbs-recording-1"), &json!("wbs-recording-compare")));
    done(json!({"action": "play", "players": [1, 2]}));

    play_for(&mut worker, &mut clock, 500);
    done(json!({"action": "choose", "player": 2}));
    play_for(&mut worker, &mut clock, 500);
    let answer = read(wbs_plugin::route_get(ROUTE, "")).1;
    assert_eq!((&answer["players"][0]["state"], &answer["players"][0]["late_samples"], &answer["stalls"]), (&json!("playing"), &json!(0), &json!(0)), "{answer}");
    assert_eq!((&answer["compare"]["aligned"], &answer["compare"]["distance"], &answer["compare"]["chosen"]), (&json!(true), &json!(-1_000), &json!(2)));

    let flows = worker.flows();
    let heard: Vec<Vec<f32>> = [0, 1, 4].iter().map(|place| tail(&flows[*place], 60_000)).collect();
    let first = sounding(&heard[0]);
    assert!(first.len() > 20_000, "{}", first.len());
    for (position, heard) in (1_000..).zip(first) {
        assert_eq!(*heard, sample(position), "position {position}");
    }
    assert_eq!(heard[0], heard[1], "the clip and the recording, at one sample of the clock");
    assert!(heard[0].iter().zip(&heard[2]).all(|(alone, compared)| (alone - compared).abs() < 1e-6), "the switch has no gap");
    // The first sample was at a place of the media clock that both flows share.
    assert_eq!(flows[0].write_head(), flows[1].write_head());

    // Both to a place, while they play, and round a loop.
    done(json!({"action": "loop", "players": [1, 2], "first_sample": 50_000, "last_sample": 59_999}));
    done(json!({"action": "seek", "places": [{"player": 1, "sample": 49_000}, {"player": 2, "sample": 49_000}]}));
    // The fade of the old place.
    play_for(&mut worker, &mut clock, 20);
    let moved_at = worker.flows()[0].write_head();
    play_for(&mut worker, &mut clock, 1_000);
    let flow = &worker.flows()[0];
    let since = (flow.write_head() + flow.buffer_length - moved_at) % flow.buffer_length;
    let heard = tail(flow, since);
    let heard = sounding(&heard);
    assert!(heard.len() > 21_000, "two turns: {}", heard.len());
    for (sample_heard, position) in heard.iter().zip((49_000..50_000).chain((50_000..60_000).cycle())) {
        assert_eq!(*sample_heard, sample(position), "position {position}");
    }
    done(json!({"action": "stop", "players": [1, 2]}));
    play_for(&mut worker, &mut clock, 50);

    // Two files of one take, by their timecode.
    done(json!({"action": "load", "player": 1, "uuid": take}));
    done(json!({"action": "load", "player": 2, "uuid": later}));
    done(json!({"action": "seek", "places": [{"player": 1, "sample": 40_000}]}));
    let answer = done(json!({"action": "align", "players": [1, 2]}));
    assert_eq!((&answer["players"][0]["position"], &answer["players"][1]["position"]), (&json!(40_000), &json!(10_000)));
    done(json!({"action": "play", "players": [1, 2]}));
    play_for(&mut worker, &mut clock, 500);
    let heard = [0, 1].map(|place| tail(&worker.flows()[place], 12_000));
    assert_eq!(heard[0], heard[1]);
    assert!(sounding(&heard[0]).len() > 5_000);
    let answer = done(json!({"action": "unload", "players": [1, 2]}));
    assert_eq!(answer["players"][0]["state"], "empty");
    wbs_recording_player_app::bank().close();
}

/// Keeps what the first player gives.
struct Kept(Vec<f32>);

impl Output for Kept {
    fn write(&mut self, place: usize, _at: u64, channels: &[Vec<f64>]) {
        if place == 0 {
            self.0.extend(channels[0].iter().map(|sample| *sample as f32));
        }
    }
}

/// A file above 4 gigabytes (RF64) that the SPROCKETS writer made, played at its end.
#[test]
#[ignore = "it writes 4.8 gigabytes"]
fn a_long_file_of_the_sprockets_writer_is_played() {
    let identifier = uuid::Uuid::from_u128(2);
    let (source, header) = write_source(identifier, &[]);
    let (frame_count, start) = (1_600_000_000u64, header.bytes.len() as u64);
    let size = frame_count * 3;
    // The source has a hole of silence, so only the file that the writer makes takes room. The last second has sound.
    let mut file = File::options().read(true).write(true).open(&source).unwrap();
    let mut change = |place: u64, bytes: &[u8]| {
        file.seek(SeekFrom::Start(place)).unwrap();
        file.write_all(bytes).unwrap();
    };
    change(start + size - 48_000 * 3, &bytes_of(0..48_000));
    let mut long_start = b"RF64\xff\xff\xff\xffWAVEds64\x1c\0\0\0".to_vec();
    for number in [start + size - 8, size, frame_count] {
        long_start.extend(number.to_le_bytes());
    }
    change(0, &long_start);
    change(header.size_at, &u32::MAX.to_le_bytes());
    let identity = wbs_sprockets::read_identity(&source).unwrap();
    change(header.checksum_at, wbs_sprockets::audio_checksum(&source, &identity).unwrap().as_bytes());
    let made = wbs_sprockets::derive(json!({"uuid": identifier.to_string(), "make": "export"}).as_object().unwrap()).unwrap();
    let path = PathBuf::from(made["path"].as_str().unwrap());
    let mut form = [0; 4];
    File::open(&path).unwrap().read_exact(&mut form).unwrap();
    assert_eq!((&form, std::fs::metadata(&path).unwrap().len() > 4 << 30), (b"RF64", true));

    let locate = |identifier| Ok(wbs_sprockets::find(identifier, &[bin().to_path_buf()]));
    let (bank, mut audio) = Bank::new(Settings { player_count: 1, channel_count: 2, clock: || media_now(48_000), locate: Box::new(locate), profiles: bin().join("profiles") });
    bank.start_reading().unwrap();
    bank.load(1, &Request { check_audio: true, ..Request::recording(made["uuid"].as_str().unwrap().parse().unwrap()) }).unwrap();
    bank.seek(&[(1, frame_count - 40_000)]).unwrap();
    bank.play(&[1]).unwrap();
    let mut kept = Kept(Vec::new());
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(2) {
        audio.pass(media_now(48_000), &mut kept);
        std::thread::sleep(Duration::from_millis(5));
    }
    bank.close();
    let expected: Vec<f32> = (8_000..48_000).map(sample).collect();
    assert!(sounding(&kept.0) == expected, "the last 40000 samples");
    for path in [source, path] {
        std::fs::remove_file(path).unwrap();
    }
}
