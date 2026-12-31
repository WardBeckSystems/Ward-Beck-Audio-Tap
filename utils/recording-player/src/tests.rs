// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The players against real files of the SPROCKETS writer, with a stand-in for the flows and a clock that the test moves.

mod allocation;
mod clips;
mod compared;
mod files;
mod matched;
mod sound;
mod trouble;

use crate::reading::{Reading, Step};
use crate::{AudioSide, Bank, Output, PlayerStatus, Refused, Request, Settings, MOST_BLOCK};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use uuid::Uuid;

/// The bin of SPROCKETS in this test program: the default folder of a home that is a new folder.
fn bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let home = std::env::temp_dir().join(format!("wbs-recording-player-{}", std::process::id()));
        // Before the first use of SPROCKETS: it must never look at the recordings of the user.
        for name in ["HOME", "USERPROFILE", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME"] {
            std::env::set_var(name, &home);
        }
        std::env::set_var("USER", "nobody-of-this-test");
        let bin = home.join("Recordings").join("WBS Sprockets");
        std::fs::create_dir_all(&bin).unwrap();
        bin
    })
}

/// Gives a name that no other test has.
fn new_name(name: &str) -> String {
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    format!("{name} {}", NUMBER.fetch_add(1, Ordering::Relaxed))
}

/// Gives the sample of `track` (the first is 0) at `position`: each sample of a take is another number.
fn sample(track: usize, position: u64) -> f64 {
    whole(track, position) as f64 / 8_388_608.0
}

fn whole(track: usize, position: u64) -> i32 {
    ((position * 4 + track as u64) % (1 << 23)) as i32 - (1 << 22)
}

fn bytes_of(samples: impl Iterator<Item = i32>) -> Vec<u8> {
    samples.flat_map(|sample| { let [first, second, third, _] = sample.to_le_bytes(); [first, second, third] }).collect()
}

/// Writes a finished file with the header of SPROCKETS, and gives its path and its identifier.
fn write_take(folder: &Path, name: &str, track_count: usize, audio: &[u8]) -> (PathBuf, Uuid) {
    static NUMBER: AtomicU64 = AtomicU64::new(1);
    let identifier = Uuid::from_u128(0x1111_0000_0000_7000_8000_0000_0000_0000 + u128::from(NUMBER.fetch_add(1, Ordering::Relaxed)));
    let tracks: Vec<String> = (1..=track_count).map(|track| format!("TRACK {track}")).collect();
    let header = wbs_sprockets::broadcast_wave_header(&tracks, 48_000 * 3600, "2026-12-31", "01:00:00:00", "100", &identifier);
    let mut file = header.bytes.clone();
    let mut put = |place: u64, bytes: &[u8]| file[place as usize..place as usize + bytes.len()].copy_from_slice(bytes);
    let checksum: String = Sha256::digest(audio).iter().map(|byte| format!("{byte:02x}")).collect();
    put(4, &((header.bytes.len() + audio.len() + audio.len() % 2 - 8) as u32).to_le_bytes());
    put(header.size_at, &(audio.len() as u32).to_le_bytes());
    put(header.checksum_at, checksum.as_bytes());
    file.extend_from_slice(audio);
    file.resize(file.len() + audio.len() % 2, 0);
    let path = folder.join(format!("{}.wav", new_name(name)));
    std::fs::write(&path, file).unwrap();
    (path, identifier)
}

/// Lets the writer of SPROCKETS make a finished recording with `audio`. Gives its path and its identifier.
fn record_audio(track_count: usize, audio: &[u8]) -> (PathBuf, Uuid) {
    let (source, identifier) = write_take(bin(), "source", track_count, audio);
    let made = wbs_sprockets::derive(json!({"uuid": identifier.to_string(), "make": "export"}).as_object().unwrap()).unwrap();
    std::fs::remove_file(source).unwrap();
    (made["path"].as_str().unwrap().into(), made["uuid"].as_str().unwrap().parse().unwrap())
}

/// A recording of `frame_count` frames in which each sample is another number.
fn record(track_count: usize, frame_count: u64) -> (PathBuf, Uuid) {
    record_audio(track_count, &bytes_of((0..frame_count).flat_map(|position| (0..track_count).map(move |track| whole(track, position)))))
}

