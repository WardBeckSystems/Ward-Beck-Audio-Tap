// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The PTZ (Pan-Tilt-Zoom) engine: the cameras, one worker thread each, the presets, the fly-to, PATH, LOOK-AT and the
//! tallies.
//!
//! Why a separate file: the engine is the job; api.rs reads the HTTP (HyperText Transfer Protocol) bodies into calls
//! here, plugin.rs joins the host. An `Engine` is a value (not a global) so that each unit test runs its own beside its
//! own simulator.
//!
//! How a move travels: the face POSTs a velocity; `drive` puts it in the camera's slot (the newest replaces the one
//! waiting: "latest wins", so a held stick never queues) and wakes the worker; the worker sends it at most every
//! `MINIMUM_GAP`. A velocity not refreshed for `DEADMAN` stops the head (a closed page must not leave a camera turning).
//! Discrete commands (presets, absolute positions, modes) queue in order. While a face shows (GET /api/ptz?watch=1
//! within `WATCH`), each worker asks its head where it is every `READ_EVERY` (lazy off screen).

use crate::driver::{Command, Driver, PelcoDriver, Readback, Velocity, ViscaIp};
use crate::freed;
use crate::tsl_in;
use crate::profile::{Profile, STANDARD};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::net::UdpSocket;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

/// The presets each camera keeps (the PRESETS module's six keys, #193).
pub const PRESETS: usize = 6;
/// The shortest time between two velocity messages to one head. Why: a held stick must not flood a camera.
pub const MINIMUM_GAP: Duration = Duration::from_millis(40);
/// A velocity not refreshed in this time stops the head. Why: the face resends every 250 milliseconds while held.
pub const DEADMAN: Duration = Duration::from_millis(1000);
/// How often a watched camera is asked where it is (#191: every 200 milliseconds while the face is shown).
pub const READ_EVERY: Duration = Duration::from_millis(200);
/// How long one GET ?watch=1 keeps the read-back going. Why: the face polls each 250 milliseconds; two missed polls
/// end it.
pub const WATCH: Duration = Duration::from_millis(2000);
/// One step of a Tap-side fly-to. Why: 20 absolute positions a second look smooth on a head.
const FLY_STEP: Duration = Duration::from_millis(50);
/// The FLY knob's range in seconds (#193).
pub const FLY_MAXIMUM_SECONDS: f64 = 10.0;
/// The RATE knob's range (#190).
pub const RATE_MINIMUM: f64 = 0.1;
pub const RATE_MAXIMUM: f64 = 2.0;
/// The pan and tilt ranges the face and IS-12 use (#190).
pub const PAN_RANGE: f64 = 170.0;
pub const TILT_RANGE: f64 = 60.0;
/// The lines kept in the event list. Why: the face shows the last one; the list must have a limit.
const EVENTS: usize = 32;

/// The protocol a camera speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Visca,
    PelcoD,
}

impl Protocol {
    /// The name in the API (Application Programming Interface) ("visca", "pelco-d").
    pub fn name(self) -> &'static str {
        match self {
            Protocol::Visca => "visca",
            Protocol::PelcoD => "pelco-d",
        }
    }
    /// Reads a name; None for an unknown one.
    pub fn parse(text: &str) -> Option<Protocol> {
        match text.to_ascii_lowercase().replace(['_', ' '], "-").as_str() {
            "visca" | "visca-ip" | "visca-over-ip" => Some(Protocol::Visca),
            "pelco-d" | "pelco" | "pelcod" => Some(Protocol::PelcoD),
            _ => None,
        }
    }
}

/// Where a camera stands in the PLACEMENT, in the placement's own units, and which way it faces (degrees, 0 = along).
/// The settings file and the API keep the placement's own keys: across is "x", along is "y", height is "z".
/// Why: LOOK-AT turns a placed talent's across / along into pan / tilt from here.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub across: f64,
    pub along: f64,
    pub height: f64,
    pub heading: f64,
}

/// What the user set for a camera (kept in ptz.json).
#[derive(Clone, Debug, PartialEq)]
pub struct Configuration {
    /// the camera's number (the key "n" in the settings file and the API)
    pub number: u32,
    pub name: String,
    pub protocol: Protocol,
    /// the VISCA (Video System Control Architecture) head's numbers (profile.rs); Pelco-D does not use it
    pub profile: &'static Profile,
    /// "10.0.0.20", "10.0.0.20:52381", "10.0.0.30:4001" (Pelco over TCP (Transmission Control Protocol)) or
    /// "/dev/ttyUSB0"
    pub address: String,
    /// the Pelco-D camera address (1 … 255)
    pub pelco_address: u8,
    /// the NMOS (Networked Media Open Specifications) / MXL (Media eXchange Layer) video flow of this camera, when
    /// known (the POOL MANAGER's "C" group)
    pub flow_id: Option<String>,
    /// the FreeD camera id whose D1 messages are this camera's position
    pub freed_id: Option<u8>,
    /// the TSL (Television Systems Limited) display address whose tally is this camera's; None: no TSL tally
    pub tsl_address: Option<u16>,
    pub place: Place,
}

/// A stored preset. None in a field: the head did not say (a Pelco-D head stores in its own memory only).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pose {
    pub pan: Option<f64>,
    pub tilt: Option<f64>,
    pub zoom: Option<f64>,
}

