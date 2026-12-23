// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A small VISCA (Video System Control Architecture) over IP (Internet Protocol) camera: it answers the commands and inquiries the engine sends, and moves.
//!
//! Why: the PTZ (Pan-Tilt-Zoom) bucket must be proven without a robotic head on the bench (#188 "tools/ptz-sim"). The unit tests run
//! one on 127.0.0.1 and check that a move turned it; the `ptz-sim` binary runs one on a port for a console to drive.
//!
//! What it does:
//! - acknowledgement then completion for each command it knows, a syntax error (90 60 02) for the rest.
//! - Pan / tilt / zoom / focus at the commanded speed (integrated every few milliseconds), absolute positions at once,
//!   16 memories, focus and exposure modes, the iris position.
//! - With `pedestal`, the WBS (Ward-Beck Systems) `PED` / `DOLLY` extension (visca.rs) and its position inquiry; without, it refuses them as a
//!   plain head does, so the engine hides those faders.
//! - Optionally FreeD D1 to an address, 50 times a second, so the FreeD read-back can be checked too.
//! - It keeps every VISCA message it received, so a test can count them.

use crate::freed;
use crate::profile::{Profile, STANDARD};
use crate::visca::{self, from_nibbles};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Degrees a second at the fastest pan speed. Why: a believable head, quick enough for the tests.
const PAN_DEGREES_PER_SECOND: f64 = 90.0;
/// Zoom steps a second at variable speed 7 (wide to tele in two seconds).
const ZOOM_STEPS_PER_SECOND: f64 = 8192.0;
/// Millimetres a second at the fastest pedestal / track speed.
const AXIS_MILLIMETRES_PER_SECOND: f64 = 400.0;
/// The pan and tilt end stops (±170°, ±60°, as #190 asks).
const PAN_LIMIT: f64 = 170.0;
const TILT_LIMIT: f64 = 60.0;

/// The simulated head. Why: the tests read and set it through `Sim::state`.
#[derive(Clone, Debug)]
pub struct SimState {
    /// degrees
    pub pan: f64,
    pub tilt: f64,
    /// VISCA steps 0 … 16384
    pub zoom: f64,
    /// the focus position in the head's own numbers (profile.rs)
    pub focus: f64,
    /// which head it answers as
    pub profile: &'static Profile,
    /// iris position 1 … 17
    pub iris: u16,
    pub autofocus: bool,
    pub autoiris: bool,
    /// speeds now: degrees a second, zoom / focus steps a second, millimetres a second
    pub pan_speed_now: f64,
    pub tilt_speed_now: f64,
    pub zoom_speed_now: f64,
    pub focus_speed_now: f64,
    pub pedestal_speed_now: f64,
    pub dolly_speed_now: f64,
    /// pedestal height and track position, millimetres
    pub pedestal_millimetres: f64,
    pub dolly_millimetres: f64,
    /// has a pedestal and a track (answers the WBS extension)
    pub pedestal: bool,
    /// the head's memories: pan, tilt, zoom, focus
    pub memories: [Option<(f64, f64, f64, f64)>; 16],
    /// every VISCA message received (no IP header)
    pub received: Vec<Vec<u8>>,
    /// how many of the next commands to refuse with "command buffer full"
    pub busy_answers: u32,
    /// where to send FreeD D1, and its camera id
    pub freed_to: Option<(SocketAddr, u8)>,
}

impl SimState {
    fn new(pedestal: bool) -> SimState {
        SimState {
            pan: 0.0,
            tilt: 0.0,
            zoom: 0.0,
            focus: 24576.0,
            profile: &STANDARD,
            iris: 9,
            autofocus: true,
            autoiris: true,
            pan_speed_now: 0.0,
            tilt_speed_now: 0.0,
            zoom_speed_now: 0.0,
            focus_speed_now: 0.0,
            pedestal_speed_now: 0.0,
            dolly_speed_now: 0.0,
            pedestal_millimetres: 1200.0,
            dolly_millimetres: 0.0,
            pedestal,
            memories: [None; 16],
            received: Vec::new(),
            freed_to: None,
            busy_answers: 0,
        }
    }

