// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The PTZ engine: the cameras, one worker thread each, the presets, the fly-to, PATH, LOOK-AT and the tallies.
//!
//! Why a separate file: the engine is the job; api.rs reads the HTTP bodies into calls here, plugin.rs joins the host.
//! An `Engine` is a value (not a global) so that each unit test runs its own beside its own simulator.
//!
//! How a move travels: the face POSTs a velocity; `drive` puts it in the camera's slot (the newest replaces the one
//! waiting: "latest wins", so a held stick never queues) and wakes the worker; the worker sends it at most every
//! `MIN_GAP`. A velocity not refreshed for `DEADMAN` stops the head (a closed page must not leave a camera turning).
//! Discrete commands (presets, absolute positions, modes) queue in order. While a face shows (GET /api/ptz?watch=1
//! within `WATCH`), each worker asks its head where it is every `READ_EVERY` (lazy off screen).

use crate::driver::{Cmd, Driver, PelcoD, Readback, Vel, ViscaIp};
use crate::freed;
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
pub const MIN_GAP: Duration = Duration::from_millis(40);
/// A velocity not refreshed in this time stops the head. Why: the face resends every 250 ms while held.
pub const DEADMAN: Duration = Duration::from_millis(1000);
/// How often a watched camera is asked where it is (#191: every 200 ms while the face is shown).
pub const READ_EVERY: Duration = Duration::from_millis(200);
/// How long one GET ?watch=1 keeps the read-back going. Why: the face polls each 250 ms; two missed polls end it.
pub const WATCH: Duration = Duration::from_millis(2000);
/// One step of a Tap-side fly-to. Why: 20 absolute positions a second look smooth on a head.
const FLY_STEP: Duration = Duration::from_millis(50);
/// The FLY knob's range in seconds (#193).
pub const FLY_MAX_S: f64 = 10.0;
/// The RATE knob's range (#190).
pub const RATE_MIN: f64 = 0.1;
pub const RATE_MAX: f64 = 2.0;
/// The pan and tilt ranges the face and IS-12 use (#190).
pub const PAN_RANGE: f64 = 170.0;
pub const TILT_RANGE: f64 = 60.0;
/// The lines kept in the event list. Why: the face shows the last one; the list must have a limit.
const EVENTS: usize = 32;

/// The protocol a camera speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proto {
    Visca,
    PelcoD,
}

impl Proto {
    /// The name in the API ("visca", "pelco-d").
    pub fn name(self) -> &'static str {
        match self {
            Proto::Visca => "visca",
            Proto::PelcoD => "pelco-d",
        }
    }
    /// Reads a name; None for an unknown one.
    pub fn parse(s: &str) -> Option<Proto> {
        match s.to_ascii_lowercase().replace(['_', ' '], "-").as_str() {
            "visca" | "visca-ip" | "visca-over-ip" => Some(Proto::Visca),
            "pelco-d" | "pelco" | "pelcod" => Some(Proto::PelcoD),
            _ => None,
        }
    }
}

/// Where a camera stands in the PLACEMENT, in the placement's own units, and which way it faces (degrees, 0 = +y).
/// Why: LOOK-AT turns a placed talent's x / y into pan / tilt from here.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub heading: f64,
}

/// What the user set for a camera (kept in ptz.json).
#[derive(Clone, Debug, PartialEq)]
pub struct Conf {
    pub n: u32,
    pub name: String,
    pub proto: Proto,
    /// "10.0.0.20", "10.0.0.20:52381", "10.0.0.30:4001" (Pelco over TCP) or "/dev/ttyUSB0"
    pub address: String,
    /// the Pelco-D camera address (1 … 255)
    pub pelco_addr: u8,
    /// the NMOS / MXL video flow of this camera, when known (the POOL MANAGER's "C" group)
    pub flow_id: Option<String>,
    /// the FreeD camera id whose D1 messages are this camera's position
    pub freed_id: Option<u8>,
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
    pub rb: Readback,
    /// the speeds last sent to the head (RATE applied)
    pub moving: Vel,
    /// the speeds the controls ask for now (before RATE): a partial move keeps the other axes
    pub want: Vel,
    pub rate: f64,
    pub pgm: bool,
    pub pvw: bool,
    pub presets: [Option<Pose>; PRESETS],
    /// the preset a fly-to or recall is going to (0-based)
    pub going_to: Option<usize>,
    pub flying: bool,
    pub freed_at: Option<Instant>,
}

