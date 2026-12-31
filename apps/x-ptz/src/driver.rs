// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The drivers: one per protocol, each turning the engine's commands into bytes on the wire and reading the head back.
//!
//! Why a separate file: the engine (engine.rs) knows commands and poses; only this file knows sockets. A camera's
//! worker owns its driver, so a slow camera never holds up another.
//!
//! - VISCA (Video System Control Architecture) over IP (Internet Protocol) (UDP (User Datagram Protocol) 52381): every command waits for its acknowledgement (150 milliseconds at most), never for completion (a long
//!   absolute move would block the stick). A syntax error means "this head has no such thing" (`Ok(false)`).
//! - Pelco-D over TCP (Transmission Control Protocol) (a serial-to-IP box) or a serial device path (set the baud with stty first): velocity and
//!   presets only, no read-back.

use crate::pelco;
use crate::profile::Profile;
use crate::visca::{self, Axis, Reply};
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

/// The signed speeds of every axis, −1 … 1. Why: the stick, the rocker and the faders send one of these.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Velocity {
    pub pan: f64,
    pub tilt: f64,
    pub zoom: f64,
    pub focus: f64,
    pub pedestal: f64,
    pub dolly: f64,
}

impl Velocity {
    /// True when every axis is still. Why: the deadman stops only a head that moves.
    pub fn is_still(&self) -> bool {
        [self.pan, self.tilt, self.zoom, self.focus, self.pedestal, self.dolly].iter().all(|speed| speed.abs() < 0.02)
    }
}

/// One command to a head. Why: the worker queues these; the driver sends them.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Drive(Velocity),
    Stop,
    /// pan and tilt in degrees, zoom in %, at speed 0 … 1
    Absolute { pan: f64, tilt: f64, zoom: Option<f64>, speed: f64 },
    Zoom(f64),
    Focus(f64),
    Iris(f64),
    AutoFocus(bool),
    AutoIris(bool),
    /// the head's own memory `preset` (0-based): set or recall
    Memory { set: bool, preset: u8 },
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
    pub pedestal_millimetres: Option<f64>,
    pub dolly_millimetres: Option<f64>,
    /// Some(true): the head drives `PED` / `DOLLY`; Some(false): it refused the inquiry
    pub axes: Option<bool>,
}

/// A head's driver. Why: the worker talks to every protocol the same way.
pub trait Driver: Send {
    /// Sends one command. Ok(false): the head has no such thing (the engine falls back or says so).
    fn send(&mut self, command: &Command) -> Result<bool, String>;
    /// Asks the head where it is. Why: the knobs follow the camera (#191).
    fn read(&mut self) -> Result<Readback, String>;
    /// True when the head takes absolute positions (a Tap-side fly-to needs them).
    fn absolute(&self) -> bool;
}

/// The VISCA over IP driver. Why: most PTZ (Pan-Tilt-Zoom) heads speak it.
pub struct ViscaIp {
    socket: UdpSocket,
    sequence: u32,
    reset: bool,
    /// the speeds last sent, so that only a changed axis goes out
    last: Velocity,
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
    /// Opens a socket to `address` ("10.0.0.20" or "10.0.0.20:52381").
    pub fn open(address: &str, profile: &'static Profile) -> Result<ViscaIp, String> {
        let target = if address.contains(':') { address.to_string() } else { format!("{address}:{}", visca::PORT) };
        let target_address = target.to_socket_addrs().map_err(|error| format!("{target}: {error}"))?.next().ok_or(format!("{target}: no address"))?;
        let socket = UdpSocket::bind(if target_address.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).map_err(|error| error.to_string())?;
        socket.connect(target_address).map_err(|error| error.to_string())?;
        Ok(ViscaIp { socket, sequence: 0, reset: false, last: Velocity::default(), timeout: Duration::from_millis(150), profile, pan_maximum: visca::PAN_SPEED_MAXIMUM, tilt_maximum: visca::TILT_SPEED_MAXIMUM })
    }

