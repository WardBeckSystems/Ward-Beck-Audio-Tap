// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A small VISCA over IP camera: it answers the commands and inquiries the engine sends, and moves.
//!
//! Why: the PTZ bucket must be proven without a robotic head on the bench (#188 "tools/ptz-sim"). The unit tests run
//! one on 127.0.0.1 and check that a move turned it; the `ptz-sim` binary runs one on a port for a console to drive.
//!
//! What it does:
//! - ACK then completion for each command it knows, a syntax error (90 60 02) for the rest.
//! - Pan / tilt / zoom / focus at the commanded speed (integrated every few ms), absolute positions at once,
//!   16 memories, focus and exposure modes, the iris position.
//! - With `pedestal`, the WBS PED / DOLLY extension (visca.rs) and its position inquiry; without, it refuses them as a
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
const PAN_DEG_S: f64 = 90.0;
/// Zoom steps a second at variable speed 7 (wide to tele in two seconds).
const ZOOM_STEPS_S: f64 = 8192.0;
/// Millimetres a second at the fastest pedestal / track speed.
const AXIS_MM_S: f64 = 400.0;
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
    /// speeds now: degrees a second, zoom / focus steps a second, mm a second
    pub pan_v: f64,
    pub tilt_v: f64,
    pub zoom_v: f64,
    pub focus_v: f64,
    pub ped_v: f64,
    pub dolly_v: f64,
    /// pedestal height and track position, mm
    pub ped_mm: f64,
    pub dolly_mm: f64,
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
            pan_v: 0.0,
            tilt_v: 0.0,
            zoom_v: 0.0,
            focus_v: 0.0,
            ped_v: 0.0,
            dolly_v: 0.0,
            ped_mm: 1200.0,
            dolly_mm: 0.0,
            pedestal,
            memories: [None; 16],
            received: Vec::new(),
            freed_to: None,
            busy_answers: 0,
        }
    }

    /// Moves every axis by its speed for `dt` seconds, held by the end stops.
    fn integrate(&mut self, dt: f64) {
        self.pan = (self.pan + self.pan_v * dt).clamp(-PAN_LIMIT, PAN_LIMIT);
        self.tilt = (self.tilt + self.tilt_v * dt).clamp(-TILT_LIMIT, TILT_LIMIT);
        self.zoom = (self.zoom + self.zoom_v * dt).clamp(0.0, visca::ZOOM_MAX);
        let (near, far) = (self.profile.focus_near, self.profile.focus_far);
        self.focus = (self.focus + self.focus_v * dt).clamp(near.min(far) as f64, near.max(far) as f64);
        self.ped_mm = (self.ped_mm + self.ped_v * dt).clamp(300.0, 2200.0);
        self.dolly_mm = (self.dolly_mm + self.dolly_v * dt).clamp(-10000.0, 10000.0);
    }

    /// Does one command. Gives false for one it does not know (the head answers a syntax error).
    fn command(&mut self, m: &[u8]) -> bool {
        let var = |b: u8| (b & 0x0F) as f64 / visca::VAR_MAX as f64;
        match m {
            [0x81, 0x01, 0x06, 0x01, ps, ts, x, y, 0xFF] => {
                let p = *ps as f64 / visca::PAN_SPEED_MAX as f64 * PAN_DEG_S;
                let t = *ts as f64 / visca::TILT_SPEED_MAX as f64 * PAN_DEG_S;
                self.pan_v = match x { 0x02 => p, 0x01 => -p, _ => 0.0 };
                self.tilt_v = match y { 0x01 => t, 0x02 => -t, _ => 0.0 };
            }
            [0x81, 0x01, 0x06, 0x02, _, _, rest @ ..] if rest.len() == self.profile.pan_nibbles + self.profile.tilt_nibbles + 1 => {
                let (pan, tilt) = rest[..rest.len() - 1].split_at(self.profile.pan_nibbles);
                self.pan = visca::nibbles_to_degrees(pan, self.profile.units_per_degree).clamp(-PAN_LIMIT, PAN_LIMIT);
                self.tilt = visca::nibbles_to_degrees(tilt, self.profile.units_per_degree).clamp(-TILT_LIMIT, TILT_LIMIT);
                self.pan_v = 0.0;
                self.tilt_v = 0.0;
            }
            [0x81, 0x01, 0x06, 0x04, 0xFF] => {
                self.pan = 0.0;
                self.tilt = 0.0;
            }
            [0x81, 0x01, 0x04, 0x07, b, 0xFF] => {
                self.zoom_v = match b & 0xF0 { 0x20 => var(*b) * ZOOM_STEPS_S, 0x30 => -var(*b) * ZOOM_STEPS_S, _ => 0.0 };
            }
            [0x81, 0x01, 0x04, 0x47, n @ .., 0xFF] if n.len() == 4 => self.zoom = from_nibbles(n).unwrap_or(0) as f64,
            [0x81, 0x01, 0x04, 0x08, b, 0xFF] => {
                // toward far, which on the wire is usually toward zero
                let toward_far = if self.profile.focus_far > self.profile.focus_near { ZOOM_STEPS_S } else { -ZOOM_STEPS_S };
                self.focus_v = match b & 0xF0 { 0x20 => var(*b) * toward_far, 0x30 => -var(*b) * toward_far, _ => 0.0 };
            }
            [0x81, 0x01, 0x04, 0x48, n @ .., 0xFF] if n.len() == 4 => {
                self.focus = from_nibbles(n).unwrap_or(0) as f64;
                self.autofocus = false;
            }
            [0x81, 0x01, 0x04, 0x38, m, 0xFF] => self.autofocus = *m == 0x02,
            [0x81, 0x01, 0x04, 0x39, m, 0xFF] => self.autoiris = *m == 0x00,
            [0x81, 0x01, 0x04, 0x4B, 0x00, 0x00, p, q, 0xFF] => {
                self.iris = ((*p as u16) << 4) | *q as u16;
                self.autoiris = false;
            }
            [0x81, 0x01, 0x04, 0x3F, op, k, 0xFF] if (*k as usize) < 16 => match op {
                0x01 => self.memories[*k as usize] = Some((self.pan, self.tilt, self.zoom, self.focus)),
                0x02 => {
                    if let Some((p, t, z, f)) = self.memories[*k as usize] {
                        (self.pan, self.tilt, self.zoom, self.focus) = (p, t, z, f);
                    }
                }
                0x00 => self.memories[*k as usize] = None,
                _ => return false,
            },
            [0x81, 0x01, 0x06, 0x50, a, s, d, 0xFF] if self.pedestal => {
                let v = *s as f64 / visca::AXIS_SPEED_MAX as f64 * AXIS_MM_S;
                let v = match d { 0x01 => v, 0x02 => -v, _ => 0.0 };
                match a { 0x01 => self.ped_v = v, 0x02 => self.dolly_v = v, _ => return false }
            }
            _ => return false,
        }
        true
    }

    /// Answers one inquiry: the bytes between 90 50 and FF. None: it does not know it (a syntax error).
    fn inquiry(&self, m: &[u8]) -> Option<Vec<u8>> {
        let n = |v: u16| [((v >> 12) & 0xF) as u8, ((v >> 8) & 0xF) as u8, ((v >> 4) & 0xF) as u8, (v & 0xF) as u8];
        Some(match m {
            m if m == visca::INQ_PAN_TILT => [
                visca::degree_nibbles(self.pan, self.profile.units_per_degree, self.profile.pan_nibbles),
                visca::degree_nibbles(self.tilt, self.profile.units_per_degree, self.profile.tilt_nibbles),
            ]
            .concat(),
            m if m == visca::INQ_SPEED_STEP && self.profile.asks_speed_step => vec![0x18],
            m if m == visca::INQ_ZOOM => n(self.zoom.round() as u16).to_vec(),
            m if m == visca::INQ_FOCUS => n(self.focus.round() as u16).to_vec(),
            m if m == visca::INQ_FOCUS_MODE => vec![if self.autofocus { 0x02 } else { 0x03 }],
            m if m == visca::INQ_AE_MODE => vec![if self.autoiris { 0x00 } else { 0x03 }],
            m if m == visca::INQ_IRIS => vec![0, 0, ((self.iris >> 4) & 0xF) as u8, (self.iris & 0xF) as u8],
            m if m == visca::INQ_AXES && self.pedestal => {
                [n(self.ped_mm.round() as i16 as u16), n(self.dolly_mm.round() as i16 as u16)].concat()
            }
            m if m == visca::INQ_VERSION => vec![0x00, 0x20, 0x05, 0x11, 0x01, 0x00, 0x02],
            _ => return None,
        })
    }
}

