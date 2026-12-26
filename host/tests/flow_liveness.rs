// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A killed writer goes dead for every reader, end to end (Ward-Beck-Audio-Tap#135): a writer in a process of its own
//! writes two flows, one of each layout (a Ward-Beck ring, and a libmxl continuous flow), into the shared memory of a
//! split test Tap. While it lives, the router passes each flow, the METERS AS sACN (streaming Architecture for Control
//! Networks) lamps are lit, the levels route of the flow reads a level and an AES67 (Audio Engineering Society standard 67)
//! transmitter sends. After its kill, all four say that it is gone, and stay so.
//!
//! Why: each reader has its own test of a live writer; only the whole Tap shows that they agree.
//!
//! The test Tap has its own ports (never 8467), shared memory and folders, WBS_DRY_RUN=1, WBS_AES67_TTL=0 (Time To
//! Live 0), no SAP (Session Announcement Protocol), and sACN aimed at one loopback address.

#![cfg(target_os = "linux")]

use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Set for the writer process: the shared memory folder that it writes into.
const WRITER_FOLDER: &str = "WBS_TEST_FLOW_WRITER";
const DOMAIN: &str = "domain-wbs-dmf-01";
/// The two flows: ids of on-demand flows, so that each can have an AES67 transmitter.
const RING_FLOW: &str = "wbs-rack-liveness-ring";
const CONTINUOUS_FLOW: &str = "wbs-rack-liveness-continuous";
const RING_FRAMES: usize = 48000;
const BLOCK_FRAMES: usize = 480;

/// How long a slow runner gets for all four readers to see the kill. Why: the readers' own limits (500 milliseconds,
/// 2 seconds) are tested in their crates; here only the end state counts, and a loaded computer answers late. A reader
/// that does not see the kill never gets there: it reads the old ring for ever.
const DEAD_DEADLINE: Duration = Duration::from_secs(60);
/// How long the readers are watched after that, to see that the old audio does not come back.
const STAYS_DEAD: Duration = Duration::from_secs(3);

/// The writer process (this test binary, started again by the test below): it commits 10 milliseconds of audio to both
/// flows each 10 milliseconds, until it is killed. Without `WRITER_FOLDER` it does nothing.
#[test]
fn flow_writer() {
    let Ok(shared_memory) = std::env::var(WRITER_FOLDER) else { return };
    let ring = wbs_mxl::MxlFlow::new(&shared_memory, DOMAIN, RING_FLOW, "RING", 48000, 2, RING_FRAMES, BLOCK_FRAMES, "generator");
    ring.set_clock_locked(false);
    ring.birth();
    let folder = Path::new(&shared_memory).join(DOMAIN).join(format!("{CONTINUOUS_FLOW}.mxl-flow"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("channels"), 0.25f32.to_le_bytes().repeat(2 * RING_FRAMES)).unwrap();
    std::fs::write(folder.join("data"), wbs_mxl::create_mxl_data_header(CONTINUOUS_FLOW, 2, 48000, BLOCK_FRAMES as u32, RING_FRAMES as u32)).unwrap();
    std::fs::write(
        folder.join("flow_def.json"),
        format!(r#"{{"id":"{CONTINUOUS_FLOW}","flow_id":"{CONTINUOUS_FLOW}","label":"CONTINUOUS","media_type":"audio/float32","sample_rate":{{"numerator":48000,"denominator":1}},"channel_count":2}}"#),
    )
    .unwrap();
    let mut data = std::fs::OpenOptions::new().write(true).open(folder.join("data")).unwrap();
    let started = Instant::now();
    for block_number in 1u64.. {
        wbs_mxl::write_planar(&ring, &[vec![0.25; BLOCK_FRAMES], vec![0.25; BLOCK_FRAMES]]);
        data.seek(SeekFrom::Start(0xC8)).unwrap();
        data.write_all(&(block_number * BLOCK_FRAMES as u64).to_le_bytes()).unwrap();
        let due = started + Duration::from_millis(10 * block_number);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
        // A test that was itself killed leaves no writer for ever.
        if started.elapsed() > Duration::from_secs(300) {
            break;
        }
    }
}

/// Starts `command` in a process group of its own, to be killed (SIGKILL) when the thread that starts it ends.
///
/// Why: a test that is stopped from outside (a time limit, a stop of cargo) runs no drop, and a group of its own gets
/// no signal of the test's group. The racks of a supervisor die with it (their own PR_SET_PDEATHSIG).
fn spawn_dying_with_the_test(mut command: Command) -> Guarded {
    use std::os::unix::process::CommandExt;
    let test_process = std::process::id();
    command.process_group(0);
    // SAFETY: prctl and getppid are async-signal-safe, and the closure does nothing else.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 || libc::getppid() as u32 != test_process {
                return Err(std::io::Error::other("the test is gone"));
            }
            Ok(())
        });
    }
    Guarded(command.spawn().unwrap())
}