    /// Sends one message and waits for its reply. Gives the reply message (no header), or Err on time-out.
    fn exchange(&mut self, payload: u16, message: &[u8]) -> Result<Vec<u8>, String> {
        if let Some(refusal) = self.socket.peer_addr().ok().and_then(|camera| wbs_net::refuse_send(camera.ip())) {
            return Err(refusal);
        }
        if !self.reset {
            // the first message resets the head's counter, so our sequence numbers are the ones it expects
            self.reset = true;
            let _ = self.socket.send(&visca::reset_sequence(0));
            let _ = self.wait(0, true);
            self.sequence = 0;
        }
        self.sequence = self.sequence.wrapping_add(1);
        let sequence = self.sequence;
        self.socket.send(&visca::wrap(payload, sequence, message)).map_err(|error| error.to_string())?;
        let answer = self.wait(sequence, false);
        if answer.is_err() {
            // a head that was switched off and on again wants the sequence reset once more
            self.reset = false;
        }
        answer
    }

    /// Waits for the reply with sequence `sequence` (any control reply when `control`).
    fn wait(&mut self, sequence: u32, control: bool) -> Result<Vec<u8>, String> {
        let end = Instant::now() + self.timeout;
        let mut buffer = [0u8; 256];
        loop {
            let remaining = end.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("no answer".into());
            }
            let _ = self.socket.set_read_timeout(Some(remaining));
            let length = self.socket.recv(&mut buffer).map_err(|_| "no answer".to_string())?;
            let Some((payload, reply_sequence, message)) = visca::unwrap(&buffer[..length]) else { continue };
            if control && payload == visca::PAYLOAD_CONTROL_REPLY {
                return Ok(message.to_vec());
            }
            if payload == visca::PAYLOAD_REPLY && reply_sequence == sequence {
                return Ok(message.to_vec());
            }
        }
    }

    /// Sends a command: Ok(true) acknowledged, Ok(false) refused as unknown, Err on no answer or another error.
    fn command(&mut self, message: &[u8]) -> Result<bool, String> {
        let mut tries = 0;
        loop {
            let reply = self.exchange(visca::PAYLOAD_COMMAND, message)?;
            match visca::reply(&reply) {
                Some(Reply::Ack | Reply::Done) => return Ok(true),
                Some(Reply::Error(0x02)) => return Ok(false),
                // 03, command buffer full: a head runs two commands at most; wait for one to finish
                Some(Reply::Error(0x03)) if tries < BUSY_TRIES => {
                    tries += 1;
                    std::thread::sleep(BUSY_PAUSE);
                }
                Some(Reply::Error(code)) => return Err(format!("camera error {code:02X}")),
                _ => return Err("bad reply".into()),
            }
        }
    }

    /// Sends an inquiry: Some(answer bytes), None when the head does not know it.
    fn inquire(&mut self, message: &[u8]) -> Result<Option<Vec<u8>>, String> {
        let reply = self.exchange(visca::PAYLOAD_INQUIRY, message)?;
        match visca::reply(&reply) {
            Some(Reply::Answer(answer)) => Ok(Some(answer.to_vec())),
            Some(Reply::Error(_)) => Ok(None),
            _ => Err("bad reply".into()),
        }
    }
}