    /// Moves every axis by its speed for `seconds` seconds, held by the end stops.
    fn integrate(&mut self, seconds: f64) {
        self.pan = (self.pan + self.pan_speed_now * seconds).clamp(-PAN_LIMIT, PAN_LIMIT);
        self.tilt = (self.tilt + self.tilt_speed_now * seconds).clamp(-TILT_LIMIT, TILT_LIMIT);
        self.zoom = (self.zoom + self.zoom_speed_now * seconds).clamp(0.0, visca::ZOOM_MAXIMUM);
        let (near, far) = (self.profile.focus_near, self.profile.focus_far);
        self.focus = (self.focus + self.focus_speed_now * seconds).clamp(near.min(far) as f64, near.max(far) as f64);
        self.pedestal_millimetres = (self.pedestal_millimetres + self.pedestal_speed_now * seconds).clamp(300.0, 2200.0);
        self.dolly_millimetres = (self.dolly_millimetres + self.dolly_speed_now * seconds).clamp(-10000.0, 10000.0);
    }

    /// Does one command. Gives false for one it does not know (the head answers a syntax error).
    fn command(&mut self, message: &[u8]) -> bool {
        let variable_speed = |byte: u8| (byte & 0x0F) as f64 / visca::VARIABLE_SPEED_MAXIMUM as f64;
        match message {
            [0x81, 0x01, 0x06, 0x01, pan_byte, tilt_byte, pan_direction, tilt_direction, 0xFF] => {
                let pan_rate = *pan_byte as f64 / visca::PAN_SPEED_MAXIMUM as f64 * PAN_DEGREES_PER_SECOND;
                let tilt_rate = *tilt_byte as f64 / visca::TILT_SPEED_MAXIMUM as f64 * PAN_DEGREES_PER_SECOND;
                self.pan_speed_now = match pan_direction { 0x02 => pan_rate, 0x01 => -pan_rate, _ => 0.0 };
                self.tilt_speed_now = match tilt_direction { 0x01 => tilt_rate, 0x02 => -tilt_rate, _ => 0.0 };
            }
            [0x81, 0x01, 0x06, 0x02, _, _, rest @ ..] if rest.len() == self.profile.pan_nibbles + self.profile.tilt_nibbles + 1 => {
                let (pan, tilt) = rest[..rest.len() - 1].split_at(self.profile.pan_nibbles);
                self.pan = visca::nibbles_to_degrees(pan, self.profile.units_per_degree).clamp(-PAN_LIMIT, PAN_LIMIT);
                self.tilt = visca::nibbles_to_degrees(tilt, self.profile.units_per_degree).clamp(-TILT_LIMIT, TILT_LIMIT);
                self.pan_speed_now = 0.0;
                self.tilt_speed_now = 0.0;
            }
            [0x81, 0x01, 0x06, 0x04, 0xFF] => {
                self.pan = 0.0;
                self.tilt = 0.0;
            }
            [0x81, 0x01, 0x04, 0x07, byte, 0xFF] => {
                self.zoom_speed_now = match byte & 0xF0 { 0x20 => variable_speed(*byte) * ZOOM_STEPS_PER_SECOND, 0x30 => -variable_speed(*byte) * ZOOM_STEPS_PER_SECOND, _ => 0.0 };
            }
            [0x81, 0x01, 0x04, 0x47, digits @ .., 0xFF] if digits.len() == 4 => self.zoom = from_nibbles(digits).unwrap_or(0) as f64,
            [0x81, 0x01, 0x04, 0x08, byte, 0xFF] => {
                // toward far, which on the wire is usually toward zero
                let toward_far = if self.profile.focus_far > self.profile.focus_near { ZOOM_STEPS_PER_SECOND } else { -ZOOM_STEPS_PER_SECOND };
                self.focus_speed_now = match byte & 0xF0 { 0x20 => variable_speed(*byte) * toward_far, 0x30 => -variable_speed(*byte) * toward_far, _ => 0.0 };
            }
            [0x81, 0x01, 0x04, 0x48, digits @ .., 0xFF] if digits.len() == 4 => {
                self.focus = from_nibbles(digits).unwrap_or(0) as f64;
                self.autofocus = false;
            }
            [0x81, 0x01, 0x04, 0x38, mode, 0xFF] => self.autofocus = *mode == 0x02,
            [0x81, 0x01, 0x04, 0x39, mode, 0xFF] => self.autoiris = *mode == 0x00,
            [0x81, 0x01, 0x04, 0x4B, 0x00, 0x00, high_digit, low_digit, 0xFF] => {
                self.iris = ((*high_digit as u16) << 4) | *low_digit as u16;
                self.autoiris = false;
            }
            [0x81, 0x01, 0x04, 0x3F, operation, memory, 0xFF] if (*memory as usize) < 16 => match operation {
                0x01 => self.memories[*memory as usize] = Some((self.pan, self.tilt, self.zoom, self.focus)),
                0x02 => {
                    if let Some((pan, tilt, zoom, focus)) = self.memories[*memory as usize] {
                        (self.pan, self.tilt, self.zoom, self.focus) = (pan, tilt, zoom, focus);
                    }
                }
                0x00 => self.memories[*memory as usize] = None,
                _ => return false,
            },
            [0x81, 0x01, 0x06, 0x50, axis, speed_byte, direction, 0xFF] if self.pedestal => {
                let rate = *speed_byte as f64 / visca::AXIS_SPEED_MAXIMUM as f64 * AXIS_MILLIMETRES_PER_SECOND;
                let rate = match direction { 0x01 => rate, 0x02 => -rate, _ => 0.0 };
                match axis { 0x01 => self.pedestal_speed_now = rate, 0x02 => self.dolly_speed_now = rate, _ => return false }
            }
            _ => return false,
        }
        true
    }

