// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The stop of the Tap ends its sACN (streaming Architecture for Control Networks) streams: on SIGTERM (signal
//! terminate) each active universe gets three packets with "stream terminated" (options bit 0x40), and nothing after.
//! Both exit paths are run: one process for each bucket (`--rack`, and the split Tap with its supervisor), and the
//! whole Tap in one process.
//!
//! Why: without them the lights hold the last colour until the receiver's time-out (Ward-Beck-Audio-Tap#120).
//!
//! No lighting traffic leaves the computer: each sender is set to one loopback address (unicast, discovery too).

#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The options bit of "stream terminated" (ANSI (American National Standards Institute) E1.31 §6.2.6).
const TERMINATED: u8 = 0x40;
/// The universes that the test settings make active: METERS AS sACN sends 1, LIGHTING sends a universe a floor.
const METER_UNIVERSES: [u16; 1] = [1];
const LIGHTING_UNIVERSES: [u16; 2] = [101, 102];

/// What arrived for one universe: the data packets before the end, and the terminated ones.
#[derive(Default, Debug)]
struct Seen {
    data: usize,
    terminated: usize,
    data_after_end: usize,
}

/// Reads the packets that wait into `seen`. Discovery packets and others are left out.
fn drain(receiver: &UdpSocket, seen: &mut BTreeMap<u16, Seen>) {
    let mut datagram = [0u8; 1500];
    while let Ok(byte_count) = receiver.recv(&mut datagram) {
        // a data packet: root vector 4 at 18, options at 112, universe at 113 (E1.31 table 4-1)
        if byte_count < 126 || datagram[18..22] != [0, 0, 0, 4] {
            continue;
        }
        let universe = seen.entry(u16::from_be_bytes([datagram[113], datagram[114]])).or_default();
        if datagram[112] & TERMINATED != 0 {
            universe.terminated += 1;
        } else {
            universe.data += 1;
            universe.data_after_end += usize::from(universe.terminated > 0);
        }
    }
}

/// The test process and its folder. The drop kills its process group and removes the folder.
struct Tap {
    child: Child,
    folder: PathBuf,
}