impl Driver for ViscaIp {
    fn send(&mut self, command: &Command) -> Result<bool, String> {
        match command {
            Command::Drive(velocity) => {
                // only the axes that changed: a held stick sends one pan-tilt message, not five
                let previous = self.last;
                let mut ok = true;
                if (velocity.pan, velocity.tilt) != (previous.pan, previous.tilt) {
                    ok &= self.command(&visca::pan_tilt_drive_within(velocity.pan, velocity.tilt, self.pan_maximum, self.tilt_maximum))?;
                }
                if velocity.zoom != previous.zoom {
                    ok &= self.command(&visca::zoom_drive(velocity.zoom))?;
                }
                if velocity.focus != previous.focus {
                    ok &= self.command(&visca::focus_drive(velocity.focus))?;
                }
                if velocity.pedestal != previous.pedestal {
                    ok &= self.command(&visca::axis_drive(Axis::Pedestal, velocity.pedestal))?;
                }
                if velocity.dolly != previous.dolly {
                    ok &= self.command(&visca::axis_drive(Axis::Dolly, velocity.dolly))?;
                }
                self.last = *velocity;
                Ok(ok)
            }
            Command::Stop => {
                let previous = self.last;
                self.last = Velocity::default();
                let mut ok = self.command(&visca::pan_tilt_stop())?;
                ok &= self.command(&visca::zoom_drive(0.0))?;
                ok &= self.command(&visca::focus_drive(0.0))?;
                // a plain head refuses the pedestal stop: that is no failure
                if previous.pedestal != 0.0 || previous.dolly != 0.0 {
                    let _ = self.command(&visca::axis_drive(Axis::Pedestal, 0.0));
                    let _ = self.command(&visca::axis_drive(Axis::Dolly, 0.0));
                }
                Ok(ok)
            }
            Command::Absolute { pan, tilt, zoom, speed } => {
                self.last.pan = 0.0;
                self.last.tilt = 0.0;
                let mut ok = self.command(&visca::pan_tilt_absolute(self.profile, *pan, *tilt, *speed, self.pan_maximum, self.tilt_maximum))?;
                if let Some(zoom) = zoom {
                    ok &= self.command(&visca::zoom_direct(*zoom))?;
                }
                Ok(ok)
            }
            Command::Zoom(zoom) => self.command(&visca::zoom_direct(*zoom)),
            Command::Focus(amount) => {
                self.command(&visca::focus_auto(false))?;
                self.command(&visca::focus_direct(self.profile, *amount))
            }
            Command::Iris(amount) => {
                // turning IRIS takes the head out of auto (#191: "turning IRIS with AUTO IRIS lit unlights it")
                let Some(position) = self.profile.iris_position(*amount) else { return Ok(false) };
                self.command(&visca::auto_iris(false))?;
                self.command(&visca::iris_direct(position))
            }
            Command::AutoFocus(on) => self.command(&visca::focus_auto(*on)),
            Command::AutoIris(on) => self.command(&visca::auto_iris(*on)),
            Command::Memory { set, preset } => self.command(&visca::memory(*set, *preset)),
        }
    }