/// One process of the test with its process group. The drop (also of a failed or panicked test) kills the whole group.
struct Guarded(Child);

impl Drop for Guarded {
    fn drop(&mut self) {
        // SAFETY: kill of the process group of our own child, which leads it and is not yet reaped.
        unsafe {
            libc::kill(-(self.0.id() as i32), libc::SIGKILL);
        }
        let _ = self.0.wait();
    }
}

/// The folder of one run, removed by the drop. Why: declared before the processes, so that they are gone first.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Sends one request to the test Tap and gives the body of a 200 answer as JSON (JavaScript Object Notation). A body to
/// send makes it a POST.
fn request(port: u16, path: &str, body: Option<&str>) -> Option<serde_json::Value> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    let method = if body.is_some() { "POST" } else { "GET" };
    let body = body.unwrap_or("");
    write!(stream, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).ok()?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response).ok()?;
    let response = String::from_utf8_lossy(&response).into_owned();
    let (head, answer) = response.split_once("\r\n\r\n")?;
    if head.split_whitespace().nth(1) != Some("200") {
        return None;
    }
    serde_json::from_str(answer).ok()
}

/// What the four readers say of one flow now. None: no answer yet.
#[derive(Debug, Default)]
struct Readings {
    /// The level of the audio in the router output that the flow is routed to, in dBFS. (The output's ring, not the
    /// router's meter: the meter falls slowly, as a meter does.)
    router: Option<f64>,
    /// The level that the levels route reads, in dBFS.
    levels: Option<f64>,
    /// The AES67 transmitter says idle.
    idle: Option<bool>,
}

/// Reads the router output `output`, the levels and the transmitter of `flow`.
fn read_all(port: u16, output: usize, flow: &str) -> Readings {
    let loudest = |levels: &serde_json::Value| levels.as_array().and_then(|list| list.iter().filter_map(serde_json::Value::as_f64).reduce(f64::max));
    Readings {
        router: request(port, &format!("/api/mxl/flow/wbs-router-out-{output}/levels"), None).and_then(|reply| loudest(&reply["peak_db"])),
        levels: request(port, &format!("/api/mxl/flow/{flow}/levels"), None).and_then(|reply| loudest(&reply["peak_db"])),
        idle: request(port, &format!("/api/aes67?fields=flow_id,running,idle&flow={flow}"), None).and_then(|reply| {
            let transmitter = reply["transmitters"].as_array()?.iter().find(|transmitter| transmitter["flow_id"] == flow && transmitter["running"] == true)?;
            transmitter["idle"].as_bool()
        }),
    }
}

/// Takes the sACN packets that wait and keeps the lamp levels (the DMX (Digital Multiplex lighting control) slots) of
/// the last data packet.
fn take_lamps(receiver: &UdpSocket, lamps: &mut Option<Vec<u8>>) {
    let mut datagram = [0u8; 1500];
    while let Ok(byte_count) = receiver.recv(&mut datagram) {
        // A data packet: root vector 4 at 18; the slots follow the start code at 125 (ANSI (American National Standards Institute) E1.31 table 4-1).
        if byte_count > 126 && datagram[18..22] == [0, 0, 0, 4] {
            *lamps = Some(datagram[126..byte_count].to_vec());
        }
    }
}

