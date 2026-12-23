// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The drivers: one per protocol, each turning the engine's commands into bytes on the wire and reading the head back.
//!
//! Why a separate file: the engine (engine.rs) knows commands and poses; only this file knows sockets. A camera's
//! worker owns its driver, so a slow camera never holds up another.
//!
//! - VISCA over IP (UDP 52381): every command waits for its ACK (150 ms at most), never for completion (a long
//!   absolute move would block the stick). A syntax error means "this head has no such thing" (`Ok(false)`).
//! - Pelco-D over TCP (a serial-to-IP box) or a serial device path (set the baud with stty first): velocity and
//!   presets only, no read-back.

use crate::pelco;
use crate::profile::Profile;
use crate::visca::{self, Axis, Reply};
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

/// The signed speeds of every axis, −1 … 1. Why: the stick, the rocker and the faders send one of these.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vel {
    pub pan: f64,
    pub tilt: f64,
    pub zoom: f64,
    pub focus: f64,
    pub ped: f64,
    pub dolly: f64,
}

impl Vel {
    /// True when every axis is still. Why: the deadman stops only a head that moves.
    pub fn is_still(&self) -> bool {
        [self.pan, self.tilt, self.zoom, self.focus, self.ped, self.dolly].iter().all(|v| v.abs() < 0.02)
    }
}

/// One command to a head. Why: the worker queues these; the driver sends them.
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Drive(Vel),
    Stop,
    /// pan and tilt in degrees, zoom in %, at speed 0 … 1
    Absolute { pan: f64, tilt: f64, zoom: Option<f64>, speed: f64 },
    Zoom(f64),
    Focus(f64),
    Iris(f64),
    AutoFocus(bool),
    AutoIris(bool),
    /// the head's own memory `k` (0-based): set or recall
    Memory { set: bool, k: u8 },
}

/// What a head said about itself. None: it did not say. Why: the engine keeps the last of each.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Readback {
    pub pan: Option<f64>,
    pub tilt: Option<f64>,
    pub zoom: Option<f64>,
    pub focus: Option<f64>,
    pub iris: Option<f64>,
    pub autofocus: Option<bool>,
    pub autoiris: Option<bool>,
    pub ped_mm: Option<f64>,
    pub dolly_mm: Option<f64>,
    /// Some(true): the head drives PED / DOLLY; Some(false): it refused the inquiry
    pub axes: Option<bool>,
}

/// A head's driver. Why: the worker talks to every protocol the same way.
pub trait Driver: Send {
    /// Sends one command. Ok(false): the head has no such thing (the engine falls back or says so).
    fn send(&mut self, c: &Cmd) -> Result<bool, String>;
    /// Asks the head where it is. Why: the knobs follow the camera (#191).
    fn read(&mut self) -> Result<Readback, String>;
    /// True when the head takes absolute positions (a Tap-side fly-to needs them).
    fn absolute(&self) -> bool;
}

/// The VISCA over IP driver. Why: most PTZ heads speak it.
pub struct ViscaIp {
    sock: UdpSocket,
    seq: u32,
    reset: bool,
    /// the speeds last sent, so that only a changed axis goes out
    last: Vel,
    timeout: Duration,
    profile: &'static Profile,
    /// the fastest pan and tilt speed bytes the head takes now
    pan_maximum: u8,
    tilt_maximum: u8,
}

/// How often, and how long apart, a command is sent again while both of the head's command buffers are busy.
const BUSY_TRIES: u32 = 25;
const BUSY_PAUSE: Duration = Duration::from_millis(20);