    /// Answers one inquiry: the bytes between 90 50 and FF. None: it does not know it (a syntax error).
    fn inquiry(&self, message: &[u8]) -> Option<Vec<u8>> {
        let nibbles = |value: u16| [((value >> 12) & 0xF) as u8, ((value >> 8) & 0xF) as u8, ((value >> 4) & 0xF) as u8, (value & 0xF) as u8];
        Some(match message {
            message if message == visca::INQUIRY_PAN_TILT => [
                visca::degree_nibbles(self.pan, self.profile.units_per_degree, self.profile.pan_nibbles),
                visca::degree_nibbles(self.tilt, self.profile.units_per_degree, self.profile.tilt_nibbles),
            ]
            .concat(),
            message if message == visca::INQUIRY_SPEED_STEP && self.profile.asks_speed_step => vec![0x18],
            message if message == visca::INQUIRY_ZOOM => nibbles(self.zoom.round() as u16).to_vec(),
            message if message == visca::INQUIRY_FOCUS => nibbles(self.focus.round() as u16).to_vec(),
            message if message == visca::INQUIRY_FOCUS_MODE => vec![if self.autofocus { 0x02 } else { 0x03 }],
            message if message == visca::INQUIRY_EXPOSURE_MODE => vec![if self.autoiris { 0x00 } else { 0x03 }],
            message if message == visca::INQUIRY_IRIS => vec![0, 0, ((self.iris >> 4) & 0xF) as u8, (self.iris & 0xF) as u8],
            message if message == visca::INQUIRY_AXES && self.pedestal => {
                [nibbles(self.pedestal_millimetres.round() as i16 as u16), nibbles(self.dolly_millimetres.round() as i16 as u16)].concat()
            }
            message if message == visca::INQUIRY_VERSION => vec![0x00, 0x20, 0x05, 0x11, 0x01, 0x00, 0x02],
            _ => return None,
        })
    }
}

/// A running simulated camera. Dropping it stops it. Why: each test runs its own on a free port.
pub struct Sim {
    address: SocketAddr,
    state: Arc<Mutex<SimState>>,
    stop: Arc<AtomicBool>,
}