/// Kills the writer of one layout's flow and checks the four readers. `sacn_address` is this run's loopback address.
fn a_killed_writer_goes_dead_for_every_reader(flow: &str, sacn_address: &str) {
    let receiver = UdpSocket::bind((sacn_address, 5568)).unwrap();
    receiver.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
    let free = || std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    let port = free();
    assert_ne!(port, 8467);
    let folder = std::env::temp_dir().join(format!("wbs-liveness-{}-{port}", std::process::id()));
    let _removed_last = Folder(folder.clone());
    for subfolder in ["shm", "log", "carts", "config", "data", "state"] {
        std::fs::create_dir_all(folder.join(subfolder)).unwrap();
    }
    // The VU (volume unit) law: its lamps fall in less than a second. The other laws hold and fall for some seconds
    // after any silence, which is their ballistics and not the reader of the flow.
    std::fs::write(folder.join("log/meter-sacn.json"), format!(r#"{{"enabled": true, "universe": 1, "law": "VU", "dest": "{sacn_address}", "meters": ["{flow}"]}}"#)).unwrap();
    let mut writer_command = Command::new(std::env::current_exe().unwrap());
    writer_command.args(["--exact", "flow_writer"]).env(WRITER_FOLDER, folder.join("shm")).stdout(Stdio::null());
    let mut writer = spawn_dying_with_the_test(writer_command);
    let mut tap_command = Command::new(env!("CARGO_BIN_EXE_ward-beck-audio-tap"));
    for variable_name in include_str!("test-tap-ports.txt").lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        tap_command.env(variable_name, free().to_string());
    }
    tap_command
        .arg("--headless")
        .env("WBS_PROCESSES", "racks")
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
        .env("WBS_AES67_SAP", "0")
        .env("WBS_NO_BROWSER", "1")
        .env("WBS_PANEL_PORTS", "0")
        .env("WBS_RINGS_EAGER", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _tap = spawn_dying_with_the_test(tap_command);
    let output = 1;

    // Route and send the flow: asked again until the router and the engine are up and see it.
    let mut lamps = None;
    let mut readings = Readings::default();
    let end = Instant::now() + Duration::from_secs(180);
    let lit = |lamps: &Option<Vec<u8>>| lamps.as_ref().is_some_and(|slots| slots.iter().any(|&slot| slot > 0));
    let alive = |readings: &Readings| readings.router.is_some_and(|level| level > -60.0) && readings.levels.is_some_and(|level| level > -60.0) && readings.idle == Some(false);
    while !(alive(&readings) && lit(&lamps)) {
        assert!(Instant::now() < end, "{flow}: not alive at every reader: {readings:?}, lamps lit: {}", lit(&lamps));
        if readings.router.is_none_or(|level| level <= -60.0) {
            request(port, "/api/router", Some(&format!(r#"{{"out": {output}, "inputs": ["{flow}"]}}"#)));
        }
        if readings.idle.is_none() {
            request(port, "/api/aes67", Some(&format!(r#"{{"flow_id": "{flow}", "enabled": true}}"#)));
        }
        std::thread::sleep(Duration::from_millis(100));
        readings = read_all(port, output, flow);
        take_lamps(&receiver, &mut lamps);
    }

    writer.0.kill().unwrap();
    writer.0.wait().unwrap();
    let killed = Instant::now();
    let dead = |readings: &Readings| readings.router.is_some_and(|level| level <= -120.0) && readings.levels.is_some_and(|level| level <= -120.0) && readings.idle == Some(true);
    while !dead(&readings) || lit(&lamps) {
        assert!(killed.elapsed() < DEAD_DEADLINE, "{flow}: after the kill: {readings:?}, lamps lit: {}", lit(&lamps));
        std::thread::sleep(Duration::from_millis(50));
        take_lamps(&receiver, &mut lamps);
        readings = read_all(port, output, flow);
        take_lamps(&receiver, &mut lamps);
    }
    println!("{flow}: dead at every reader {:?} after the kill", killed.elapsed());
    // And it stays dead. An answer that a slow computer did not give in time (None) says nothing.
    let seen_dead = Instant::now();
    while seen_dead.elapsed() < STAYS_DEAD {
        std::thread::sleep(Duration::from_millis(100));
        readings = read_all(port, output, flow);
        take_lamps(&receiver, &mut lamps);
        let back = readings.router.is_some_and(|level| level > -120.0) || readings.levels.is_some_and(|level| level > -120.0) || readings.idle == Some(false);
        assert!(!back && !lit(&lamps), "{flow}: the dead flow came back: {readings:?}, lamps lit: {}", lit(&lamps));
    }
}

/// A Ward-Beck ring (ring.header + ring.data) that another process writes.
#[test]
fn a_killed_writer_of_a_ward_beck_ring() {
    let _one = one_tap();
    a_killed_writer_goes_dead_for_every_reader(RING_FLOW, "127.135.0.1");
}

/// A libmxl continuous flow (`data` + `channels`).
#[test]
fn a_killed_writer_of_a_libmxl_flow() {
    let _one = one_tap();
    a_killed_writer_goes_dead_for_every_reader(CONTINUOUS_FLOW, "127.135.0.2");
}

/// One test Tap at a time: a split Tap is many processes.
fn one_tap() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