/// A running simulated camera. Dropping it stops it. Why: each test runs its own on a free port.
pub struct Sim {
    addr: SocketAddr,
    state: Arc<Mutex<SimState>>,
    stop: Arc<AtomicBool>,
}

impl Sim {
    /// Starts a camera on `bind` ("127.0.0.1:0" for a free port, "0.0.0.0:52381" for the real one).
    pub fn start(bind: &str, pedestal: bool) -> std::io::Result<Sim> {
        let sock = UdpSocket::bind(bind)?;
        sock.set_read_timeout(Some(Duration::from_millis(5)))?;
        let addr = sock.local_addr()?;
        let state = Arc::new(Mutex::new(SimState::new(pedestal)));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp) = (state.clone(), stop.clone());
        std::thread::Builder::new().name("ptz-sim".into()).spawn(move || run(sock, st, sp))?;
        Ok(Sim { addr, state, stop })
    }

    /// The address it answers on.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Locks its state. Why: a test reads where it points, or sets FreeD out.
    pub fn state(&self) -> MutexGuard<'_, SimState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Counts the received messages that start with `prefix`. Why: the latest-wins test counts drive commands.
    pub fn count(&self, prefix: &[u8]) -> usize {
        self.state().received.iter().filter(|m| m.starts_with(prefix)).count()
    }
}