/// Takes the protection of a finished file away, as somebody who changes it would.
fn unprotect(path: &Path) {
    let mut permissions = std::fs::metadata(path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(path, permissions).unwrap();
}

/// What each output was given: the frames of its two channels, one after the other in time.
#[derive(Default)]
struct Heard {
    places: Vec<Vec<[f64; 2]>>,
    next: Vec<u64>,
    /// False: count nothing, take no memory.
    keeps: bool,
}

impl Output for Heard {
    fn write(&mut self, place: usize, at: u64, channels: &[Vec<f64>]) {
        assert!(self.next[place] == 0 || self.next[place] <= at, "a block goes back in time");
        self.next[place] = at + channels[0].len() as u64;
        if self.keeps {
            self.places[place].extend(channels[0].iter().zip(&channels[1]).map(|(left, right)| [*left, *right]));
        }
    }
}

thread_local! {
    static NOW: Cell<u64> = const { Cell::new(0) };
}

/// A bank whose threads are steps of the test.
struct Rig {
    bank: Arc<Bank>,
    audio: AudioSide,
    readings: Vec<Reading>,
    heard: Heard,
    passes: usize,
}

const PLAYERS: usize = 3;

fn settings(clock: fn() -> u64) -> Settings {
    let folders = [bin().to_path_buf()];
    Settings { player_count: PLAYERS, channel_count: 2, clock, locate: Box::new(move |identifier| Ok(wbs_sprockets::find(identifier, &folders))), profiles: bin().join("profiles") }
}

impl Rig {
    fn new() -> Rig {
        NOW.set(80_000_000_000_000);
        let (bank, audio) = Bank::new(settings(|| NOW.get()));
        let readings = (0..PLAYERS).map(|number| bank.reading(number)).collect();
        let heard = Heard { places: vec![Vec::new(); PLAYERS + 1], next: vec![0; PLAYERS + 1], keeps: true };
        Rig { bank, audio, readings, heard, passes: 0 }
    }

    /// Reads until there is nothing to read or a read fails.
    fn read(&mut self) {
        for reading in &mut self.readings {
            loop {
                match reading.step() {
                    Step::Read => {}
                    Step::Tell => {
                        self.bank.settle();
                        if self.bank.status().players.iter().any(|player| player.state == "failed") {
                            break;
                        }
                    }
                    Step::Idle | Step::Failed => break,
                }
            }
        }
    }

    /// Does passes until the clock has gone `frame_count` samples. The blocks have many sizes.
    fn pass(&mut self, frame_count: u64) {
        let end = NOW.get() + frame_count;
        while NOW.get() < end {
            let block = [480, 37, 1024, 1, 960][self.passes % 5].min(end - NOW.get());
            self.passes += 1;
            NOW.set(NOW.get() + block);
            while self.audio.pass(NOW.get(), &mut self.heard) == MOST_BLOCK {}
        }
    }

    /// Plays `frame_count` samples, with the reading thread in time.
    fn run(&mut self, frame_count: u64) {
        let mut left = frame_count;
        while left > 0 {
            let part = left.min(4_000);
            self.read();
            self.pass(part);
            left -= part;
        }
        self.read();
    }

    /// Runs over the time from an order to its sound, and forgets what was heard before.
    fn load(&mut self, player: usize, request: &Request) {
        self.bank.load(player, request).unwrap();
        self.read();
    }

    /// Gives what was heard at `place` since the last call.
    fn take(&mut self, place: usize) -> Vec<[f64; 2]> {
        std::mem::take(&mut self.heard.places[place])
    }

    fn forget(&mut self) {
        self.heard.places.iter_mut().for_each(Vec::clear);
    }

    fn player(&self, player: usize) -> PlayerStatus {
        self.bank.status().players[player - 1].clone()
    }
}

/// Cuts the silence off at the start and the end.
fn sounding(frames: &[[f64; 2]]) -> &[[f64; 2]] {
    let is_sound = |frame: &[f64; 2]| *frame != [0.0; 2];
    let Some(first) = frames.iter().position(is_sound) else { return &[] };
    &frames[first..=frames.iter().rposition(is_sound).unwrap()]
}

/// Gives the samples `positions` of a take of two tracks.
fn stereo(positions: impl IntoIterator<Item = u64>) -> Vec<[f64; 2]> {
    positions.into_iter().map(|position| [sample(0, position), sample(1, position)]).collect()
}

/// Fails with the first difference, not with a page of numbers.
#[track_caller]
fn assert_same(heard: &[[f64; 2]], expected: &[[f64; 2]]) {
    if let Some(place) = (0..heard.len().min(expected.len())).find(|place| heard[*place] != expected[*place]) {
        panic!("frame {place} is {:?}, not {:?}", heard[place], expected[place]);
    }
    assert_eq!(heard.len(), expected.len(), "another number of frames");
}

fn reason(result: Result<(), Refused>) -> String {
    result.unwrap_err().to_string()
}