/// What the engine knows of a camera now.
#[derive(Clone, Debug, Default)]
pub struct Live {
    pub online: bool,
    pub error: String,
    pub readback: Readback,
    /// the speeds last sent to the head (RATE applied)
    pub moving: Velocity,
    /// the speeds the controls ask for now (before RATE): a partial move keeps the other axes
    pub want: Velocity,
    /// when a control last asked for a speed: the DMX (Digital Multiplex lighting control) output's deadman
    pub asked_at: Option<Instant>,
    pub rate: f64,
    /// the programme tally lamp
    pub programme: bool,
    /// the preview tally lamp
    pub preview: bool,
    pub presets: [Option<Pose>; PRESETS],
    /// the preset a fly-to or recall is going to (0-based)
    pub going_to: Option<usize>,
    pub flying: bool,
    pub freed_at: Option<Instant>,
}

/// One queued job for a worker.
#[derive(Clone, Debug)]
enum Job {
    Command(Command),
    Store(usize),
    Recall(usize, f64),
    Aim { pan: f64, tilt: f64, fly: f64 },
    Clear(usize),
}

/// A Tap-side fly-to: from, to, start and length. Why: a head without memories, or a FLY time > 0.
#[derive(Clone, Copy, Debug)]
struct Fly {
    from: (f64, f64, Option<f64>),
    to: (f64, f64, Option<f64>),
    start: Instant,
    duration: f64,
}

/// What waits for the worker.
#[derive(Default)]
struct Slot {
    velocity: Option<Velocity>,
    velocity_at: Option<Instant>,
    queue: VecDeque<Job>,
}

/// One camera: its settings, its state, its slot and its worker's stop flag.
pub struct Camera {
    pub configuration: Mutex<Configuration>,
    live: Mutex<Live>,
    slot: Mutex<Slot>,
    wake: Condvar,
    stop: AtomicBool,
}

/// Locks a mutex, poisoned or not. Why: a panicked worker must not take the API down with it.
fn lock_any<Guarded>(mutex: &Mutex<Guarded>) -> MutexGuard<'_, Guarded> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Camera {
    /// A copy of what is known now.
    pub fn live(&self) -> Live {
        lock_any(&self.live).clone()
    }
    /// The camera's settings now.
    pub fn configuration(&self) -> Configuration {
        lock_any(&self.configuration).clone()
    }
    /// Queues a job and wakes the worker.
    fn push(&self, job: Job) {
        lock_any(&self.slot).queue.push_back(job);
        self.wake.notify_all();
    }
    /// Puts a velocity in the slot (the newest replaces the one waiting) and wakes the worker.
    fn put_velocity(&self, velocity: Velocity) {
        let mut slot = lock_any(&self.slot);
        slot.velocity = Some(velocity);
        slot.velocity_at = Some(Instant::now());
        drop(slot);
        self.wake.notify_all();
    }
}

/// The PTZ engine.
pub struct Engine {
    me: Weak<Engine>,
    cameras: Mutex<Vec<Arc<Camera>>>,
    selected: Mutex<u32>,
    fly_seconds: Mutex<f64>,
    watch_until: Mutex<Option<Instant>>,
    /// PATH: its stop flag, and the preset it is on (0-based)
    path: Mutex<Option<(Arc<AtomicBool>, u32)>>,
    path_at: Mutex<Option<usize>>,
    events: Mutex<VecDeque<(u64, String)>>,
    /// the DMX (Digital Multiplex lighting control) output's settings (dmx.rs)
    dmx: Mutex<crate::dmx::Output>,
    /// The address and the port of the FreeD listener.
    freed_listen: Mutex<Option<(String, u16)>>,
    /// where TSL tally is listened for, as it was asked
    tsl_listen: Mutex<Option<(String, u16)>>,
    save_to: Option<PathBuf>,
}

/// Gives Unix time in milliseconds. Why: the event list carries it.
fn now_milliseconds() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_millis() as u64).unwrap_or(0)
}

/// Gives the reason for a refusal when the profile is Local only and `bind` is not on 127.0.0.1 (or ::1).
/// Why: Local only opens nothing to another computer, whatever address is asked (Tap #115).
pub(crate) fn refused_off_loopback(bind: &str, loopback_only: bool) -> Result<(), String> {
    use std::net::ToSocketAddrs;
    let on_this_computer = || bind.to_socket_addrs().is_ok_and(|mut addresses| addresses.all(|address| address.ip().is_loopback()));
    if loopback_only && !on_this_computer() {
        return Err("profile local: listen on 127.0.0.1 only".into());
    }
    Ok(())
}

/// The most cameras, and the highest number of one. Why: each camera has a thread, and every number up to the highest
/// has its parameters (`plugin::declare_cameras`). The parameter `ptz/camera` ends here too.
pub const MOST_CAMERAS: usize = 64;

/// Smoothstep 0 … 1. Why: a fly-to eases out of one shot and into the next, as an operator would.
fn ease(progress: f64) -> f64 {
    let progress = progress.clamp(0.0, 1.0);
    progress * progress * (3.0 - 2.0 * progress)
}

/// The pan and tilt (degrees) that aim a camera at `place` on a point. Why: LOOK-AT (#193).
pub fn aim(place: &Place, across: f64, along: f64, height: f64) -> (f64, f64) {
    let (delta_across, delta_along, delta_height) = (across - place.across, along - place.along, height - place.height);
    // Into -180 … 180 in one step: a heading comes from a caller or a file, and can be any number.
    let pan = (delta_across.atan2(delta_along).to_degrees() - place.heading + 180.0).rem_euclid(360.0) - 180.0;
    let tilt = delta_height.atan2((delta_across * delta_across + delta_along * delta_along).sqrt()).to_degrees();
    (pan.clamp(-PAN_RANGE, PAN_RANGE), tilt.clamp(-TILT_RANGE, TILT_RANGE))
}