impl ViscaIp {
    /// Opens a socket to `addr` ("10.0.0.20" or "10.0.0.20:52381").
    pub fn open(addr: &str, profile: &'static Profile) -> Result<ViscaIp, String> {
        let target = if addr.contains(':') { addr.to_string() } else { format!("{addr}:{}", visca::PORT) };
        let to = target.to_socket_addrs().map_err(|e| format!("{target}: {e}"))?.next().ok_or(format!("{target}: no address"))?;
        let sock = UdpSocket::bind(if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).map_err(|e| e.to_string())?;
        sock.connect(to).map_err(|e| e.to_string())?;
        Ok(ViscaIp { sock, seq: 0, reset: false, last: Vel::default(), timeout: Duration::from_millis(150), profile, pan_maximum: visca::PAN_SPEED_MAX, tilt_maximum: visca::TILT_SPEED_MAX })
    }

    /// Sends one message and waits for its reply. Gives the reply message (no header), or Err on time-out.
    fn exchange(&mut self, pt: u16, msg: &[u8]) -> Result<Vec<u8>, String> {
        if !self.reset {
            // the first message resets the head's counter, so our sequence numbers are the ones it expects
            self.reset = true;
            let _ = self.sock.send(&visca::reset_seq(0));
            let _ = self.wait(0, true);
            self.seq = 0;
        }
        self.seq = self.seq.wrapping_add(1);
        let seq = self.seq;
        self.sock.send(&visca::wrap(pt, seq, msg)).map_err(|e| e.to_string())?;
        let answer = self.wait(seq, false);
        if answer.is_err() {
            // a head that was switched off and on again wants the sequence reset once more
            self.reset = false;
        }
        answer
    }

    /// Waits for the reply with sequence `seq` (any control reply when `control`).
    fn wait(&mut self, seq: u32, control: bool) -> Result<Vec<u8>, String> {
        let end = Instant::now() + self.timeout;
        let mut buf = [0u8; 256];
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("no answer".into());
            }
            let _ = self.sock.set_read_timeout(Some(left));
            let n = self.sock.recv(&mut buf).map_err(|_| "no answer".to_string())?;
            let Some((pt, s, m)) = visca::unwrap(&buf[..n]) else { continue };
            if control && pt == visca::PT_CONTROL_REPLY {
                return Ok(m.to_vec());
            }
            if pt == visca::PT_REPLY && s == seq {
                return Ok(m.to_vec());
            }
        }
    }

    /// Sends a command: Ok(true) acknowledged, Ok(false) refused as unknown, Err on no answer or another error.
    fn command(&mut self, msg: &[u8]) -> Result<bool, String> {
        let mut tries = 0;
        loop {
            let r = self.exchange(visca::PT_COMMAND, msg)?;
            match visca::reply(&r) {
                Some(Reply::Ack | Reply::Done) => return Ok(true),
                Some(Reply::Error(0x02)) => return Ok(false),
                // 03, command buffer full: a head runs two commands at most; wait for one to finish
                Some(Reply::Error(0x03)) if tries < BUSY_TRIES => {
                    tries += 1;
                    std::thread::sleep(BUSY_PAUSE);
                }
                Some(Reply::Error(e)) => return Err(format!("camera error {e:02X}")),
                _ => return Err("bad reply".into()),
            }
        }
    }

    /// Sends an inquiry: Some(answer bytes), None when the head does not know it.
    fn inquire(&mut self, msg: &[u8]) -> Result<Option<Vec<u8>>, String> {
        let r = self.exchange(visca::PT_INQUIRY, msg)?;
        match visca::reply(&r) {
            Some(Reply::Answer(a)) => Ok(Some(a.to_vec())),
            Some(Reply::Error(_)) => Ok(None),
            _ => Err("bad reply".into()),
        }
    }
}