/// One queued job for a worker.
#[derive(Clone, Debug)]
enum Job {
    Cmd(Cmd),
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
    dur: f64,
}

/// What waits for the worker.
#[derive(Default)]
struct Slot {
    vel: Option<Vel>,
    vel_at: Option<Instant>,
    queue: VecDeque<Job>,
}

/// One camera: its settings, its state, its slot and its worker's stop flag.
pub struct Camera {
    pub conf: Mutex<Conf>,
    live: Mutex<Live>,
    slot: Mutex<Slot>,
    cv: Condvar,
    stop: AtomicBool,
}

/// Locks a mutex, poisoned or not. Why: a panicked worker must not take the API down with it.
fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Camera {
    /// A copy of what is known now.
    pub fn live(&self) -> Live {
        lk(&self.live).clone()
    }
    /// The camera's settings now.
    pub fn conf(&self) -> Conf {
        lk(&self.conf).clone()
    }
    /// Queues a job and wakes the worker.
    fn push(&self, j: Job) {
        lk(&self.slot).queue.push_back(j);
        self.cv.notify_all();
    }
    /// Puts a velocity in the slot (the newest replaces the one waiting) and wakes the worker.
    fn put_vel(&self, v: Vel) {
        let mut s = lk(&self.slot);
        s.vel = Some(v);
        s.vel_at = Some(Instant::now());
        drop(s);
        self.cv.notify_all();
    }
}

/// The PTZ engine.
pub struct Engine {
    me: Weak<Engine>,
    cams: Mutex<Vec<Arc<Camera>>>,
    selected: Mutex<u32>,
    fly_s: Mutex<f64>,
    watch_until: Mutex<Option<Instant>>,
    /// PATH: its stop flag, and the preset it is on (0-based)
    path: Mutex<Option<(Arc<AtomicBool>, u32)>>,
    path_at: Mutex<Option<usize>>,
    events: Mutex<VecDeque<(u64, String)>>,
    freed_port: Mutex<Option<u16>>,
    save_to: Option<PathBuf>,
}