impl Drop for Sim {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// The camera's loop: integrate, answer, send FreeD. Why: one thread a camera, as a real head is one box.
fn run(sock: UdpSocket, state: Arc<Mutex<SimState>>, stop: Arc<AtomicBool>) {
    let mut buf = [0u8; 1500];
    let mut last = Instant::now();
    let mut last_freed = Instant::now();
    let lock = || state.lock().unwrap_or_else(|e| e.into_inner());
    while !stop.load(Ordering::SeqCst) {
        let now = Instant::now();
        lock().integrate(now.duration_since(last).as_secs_f64());
        last = now;
        if now.duration_since(last_freed) >= Duration::from_millis(20) {
            last_freed = now;
            let s = lock().clone();
            if let Some((to, id)) = s.freed_to {
                let p = freed::Pose { id, pan: s.pan, tilt: s.tilt, roll: 0.0, x_mm: s.dolly_mm, y_mm: 0.0, z_mm: s.ped_mm, zoom: s.zoom as u32, focus: s.focus as u32 };
                let _ = sock.send_to(&freed::make(&p), to);
            }
        }
        let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
        let Some((pt, seq, m)) = visca::unwrap(&buf[..n]) else { continue };
        let send = |msg: &[u8], pt: u16| {
            let _ = sock.send_to(&visca::wrap(pt, seq, msg), from);
        };
        match pt {
            visca::PT_CONTROL => send(&[0x01], visca::PT_CONTROL_REPLY),
            visca::PT_COMMAND => {
                let (busy, ok) = {
                    let mut s = lock();
                    s.received.push(m.to_vec());
                    let busy = s.busy_answers > 0;
                    s.busy_answers = s.busy_answers.saturating_sub(1);
                    (busy, !busy && s.command(m))
                };
                if busy {
                    send(&[0x90, 0x60, 0x03, 0xFF], visca::PT_REPLY);
                } else if ok {
                    send(&[0x90, 0x41, 0xFF], visca::PT_REPLY);
                    send(&[0x90, 0x51, 0xFF], visca::PT_REPLY);
                } else {
                    send(&[0x90, 0x60, 0x02, 0xFF], visca::PT_REPLY);
                }
            }
            visca::PT_INQUIRY => {
                let a = {
                    let mut s = lock();
                    s.received.push(m.to_vec());
                    s.inquiry(m)
                };
                match a {
                    Some(a) => send(&[&[0x90, 0x50][..], &a, &[0xFF]].concat(), visca::PT_REPLY),
                    None => send(&[0x90, 0x60, 0x02, 0xFF], visca::PT_REPLY),
                }
            }
            _ => {}
        }
    }
}