impl Driver for ViscaIp {
    fn send(&mut self, c: &Cmd) -> Result<bool, String> {
        match c {
            Cmd::Drive(v) => {
                // only the axes that changed: a held stick sends one pan-tilt message, not five
                let l = self.last;
                let mut ok = true;
                if (v.pan, v.tilt) != (l.pan, l.tilt) {
                    ok &= self.command(&visca::pan_tilt_drive_within(v.pan, v.tilt, self.pan_maximum, self.tilt_maximum))?;
                }
                if v.zoom != l.zoom {
                    ok &= self.command(&visca::zoom_drive(v.zoom))?;
                }
                if v.focus != l.focus {
                    ok &= self.command(&visca::focus_drive(v.focus))?;
                }
                if v.ped != l.ped {
                    ok &= self.command(&visca::axis_drive(Axis::Ped, v.ped))?;
                }
                if v.dolly != l.dolly {
                    ok &= self.command(&visca::axis_drive(Axis::Dolly, v.dolly))?;
                }
                self.last = *v;
                Ok(ok)
            }
            Cmd::Stop => {
                let l = self.last;
                self.last = Vel::default();
                let mut ok = self.command(&visca::pan_tilt_stop())?;
                ok &= self.command(&visca::zoom_drive(0.0))?;
                ok &= self.command(&visca::focus_drive(0.0))?;
                // a plain head refuses the pedestal stop: that is no failure
                if l.ped != 0.0 || l.dolly != 0.0 {
                    let _ = self.command(&visca::axis_drive(Axis::Ped, 0.0));
                    let _ = self.command(&visca::axis_drive(Axis::Dolly, 0.0));
                }
                Ok(ok)
            }
            Cmd::Absolute { pan, tilt, zoom, speed } => {
                self.last.pan = 0.0;
                self.last.tilt = 0.0;
                let mut ok = self.command(&visca::pan_tilt_absolute(self.profile, *pan, *tilt, *speed, self.pan_maximum, self.tilt_maximum))?;
                if let Some(z) = zoom {
                    ok &= self.command(&visca::zoom_direct(*z))?;
                }
                Ok(ok)
            }
            Cmd::Zoom(z) => self.command(&visca::zoom_direct(*z)),
            Cmd::Focus(f) => {
                self.command(&visca::focus_auto(false))?;
                self.command(&visca::focus_direct(self.profile, *f))
            }
            Cmd::Iris(f) => {
                // turning IRIS takes the head out of auto (#191: "turning IRIS with AUTO IRIS lit unlights it")
                let Some(position) = self.profile.iris_position(*f) else { return Ok(false) };
                self.command(&visca::auto_iris(false))?;
                self.command(&visca::iris_direct(position))
            }
            Cmd::AutoFocus(on) => self.command(&visca::focus_auto(*on)),
            Cmd::AutoIris(on) => self.command(&visca::auto_iris(*on)),
            Cmd::Memory { set, k } => self.command(&visca::memory(*set, *k)),
        }
    }