impl Engine {
    /// Makes an engine. `save_to`: the settings file (None in the tests). It reads the file and starts the workers.
    pub fn new(save_to: Option<PathBuf>) -> Arc<Engine> {
        let engine = Arc::new_cyclic(|me| Engine {
            me: me.clone(),
            cameras: Mutex::new(Vec::new()),
            selected: Mutex::new(1),
            fly_seconds: Mutex::new(2.0),
            watch_until: Mutex::new(None),
            path: Mutex::new(None),
            path_at: Mutex::new(None),
            events: Mutex::new(VecDeque::new()),
            dmx: Mutex::new(Default::default()),
            freed_listen: Mutex::new(None),
            tsl_listen: Mutex::new(None),
            save_to,
        });
        engine.load();
        engine
    }

    /// Notes an event (the face shows the last one; the log gets each). Why: a fault must say what it was.
    pub fn event(&self, message: impl Into<String>) {
        let text = message.into();
        wbs_log::information("ptz", &text);
        let mut events = lock_any(&self.events);
        events.push_front((now_milliseconds(), text));
        events.truncate(EVENTS);
    }

    /// The DMX (Digital Multiplex lighting control) output's settings.
    pub fn dmx(&self) -> crate::dmx::Output {
        lock_any(&self.dmx).clone()
    }

    /// Changes the DMX output's settings and keeps them.
    pub fn set_dmx(&self, asked: &Value) -> Result<(), String> {
        let changed = self.dmx().changed(asked)?;
        *lock_any(&self.dmx) = changed;
        self.save();
        Ok(())
    }

    /// The cameras, in number order.
    pub fn cameras(&self) -> Vec<Arc<Camera>> {
        let mut cameras = lock_any(&self.cameras).clone();
        cameras.sort_by_key(|camera| lock_any(&camera.configuration).number);
        cameras
    }

    /// The camera numbered `number`.
    pub fn camera(&self, number: u32) -> Option<Arc<Camera>> {
        lock_any(&self.cameras).iter().find(|camera| lock_any(&camera.configuration).number == number).cloned()
    }

    /// The camera the bucket drives now (CAMERA SELECT), if it exists.
    pub fn selected(&self) -> u32 {
        *lock_any(&self.selected)
    }

    /// Selects camera `number`. Err for a number with no camera.
    pub fn select(&self, number: u32) -> Result<(), String> {
        if self.camera(number).is_none() {
            return Err(format!("no camera {number}"));
        }
        *lock_any(&self.selected) = number;
        self.save();
        Ok(())
    }

    /// The FLY time in seconds.
    pub fn fly_seconds(&self) -> f64 {
        *lock_any(&self.fly_seconds)
    }

    /// Sets the FLY time (clamped 0 … 10 seconds).
    pub fn set_fly(&self, seconds: f64) {
        *lock_any(&self.fly_seconds) = seconds.clamp(0.0, FLY_MAXIMUM_SECONDS);
        self.save();
    }

    /// Keeps the read-back going for `WATCH`. Why: GET /api/ptz?watch=1 from a face that shows.
    pub fn watch(&self) {
        *lock_any(&self.watch_until) = Some(Instant::now() + WATCH);
    }

    /// True while a face shows.
    fn watched(&self) -> bool {
        lock_any(&self.watch_until).is_some_and(|until| Instant::now() < until)
    }

    /// Adds a camera and starts its worker. Gives its number (the lowest free one).
    pub fn add(&self, mut settings: Configuration, presets: [Option<Pose>; PRESETS], rate: f64) -> u32 {
        let number = {
            let cameras = lock_any(&self.cameras);
            let used: Vec<u32> = cameras.iter().map(|camera| lock_any(&camera.configuration).number).collect();
            if settings.number > 0 && !used.contains(&settings.number) {
                settings.number
            } else {
                (1..).find(|candidate| !used.contains(candidate)).unwrap_or(1)
            }
        };
        settings.number = number;
        if settings.name.trim().is_empty() {
            settings.name = format!("CAM {number}");
        }
        let camera = Arc::new(Camera {
            configuration: Mutex::new(settings),
            live: Mutex::new(Live { rate: rate.clamp(RATE_MINIMUM, RATE_MAXIMUM), presets, ..Live::default() }),
            slot: Mutex::new(Slot::default()),
            wake: Condvar::new(),
            stop: AtomicBool::new(false),
        });
        lock_any(&self.cameras).push(camera.clone());
        let me = self.me.clone();
        let _ = std::thread::Builder::new().name(format!("ptz-cam-{number}")).spawn(move || worker(camera, me));
        number
    }

    /// Removes camera `number` and stops its worker. Gives false when there is none.
    pub fn remove(&self, number: u32) -> bool {
        let mut cameras = lock_any(&self.cameras);
        let Some(position) = cameras.iter().position(|camera| lock_any(&camera.configuration).number == number) else { return false };
        let camera = cameras.remove(position);
        camera.stop.store(true, Ordering::SeqCst);
        camera.wake.notify_all();
        drop(cameras);
        self.save();
        true
    }

    /// Changes a camera's settings with `change`; a new address or protocol restarts its worker's driver.
    pub fn configure(&self, number: u32, change: impl FnOnce(&mut Configuration)) -> Result<(), String> {
        let camera = self.camera(number).ok_or(format!("no camera {number}"))?;
        change(&mut lock_any(&camera.configuration));
        camera.wake.notify_all();
        self.save();
        Ok(())
    }