impl Sim {
    /// Starts a camera on `bind` ("127.0.0.1:0" for a free port, "0.0.0.0:52381" for the real one).
    pub fn start(bind: &str, pedestal: bool) -> std::io::Result<Sim> {
        let socket = UdpSocket::bind(bind)?;
        socket.set_read_timeout(Some(Duration::from_millis(5)))?;
        let address = socket.local_addr()?;
        let state = Arc::new(Mutex::new(SimState::new(pedestal)));
        let stop = Arc::new(AtomicBool::new(false));
        let (shared_state, stop_flag) = (state.clone(), stop.clone());
        std::thread::Builder::new().name("ptz-sim".into()).spawn(move || run(socket, shared_state, stop_flag))?;
        Ok(Sim { address, state, stop })
    }

    /// The address it answers on.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Locks its state. Why: a test reads where it points, or sets FreeD out.
    pub fn state(&self) -> MutexGuard<'_, SimState> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Counts the received messages that start with `prefix`. Why: the latest-wins test counts drive commands.
    pub fn count(&self, prefix: &[u8]) -> usize {
        self.state().received.iter().filter(|message| message.starts_with(prefix)).count()
    }
}

impl Drop for Sim {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// The camera's loop: integrate, answer, send FreeD. Why: one thread a camera, as a real head is one box.
fn run(socket: UdpSocket, state: Arc<Mutex<SimState>>, stop: Arc<AtomicBool>) {
    let mut buffer = [0u8; 1500];
    let mut last = Instant::now();
    let mut last_freed = Instant::now();
    let lock = || state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    while !stop.load(Ordering::SeqCst) {
        let now = Instant::now();
        lock().integrate(now.duration_since(last).as_secs_f64());
        last = now;
        if now.duration_since(last_freed) >= Duration::from_millis(20) {
            last_freed = now;
            let state = lock().clone();
            if let Some((to, id)) = state.freed_to {
                let pose = freed::Pose { id, pan: state.pan, tilt: state.tilt, roll: 0.0, track_millimetres: state.dolly_millimetres, depth_millimetres: 0.0, height_millimetres: state.pedestal_millimetres, zoom: state.zoom as u32, focus: state.focus as u32 };
                let _ = socket.send_to(&freed::make(&pose), to);
            }
        }
        let Ok((length, from)) = socket.recv_from(&mut buffer) else { continue };
        let Some((payload, sequence, message)) = visca::unwrap(&buffer[..length]) else { continue };
        let send = |bytes: &[u8], payload: u16| {
            let _ = socket.send_to(&visca::wrap(payload, sequence, bytes), from);
        };
        match payload {
            visca::PAYLOAD_CONTROL => send(&[0x01], visca::PAYLOAD_CONTROL_REPLY),
            visca::PAYLOAD_COMMAND => {
                let (busy, accepted) = {
                    let mut state = lock();
                    state.received.push(message.to_vec());
                    let busy = state.busy_answers > 0;
                    state.busy_answers = state.busy_answers.saturating_sub(1);
                    (busy, !busy && state.command(message))
                };
                if busy {
                    send(&[0x90, 0x60, 0x03, 0xFF], visca::PAYLOAD_REPLY);
                } else if accepted {
                    send(&[0x90, 0x41, 0xFF], visca::PAYLOAD_REPLY);
                    send(&[0x90, 0x51, 0xFF], visca::PAYLOAD_REPLY);
                } else {
                    send(&[0x90, 0x60, 0x02, 0xFF], visca::PAYLOAD_REPLY);
                }
            }
            visca::PAYLOAD_INQUIRY => {
                let answer = {
                    let mut state = lock();
                    state.received.push(message.to_vec());
                    state.inquiry(message)
                };
                match answer {
                    Some(answer) => send(&[&[0x90, 0x50][..], &answer, &[0xFF]].concat(), visca::PAYLOAD_REPLY),
                    None => send(&[0x90, 0x60, 0x02, 0xFF], visca::PAYLOAD_REPLY),
                }
            }
            _ => {}
        }
    }
}