    fn read(&mut self) -> Result<Readback, String> {
        let mut readback = Readback::default();
        if self.profile.asks_speed_step {
            if let Some(answer) = self.inquire(&visca::INQUIRY_SPEED_STEP)? {
                let extended = answer.first() == Some(&0x18);
                self.pan_maximum = if extended { visca::EXTENDED_SPEED_MAXIMUM } else { visca::PAN_SPEED_MAXIMUM };
                self.tilt_maximum = if extended { visca::EXTENDED_SPEED_MAXIMUM } else { visca::TILT_SPEED_MAXIMUM };
            }
        }
        if let Some(answer) = self.inquire(&visca::INQUIRY_PAN_TILT)? {
            let (pan_nibbles, tilt_nibbles) = (self.profile.pan_nibbles, self.profile.tilt_nibbles);
            if answer.len() != pan_nibbles + tilt_nibbles {
                // never turn a head by numbers that do not fit it
                return Err(format!("this head answers {} position digits, model {} expects {}: set the camera's model", answer.len(), self.profile.name, pan_nibbles + tilt_nibbles));
            }
            readback.pan = Some(visca::nibbles_to_degrees(&answer[..pan_nibbles], self.profile.units_per_degree));
            readback.tilt = Some(visca::nibbles_to_degrees(&answer[pan_nibbles..], self.profile.units_per_degree));
        }
        if let Some(answer) = self.inquire(&visca::INQUIRY_ZOOM)? {
            // past the optical end a head counts its digital zoom; the knob stops at 100 %
            readback.zoom = visca::from_nibbles(&answer).map(|raw| ((raw as f64 / visca::ZOOM_MAXIMUM).min(1.0) * 1000.0).round() / 10.0);
        }
        if let Some(answer) = self.inquire(&visca::INQUIRY_FOCUS)? {
            readback.focus = visca::from_nibbles(&answer).map(|raw| visca::focus_percent(self.profile, raw));
        }
        if let Some(answer) = self.inquire(&visca::INQUIRY_FOCUS_MODE)? {
            readback.autofocus = answer.first().map(|mode| *mode == 0x02);
        }
        if let Some(answer) = self.inquire(&visca::INQUIRY_EXPOSURE_MODE)? {
            readback.autoiris = answer.first().map(|mode| *mode == 0x00);
        }
        if let Some(answer) = self.inquire(&visca::INQUIRY_IRIS)? {
            if answer.len() >= 4 {
                readback.iris = self.profile.iris_aperture(((answer[2] as u16 & 0xF) << 4) | (answer[3] as u16 & 0xF));
            }
        }
        match self.inquire(&visca::INQUIRY_AXES)? {
            Some(answer) => {
                readback.axes = Some(true);
                readback.pedestal_millimetres = visca::from_nibbles(&answer).map(|raw| raw as i16 as f64);
                readback.dolly_millimetres = answer.get(4..).and_then(visca::from_nibbles).map(|raw| raw as i16 as f64);
            }
            None => readback.axes = Some(false),
        }
        Ok(readback)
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

/// Tells if `target` is a character device below /dev.
///
/// Why: the address comes from a caller. Any other path is a file that the frames would write over, or a pipe that
/// holds the camera's worker for ever.
fn is_serial_device(target: &str) -> bool {
    #[cfg(unix)]
    let is_device = std::fs::metadata(target).is_ok_and(|metadata| std::os::unix::fs::FileTypeExt::is_char_device(&metadata.file_type()));
    #[cfg(not(unix))]
    let is_device = true;
    is_device && target.starts_with("/dev/") && !target.split('/').any(|part| part == "..")
}

/// The Pelco-D driver.
pub struct PelcoDriver {
    link: PelcoLink,
    address: u8,
}

impl PelcoDriver {
    /// Opens `target` ("host:port" for TCP, "/dev/ttyUSB0" for a serial device) for camera address `address`.
    pub fn open(target: &str, address: u8) -> Result<PelcoDriver, String> {
        let link = if target.starts_with('/') {
            if !is_serial_device(target) {
                return Err(format!("{target}: not a serial device"));
            }
            PelcoLink::Serial(std::fs::OpenOptions::new().write(true).open(target).map_err(|error| format!("{target}: {error}"))?)
        } else {
            let target_address = target.to_socket_addrs().map_err(|error| format!("{target}: {error}"))?.next().ok_or(format!("{target}: no address"))?;
            let stream = TcpStream::connect_timeout(&target_address, Duration::from_millis(500)).map_err(|error| format!("{target}: {error}"))?;
            let _ = stream.set_nodelay(true);
            let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
            PelcoLink::Tcp(stream)
        };
        Ok(PelcoDriver { link, address })
    }

    /// Writes one frame.
    fn put(&mut self, frame: &[u8; 7]) -> Result<bool, String> {
        match &mut self.link {
            PelcoLink::Tcp(stream) => stream.write_all(frame),
            PelcoLink::Serial(stream) => stream.write_all(frame),
        }
        .map(|_| true)
        .map_err(|error| error.to_string())
    }
}

impl Driver for PelcoDriver {
    fn send(&mut self, command: &Command) -> Result<bool, String> {
        match command {
            Command::Drive(velocity) => self.put(&pelco::drive(self.address, velocity.pan, velocity.tilt, velocity.zoom, velocity.focus)),
            Command::Stop => self.put(&pelco::stop(self.address)),
            Command::Memory { set, preset } => self.put(&pelco::preset(self.address, *set, preset + 1)),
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