    fn read(&mut self) -> Result<Readback, String> {
        let mut r = Readback::default();
        if self.profile.asks_speed_step {
            if let Some(answer) = self.inquire(&visca::INQ_SPEED_STEP)? {
                let extended = answer.first() == Some(&0x18);
                self.pan_maximum = if extended { visca::EXTENDED_SPEED_MAX } else { visca::PAN_SPEED_MAX };
                self.tilt_maximum = if extended { visca::EXTENDED_SPEED_MAX } else { visca::TILT_SPEED_MAX };
            }
        }
        if let Some(a) = self.inquire(&visca::INQ_PAN_TILT)? {
            let (pan_nibbles, tilt_nibbles) = (self.profile.pan_nibbles, self.profile.tilt_nibbles);
            if a.len() != pan_nibbles + tilt_nibbles {
                // never turn a head by numbers that do not fit it
                return Err(format!("this head answers {} position digits, model {} expects {}: set the camera's model", a.len(), self.profile.name, pan_nibbles + tilt_nibbles));
            }
            r.pan = Some(visca::nibbles_to_degrees(&a[..pan_nibbles], self.profile.units_per_degree));
            r.tilt = Some(visca::nibbles_to_degrees(&a[pan_nibbles..], self.profile.units_per_degree));
        }
        if let Some(a) = self.inquire(&visca::INQ_ZOOM)? {
            // past the optical end a head counts its digital zoom; the knob stops at 100 %
            r.zoom = visca::from_nibbles(&a).map(|u| ((u as f64 / visca::ZOOM_MAX).min(1.0) * 1000.0).round() / 10.0);
        }
        if let Some(a) = self.inquire(&visca::INQ_FOCUS)? {
            r.focus = visca::from_nibbles(&a).map(|u| visca::focus_percent(self.profile, u));
        }
        if let Some(a) = self.inquire(&visca::INQ_FOCUS_MODE)? {
            r.autofocus = a.first().map(|m| *m == 0x02);
        }
        if let Some(a) = self.inquire(&visca::INQ_AE_MODE)? {
            r.autoiris = a.first().map(|m| *m == 0x00);
        }
        if let Some(a) = self.inquire(&visca::INQ_IRIS)? {
            if a.len() >= 4 {
                r.iris = self.profile.iris_f_number(((a[2] as u16 & 0xF) << 4) | (a[3] as u16 & 0xF));
            }
        }
        match self.inquire(&visca::INQ_AXES)? {
            Some(a) => {
                r.axes = Some(true);
                r.ped_mm = visca::from_nibbles(&a).map(|u| u as i16 as f64);
                r.dolly_mm = a.get(4..).and_then(visca::from_nibbles).map(|u| u as i16 as f64);
            }
            None => r.axes = Some(false),
        }
        Ok(r)
    }

    fn absolute(&self) -> bool {
        true
    }
}

/// Where a Pelco-D head's bytes go. Why: TCP to a serial server, or a serial device.
enum PelcoLink {
    Tcp(TcpStream),
    Serial(std::fs::File),
}

/// The Pelco-D driver.
pub struct PelcoD {
    link: PelcoLink,
    addr: u8,
}

impl PelcoD {
    /// Opens `target` ("host:port" for TCP, "/dev/ttyUSB0" for a serial device) for camera address `addr`.
    pub fn open(target: &str, addr: u8) -> Result<PelcoD, String> {
        let link = if target.starts_with('/') {
            PelcoLink::Serial(std::fs::OpenOptions::new().write(true).open(target).map_err(|e| format!("{target}: {e}"))?)
        } else {
            let to = target.to_socket_addrs().map_err(|e| format!("{target}: {e}"))?.next().ok_or(format!("{target}: no address"))?;
            let s = TcpStream::connect_timeout(&to, Duration::from_millis(500)).map_err(|e| format!("{target}: {e}"))?;
            let _ = s.set_nodelay(true);
            let _ = s.set_write_timeout(Some(Duration::from_millis(200)));
            PelcoLink::Tcp(s)
        };
        Ok(PelcoD { link, addr })
    }

    /// Writes one frame.
    fn put(&mut self, f: &[u8; 7]) -> Result<bool, String> {
        match &mut self.link {
            PelcoLink::Tcp(s) => s.write_all(f),
            PelcoLink::Serial(s) => s.write_all(f),
        }
        .map(|_| true)
        .map_err(|e| e.to_string())
    }
}

impl Driver for PelcoD {
    fn send(&mut self, c: &Cmd) -> Result<bool, String> {
        match c {
            Cmd::Drive(v) => self.put(&pelco::drive(self.addr, v.pan, v.tilt, v.zoom, v.focus)),
            Cmd::Stop => self.put(&pelco::stop(self.addr)),
            Cmd::Memory { set, k } => self.put(&pelco::preset(self.addr, *set, k + 1)),
            // no absolute positions, no iris position, no auto modes on Pelco-D
            _ => Ok(false),
        }
    }
    fn read(&mut self) -> Result<Readback, String> {
        Ok(Readback { axes: Some(false), ..Readback::default() })
    }
    fn absolute(&self) -> bool {
        false
    }
}