    /// Drives camera `number`: each Some speed replaces that axis, the others keep what was asked (the stick and the
    /// ZOOM rocker held together). RATE scales pan and tilt. Why: the stick, the rocker, `PED` / `DOLLY`.
    pub fn drive(&self, number: u32, ask: [Option<f64>; 6]) -> Result<(), String> {
        let camera = self.camera(number).ok_or(format!("no camera {number}"))?;
        let (rate, mut velocity) = {
            let mut live = lock_any(&camera.live);
            live.asked_at = Some(Instant::now());
            let want = &mut live.want;
            for (slot, asked) in [&mut want.pan, &mut want.tilt, &mut want.zoom, &mut want.focus, &mut want.pedestal, &mut want.dolly].into_iter().zip(ask) {
                if let Some(speed) = asked {
                    *slot = if speed.is_finite() { speed.clamp(-1.0, 1.0) } else { 0.0 };
                }
            }
            (live.rate, live.want)
        };
        velocity.pan = (velocity.pan * rate).clamp(-1.0, 1.0);
        velocity.tilt = (velocity.tilt * rate).clamp(-1.0, 1.0);
        camera.put_velocity(velocity);
        Ok(())
    }

    /// Stops every axis of camera `number` at once (STOP, a stick let go), and any fly-to or PATH on it.
    pub fn stop(&self, number: u32) -> Result<(), String> {
        let camera = self.camera(number).ok_or(format!("no camera {number}"))?;
        if lock_any(&self.path).as_ref().is_some_and(|(_, path_camera)| *path_camera == number) {
            self.path_stop();
        }
        lock_any(&camera.live).want = Velocity::default();
        {
            let mut slot = lock_any(&camera.slot);
            slot.velocity = None;
            slot.queue.retain(|job| !matches!(job, Job::Recall(..) | Job::Aim { .. }));
            slot.queue.push_front(Job::Command(Command::Stop));
        }
        camera.wake.notify_all();
        Ok(())
    }

    /// Sends one discrete command to camera `number` (absolute pan / tilt / zoom, focus, iris, the auto keys).
    pub fn command(&self, number: u32, command: Command) -> Result<(), String> {
        let camera = self.camera(number).ok_or(format!("no camera {number}"))?;
        // the knobs answer at once, before the next read-back
        {
            let mut live = lock_any(&camera.live);
            match &command {
                Command::Iris(iris) => {
                    live.readback.iris = Some(*iris);
                    live.readback.autoiris = Some(false);
                }
                Command::Focus(focus) => {
                    live.readback.focus = Some(*focus);
                    live.readback.autofocus = Some(false);
                }
                Command::Zoom(zoom) => live.readback.zoom = Some(*zoom),
                Command::AutoIris(on) => live.readback.autoiris = Some(*on),
                Command::AutoFocus(on) => live.readback.autofocus = Some(*on),
                _ => {}
            }
        }
        // a newer position of the same knob replaces one still waiting (latest wins for knobs too)
        {
            let mut slot = lock_any(&camera.slot);
            let same = |job: &Job| matches!((job, &command),
                (Job::Command(Command::Iris(_)), Command::Iris(_)) | (Job::Command(Command::Focus(_)), Command::Focus(_)) | (Job::Command(Command::Zoom(_)), Command::Zoom(_))
                | (Job::Command(Command::Absolute { .. }), Command::Absolute { .. }));
            slot.queue.retain(|job| !same(job));
        }
        camera.push(Job::Command(command));
        Ok(())
    }

    /// Sets camera `number`'s RATE (0.1 … 2×).
    pub fn set_rate(&self, number: u32, rate: f64) -> Result<(), String> {
        let camera = self.camera(number).ok_or(format!("no camera {number}"))?;
        lock_any(&camera.live).rate = rate.clamp(RATE_MINIMUM, RATE_MAXIMUM);
        self.save();
        Ok(())
    }

    /// Stores preset `preset` (0-based) on camera `number`: where it is now, and in the head's own memory.
    pub fn store(&self, number: u32, preset: usize) -> Result<(), String> {
        let camera = self.camera(number).ok_or(format!("no camera {number}"))?;
        if preset >= PRESETS {
            return Err(format!("preset {} is not 1-{PRESETS}", preset + 1));
        }
        camera.push(Job::Store(preset));
        Ok(())
    }

    /// Recalls preset `preset` (0-based) on camera `number` over the FLY time.
    pub fn recall(&self, number: u32, preset: usize) -> Result<(), String> {
        let camera = self.camera(number).ok_or(format!("no camera {number}"))?;
        if preset >= PRESETS {
            return Err(format!("preset {} is not 1-{PRESETS}", preset + 1));
        }
        if lock_any(&camera.live).presets[preset].is_none() {
            return Err(format!("preset {} is empty", preset + 1));
        }
        camera.push(Job::Recall(preset, self.fly_seconds()));
        Ok(())
    }

    /// Clears preset `preset` on camera `number`.
    pub fn clear(&self, number: u32, preset: usize) -> Result<(), String> {
        let camera = self.camera(number).ok_or(format!("no camera {number}"))?;
        if preset >= PRESETS {
            return Err(format!("preset {} is not 1-{PRESETS}", preset + 1));
        }
        camera.push(Job::Clear(preset));
        Ok(())
    }

    /// Aims camera `number` at a point of the placement (its own units) over the FLY time. Gives the pan and tilt.
    pub fn look_at(&self, number: u32, across: f64, along: f64, height: f64) -> Result<(f64, f64), String> {
        let camera = self.camera(number).ok_or(format!("no camera {number}"))?;
        let (pan, tilt) = aim(&lock_any(&camera.configuration).place, across, along, height);
        camera.push(Job::Aim { pan, tilt, fly: self.fly_seconds() });
        Ok((pan, tilt))
    }