/// Gives Unix time in ms. Why: the event list carries it.
fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Smoothstep 0 … 1. Why: a fly-to eases out of one shot and into the next, as an operator would.
fn ease(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The pan and tilt (degrees) that aim a camera at `place` on a point. Why: LOOK-AT (#193).
pub fn aim(place: &Place, x: f64, y: f64, z: f64) -> (f64, f64) {
    let (dx, dy, dz) = (x - place.x, y - place.y, z - place.z);
    let mut pan = dx.atan2(dy).to_degrees() - place.heading;
    while pan > 180.0 {
        pan -= 360.0;
    }
    while pan < -180.0 {
        pan += 360.0;
    }
    let tilt = dz.atan2((dx * dx + dy * dy).sqrt()).to_degrees();
    (pan.clamp(-PAN_RANGE, PAN_RANGE), tilt.clamp(-TILT_RANGE, TILT_RANGE))
}

impl Engine {
    /// Makes an engine. `save_to`: the settings file (None in the tests). It reads the file and starts the workers.
    pub fn new(save_to: Option<PathBuf>) -> Arc<Engine> {
        let e = Arc::new_cyclic(|me| Engine {
            me: me.clone(),
            cams: Mutex::new(Vec::new()),
            selected: Mutex::new(1),
            fly_s: Mutex::new(2.0),
            watch_until: Mutex::new(None),
            path: Mutex::new(None),
            path_at: Mutex::new(None),
            events: Mutex::new(VecDeque::new()),
            freed_port: Mutex::new(None),
            save_to,
        });
        e.load();
        e
    }

    /// Notes an event (the face shows the last one; the log gets each). Why: a fault must say what it was.
    pub fn event(&self, msg: impl Into<String>) {
        let m = msg.into();
        wbs_log::info("ptz", &m);
        let mut ev = lk(&self.events);
        ev.push_front((now_ms(), m));
        ev.truncate(EVENTS);
    }

    /// The cameras, in number order.
    pub fn cameras(&self) -> Vec<Arc<Camera>> {
        let mut c = lk(&self.cams).clone();
        c.sort_by_key(|c| lk(&c.conf).n);
        c
    }

    /// The camera numbered `n`.
    pub fn camera(&self, n: u32) -> Option<Arc<Camera>> {
        lk(&self.cams).iter().find(|c| lk(&c.conf).n == n).cloned()
    }

    /// The camera the bucket drives now (CAMERA SELECT), if it exists.
    pub fn selected(&self) -> u32 {
        *lk(&self.selected)
    }

    /// Selects camera `n`. Err for a number with no camera.
    pub fn select(&self, n: u32) -> Result<(), String> {
        if self.camera(n).is_none() {
            return Err(format!("no camera {n}"));
        }
        *lk(&self.selected) = n;
        self.save();
        Ok(())
    }

    /// The FLY time in seconds.
    pub fn fly_s(&self) -> f64 {
        *lk(&self.fly_s)
    }

    /// Sets the FLY time (clamped 0 … 10 s).
    pub fn set_fly(&self, s: f64) {
        *lk(&self.fly_s) = s.clamp(0.0, FLY_MAX_S);
        self.save();
    }

    /// Keeps the read-back going for `WATCH`. Why: GET /api/ptz?watch=1 from a face that shows.
    pub fn watch(&self) {
        *lk(&self.watch_until) = Some(Instant::now() + WATCH);
    }

    /// True while a face shows.
    fn watched(&self) -> bool {
        lk(&self.watch_until).is_some_and(|t| Instant::now() < t)
    }

    /// Adds a camera and starts its worker. Gives its number (the lowest free one).
    pub fn add(&self, mut c: Conf, presets: [Option<Pose>; PRESETS], rate: f64) -> u32 {
        let n = {
            let cams = lk(&self.cams);
            let used: Vec<u32> = cams.iter().map(|c| lk(&c.conf).n).collect();
            if c.n > 0 && !used.contains(&c.n) { c.n } else { (1..).find(|n| !used.contains(n)).unwrap_or(1) }
        };
        c.n = n;
        if c.name.trim().is_empty() {
            c.name = format!("CAM {n}");
        }
        let cam = Arc::new(Camera {
            conf: Mutex::new(c),
            live: Mutex::new(Live { rate: rate.clamp(RATE_MIN, RATE_MAX), presets, ..Live::default() }),
            slot: Mutex::new(Slot::default()),
            cv: Condvar::new(),
            stop: AtomicBool::new(false),
        });
        lk(&self.cams).push(cam.clone());
        let me = self.me.clone();
        let _ = std::thread::Builder::new().name(format!("ptz-cam-{n}")).spawn(move || worker(cam, me));
        n
    }

    /// Removes camera `n` and stops its worker. Gives false when there is none.
    pub fn remove(&self, n: u32) -> bool {
        let mut cams = lk(&self.cams);
        let Some(i) = cams.iter().position(|c| lk(&c.conf).n == n) else { return false };
        let c = cams.remove(i);
        c.stop.store(true, Ordering::SeqCst);
        c.cv.notify_all();
        drop(cams);
        self.save();
        true
    }

    /// Changes a camera's settings with `f`; a new address or protocol restarts its worker's driver.
    pub fn configure(&self, n: u32, f: impl FnOnce(&mut Conf)) -> Result<(), String> {
        let c = self.camera(n).ok_or(format!("no camera {n}"))?;
        f(&mut lk(&c.conf));
        c.cv.notify_all();
        self.save();
        Ok(())
    }

    /// Drives camera `n`: each Some speed replaces that axis, the others keep what was asked (the stick and the
    /// ZOOM rocker held together). RATE scales pan and tilt. Why: the stick, the rocker, PED / DOLLY.
    pub fn drive(&self, n: u32, ask: [Option<f64>; 6]) -> Result<(), String> {
        let c = self.camera(n).ok_or(format!("no camera {n}"))?;
        let (rate, mut v) = {
            let mut l = lk(&c.live);
            let w = &mut l.want;
            for (slot, a) in [&mut w.pan, &mut w.tilt, &mut w.zoom, &mut w.focus, &mut w.ped, &mut w.dolly].into_iter().zip(ask) {
                if let Some(a) = a {
                    *slot = if a.is_finite() { a.clamp(-1.0, 1.0) } else { 0.0 };
                }
            }
            (l.rate, l.want)
        };
        v.pan = (v.pan * rate).clamp(-1.0, 1.0);
        v.tilt = (v.tilt * rate).clamp(-1.0, 1.0);
        c.put_vel(v);
        Ok(())
    }

    /// Stops every axis of camera `n` at once (STOP, a stick let go), and any fly-to or PATH on it.
    pub fn stop(&self, n: u32) -> Result<(), String> {
        let c = self.camera(n).ok_or(format!("no camera {n}"))?;
        if lk(&self.path).as_ref().is_some_and(|(_, pn)| *pn == n) {
            self.path_stop();
        }
        lk(&c.live).want = Vel::default();
        {
            let mut s = lk(&c.slot);
            s.vel = None;
            s.queue.retain(|j| !matches!(j, Job::Recall(..) | Job::Aim { .. }));
            s.queue.push_front(Job::Cmd(Cmd::Stop));
        }
        c.cv.notify_all();
        Ok(())
    }

    /// Sends one discrete command to camera `n` (absolute pan / tilt / zoom, focus, iris, the auto keys).
    pub fn command(&self, n: u32, cmd: Cmd) -> Result<(), String> {
        let c = self.camera(n).ok_or(format!("no camera {n}"))?;
        // the knobs answer at once, before the next read-back
        {
            let mut l = lk(&c.live);
            match &cmd {
                Cmd::Iris(f) => {
                    l.rb.iris = Some(*f);
                    l.rb.autoiris = Some(false);
                }
                Cmd::Focus(f) => {
                    l.rb.focus = Some(*f);
                    l.rb.autofocus = Some(false);
                }
                Cmd::Zoom(z) => l.rb.zoom = Some(*z),
                Cmd::AutoIris(on) => l.rb.autoiris = Some(*on),
                Cmd::AutoFocus(on) => l.rb.autofocus = Some(*on),
                _ => {}
            }
        }
        // a newer position of the same knob replaces one still waiting (latest wins for knobs too)
        {
            let mut s = lk(&c.slot);
            let same = |j: &Job| matches!((j, &cmd),
                (Job::Cmd(Cmd::Iris(_)), Cmd::Iris(_)) | (Job::Cmd(Cmd::Focus(_)), Cmd::Focus(_)) | (Job::Cmd(Cmd::Zoom(_)), Cmd::Zoom(_))
                | (Job::Cmd(Cmd::Absolute { .. }), Cmd::Absolute { .. }));
            s.queue.retain(|j| !same(j));
        }
        c.push(Job::Cmd(cmd));
        Ok(())
    }

    /// Sets camera `n`'s RATE (0.1 … 2×).
    pub fn set_rate(&self, n: u32, r: f64) -> Result<(), String> {
        let c = self.camera(n).ok_or(format!("no camera {n}"))?;
        lk(&c.live).rate = r.clamp(RATE_MIN, RATE_MAX);
        self.save();
        Ok(())
    }

    /// Stores preset `k` (0-based) on camera `n`: where it is now, and in the head's own memory.
    pub fn store(&self, n: u32, k: usize) -> Result<(), String> {
        let c = self.camera(n).ok_or(format!("no camera {n}"))?;
        if k >= PRESETS {
            return Err(format!("preset {} is not 1-{PRESETS}", k + 1));
        }
        c.push(Job::Store(k));
        Ok(())
    }

    /// Recalls preset `k` (0-based) on camera `n` over the FLY time.
    pub fn recall(&self, n: u32, k: usize) -> Result<(), String> {
        let c = self.camera(n).ok_or(format!("no camera {n}"))?;
        if k >= PRESETS {
            return Err(format!("preset {} is not 1-{PRESETS}", k + 1));
        }
        if lk(&c.live).presets[k].is_none() {
            return Err(format!("preset {} is empty", k + 1));
        }
        c.push(Job::Recall(k, self.fly_s()));
        Ok(())
    }

    /// Clears preset `k` on camera `n`.
    pub fn clear(&self, n: u32, k: usize) -> Result<(), String> {
        let c = self.camera(n).ok_or(format!("no camera {n}"))?;
        if k >= PRESETS {
            return Err(format!("preset {} is not 1-{PRESETS}", k + 1));
        }
        c.push(Job::Clear(k));
        Ok(())
    }

    /// Aims camera `n` at a point of the placement (its own units) over the FLY time. Gives the pan and tilt.
    pub fn look_at(&self, n: u32, x: f64, y: f64, z: f64) -> Result<(f64, f64), String> {
        let c = self.camera(n).ok_or(format!("no camera {n}"))?;
        let (pan, tilt) = aim(&lk(&c.conf).place, x, y, z);
        c.push(Job::Aim { pan, tilt, fly: self.fly_s() });
        Ok((pan, tilt))
    }

    /// Sets camera `n`'s tally lamps (from the TALLY bucket: TSL or IS-07).
    pub fn tally(&self, n: u32, pgm: bool, pvw: bool) -> Result<(), String> {
        let c = self.camera(n).ok_or(format!("no camera {n}"))?;
        let mut l = lk(&c.live);
        l.pgm = pgm;
        l.pvw = pvw;
        Ok(())
    }

    /// PATH: recalls the stored presets of camera `n` in order 1 → 6, each after the FLY time (at least 1 s), once.
    pub fn path_start(&self, n: u32) -> Result<(), String> {
        let c = self.camera(n).ok_or(format!("no camera {n}"))?;
        let stored: Vec<usize> = lk(&c.live).presets.iter().enumerate().filter(|(_, p)| p.is_some()).map(|(i, _)| i).collect();
        if stored.is_empty() {
            return Err("no stored presets".into());
        }
        self.path_stop();
        let flag = Arc::new(AtomicBool::new(false));
        *lk(&self.path) = Some((flag.clone(), n));
        let me = self.me.clone();
        let _ = std::thread::Builder::new().name("ptz-path".into()).spawn(move || {
            for k in stored {
                let Some(e) = me.upgrade() else { return };
                if flag.load(Ordering::SeqCst) {
                    return;
                }
                *lk(&e.path_at) = Some(k);
                let fly = e.fly_s();
                c.push(Job::Recall(k, fly));
                drop(e);
                // each after its FLY time, so the head arrives before it leaves again
                let end = Instant::now() + Duration::from_secs_f64(fly.max(1.0));
                while Instant::now() < end {
                    if flag.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            if let Some(e) = me.upgrade() {
                let mut p = lk(&e.path);
                if p.as_ref().is_some_and(|(f, _)| Arc::ptr_eq(f, &flag)) {
                    *p = None;
                    *lk(&e.path_at) = None;
                }
            }
        });
        Ok(())
    }

    /// Stops PATH.
    pub fn path_stop(&self) {
        if let Some((f, _)) = lk(&self.path).take() {
            f.store(true, Ordering::SeqCst);
        }
        *lk(&self.path_at) = None;
    }

    /// The camera PATH runs on, and the preset it is on.
    pub fn path_state(&self) -> Option<(u32, Option<usize>)> {
        lk(&self.path).as_ref().map(|(_, n)| (*n, *lk(&self.path_at)))
    }

    /// Listens for FreeD D1 on UDP `bind` ("0.0.0.0:40000"). Gives the port. Why: position read-back from FreeD.
    pub fn start_freed(&self, bind: &str) -> Result<u16, String> {
        let sock = UdpSocket::bind(bind).map_err(|e| format!("FreeD {bind}: {e}"))?;
        let port = sock.local_addr().map_err(|e| e.to_string())?.port();
        let _ = sock.set_read_timeout(Some(Duration::from_millis(200)));
        *lk(&self.freed_port) = Some(port);
        let me = self.me.clone();
        let _ = std::thread::Builder::new().name("ptz-freed".into()).spawn(move || {
            let mut buf = [0u8; 256];
            loop {
                if wbs_common::is_shutting_down() {
                    return;
                }
                let r = sock.recv(&mut buf);
                let Some(e) = me.upgrade() else { return };
                let Ok(n) = r else { continue };
                let Some(p) = freed::parse(&buf[..n]) else { continue };
                for c in e.cameras() {
                    if lk(&c.conf).freed_id == Some(p.id) {
                        let mut l = lk(&c.live);
                        l.rb.pan = Some(p.pan);
                        l.rb.tilt = Some(p.tilt);
                        l.rb.ped_mm = Some(p.z_mm);
                        l.rb.dolly_mm = Some(p.x_mm);
                        l.freed_at = Some(Instant::now());
                        l.online = true;
                    }
                }
            }
        });
        Ok(port)
    }

    /// The FreeD port listened on, if any.
    pub fn freed_port(&self) -> Option<u16> {
        *lk(&self.freed_port)
    }

    /// The last events, newest first.
    pub fn events(&self) -> Vec<(u64, String)> {
        lk(&self.events).iter().cloned().collect()
    }

    /// Writes the settings, the presets and the picks to the settings file. A write error is logged once.
    pub fn save(&self) {
        let Some(p) = &self.save_to else { return };
        let cams: Vec<Value> = self
            .cameras()
            .iter()
            .map(|c| {
                let (cf, l) = (c.conf(), c.live());
                json!({
                    "n": cf.n, "name": cf.name, "protocol": cf.proto.name(), "address": cf.address, "pelco_addr": cf.pelco_addr,
                    "flow_id": cf.flow_id, "freed_id": cf.freed_id,
                    "place": {"x": cf.place.x, "y": cf.place.y, "z": cf.place.z, "heading": cf.place.heading},
                    "rate": l.rate,
                    "presets": l.presets.iter().map(|p| p.map(|p| json!({"pan": p.pan, "tilt": p.tilt, "zoom": p.zoom}))).collect::<Vec<_>>(),
                })
            })
            .collect();
        let v = json!({"selected": self.selected(), "fly_s": self.fly_s(), "cameras": cams});
        if let Err(e) = std::fs::write(p, v.to_string()) {
            wbs_log::log_limited(wbs_log::Level::Warn, "ptz", "save", Duration::from_secs(60), &format!("{}: {e}", p.display()));
        }
    }

    /// Reads the settings file and starts a worker for each camera in it. A missing or bad file: no cameras.
    fn load(&self) {
        let Some(p) = &self.save_to else { return };
        let Some(v) = std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) else { return };
        for c in v["cameras"].as_array().into_iter().flatten() {
            let Some(conf) = conf_of(c) else { continue };
            let mut presets = [None; PRESETS];
            for (i, p) in c["presets"].as_array().into_iter().flatten().enumerate().take(PRESETS) {
                if p.is_object() {
                    presets[i] = Some(Pose { pan: p["pan"].as_f64(), tilt: p["tilt"].as_f64(), zoom: p["zoom"].as_f64() });
                }
            }
            self.add(conf, presets, c["rate"].as_f64().unwrap_or(1.0));
        }
        *lk(&self.selected) = v["selected"].as_u64().unwrap_or(1) as u32;
        *lk(&self.fly_s) = v["fly_s"].as_f64().unwrap_or(2.0).clamp(0.0, FLY_MAX_S);
    }
}

/// Reads a camera's settings from JSON (the settings file, or POST {add}). None without an address.
pub fn conf_of(c: &Value) -> Option<Conf> {
    let address = c["address"].as_str()?.trim().to_string();
    if address.is_empty() {
        return None;
    }
    let pl = &c["place"];
    Some(Conf {
        n: c["n"].as_u64().unwrap_or(0) as u32,
        name: c["name"].as_str().unwrap_or("").trim().to_uppercase(),
        proto: c["protocol"].as_str().and_then(Proto::parse).unwrap_or(Proto::Visca),
        address,
        pelco_addr: c["pelco_addr"].as_u64().unwrap_or(1).clamp(1, 255) as u8,
        flow_id: c["flow_id"].as_str().filter(|s| !s.is_empty()).map(String::from),
        freed_id: c["freed_id"].as_u64().map(|v| v.min(255) as u8),
        place: Place {
            x: pl["x"].as_f64().unwrap_or(0.0),
            y: pl["y"].as_f64().unwrap_or(0.0),
            z: pl["z"].as_f64().unwrap_or(0.0),
            heading: pl["heading"].as_f64().unwrap_or(0.0),
        },
    })
}

/// Opens the driver of a camera's settings.
fn open(c: &Conf) -> Result<Box<dyn Driver>, String> {
    Ok(match c.proto {
        Proto::Visca => Box::new(ViscaIp::open(&c.address)?),
        Proto::PelcoD => Box::new(PelcoD::open(&c.address, c.pelco_addr)?),
    })
}

/// One camera's worker: it owns the driver, sends the slot, flies, reads back. Why: a slow head holds up only itself.
fn worker(cam: Arc<Camera>, eng: Weak<Engine>) {
    let mut drv: Option<Box<dyn Driver>> = None;
    let mut opened_for: Option<(Proto, String, u8)> = None;
    let mut last_open_try: Option<Instant> = None;
    let mut last_vel_sent: Option<Instant> = None;
    let mut last_read: Option<Instant> = None;
    let mut fly: Option<Fly> = None;
    let mut last_fly_step: Option<Instant> = None;
    let mut first_read = true;
    let n = lk(&cam.conf).n;
    let say = |m: String| {
        if let Some(e) = eng.upgrade() {
            e.event(m);
        }
    };
    let fail = |e: &String| {
        let mut l = lk(&cam.live);
        l.online = false;
        l.error = e.clone();
    };
    loop {
        if cam.stop.load(Ordering::SeqCst) || wbs_common::is_shutting_down() || eng.strong_count() == 0 {
            return;
        }
        // (re)open the driver when the settings changed or the last open failed (2 s apart)
        let conf = lk(&cam.conf).clone();
        let key = (conf.proto, conf.address.clone(), conf.pelco_addr);
        if opened_for.as_ref() != Some(&key) && last_open_try.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            last_open_try = Some(Instant::now());
            match open(&conf) {
                Ok(d) => {
                    drv = Some(d);
                    opened_for = Some(key);
                    first_read = true;
                }
                Err(e) => {
                    drv = None;
                    fail(&e);
                    say(format!("CAM {n}: {e}"));
                }
            }
        }
        // wait for work, at most one fly step / read period
        let (job, vel) = {
            let mut s = lk(&cam.slot);
            if s.queue.is_empty() {
                // a velocity waits out the rest of MIN_GAP; nothing waits one fly step (or a wake-up)
                let wait = match (s.vel.is_some(), last_vel_sent) {
                    (true, Some(t)) => MIN_GAP.saturating_sub(t.elapsed()),
                    (true, None) => Duration::ZERO,
                    (false, _) => FLY_STEP,
                };
                if !wait.is_zero() {
                    s = cam.cv.wait_timeout(s, wait).map(|r| r.0).unwrap_or_else(|e| e.into_inner().0);
                }
            }
            let job = s.queue.pop_front();
            let gap_ok = last_vel_sent.is_none_or(|t| t.elapsed() >= MIN_GAP);
            let vel = if job.is_none() && gap_ok { s.vel.take() } else { None };
            // the deadman: a velocity not refreshed stops the head
            let dead = s.vel.is_none() && s.vel_at.is_some_and(|t| t.elapsed() > DEADMAN) && !lk(&cam.live).moving.is_still();
            if dead {
                s.vel_at = None;
            }
            (job.or(dead.then_some(Job::Cmd(Cmd::Stop))), vel)
        };
        let Some(d) = drv.as_mut() else {
            continue;
        };
        if let Some(v) = vel {
            fly = None;
            lk(&cam.live).flying = false;
            last_vel_sent = Some(Instant::now());
            match d.send(&Cmd::Drive(v)) {
                Ok(_) => lk(&cam.live).moving = v,
                Err(e) => fail(&e),
            }
        }
        if let Some(job) = job {
            let keeps = matches!(job, Job::Store(_) | Job::Clear(_));
            let r = run_job(&cam, d.as_mut(), job, &mut fly, &say);
            if let Err(e) = r {
                fail(&e);
                say(format!("CAM {n}: {e}"));
            } else if keeps {
                // a preset changed: it must stay after a restart
                if let Some(e) = eng.upgrade() {
                    e.save();
                }
            }
        }
        // the Tap-side fly-to, one step each FLY_STEP
        if let Some(f) = fly {
            if last_fly_step.is_none_or(|t| t.elapsed() >= FLY_STEP) {
                last_fly_step = Some(Instant::now());
                let t = if f.dur <= 0.0 { 1.0 } else { f.start.elapsed().as_secs_f64() / f.dur };
                let k = ease(t);
                let pan = f.from.0 + (f.to.0 - f.from.0) * k;
                let tilt = f.from.1 + (f.to.1 - f.from.1) * k;
                let zoom = match (f.from.2, f.to.2) {
                    (Some(a), Some(b)) => Some(a + (b - a) * k),
                    (_, b) => b.filter(|_| t >= 1.0),
                };
                if let Err(e) = d.send(&Cmd::Absolute { pan, tilt, zoom, speed: 1.0 }) {
                    fail(&e);
                }
                if t >= 1.0 {
                    fly = None;
                    let mut l = lk(&cam.live);
                    l.flying = false;
                    l.going_to = None;
                }
            }
        }
        // the read-back: while a face shows, while flying, and once after (re)opening
        let watched = eng.upgrade().is_some_and(|e| e.watched());
        if (first_read || watched || fly.is_some()) && last_read.is_none_or(|t| t.elapsed() >= READ_EVERY) {
            last_read = Some(Instant::now());
            first_read = false;
            read_into(&cam, d.as_mut());
        }
    }
}

/// Reads the head and keeps what it said. Why: the worker calls it each READ_EVERY while watched.
fn read_into(cam: &Camera, d: &mut dyn Driver) {
    let freed_fresh = lk(&cam.live).freed_at.is_some_and(|t| t.elapsed() < Duration::from_millis(500));
    match d.read() {
        Ok(r) => {
            let mut l = lk(&cam.live);
            l.online = true;
            l.error.clear();
            // FreeD, when it comes, is the truth for pan / tilt / height / track; VISCA for the lens
            let keep = |a: Option<f64>, b: Option<f64>| if freed_fresh { a.or(b) } else { b.or(a) };
            let rb = Readback {
                pan: keep(l.rb.pan, r.pan),
                tilt: keep(l.rb.tilt, r.tilt),
                ped_mm: keep(l.rb.ped_mm, r.ped_mm),
                dolly_mm: keep(l.rb.dolly_mm, r.dolly_mm),
                zoom: r.zoom.or(l.rb.zoom),
                focus: r.focus.or(l.rb.focus),
                iris: r.iris.or(l.rb.iris),
                autofocus: r.autofocus.or(l.rb.autofocus),
                autoiris: r.autoiris.or(l.rb.autoiris),
                axes: if freed_fresh { Some(true) } else { r.axes.or(l.rb.axes) },
            };
            l.rb = rb;
        }
        Err(e) => {
            let mut l = lk(&cam.live);
            l.online = freed_fresh;
            l.error = e;
        }
    }
}

/// Runs one queued job on the head.
fn run_job(cam: &Camera, d: &mut dyn Driver, job: Job, fly: &mut Option<Fly>, say: &dyn Fn(String)) -> Result<(), String> {
    let n = lk(&cam.conf).n;
    match job {
        Job::Cmd(c) => {
            if matches!(c, Cmd::Stop) {
                *fly = None;
                let mut l = lk(&cam.live);
                l.flying = false;
                l.going_to = None;
                l.moving = Vel::default();
            }
            if matches!(c, Cmd::Absolute { .. }) {
                *fly = None;
            }
            if !d.send(&c)? {
                say(format!("CAM {n}: the head has no {}", cmd_name(&c)));
            }
        }
        Job::Store(k) => {
            if d.absolute() {
                read_into(cam, d);
            }
            let rb = lk(&cam.live).rb;
            let pose = Pose { pan: rb.pan, tilt: rb.tilt, zoom: rb.zoom };
            let in_head = d.send(&Cmd::Memory { set: true, k: k as u8 }).unwrap_or(false);
            if pose.pan.is_none() && !in_head {
                return Err(format!("preset {} not stored: the head did not answer", k + 1));
            }
            lk(&cam.live).presets[k] = Some(pose);
        }
        Job::Clear(k) => lk(&cam.live).presets[k] = None,
        Job::Recall(k, fly_s) => {
            let p = lk(&cam.live).presets[k].ok_or(format!("preset {} is empty", k + 1))?;
            let to = p.pan.zip(p.tilt);
            lk(&cam.live).going_to = Some(k);
            // a cut (no FLY time) uses the head's own memory; a FLY time, or a head without memories, flies Tap-side
            if (fly_s < 0.05 || !d.absolute() || to.is_none()) && d.send(&Cmd::Memory { set: false, k: k as u8 })? {
                lk(&cam.live).going_to = None;
                return Ok(());
            }
            let (pan, tilt) = to.ok_or(format!("preset {} has no position to fly to", k + 1))?;
            start_fly(cam, d, fly, (pan, tilt, p.zoom), fly_s);
        }
        Job::Aim { pan, tilt, fly: fly_s } => {
            if !d.absolute() {
                return Err("LOOK-AT needs a head that takes positions".into());
            }
            start_fly(cam, d, fly, (pan, tilt, None), fly_s);
        }
    }
    Ok(())
}

/// Starts a Tap-side fly-to from where the head is now.
fn start_fly(cam: &Camera, d: &mut dyn Driver, fly: &mut Option<Fly>, to: (f64, f64, Option<f64>), fly_s: f64) {
    // read where it is now: another controller (or a hand) may have moved it since the last read-back
    read_into(cam, d);
    let rb = lk(&cam.live).rb;
    let from = (rb.pan.unwrap_or(to.0), rb.tilt.unwrap_or(to.1), rb.zoom);
    *fly = Some(Fly { from, to, start: Instant::now(), dur: fly_s });
    lk(&cam.live).flying = true;
}

/// A command's name for "the head has no …".
fn cmd_name(c: &Cmd) -> &'static str {
    match c {
        Cmd::Drive(_) => "such axis",
        Cmd::Stop => "stop",
        Cmd::Absolute { .. } => "absolute position",
        Cmd::Zoom(_) => "zoom position",
        Cmd::Focus(_) => "focus position",
        Cmd::Iris(_) => "iris position",
        Cmd::AutoFocus(_) => "auto focus",
        Cmd::AutoIris(_) => "auto iris",
        Cmd::Memory { .. } => "memories",
    }
}