impl Drop for Tap {
    fn drop(&mut self) {
        // SAFETY: kill of our own process group (the child was started as its leader).
        unsafe {
            libc::kill(-(self.child.id() as i32), 9);
        }
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Makes one born audio flow in the test shared memory, so that METERS AS sACN has a meter to light.
fn plant_flow(shared_memory: &Path) {
    let folder = shared_memory.join("domain-wbs-dmf-01").join("sacn-stop-test");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("flow_def.json"), r#"{"flow_id":"sacn-stop-test","label":"TEST","media_type":"audio/float32","sample_rate":48000,"channel_count":2}"#).unwrap();
    std::fs::write(folder.join("data"), b"").unwrap();
}

/// Starts the binary with `arguments` and `processes` (WBS_PROCESSES), both sACN senders on and aimed at
/// `destination`, waits for each universe, sends SIGTERM and checks the end of each stream.
fn stop_ends_the_streams(arguments: &[&str], processes: &str, destination: &str, universes: &[u16]) {
    // one test Tap at a time: a split Tap is many processes
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let receiver = UdpSocket::bind((destination, 5568)).unwrap();
    receiver.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
    let port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    assert_ne!(port, 8467);
    let folder = std::env::temp_dir().join(format!("wbs-sacn-stop-{}-{port}", std::process::id()));
    for subfolder in ["shm", "log", "carts", "config", "data", "state"] {
        std::fs::create_dir_all(folder.join(subfolder)).unwrap();
    }
    std::fs::write(folder.join("log/meter-sacn.json"), format!(r#"{{"enabled": true, "universe": 1, "every_flow": true, "dest": "{destination}"}}"#)).unwrap();
    std::fs::write(folder.join("log/lighting.json"), format!(r#"{{"out": {{"enabled": true, "universe": 101, "dest": "{destination}"}}}}"#)).unwrap();
    plant_flow(&folder.join("shm"));
    let mut tap_command = Command::new(env!("CARGO_BIN_EXE_ward-beck-audio-tap"));
    let free = || std::net::TcpListener::bind(("0.0.0.0", 0)).unwrap().local_addr().unwrap().port().to_string();
    for variable_name in include_str!("test-tap-ports.txt").lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        tap_command.env(variable_name, free());
    }
    use std::os::unix::process::CommandExt;
    let child = tap_command
        .args(arguments)
        .env("WBS_PROCESSES", processes)
        .env("WBS_PORT", port.to_string())
        .env("WBS_SHM_BASE", folder.join("shm"))
        .env("WBS_LOG_FILE", folder.join("log/tap.log"))
        .env("WBS_CARTS_DIR", folder.join("carts"))
        .env("WBS_CONFIG", folder.join("config/tap.json"))
        .env("XDG_CONFIG_HOME", folder.join("config"))
        .env("XDG_DATA_HOME", folder.join("data"))
        .env("XDG_STATE_HOME", folder.join("state"))
        .env("WBS_DRY_RUN", "1")
        .env("WBS_PROFILE", "full")
        .env("WBS_AES67_TTL", "0")
        .env("WBS_NO_BROWSER", "1")
        .env("WBS_PANEL_PORTS", "0")
        .env("WBS_RINGS_EAGER", "0")
        // a rack stops when its standard input ends: the test holds it open
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let mut tap = Tap { child, folder };
    let mut seen = BTreeMap::new();
    let end = Instant::now() + Duration::from_secs(60);
    while !universes.iter().all(|universe| seen.get(universe).is_some_and(|counts: &Seen| counts.data > 0)) {
        assert!(Instant::now() < end, "no data for each of {universes:?}: {seen:?}");
        drain(&receiver, &mut seen);
    }
    // SAFETY: a signal to our own child, not yet reaped.
    unsafe {
        libc::kill(tap.child.id() as i32, libc::SIGTERM);
    }
    // The supervisor's stop: the signal, then the end of the life line (supervisor.rs `term`). Why: a rack takes the
    // signal alone, from its parent, as a supervisor that ran itself again (child.rs `only_taken_over`) and runs on.
    drop(tap.child.stdin.take());
    let end = Instant::now() + Duration::from_secs(30);
    let status = loop {
        drain(&receiver, &mut seen);
        if let Some(status) = tap.child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < end, "still running after SIGTERM");
    };
    drain(&receiver, &mut seen);
    assert_eq!(status.code(), Some(0), "exit of the stop");
    for universe in universes {
        let counts = &seen[universe];
        assert_eq!((counts.terminated, counts.data_after_end), (3, 0), "universe {universe}: {counts:?}");
    }
}

/// The process of one bucket (the split Tap, the default on Linux): METERS AS sACN.
#[test]
fn the_meter_process_ends_its_streams() {
    stop_ends_the_streams(&["--rack", "meter-sacn"], "racks", "127.120.0.1", &METER_UNIVERSES);
}

/// The process of one bucket: LIGHTING.
#[test]
fn the_lighting_process_ends_its_streams() {
    stop_ends_the_streams(&["--rack", "lighting"], "racks", "127.120.0.2", &LIGHTING_UNIVERSES);
}

/// The whole Tap in one process (the default on Windows and macOS): both senders.
#[test]
fn the_one_process_tap_ends_its_streams() {
    let universes: Vec<u16> = METER_UNIVERSES.into_iter().chain(LIGHTING_UNIVERSES).collect();
    stop_ends_the_streams(&["--headless"], "one", "127.120.0.3", &universes);
}

/// The split Tap as a service stop finds it: SIGTERM to the supervisor, which stops each bucket.
#[test]
fn the_split_tap_ends_its_streams() {
    let universes: Vec<u16> = METER_UNIVERSES.into_iter().chain(LIGHTING_UNIVERSES).collect();
    stop_ends_the_streams(&["--headless"], "racks", "127.120.0.4", &universes);
}