    /// Sets camera `number`'s tally lamps (from the TALLY bucket: TSL (Television Systems Limited tally protocol) or
    /// IS-07).
    pub fn tally(&self, number: u32, programme: bool, preview: bool) -> Result<(), String> {
        let camera = self.camera(number).ok_or(format!("no camera {number}"))?;
        let mut live = lock_any(&camera.live);
        live.programme = programme;
        live.preview = preview;
        Ok(())
    }

    /// PATH: recalls the stored presets of camera `number` in order 1 → 6, each after the FLY time (at least 1 second),
    /// once.
    pub fn path_start(&self, number: u32) -> Result<(), String> {
        let camera = self.camera(number).ok_or(format!("no camera {number}"))?;
        let stored: Vec<usize> = lock_any(&camera.live).presets.iter().enumerate().filter(|(_, pose)| pose.is_some()).map(|(preset, _)| preset).collect();
        if stored.is_empty() {
            return Err("no stored presets".into());
        }
        self.path_stop();
        let flag = Arc::new(AtomicBool::new(false));
        *lock_any(&self.path) = Some((flag.clone(), number));
        let me = self.me.clone();
        let _ = std::thread::Builder::new().name("ptz-path".into()).spawn(move || {
            for preset in stored {
                let Some(engine) = me.upgrade() else { return };
                if flag.load(Ordering::SeqCst) {
                    return;
                }
                *lock_any(&engine.path_at) = Some(preset);
                let fly = engine.fly_seconds();
                camera.push(Job::Recall(preset, fly));
                drop(engine);
                // each after its FLY time, so the head arrives before it leaves again
                let end = Instant::now() + Duration::from_secs_f64(fly.max(1.0));
                while Instant::now() < end {
                    if flag.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            if let Some(engine) = me.upgrade() {
                let mut path = lock_any(&engine.path);
                if path.as_ref().is_some_and(|(running_flag, _)| Arc::ptr_eq(running_flag, &flag)) {
                    *path = None;
                    *lock_any(&engine.path_at) = None;
                }
            }
        });
        Ok(())
    }

    /// Stops PATH.
    pub fn path_stop(&self) {
        if let Some((flag, _)) = lock_any(&self.path).take() {
            flag.store(true, Ordering::SeqCst);
        }
        *lock_any(&self.path_at) = None;
    }

    /// The camera PATH runs on, and the preset it is on.
    pub fn path_state(&self) -> Option<(u32, Option<usize>)> {
        lock_any(&self.path).as_ref().map(|(_, number)| (*number, *lock_any(&self.path_at)))
    }

    /// Listens for FreeD D1 on UDP (User Datagram Protocol) `bind` ("0.0.0.0:40000"). Gives the port. Why: position
    /// read-back from FreeD. One listener; a second call with another address is refused until the Tap restarts, as
    /// `start_tsl` does: each listener is a socket and a thread.
    pub fn start_freed(&self, bind: &str) -> Result<u16, String> {
        let mut listen = lock_any(&self.freed_listen);
        if let Some((known, port)) = listen.as_ref() {
            return if known == bind { Ok(*port) } else { Err(format!("FreeD is already listened for on {known}")) };
        }
        refused_off_loopback(bind, wbs_common::profile::gates().loopback_only).map_err(|error| format!("FreeD {bind}: {error}"))?;
        let socket = UdpSocket::bind(bind).map_err(|error| format!("FreeD {bind}: {error}"))?;
        let port = socket.local_addr().map_err(|error| error.to_string())?.port();
        let _ = socket.set_read_timeout(Some(Duration::from_millis(200)));
        *listen = Some((bind.to_string(), port));
        drop(listen);
        let me = self.me.clone();
        let _ = std::thread::Builder::new().name("ptz-freed".into()).spawn(move || {
            let mut buffer = [0u8; 256];
            loop {
                if wbs_common::is_shutting_down() {
                    return;
                }
                let received = socket.recv(&mut buffer);
                let Some(engine) = me.upgrade() else { return };
                let Ok(length) = received else { continue };
                let Some(packet) = freed::parse(&buffer[..length]) else { continue };
                for camera in engine.cameras() {
                    if lock_any(&camera.configuration).freed_id == Some(packet.id) {
                        let mut live = lock_any(&camera.live);
                        live.readback.pan = Some(packet.pan);
                        live.readback.tilt = Some(packet.tilt);
                        live.readback.pedestal_millimetres = Some(packet.height_millimetres);
                        live.readback.dolly_millimetres = Some(packet.track_millimetres);
                        live.freed_at = Some(Instant::now());
                        live.online = true;
                    }
                }
            }
        });
        Ok(port)
    }

    /// Listens for TSL (Television Systems Limited) tally, v3.1 or v5.0, on UDP (User Datagram Protocol) `bind`.
    /// Gives the port. Only when asked (and again after a restart): nothing listens by itself. One listener; a second
    /// call with another address is refused until the Tap restarts.
    pub fn start_tsl(&self, bind: &str) -> Result<u16, String> {
        let mut listen = lock_any(&self.tsl_listen);
        if let Some((known, port)) = listen.as_ref() {
            return if known == bind { Ok(*port) } else { Err(format!("TSL tally is already listened for on {known}")) };
        }
        refused_off_loopback(bind, wbs_common::profile::gates().loopback_only).map_err(|error| format!("TSL {bind}: {error}"))?;
        let socket = UdpSocket::bind(bind).map_err(|error| format!("TSL {bind}: {error}"))?;
        let port = socket.local_addr().map_err(|error| error.to_string())?.port();
        let _ = socket.set_read_timeout(Some(Duration::from_millis(200)));
        *listen = Some((bind.to_string(), port));
        drop(listen);
        let me = self.me.clone();
        let _ = std::thread::Builder::new().name("ptz-tsl".into()).spawn(move || {
            let mut buffer = [0u8; 2048];
            loop {
                if wbs_common::is_shutting_down() {
                    return;
                }
                let received = socket.recv(&mut buffer);
                let Some(engine) = me.upgrade() else { return };
                let Ok(length) = received else { continue };
                for tally in tsl_in::parse(&buffer[..length]) {
                    for camera in engine.cameras() {
                        if lock_any(&camera.configuration).tsl_address == Some(tally.address) {
                            let mut live = lock_any(&camera.live);
                            live.programme = tally.programme;
                            live.preview = tally.preview;
                        }
                    }
                }
            }
        });
        Ok(port)
    }

    /// The TSL tally port listened on, if any.
    pub fn tsl_port(&self) -> Option<u16> {
        lock_any(&self.tsl_listen).as_ref().map(|(_, port)| *port)
    }

    /// The FreeD port listened on, if any.
    pub fn freed_port(&self) -> Option<u16> {
        lock_any(&self.freed_listen).as_ref().map(|(_, port)| *port)
    }

    /// The last events, newest first.
    pub fn events(&self) -> Vec<(u64, String)> {
        lock_any(&self.events).iter().cloned().collect()
    }

    /// Writes the settings, the presets and the picks to the settings file. A write error is logged once.
    pub fn save(&self) {
        let Some(path) = &self.save_to else { return };
        let cameras: Vec<Value> = self
            .cameras()
            .iter()
            .map(|camera| {
                let (settings, live) = (camera.configuration(), camera.live());
                json!({
                    "n": settings.number, "name": settings.name, "protocol": settings.protocol.name(), "model": settings.profile.name, "address": settings.address,
                    "pelco_addr": settings.pelco_address, "flow_id": settings.flow_id, "freed_id": settings.freed_id, "tsl_address": settings.tsl_address,
                    "place": {"x": settings.place.across, "y": settings.place.along, "z": settings.place.height, "heading": settings.place.heading},
                    "rate": live.rate,
                    "presets": live.presets.iter().map(|preset| preset.map(|pose| json!({"pan": pose.pan, "tilt": pose.tilt, "zoom": pose.zoom}))).collect::<Vec<_>>(),
                })
            })
            .collect();
        let listen = lock_any(&self.tsl_listen).as_ref().map(|(bind, _)| bind.clone());
        let document = json!({"selected": self.selected(), "fly_s": self.fly_seconds(), "tsl": listen, "dmx": self.dmx().json(), "cameras": cameras});
        if let Err(error) = std::fs::write(path, document.to_string()) {
            wbs_log::log_limited(wbs_log::Level::Warn, "ptz", "save", Duration::from_secs(60), &format!("{}: {error}", path.display()));
        }
    }

    /// Reads the settings file and starts a worker for each camera in it. A missing or bad file: no cameras.
    fn load(&self) {
        let Some(path) = &self.save_to else { return };
        let Some(document) = std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) else { return };
        for camera in document["cameras"].as_array().into_iter().flatten() {
            let Some(settings) = configuration_of(camera) else { continue };
            let mut presets = [None; PRESETS];
            for (index, preset) in camera["presets"].as_array().into_iter().flatten().enumerate().take(PRESETS) {
                if preset.is_object() {
                    presets[index] = Some(Pose { pan: preset["pan"].as_f64(), tilt: preset["tilt"].as_f64(), zoom: preset["zoom"].as_f64() });
                }
            }
            self.add(settings, presets, camera["rate"].as_f64().unwrap_or(1.0));
        }
        if let Some(bind) = document["tsl"].as_str() {
            if let Err(error) = self.start_tsl(bind) {
                self.event(error);
            }
        }
        if let Ok(output) = crate::dmx::Output::default().changed(&document["dmx"]) {
            *lock_any(&self.dmx) = output;
        }
        *lock_any(&self.selected) = document["selected"].as_u64().unwrap_or(1) as u32;
        *lock_any(&self.fly_seconds) = document["fly_s"].as_f64().unwrap_or(2.0).clamp(0.0, FLY_MAXIMUM_SECONDS);
    }
}

/// Reads a camera's settings from JSON (JavaScript Object Notation) (the settings file, or POST {add}). None without an address.
pub fn configuration_of(camera: &Value) -> Option<Configuration> {
    let address = camera["address"].as_str()?.trim().to_string();
    if address.is_empty() {
        return None;
    }
    let place = &camera["place"];
    Some(Configuration {
        // A number past the last one is as none: the camera takes the lowest free one (`Engine::add`).
        number: camera["n"].as_u64().filter(|number| *number <= MOST_CAMERAS as u64).unwrap_or(0) as u32,
        name: camera["name"].as_str().unwrap_or("").trim().to_uppercase(),
        protocol: camera["protocol"].as_str().and_then(Protocol::parse).unwrap_or(Protocol::Visca),
        profile: camera["model"].as_str().and_then(Profile::parse).unwrap_or(&STANDARD),
        address,
        pelco_address: camera["pelco_addr"].as_u64().unwrap_or(1).clamp(1, 255) as u8,
        flow_id: camera["flow_id"].as_str().filter(|text| !text.is_empty()).map(String::from),
        freed_id: camera["freed_id"].as_u64().map(|id| id.min(255) as u8),
        tsl_address: camera["tsl_address"].as_u64().map(|address| address.min(65534) as u16),
        place: Place {
            across: place["x"].as_f64().unwrap_or(0.0),
            along: place["y"].as_f64().unwrap_or(0.0),
            height: place["z"].as_f64().unwrap_or(0.0),
            heading: place["heading"].as_f64().unwrap_or(0.0),
        },
    })
}

/// Opens the driver of a camera's settings.
fn open(settings: &Configuration) -> Result<Box<dyn Driver>, String> {
    Ok(match settings.protocol {
        Protocol::Visca => Box::new(ViscaIp::open(&settings.address, settings.profile)?),
        Protocol::PelcoD => Box::new(PelcoDriver::open(&settings.address, settings.pelco_address)?),
    })
}

/// One camera's worker: it owns the driver, sends the slot, flies, reads back. Why: a slow head holds up only itself.
fn worker(camera: Arc<Camera>, engine: Weak<Engine>) {
    let mut driver: Option<Box<dyn Driver>> = None;
    let mut opened_for: Option<(Protocol, String, u8, &str)> = None;
    let mut last_open_try: Option<Instant> = None;
    let mut last_velocity_sent: Option<Instant> = None;
    let mut last_read: Option<Instant> = None;
    let mut fly: Option<Fly> = None;
    let mut last_fly_step: Option<Instant> = None;
    let mut first_read = true;
    let number = lock_any(&camera.configuration).number;
    let say = |message: String| {
        if let Some(engine) = engine.upgrade() {
            engine.event(message);
        }
    };
    let fail = |error: &String| {
        let mut live = lock_any(&camera.live);
        live.online = false;
        live.error = error.clone();
    };
    loop {
        if camera.stop.load(Ordering::SeqCst) || wbs_common::is_shutting_down() || engine.strong_count() == 0 {
            return;
        }
        // (re)open the driver when the settings changed or the last open failed (2 seconds apart)
        let settings = lock_any(&camera.configuration).clone();
        let key = (settings.protocol, settings.address.clone(), settings.pelco_address, settings.profile.name);
        if opened_for.as_ref() != Some(&key) && last_open_try.is_none_or(|tried| tried.elapsed() > Duration::from_secs(2)) {
            last_open_try = Some(Instant::now());
            match open(&settings) {
                Ok(opened) => {
                    driver = Some(opened);
                    opened_for = Some(key);
                    first_read = true;
                }
                Err(error) => {
                    driver = None;
                    fail(&error);
                    say(format!("CAM {number}: {error}"));
                }
            }
        }
        // wait for work, at most one fly step / read period
        let (job, velocity) = {
            let mut slot = lock_any(&camera.slot);
            if slot.queue.is_empty() {
                // a velocity waits out the rest of MINIMUM_GAP; nothing waits one fly step (or a wake-up)
                let wait = match (slot.velocity.is_some(), last_velocity_sent) {
                    (true, Some(sent)) => MINIMUM_GAP.saturating_sub(sent.elapsed()),
                    (true, None) => Duration::ZERO,
                    (false, _) => FLY_STEP,
                };
                if !wait.is_zero() {
                    slot = camera.wake.wait_timeout(slot, wait).map(|woken| woken.0).unwrap_or_else(|poisoned| poisoned.into_inner().0);
                }
            }
            let job = slot.queue.pop_front();
            let gap_passed = last_velocity_sent.is_none_or(|sent| sent.elapsed() >= MINIMUM_GAP);
            let velocity = if job.is_none() && gap_passed { slot.velocity.take() } else { None };
            // the deadman: a velocity not refreshed stops the head
            let dead = slot.velocity.is_none() && slot.velocity_at.is_some_and(|at| at.elapsed() > DEADMAN) && !lock_any(&camera.live).moving.is_still();
            if dead {
                slot.velocity_at = None;
            }
            (job.or(dead.then_some(Job::Command(Command::Stop))), velocity)
        };
        let Some(head) = driver.as_mut() else {
            continue;
        };
        if let Some(velocity) = velocity {
            fly = None;
            lock_any(&camera.live).flying = false;
            last_velocity_sent = Some(Instant::now());
            match head.send(&Command::Drive(velocity)) {
                Ok(_) => lock_any(&camera.live).moving = velocity,
                Err(error) => fail(&error),
            }
        }
        if let Some(job) = job {
            let keeps = matches!(job, Job::Store(_) | Job::Clear(_));
            let result = run_job(&camera, head.as_mut(), job, &mut fly, &say);
            if let Err(error) = result {
                fail(&error);
                say(format!("CAM {number}: {error}"));
            } else if keeps {
                // a preset changed: it must stay after a restart
                if let Some(engine) = engine.upgrade() {
                    engine.save();
                }
            }
        }
        // the Tap-side fly-to, one step each FLY_STEP
        if let Some(flight) = fly {
            if last_fly_step.is_none_or(|stepped| stepped.elapsed() >= FLY_STEP) {
                last_fly_step = Some(Instant::now());
                let progress = if flight.duration <= 0.0 { 1.0 } else { flight.start.elapsed().as_secs_f64() / flight.duration };
                let eased = ease(progress);
                let pan = flight.from.0 + (flight.to.0 - flight.from.0) * eased;
                let tilt = flight.from.1 + (flight.to.1 - flight.from.1) * eased;
                let zoom = match (flight.from.2, flight.to.2) {
                    (Some(from_zoom), Some(to_zoom)) => Some(from_zoom + (to_zoom - from_zoom) * eased),
                    (_, to_zoom) => to_zoom.filter(|_| progress >= 1.0),
                };
                if let Err(error) = head.send(&Command::Absolute { pan, tilt, zoom, speed: 1.0 }) {
                    fail(&error);
                }
                if progress >= 1.0 {
                    fly = None;
                    let mut live = lock_any(&camera.live);
                    live.flying = false;
                    live.going_to = None;
                }
            }
        }
        // the read-back: while a face shows, while flying, and once after (re)opening
        let watched = engine.upgrade().is_some_and(|engine| engine.watched());
        if (first_read || watched || fly.is_some()) && last_read.is_none_or(|read| read.elapsed() >= READ_EVERY) {
            last_read = Some(Instant::now());
            first_read = false;
            read_into(&camera, head.as_mut());
        }
    }
}

/// Reads the head and keeps what it said. Why: the worker calls it each READ_EVERY while watched.
fn read_into(camera: &Camera, driver: &mut dyn Driver) {
    let freed_fresh = lock_any(&camera.live).freed_at.is_some_and(|at| at.elapsed() < Duration::from_millis(500));
    match driver.read() {
        Ok(reading) => {
            let mut live = lock_any(&camera.live);
            live.online = true;
            live.error.clear();
            // FreeD, when it comes, is the truth for pan / tilt / height / track; VISCA (Video System Control
            // Architecture) for the lens
            let keep = |kept: Option<f64>, read: Option<f64>| if freed_fresh { kept.or(read) } else { read.or(kept) };
            let readback = Readback {
                pan: keep(live.readback.pan, reading.pan),
                tilt: keep(live.readback.tilt, reading.tilt),
                pedestal_millimetres: keep(live.readback.pedestal_millimetres, reading.pedestal_millimetres),
                dolly_millimetres: keep(live.readback.dolly_millimetres, reading.dolly_millimetres),
                zoom: reading.zoom.or(live.readback.zoom),
                focus: reading.focus.or(live.readback.focus),
                iris: reading.iris.or(live.readback.iris),
                autofocus: reading.autofocus.or(live.readback.autofocus),
                autoiris: reading.autoiris.or(live.readback.autoiris),
                axes: if freed_fresh { Some(true) } else { reading.axes.or(live.readback.axes) },
            };
            live.readback = readback;
        }
        Err(error) => {
            let mut live = lock_any(&camera.live);
            live.online = freed_fresh;
            live.error = error;
        }
    }
}

/// Runs one queued job on the head.
fn run_job(camera: &Camera, driver: &mut dyn Driver, job: Job, fly: &mut Option<Fly>, say: &dyn Fn(String)) -> Result<(), String> {
    let number = lock_any(&camera.configuration).number;
    match job {
        Job::Command(command) => {
            if matches!(command, Command::Stop) {
                *fly = None;
                let mut live = lock_any(&camera.live);
                live.flying = false;
                live.going_to = None;
                live.moving = Velocity::default();
            }
            if matches!(command, Command::Absolute { .. }) {
                *fly = None;
            }
            if !driver.send(&command)? {
                say(format!("CAM {number}: the head has no {}", command_name(&command)));
            }
        }
        Job::Store(preset) => {
            if driver.absolute() {
                read_into(camera, driver);
            }
            let readback = lock_any(&camera.live).readback;
            let pose = Pose { pan: readback.pan, tilt: readback.tilt, zoom: readback.zoom };
            let in_head = driver.send(&Command::Memory { set: true, preset: preset as u8 }).unwrap_or(false);
            if pose.pan.is_none() && !in_head {
                return Err(format!("preset {} not stored: the head did not answer", preset + 1));
            }
            lock_any(&camera.live).presets[preset] = Some(pose);
        }
        Job::Clear(preset) => lock_any(&camera.live).presets[preset] = None,
        Job::Recall(preset, fly_seconds) => {
            let pose = lock_any(&camera.live).presets[preset].ok_or(format!("preset {} is empty", preset + 1))?;
            let to = pose.pan.zip(pose.tilt);
            lock_any(&camera.live).going_to = Some(preset);
            // a cut (no FLY time) uses the head's own memory; a FLY time, or a head without memories, flies Tap-side
            if (fly_seconds < 0.05 || !driver.absolute() || to.is_none()) && driver.send(&Command::Memory { set: false, preset: preset as u8 })? {
                lock_any(&camera.live).going_to = None;
                return Ok(());
            }
            let (pan, tilt) = to.ok_or(format!("preset {} has no position to fly to", preset + 1))?;
            start_fly(camera, driver, fly, (pan, tilt, pose.zoom), fly_seconds);
        }
        Job::Aim { pan, tilt, fly: fly_seconds } => {
            if !driver.absolute() {
                return Err("LOOK-AT needs a head that takes positions".into());
            }
            start_fly(camera, driver, fly, (pan, tilt, None), fly_seconds);
        }
    }
    Ok(())
}

/// Starts a Tap-side fly-to from where the head is now.
fn start_fly(camera: &Camera, driver: &mut dyn Driver, fly: &mut Option<Fly>, to: (f64, f64, Option<f64>), fly_seconds: f64) {
    // read where it is now: another controller (or a hand) may have moved it since the last read-back
    read_into(camera, driver);
    let readback = lock_any(&camera.live).readback;
    let from = (readback.pan.unwrap_or(to.0), readback.tilt.unwrap_or(to.1), readback.zoom);
    *fly = Some(Fly { from, to, start: Instant::now(), duration: fly_seconds });
    lock_any(&camera.live).flying = true;
}

/// A command's name for "the head has no …".
fn command_name(command: &Command) -> &'static str {
    match command {
        Command::Drive(_) => "such axis",
        Command::Stop => "stop",
        Command::Absolute { .. } => "absolute position",
        Command::Zoom(_) => "zoom position",
        Command::Focus(_) => "focus position",
        Command::Iris(_) => "iris position",
        Command::AutoFocus(_) => "auto focus",
        Command::AutoIris(_) => "auto iris",
        Command::Memory { .. } => "memories",
    }
}
