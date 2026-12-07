// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! SPROCKETS, the recorder and player (the XTM's SPROCKETS tab; user, 2026-12-04: "sprockets … this is the name of
//! the recorder and player"; first called the LAYBACK rack; user, 2026-12-04: "a time code locked wave recorder … records 10 minute
//! chunks that are time coded … a multi track that is based on the film layback amplifier … M410 transcription amp
//! … record to a folder in the disk based on the ntp time … an overlap of 1 second exactly in the 10 min … an in and
//! out … take the markings: the ARM, the Enable capture, and the inputs selection, and the time code as displayed").
//! The archive's transcription amplifier is the M411 (1969, mono; the M411S two of them): GAIN adjustable, the
//! SCRATCH filter selectable (−6 dB at 6 kHz, −20 dB at 10 kHz: here a third-order Butterworth low-pass at 5 kHz).
//!
//!   M411 ×8     a track: its input (any MXL flow, one channel of it or the mono sum), GAIN, SCRATCH, ARM.
//!   TRANSPORT   the time of day as UTC timecode (this machine's clock, kept by NTP; LOCK lit while NTP is synchronized),
//!               ENABLE CAPTURE, IN and OUT (a capture starts at IN and stops at OUT; without them, at once and on
//!               until it is switched off), the frame rate.
//!
//! Capture: every armed track into one 24-bit 48 kHz Broadcast WAVE, always stamped TC UTC 100 off the MXL clock (bext
//! TimeReference = samples since UTC midnight, iXML track names and timecode rate), in `<folder>/YYYY-MM-DD/YYYY-MM-DD HH-MM-SS.wav` (named and foldered by the machine's local clock). A file is cut
//! on every 10-minute mark of the day (00:00, 00:10 …) and runs one second past it: consecutive files overlap by
//! exactly 48 000 samples. Arming or disarming a track while capturing cuts a file there too (same overlap).
//! The tracks after GAIN and SCRATCH are also the rack's output, the MXL flow `wbs-sprockets` (the record head, a channel a track).
//!
//! GET  /api/sprockets   everything: tracks, transport, timecode, NTP lock, files, meters, free disk
//! POST /api/sprockets   {track: {n: 1…8, flow?, ch?: 0 (mono sum) | 1…, gain_db?: -20…20, scratch?, arm?}} ·
//!                     {capture: bool} · {in: "HH:MM:SS:FF" | ""} · {out: …} · {fps: "24"|"25"|"29.97"|"30"|"100"} ·
//!                     {folder: path} ("" = the default; the last few are kept as `recent`)
//! The status's `folders`: where the bin can go: the folder now, the default, the recent ones and a WBS Sprockets
//! folder on each mounted drive (/media/<user>/*, /run/media/<user>/*, /mnt/*, /Volumes/*).
//! Kept in sprockets.json beside the log.

mod plugin;
pub use plugin::plug;

use wbs_rackio::{lock, Reader, RING_S};
use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wbs_mxl::{engine, MxlFlow};

pub const RATE: u32 = 48000;
const R: u64 = RATE as u64;
/// Tracks to start with; the machine has 1 … MAX_TRACKS, an M411 for each (user, 2026-12-04: "as the tracks grow the
/// number of amps and tracks grow").
pub const TRACKS: usize = 8;
pub const MAX_TRACKS: usize = 64;
/// A file every ten minutes of the day …
pub const CHUNK: u64 = 600 * R;
/// … running exactly one second into the next.
pub const OVERLAP: u64 = R;
const DAY: u64 = 86400 * R;
/// Most a reader catches up in one pass (its ring holds RING_S seconds).
const MAX_CATCH: usize = RATE as usize * 2;
/// the timecode rates; 100 the default (user, 2026-12-06: "a TC for UTC for the speed this runs at. Default 100")
pub const FPS: [&str; 5] = ["24", "25", "29.97", "30", "100"];
pub const FLOW: &str = "wbs-sprockets";
/// The EQ trims' reach, ± dB.
pub const TRIM_DB: f64 = 6.0;
/// GAP EQ: 0 … +5.5 dB, its peak falling from 20 kHz to 10 kHz as it comes up.
pub const GAP_DB: f64 = 5.5;

#[derive(Clone)]
struct Track {
    flow: String,
    label: String,
    /// 0: the mono sum of every channel; n: channel n
    ch: usize,
    gain_db: f64,
    /// the EQ trims (user, 2026-12-04: "the EQ functions as trim pots": LO EQ / HI EQ / GAP EQ): dB
    lo_db: f64,
    hi_db: f64,
    gap_db: f64,
    scratch: bool,
    arm: bool,
    peak: f64,
    rms: f64,
    /// every channel of the input, peak of the last block (linear)
    inputs: Vec<f64>,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Off,
    /// waiting for IN
    Wait,
    Roll,
}

struct FileInfo {
    path: String,
    tc: String,
    tracks: usize,
    samples: u64,
    open: bool,
}

struct Sprockets {
    tracks: Vec<Track>,
    mode: Mode,
    tc_in: Option<u64>,
    tc_out: Option<u64>,
    fps: String,
    folder: String,
    /// the folders used before, newest first (RECENT at most)
    recent: Vec<String>,
    /// the clock: samples since the Unix epoch, and since local midnight
    now: u64,
    sod: u64,
    synced: bool,
    ntp_offset: String,
    files: VecDeque<FileInfo>,
    errors: Vec<String>,
    dirty: bool,
    film: Film,
}

/// The FILM: magnetic film (full-coat, sepmag) running past a RECORD head and a PLAY head (user, 2026-12-04: "a
/// record head playout that is a single MXL flow in and out for the record buffer and the playback buffer head … so
/// the user can move the sprocket to head offset to make sync"). What comes in at the RECORD head is laid on the film;
/// the PLAY head reads it back `offset_perfs` perforations later, out as `wbs-sprockets-play`. Sprocket driven: the
/// offset is exact, a whole number of perforations (35 mm: four to a frame, 18 in/s at 24 fps; 16 mm: one, 7.2 in/s).
struct Film {
    /// the machine's one input flow, fanned out to the amps (channel n to track n); empty when they pick their own
    input: String,
    input_label: String,
    offset_perfs: u32,
    in_peak: Vec<f64>,
    out_peak: Vec<f64>,
    /// perforations run since the start (the footage counter)
    perfs_run: f64,
    /// tracks on the heads (the input's channels)
    tracks: usize,
}

pub const FILM_FLOW: &str = "wbs-sprockets-play";
/// The heads have as many tracks as the RECORD head's flow has channels (user, 2026-12-04: "a N TRACK TAP HEAD"),
/// 1 … 64; eight with nothing on it.
pub const FILM_CH: usize = 8;
/// The longest head offset: four seconds of film.
const FILM_RING_S: usize = 5;

impl Film {
    /// film frames a second: 24, or 25 where the timecode is 25
    fn fps(fps: &str) -> f64 { if fps == "25" { 25.0 } else { 24.0 } }
    /// The stock the tracks need (user, 2026-12-04: "WIDE BANDWIDTH SPROCKETS"): 16 mm for one, 35 mm up to six,
    /// 70 mm (5-perf) up to 24 on interleaved odd / even head stacks, wide beyond.
    fn format(&self) -> &'static str {
        match self.tracks { 0..=1 => "16", 2..=6 => "35", 7..=24 => "70", _ => "WIDE" }
    }
    fn perfs_per_frame(&self) -> f64 { match self.format() { "16" => 1.0, "35" => 4.0, _ => 5.0 } }
    fn ips24(&self) -> f64 { match self.format() { "16" => 7.2, "35" => 18.0, _ => 22.5 } }
    fn frames_per_foot(&self) -> f64 { match self.format() { "16" => 40.0, "35" => 16.0, _ => 12.8 } }
    fn samples_per_perf(&self, fps: &str) -> f64 { RATE as f64 / (Self::fps(fps) * self.perfs_per_frame()) }
    fn max_perfs(&self, fps: &str) -> u32 { (((FILM_RING_S - 1) * RATE as usize) as f64 / self.samples_per_perf(fps)) as u32 }
    fn json(&self, fps: &str) -> Value {
        let ppf = self.perfs_per_frame() as u32;
        let fpf = self.frames_per_foot();
        let frames = self.perfs_run / self.perfs_per_frame();
        json!({
            "input": self.input, "input_label": self.input_label, "format": self.format(), "stacks": if self.tracks > 6 { 2 } else { 1 },
            "offset_perfs": self.offset_perfs, "max_perfs": self.max_perfs(fps),
            "offset_frames": format!("{}+{}", self.offset_perfs / ppf, self.offset_perfs % ppf),
            "offset_ms": (self.offset_perfs as f64 * self.samples_per_perf(fps) / RATE as f64 * 10000.0).round() / 10.0,
            "perfs_per_frame": ppf, "film_fps": Self::fps(fps),
            "ips": self.ips24() * Self::fps(fps) / 24.0,
            "feet": format!("{}+{:02}", (frames / fpf) as u64, (frames % fpf) as u64),
            "perfs_run": self.perfs_run,
            "in": self.in_peak.iter().map(|v| dbfs(*v)).collect::<Vec<_>>(),
            "out": self.out_peak.iter().map(|v| dbfs(*v)).collect::<Vec<_>>(),
            "out_flow": FILM_FLOW, "tracks": self.tracks,
        })
    }
}

fn default_folder() -> String {
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Recordings").join("WBS Sprockets").to_string_lossy().into_owned()
}

const RECENT: usize = 6;

/// A WBS Sprockets folder on every mounted drive (removable disks, network mounts, the Mac's volumes).
fn drive_folders() -> Vec<String> {
    let user = std::env::var("USER").unwrap_or_default();
    let roots = [format!("/media/{user}"), format!("/run/media/{user}"), "/mnt".into(), "/Volumes".into()];
    let mut out = Vec::new();
    for r in roots {
        let Ok(rd) = std::fs::read_dir(&r) else { continue };
        let mut ds: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        ds.sort();
        out.extend(ds.into_iter().map(|p| p.join("WBS Sprockets").to_string_lossy().into_owned()));
    }
    out
}

/// Where the bin can go: the folder now, the default, the recent ones, then each drive's; no folder twice.
fn folder_choices(now: &str, recent: &[String], drives: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in std::iter::once(now.to_string()).chain(std::iter::once(default_folder())).chain(recent.iter().cloned()).chain(drives.iter().cloned()) {
        if !f.is_empty() && !out.contains(&f) {
            out.push(f);
        }
    }
    out
}

/// A new folder for the bin: the one it leaves goes to the head of the recent ones.
fn set_folder(g: &mut Sprockets, s: &str) {
    let new = if s.is_empty() { default_folder() } else { s.to_string() };
    if new != g.folder {
        let old = std::mem::replace(&mut g.folder, new.clone());
        g.recent.retain(|f| *f != old && *f != new);
        g.recent.insert(0, old);
        g.recent.truncate(RECENT);
    }
    g.dirty = true;
}

fn state() -> &'static Mutex<Sprockets> {
    static S: OnceLock<Mutex<Sprockets>> = OnceLock::new();
    S.get_or_init(|| {
        let t = Track { flow: String::new(), label: String::new(), ch: 0, gain_db: 0.0, lo_db: 0.0, hi_db: 0.0, gap_db: 0.0, scratch: false, arm: false, peak: 0.0, rms: 0.0, inputs: Vec::new() };
        Mutex::new(Sprockets {
            tracks: vec![t; TRACKS],
            mode: Mode::Off,
            tc_in: None,
            tc_out: None,
            fps: "100".into(),
            folder: default_folder(),
            recent: Vec::new(),
            now: 0,
            sod: 0,
            synced: false,
            ntp_offset: String::new(),
            files: VecDeque::new(),
            errors: Vec::new(),
            dirty: true,
            film: Film { input: String::new(), input_label: String::new(), offset_perfs: 24, in_peak: Vec::new(), out_peak: Vec::new(), perfs_run: 0.0, tracks: FILM_CH },
        })
    })
}

// ── timecode ─────────────────────────────────────────────────────────────────────────────────────────────────────────

fn nominal(fps: &str) -> u64 {
    match fps { "24" => 24, "25" => 25, "100" => 100, _ => 30 }
}
fn drop_frame(fps: &str) -> bool {
    fps == "29.97"
}

/// Samples since midnight → the timecode label (29.97: drop frame, `;` before the frames).
pub fn tc_label(sod: u64, fps: &str) -> String {
    let n = nominal(fps);
    let (h, m, s, f) = if drop_frame(fps) {
        let mut fr = sod * 30000 / (1001 * R);
        let (d, md) = (fr / 17982, fr % 17982);
        fr += 18 * d + if md < 2 { 0 } else { 2 * ((md - 2) / 1798) };
        (fr / 108000, (fr / 1800) % 60, (fr / 30) % 60, fr % 30)
    } else {
        let fr = sod * n / R;
        (fr / (3600 * n), (fr / (60 * n)) % 60, (fr / n) % 60, fr % n)
    };
    format!("{:02}:{:02}:{:02}{}{:02}", h % 24, m, s, if drop_frame(fps) { ';' } else if n >= 100 { '.' } else { ':' }, f)
}

/// "HH:MM:SS:FF" (any of `:;.,` between) → samples since midnight, at the start of that frame.
pub fn tc_parse(s: &str, fps: &str) -> Result<u64, String> {
    let p: Vec<u64> = s.split([':', ';', '.', ',']).map(|x| x.trim().parse::<u64>()).collect::<Result<_, _>>().map_err(|_| format!("'{s}' is not HH:MM:SS:FF"))?;
    let [h, m, sec, f] = match p.as_slice() {
        [h, m, sec] => [*h, *m, *sec, 0],
        [h, m, sec, f] => [*h, *m, *sec, *f],
        _ => return Err(format!("'{s}' is not HH:MM:SS:FF")),
    };
    let n = nominal(fps);
    if h > 23 || m > 59 || sec > 59 || f >= n {
        return Err(format!("'{s}' is not a time of day at {fps} fps"));
    }
    if drop_frame(fps) {
        if sec == 0 && f < 2 && m % 10 != 0 {
            return Err(format!("{s}: drop frame skips frames 00 and 01 of that minute"));
        }
        let tm = 60 * h + m;
        let fr = 108000 * h + 1800 * m + 30 * sec + f - 2 * (tm - tm / 10);
        // the frame's first sample (rounded up: the label of that sample is this frame)
        Ok((fr * 1001 * R).div_ceil(30000))
    } else {
        Ok(((3600 * h + 60 * m + sec) * n + f) * R / n)
    }
}

// ── the clock ────────────────────────────────────────────────────────────────────────────────────────────────────────

/// UTC samples since the Unix epoch, from the MXL clock (TAI − 37 s): the clock every flow is indexed by, so the
/// timecode recorded and the flows' heads count the same seconds (user, 2026-12-06: "MXL should go towards this").
fn wall() -> u64 {
    let ns = wbs_mxl::current_tai_ns() as u128 - (wbs_mxl::TAI_OFFSET_SEC * 1e9) as u128;
    (ns * R as u128 / 1_000_000_000) as u64
}

/// The timecode is UTC (user, 2026-12-06: "a TC for UTC"): no zone offset, the day starts at UTC midnight.
fn gmtoff(_unix_s: i64) -> i64 {
    0
}

/// Seconds east of UTC on this machine, now (daylight time included): only the files' names and day folders use it
/// (user, 2026-12-06: "as much machine time as possible").
fn local_off(unix_s: i64) -> i64 {
    #[cfg(unix)]
    unsafe {
        let t = unix_s as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if !libc::localtime_r(&t, &mut tm).is_null() {
            return tm.tm_gmtoff as i64;
        }
    }
    #[cfg(windows)]
    // SAFETY: gmtime_s / mktime read `t` and write only into `tm`
    unsafe {
        let t = unix_s as libc::time_t;
        // the UTC fields read back as local time: the difference is the zone's offset (daylight saving by mktime)
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::gmtime_s(&mut tm, &t) == 0 {
            tm.tm_isdst = -1;
            let back = _mktime64(&mut tm);
            if back != -1 {
                return (t - back) as i64;
            }
        }
    }
    let _ = unix_s;
    0
}

/// Everything recorded carries TC UTC 100, whatever rate the TRANSPORT shows (user, 2026-12-06: "everything recorded
/// should be using this time code. the rest are just there for convenience").
pub const RECORD_FPS: &str = "100";

/// The local date (YYYY-MM-DD) of samples since the Unix epoch, shifted by `off` seconds.
fn date_of(now: u64, off: i64) -> String {
    let days = ((now / R) as i64 + off).div_euclid(86400);
    // civil from days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

// ── the SCRATCH filter: third-order Butterworth low-pass at 5 kHz (a biquad, Q 1, and a one-pole) ──────────────────

#[derive(Clone, Copy, Default)]
struct Scratch {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
    p: f64,
    x1: f64,
    y1: f64,
}

impl Scratch {
    fn new() -> Self {
        let fc = 5000.0;
        let w = (std::f64::consts::PI * fc / RATE as f64).tan();
        // biquad, Q = 1 (the third-order Butterworth's complex pair)
        let (q, w2) = (1.0, w * w);
        let n = 1.0 / (1.0 + w / q + w2);
        let b0 = w2 * n;
        let mut s = Scratch { b: [b0, 2.0 * b0, b0], a: [2.0 * (w2 - 1.0) * n, (1.0 - w / q + w2) * n], ..Default::default() };
        // one-pole (the real pole)
        s.p = (1.0 - w) / (1.0 + w);
        s
    }
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        // the one-pole, by the bilinear transform
        let out = (1.0 - self.p) * 0.5 * (y + self.x1) + self.p * self.y1;
        self.x1 = y;
        self.y1 = out;
        out
    }
}

// ── the EQ trims: LO (shelf, 100 Hz: below 200 Hz), HI (shelf, 5 kHz: set at 4–6 kHz), GAP (a
// resonant peak, 0 … +5.5 dB, 20 → 10 kHz as it comes up: the head-gap loss) ───────────────

#[derive(Clone, Copy, Default)]
struct Biquad { b: [f64; 3], a: [f64; 2], z: [f64; 2], db: f64, set: bool }

#[derive(Clone, Copy, PartialEq)]
enum Shape { Low, High, Peak }

impl Biquad {
    /// RBJ cookbook coefficients (shelves at S = 1).
    fn tune(&mut self, shape: Shape, f: f64, q: f64, db: f64) {
        if self.set && self.db == db { return; }
        (self.set, self.db) = (true, db);
        let a = 10f64.powf(db / 40.0);
        let w = std::f64::consts::TAU * f / RATE as f64;
        let (cw, sw) = (w.cos(), w.sin());
        let (b0, b1, b2, a0, a1, a2) = match shape {
            Shape::Peak => { let al = sw / (2.0 * q); (1.0 + al * a, -2.0 * cw, 1.0 - al * a, 1.0 + al / a, -2.0 * cw, 1.0 - al / a) }
            Shape::Low | Shape::High => {
                let al = sw / 2.0 * std::f64::consts::SQRT_2;
                let k = 2.0 * a.sqrt() * al;
                let s = if shape == Shape::Low { 1.0 } else { -1.0 };
                (a * ((a + 1.0) - s * (a - 1.0) * cw + k), s * 2.0 * a * ((a - 1.0) - s * (a + 1.0) * cw), a * ((a + 1.0) - s * (a - 1.0) * cw - k),
                 (a + 1.0) + s * (a - 1.0) * cw + k, -s * 2.0 * ((a - 1.0) + s * (a + 1.0) * cw), (a + 1.0) + s * (a - 1.0) * cw - k)
            }
        };
        self.b = [b0 / a0, b1 / a0, b2 / a0];
        self.a = [a1 / a0, a2 / a0];
    }
    fn run(&mut self, x: f64) -> f64 {
        if self.db == 0.0 { return x; }
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

// ── Broadcast WAVE ───────────────────────────────────────────────────────────────────────────────────────────────────

/// A file's header: RIFF/WAVE, bext (602 bytes + coding history), fmt (PCM, or EXTENSIBLE past two channels), iXML,
/// then the data chunk's header. Returns the header and the offset of the data chunk's size field.
pub fn bwf_header(tracks: &[String], sod: u64, date: &str, tc: &str, fps: &str) -> (Vec<u8>, u64) {
    let ch = tracks.len().max(1) as u16;
    let mut h = Vec::new();
    h.extend_from_slice(b"RIFF\0\0\0\0WAVE");
    // bext
    let history = format!("A=PCM,F={RATE},W=24,M=multitrack,T=Ward-Beck SPROCKETS M411\r\n");
    let mut bext = vec![0u8; 602];
    let put = |b: &mut Vec<u8>, at: usize, len: usize, s: &str| { let s = s.as_bytes(); b[at..at + s.len().min(len)].copy_from_slice(&s[..s.len().min(len)]); };
    put(&mut bext, 0, 256, &format!("SPROCKETS {tc} {fps} fps: {}", tracks.join(", ")));
    put(&mut bext, 256, 32, "Ward-Beck Systems SPROCKETS");
    put(&mut bext, 288, 32, &format!("WBS{}", tc.replace([':', ';'], "")));
    put(&mut bext, 320, 10, date);
    let hms: String = tc.chars().take(8).collect();
    put(&mut bext, 330, 8, &hms);
    bext[338..346].copy_from_slice(&sod.to_le_bytes());
    bext[346..348].copy_from_slice(&1u16.to_le_bytes());
    bext.extend_from_slice(history.as_bytes());
    if bext.len() % 2 == 1 { bext.push(0); }
    h.extend_from_slice(b"bext");
    h.extend_from_slice(&(bext.len() as u32).to_le_bytes());
    h.extend_from_slice(&bext);
    // fmt
    let (bits, align) = (24u16, ch * 3);
    let ext = ch > 2;
    h.extend_from_slice(b"fmt ");
    h.extend_from_slice(&(if ext { 40u32 } else { 16 }).to_le_bytes());
    h.extend_from_slice(&(if ext { 0xFFFEu16 } else { 1 }).to_le_bytes());
    h.extend_from_slice(&ch.to_le_bytes());
    h.extend_from_slice(&RATE.to_le_bytes());
    h.extend_from_slice(&(RATE * align as u32).to_le_bytes());
    h.extend_from_slice(&align.to_le_bytes());
    h.extend_from_slice(&bits.to_le_bytes());
    if ext {
        h.extend_from_slice(&22u16.to_le_bytes());
        h.extend_from_slice(&bits.to_le_bytes());
        h.extend_from_slice(&0u32.to_le_bytes()); // no speaker positions: tracks
        // KSDATAFORMAT_SUBTYPE_PCM
        h.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71]);
    }
    // iXML: the tracks' names and the timecode
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let (rate, flag) = match fps { "24" => ("24/1", "NDF"), "25" => ("25/1", "NDF"), "29.97" => ("30000/1001", "DF"), "100" => ("100/1", "NDF"), _ => ("30/1", "NDF") };
    let list: String = tracks.iter().enumerate().map(|(i, t)| format!("<TRACK><CHANNEL_INDEX>{0}</CHANNEL_INDEX><INTERLEAVE_INDEX>{0}</INTERLEAVE_INDEX><NAME>{1}</NAME></TRACK>", i + 1, esc(t))).collect();
    let mut x = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><BWFXML><IXML_VERSION>1.61</IXML_VERSION><PROJECT>WBS SPROCKETS</PROJECT><TAPE>{date}</TAPE><SPEED><MASTER_SPEED>{rate}</MASTER_SPEED><CURRENT_SPEED>{rate}</CURRENT_SPEED><TIMECODE_RATE>{rate}</TIMECODE_RATE><TIMECODE_FLAG>{flag}</TIMECODE_FLAG><FILE_SAMPLE_RATE>{RATE}</FILE_SAMPLE_RATE><AUDIO_BIT_DEPTH>24</AUDIO_BIT_DEPTH><TIMESTAMP_SAMPLES_SINCE_MIDNIGHT_HI>{}</TIMESTAMP_SAMPLES_SINCE_MIDNIGHT_HI><TIMESTAMP_SAMPLES_SINCE_MIDNIGHT_LO>{}</TIMESTAMP_SAMPLES_SINCE_MIDNIGHT_LO><TIMESTAMP_SAMPLE_RATE>{RATE}</TIMESTAMP_SAMPLE_RATE></SPEED><TRACK_LIST><TRACK_COUNT>{}</TRACK_COUNT>{list}</TRACK_LIST></BWFXML>", sod >> 32, sod & 0xFFFF_FFFF, tracks.len()).into_bytes();
    if x.len() % 2 == 1 { x.push(b' '); }
    h.extend_from_slice(b"iXML");
    h.extend_from_slice(&(x.len() as u32).to_le_bytes());
    h.extend_from_slice(&x);
    h.extend_from_slice(b"data\0\0\0\0");
    let at = h.len() as u64 - 4;
    (h, at)
}

enum Cmd {
    Open { id: u64, path: PathBuf, header: Vec<u8>, size_at: u64 },
    Data { id: u64, bytes: Vec<u8> },
    Close { id: u64 },
}

/// The writer: files open, written and closed away from the audio. Sizes are put right every second, so a file cut
/// short by a crash still opens.
fn writer(rx: Receiver<Cmd>) {
    struct Open { f: BufWriter<File>, size_at: u64, data: u64, synced: Instant, path: PathBuf }
    let mut open: Vec<(u64, Open)> = Vec::new();
    let fix = |o: &mut Open| -> std::io::Result<()> {
        o.f.flush()?;
        let f = o.f.get_mut();
        let end = f.stream_position()?;
        f.seek(SeekFrom::Start(4))?;
        f.write_all(&((end - 8).min(u32::MAX as u64) as u32).to_le_bytes())?;
        f.seek(SeekFrom::Start(o.size_at))?;
        f.write_all(&(o.data.min(u32::MAX as u64) as u32).to_le_bytes())?;
        f.seek(SeekFrom::Start(end))?;
        Ok(())
    };
    let fail = |what: &str, p: &PathBuf, e: std::io::Error| {
        let m = format!("{what} {}: {e}", p.display());
        wbs_log::warn("sprockets", &m);
        lock(state()).errors.push(m);
    };
    while let Ok(c) = rx.recv() {
        match c {
            Cmd::Open { id, path, header, size_at } => {
                let r = path.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| File::create(&path)).and_then(|f| {
                    let mut f = BufWriter::with_capacity(1 << 20, f);
                    f.write_all(&header)?;
                    Ok(f)
                });
                match r {
                    Ok(f) => {
                        wbs_log::info("sprockets", &format!("capturing {}", path.display()));
                        open.push((id, Open { f, size_at, data: 0, synced: Instant::now(), path }));
                    }
                    Err(e) => fail("could not open", &path, e),
                }
            }
            Cmd::Data { id, bytes } => {
                if let Some((_, o)) = open.iter_mut().find(|(i, _)| *i == id) {
                    let r = o.f.write_all(&bytes).and_then(|_| {
                        o.data += bytes.len() as u64;
                        if o.synced.elapsed() >= Duration::from_secs(1) { o.synced = Instant::now(); fix(o) } else { Ok(()) }
                    });
                    if let Err(e) = r {
                        let p = o.path.clone();
                        open.retain(|(i, _)| *i != id);
                        fail("could not write", &p, e);
                    }
                }
            }
            Cmd::Close { id } => {
                if let Some(k) = open.iter().position(|(i, _)| *i == id) {
                    let (_, mut o) = open.remove(k);
                    if o.data % 2 == 1 { let _ = o.f.write_all(&[0]); }
                    match fix(&mut o) {
                        Ok(()) => wbs_log::info("sprockets", &format!("closed {} ({} MB)", o.path.display(), o.data / 1_000_000)),
                        Err(e) => fail("could not close", &o.path, e),
                    }
                }
            }
        }
    }
}

// ── status and changes ───────────────────────────────────────────────────────────────────────────────────────────────

fn dbfs(v: f64) -> f64 {
    if v > 1e-6 { (20.0 * v.log10() * 10.0).round() / 10.0 } else { -120.0 }
}

/// Free space where the files go (bytes), when it can be told.
fn free_bytes(folder: &str) -> Option<u64> {
    #[cfg(unix)]
    {
        let mut p = PathBuf::from(folder);
        while !p.exists() {
            p = p.parent()?.to_path_buf();
        }
        let c = std::ffi::CString::new(p.to_string_lossy().as_bytes()).ok()?;
        unsafe {
            let mut s: libc::statvfs = std::mem::zeroed();
            if libc::statvfs(c.as_ptr(), &mut s) == 0 {
                return Some(s.f_bavail as u64 * s.f_frsize as u64);
            }
        }
    }
    let _ = folder;
    None
}

impl Sprockets {
    fn armed(&self) -> Vec<usize> {
        (0..self.tracks.len()).filter(|&i| self.tracks[i].arm).collect()
    }
    fn json(&self) -> Value {
        let armed = self.armed().len();
        let free = free_bytes(&self.folder);
        let per_s = (armed.max(1) * 3) as u64 * R;
        json!({
            "tracks": self.tracks.iter().enumerate().map(|(i, t)| json!({
                "n": i + 1, "flow": t.flow, "label": t.label, "ch": t.ch, "gain_db": t.gain_db, "lo_db": t.lo_db, "hi_db": t.hi_db, "gap_db": t.gap_db,
                "scratch": t.scratch, "arm": t.arm, "dbfs": dbfs(t.peak), "rms": dbfs(t.rms), "inputs": t.inputs.iter().map(|v| dbfs(*v)).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "capture": self.mode != Mode::Off,
            "state": match self.mode { Mode::Off => "off", Mode::Wait => "wait", Mode::Roll => "roll" },
            "in": self.tc_in.map(|s| tc_label(s, &self.fps)).unwrap_or_default(),
            "out": self.tc_out.map(|s| tc_label(s, &self.fps)).unwrap_or_default(),
            "fps": self.fps, "fps_choices": FPS,
            "tc": tc_label(self.sod, &self.fps),
            "sod": self.sod,
            "next_cut_s": ((CHUNK - self.sod % CHUNK) as f64 / R as f64 * 10.0).round() / 10.0,
            "chunk_s": CHUNK / R, "overlap_s": OVERLAP / R,
            "lock": self.synced, "ntp_offset": self.ntp_offset,
            "folder": self.folder,
            "folders": folder_choices(&self.folder, &self.recent, &drive_folders()),
            "free_bytes": free,
            "free_hours": free.map(|f| ((f / per_s) as f64 / 3600.0 * 10.0).round() / 10.0),
            "files": self.files.iter().map(|f| json!({"path": f.path, "tc": f.tc, "tracks": f.tracks, "seconds": (f.samples as f64 / R as f64).round(), "open": f.open})).collect::<Vec<_>>(),
            "flow": FLOW,
            "film": self.film.json(&self.fps),
            "error": self.errors.join("; "),
        })
    }
}

pub fn status() -> Value {
    lock(state()).json()
}

fn num(v: &Value, lo: f64, hi: f64, what: &str) -> Result<f64, String> {
    let x = v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).ok_or(format!("{what} is not a number"))?;
    Ok(x.clamp(lo, hi))
}

/// Apply one POST; the reply is the whole status.
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let mut g = lock(state());
    if let Some(Value::Object(t)) = d.get("track") {
        let n = t.get("n").and_then(Value::as_u64).filter(|n| (1..=g.tracks.len() as u64).contains(n)).ok_or(format!("track n is 1 … {}", g.tracks.len()))? as usize;
        let tr = &mut g.tracks[n - 1];
        if let Some(v) = t.get("flow") {
            let v = v.as_str().unwrap_or_default().trim().to_string();
            if v == FLOW {
                return Err("a track cannot take the SPROCKETS' own output".into());
            }
            tr.flow = v;
            tr.label.clear();
        }
        if let Some(v) = t.get("ch") { tr.ch = num(v, 0.0, wbs_rackio::MAX_CHANNELS as f64, "ch")? as usize; }
        if let Some(v) = t.get("gain_db") { tr.gain_db = (num(v, -20.0, 20.0, "gain_db")? * 2.0).round() / 2.0; }
        for (k, slot) in [("lo_db", 0), ("hi_db", 1), ("gap_db", 2)] {
            if let Some(v) = t.get(k) {
                let lo = if slot == 2 { 0.0 } else { -TRIM_DB };
                let x = (num(v, lo, if slot == 2 { GAP_DB } else { TRIM_DB }, k)? * 2.0).round() / 2.0;
                match slot { 0 => tr.lo_db = x, 1 => tr.hi_db = x, _ => tr.gap_db = x }
            }
        }
        if let Some(v) = t.get("scratch") { tr.scratch = wbs_pyshim::truthy(v); }
        if let Some(v) = t.get("arm") { tr.arm = wbs_pyshim::truthy(v); }
        g.dirty = true;
    }
    // the number of tracks: an M411 each, the film as wide as they need
    if let Some(v) = d.get("tracks") {
        let n = num(v, 1.0, MAX_TRACKS as f64, "tracks")? as usize;
        let blank = Track { flow: g.film.input.clone(), label: String::new(), ch: 0, gain_db: 0.0, lo_db: 0.0, hi_db: 0.0, gap_db: 0.0, scratch: false, arm: false, peak: 0.0, rms: 0.0, inputs: Vec::new() };
        let len = g.tracks.len();
        g.tracks.resize(n, blank);
        if !g.film.input.is_empty() { for i in len..n { g.tracks[i].ch = i + 1; } }
        g.film.tracks = n;
        g.dirty = true;
    }
    // the machine's input: one flow, channel n to track n
    if let Some(v) = d.get("input") {
        let v = v.as_str().unwrap_or_default().trim().to_string();
        if v == FLOW || v == FILM_FLOW {
            return Err("the SPROCKETS cannot record its own heads".into());
        }
        for (i, t) in g.tracks.iter_mut().enumerate() {
            t.flow = v.clone();
            t.ch = if v.is_empty() { 0 } else { i + 1 };
            t.label.clear();
        }
        g.film.input = v;
        g.film.input_label.clear();
        g.dirty = true;
    }
    if let Some(Value::Object(f)) = d.get("film") {
        if let Some(v) = f.get("offset_perfs") {
            let max = g.film.max_perfs(&g.fps) as f64;
            g.film.offset_perfs = num(v, 0.0, max, "offset_perfs")?.round() as u32;
        }
        g.dirty = true;
    }
    if let Some(v) = d.get("fps") {
        let v = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
        if !FPS.contains(&v.as_str()) {
            return Err(format!("fps is one of {}", FPS.join(", ")));
        }
        g.fps = v;
    }
    for (k, which) in [("in", 0), ("out", 1)] {
        if let Some(v) = d.get(k) {
            let s = v.as_str().unwrap_or_default().trim();
            let t = if s.is_empty() { None } else { Some(tc_parse(s, &g.fps)?) };
            if which == 0 { g.tc_in = t } else { g.tc_out = t }
        }
    }
    if let Some(v) = d.get("folder") {
        let s = v.as_str().unwrap_or_default().trim().to_string();
        set_folder(&mut g, &s);
    }
    if let Some(v) = d.get("capture") {
        let on = wbs_pyshim::truthy(v);
        g.mode = match (on, g.tc_in) { (false, _) => Mode::Off, (true, Some(_)) => Mode::Wait, (true, None) => Mode::Roll };
        g.errors.clear();
        wbs_log::info("sprockets", if on { "ENABLE CAPTURE" } else { "capture off" });
    }
    drop(g);
    save();
    Ok(status())
}

// ── the engine ───────────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Default)]
struct In {
    src: String,
    r: Option<Reader>,
    cursor: usize,
}

impl In {
    /// `n` samples of channel `ch` (0: the mono sum), as many as the flow has (the rest silence); `peaks` gets every
    /// channel's peak (the input's meters).
    fn take(&mut self, n: usize, ch: usize, peaks: &mut Vec<f64>) -> Vec<f64> {
        let mut out = vec![0.0; n];
        let Some(r) = &self.r else { peaks.clear(); return out };
        peaks.resize(r.channels().min(wbs_rackio::MAX_CHANNELS), 0.0);
        let Some(head) = r.head() else {
            self.r = None;
            return out;
        };
        let len = r.len().max(1);
        let mut a = (head + len - self.cursor) % len;
        if a > MAX_CATCH {
            self.cursor = (head + len - MAX_CATCH) % len;
            a = MAX_CATCH;
        }
        let a = a.min(n);
        if a == 0 {
            return out;
        }
        let c = r.read(self.cursor, a);
        self.cursor = (self.cursor + a) % len;
        for (p, v) in peaks.iter_mut().zip(&c) {
            *p = v.iter().take(a).fold(0.0f64, |m, x| m.max((*x as f64).abs()));
        }
        // a short read lands at the end: the newest samples are now
        let off = n - a;
        if ch == 0 {
            let k = 1.0 / c.len().max(1) as f64;
            for v in &c {
                for (i, x) in v.iter().take(a).enumerate() {
                    out[off + i] += *x as f64 * k;
                }
            }
        } else if let Some(v) = c.get(ch - 1) {
            for (i, x) in v.iter().take(a).enumerate() {
                out[off + i] = *x as f64;
            }
        }
        out
    }
}

/// A file being written: its id, the tracks it holds (by index), when it ends (an overlap's tail), its row in `files`.
struct Rec {
    id: u64,
    tracks: Vec<usize>,
    end: Option<u64>,
    path: String,
    buf: Vec<u8>,
}

pub fn start() {
    restore();
    let (tx, rx) = channel();
    std::thread::Builder::new().name("sprockets-writer".into()).spawn(move || writer(rx)).ok();
    std::thread::Builder::new().name("sprockets".into()).spawn(move || worker(tx)).ok();
}

fn open_file(g: &mut Sprockets, tx: &Sender<Cmd>, id: u64, t: u64, tracks: Vec<usize>) -> Rec {
    let off = gmtoff((t / R) as i64);
    let sod = ((t as i64 + off * R as i64).rem_euclid(DAY as i64)) as u64;
    let tc = tc_label(sod, RECORD_FPS);
    // the name and the day folder on this machine's clock; the timecode inside UTC
    let loc = local_off((t / R) as i64);
    let date = date_of(t, loc);
    let lsod = ((t as i64 + loc * R as i64).rem_euclid(DAY as i64)) as u64;
    let names: Vec<String> = tracks.iter().map(|&i| {
        let tr = &g.tracks[i];
        let src = if tr.label.is_empty() { tr.flow.clone() } else { tr.label.clone() };
        format!("TRK{} {}{}", i + 1, src, if tr.ch == 0 { String::new() } else { format!(" ch{}", tr.ch) })
    }).collect();
    // named by the machine's clock (local time of day), TC UTC 100 in the file's bext and iXML
    let clock = format!("{:02}-{:02}-{:02}", lsod / R / 3600, (lsod / R / 60) % 60, (lsod / R) % 60);
    let mut path = PathBuf::from(&g.folder).join(&date).join(format!("{date} {clock}.wav"));
    let mut k = 2;
    while path.exists() || g.files.iter().any(|f| f.path == path.to_string_lossy()) {
        path = PathBuf::from(&g.folder).join(&date).join(format!("{date} {clock} ({k}).wav"));
        k += 1;
    }
    let (header, size_at) = bwf_header(&names, sod, &date, &tc, RECORD_FPS);
    let _ = tx.send(Cmd::Open { id, path: path.clone(), header, size_at });
    let p = path.to_string_lossy().into_owned();
    g.files.push_front(FileInfo { path: p.clone(), tc, tracks: tracks.len(), samples: 0, open: true });
    g.files.truncate(12);
    Rec { id, tracks, end: None, path: p, buf: Vec::new() }
}

fn close_file(g: &mut Sprockets, tx: &Sender<Cmd>, r: &mut Rec) {
    if !r.buf.is_empty() {
        let _ = tx.send(Cmd::Data { id: r.id, bytes: std::mem::take(&mut r.buf) });
    }
    let _ = tx.send(Cmd::Close { id: r.id });
    if let Some(f) = g.files.iter_mut().find(|f| f.path == r.path) {
        f.open = false;
    }
}

fn worker(tx: Sender<Cmd>) {
    let out = {
        let e = engine();
        let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), FLOW, "SPROCKETS record head (M411 ×8)", RATE, TRACKS, RATE as usize * RING_S, 256, "rack"));
        wbs_mxl::register_flow(f.clone());
        f
    };
    let rec_flow = |n: usize| {
        let e = engine();
        let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), FLOW, &format!("SPROCKETS record head (M411 ×{n})"), RATE, n, RATE as usize * RING_S, 256, "rack"));
        wbs_mxl::register_flow(f.clone());
        f
    };
    let mut out = out;
    wbs_log::info("sprockets", &format!("SPROCKETS: M411 tracks; files cut every {} min, {} s overlap", CHUNK / R / 60, OVERLAP / R));
    let film_flow = |ch: usize| {
        let e = engine();
        let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), FILM_FLOW, &format!("SPROCKETS play head ({ch} tracks)"), RATE, ch, RATE as usize * RING_S, 256, "rack"));
        wbs_mxl::register_flow(f.clone());
        f
    };
    let mut film_ch = FILM_CH;
    let mut film_out = film_flow(film_ch);
    let film_len = FILM_RING_S * RATE as usize;
    let mut film: Vec<Vec<f32>> = vec![vec![0.0; film_len]; film_ch];
    let mut film_w = 0usize;
    let mut ins: Vec<In> = (0..TRACKS).map(|_| In::default()).collect();
    let mut filt: Vec<Scratch> = vec![Scratch::new(); TRACKS];
    let mut eq: Vec<[Biquad; 3]> = vec![[Biquad::default(); 3]; TRACKS];
    let mut clock = Instant::now();
    let mut t = wall();
    let mut tries = Instant::now() - Duration::from_secs(10);
    let mut asked = Instant::now() - Duration::from_secs(60);
    let mut off = gmtoff((t / R) as i64);
    let (mut cur, mut tail): (Option<Rec>, Option<Rec>) = (None, None);
    let mut next_id = 1u64;
    loop {
        std::thread::sleep(Duration::from_millis(5));
        // the receivers, the NTP lock and the local time's offset, now and then
        {
            let mut g = lock(state());
            if g.dirty || tries.elapsed() >= Duration::from_secs(1) {
                g.dirty = false;
                tries = Instant::now();
                off = gmtoff((t / R) as i64);
                let mut errs = Vec::new();
                // as many amps as tracks
                let nt = g.tracks.len();
                if ins.len() != nt {
                    ins.resize_with(nt, In::default);
                    filt.resize(nt, Scratch::new());
                    eq.resize(nt, [Biquad::default(); 3]);
                    out = rec_flow(nt);
                    wbs_log::info("sprockets", &format!("SPROCKETS: {nt} tracks, {} film", g.film.format()));
                }
                for (i, inp) in ins.iter_mut().enumerate() {
                    let want = g.tracks[i].flow.clone();
                    if inp.src != want {
                        *inp = In { src: want.clone(), ..In::default() };
                    }
                    if !want.is_empty() && inp.r.is_none() {
                        match Reader::open(&want) {
                            Some(r) => {
                                inp.cursor = r.head().unwrap_or(0);
                                if r.rate() != RATE {
                                    errs.push(format!("TRK {}: {} Hz (SPROCKETS runs at {RATE})", i + 1, r.rate()));
                                }
                                g.tracks[i].label = r.label();
                                inp.r = Some(r);
                            }
                            None => errs.push(format!("TRK {}: {want} not found", i + 1)),
                        }
                    }
                }
                // the machine's input: its name
                if !g.film.input.is_empty() && g.film.input_label.is_empty() {
                    if let Some(r) = Reader::open(&g.film.input) { g.film.input_label = r.label(); }
                }
                // keep the writer's complaints, renew the receivers'
                g.errors.retain(|e| !e.starts_with("TRK ") && !e.starts_with("FILM: "));
                g.errors.extend(errs);
            }
        }
        if asked.elapsed() >= Duration::from_secs(10) {
            asked = Instant::now();
            let st = wbs_plugin::services::ntp().status();
            let synced = st.get("synchronized").and_then(Value::as_bool).unwrap_or(false);
            let offset = st.pointer("/status/offset").or_else(|| st.get("offset")).and_then(Value::as_str).unwrap_or_default().to_string();
            let mut g = lock(state());
            g.synced = synced;
            g.ntp_offset = offset;
        }
        let n = ((clock.elapsed().as_secs_f64() * RATE as f64) as usize).min(RATE as usize);
        if n == 0 {
            continue;
        }
        clock += Duration::from_secs_f64(n as f64 / RATE as f64);
        // the clock follows this machine's (NTP's) time; a step over 20 ms is taken as it comes
        let w = wall();
        let drift = w as i64 - (t + n as u64) as i64;
        if drift.abs() > (R / 50) as i64 {
            wbs_log::warn("sprockets", &format!("clock stepped {:+.1} ms: timecode follows", drift as f64 * 1000.0 / R as f64));
            t = w - n as u64;
        }

        let mut g = lock(state());
        // the tracks: GAIN, SCRATCH, the output flow
        let nt = g.tracks.len().min(ins.len());
        let mut tr: Vec<Vec<f64>> = Vec::with_capacity(nt);
        for i in 0..nt {
            let (ch, k, scratch) = (g.tracks[i].ch, 10f64.powf(g.tracks[i].gain_db / 20.0), g.tracks[i].scratch);
            eq[i][0].tune(Shape::Low, 100.0, 0.7, g.tracks[i].lo_db);
            eq[i][1].tune(Shape::High, 5000.0, 0.7, g.tracks[i].hi_db);
            let gap = g.tracks[i].gap_db;
            eq[i][2].tune(Shape::Peak, 20000.0 - 10000.0 * gap / GAP_DB, 2.0, gap);
            let mut peaks = std::mem::take(&mut g.tracks[i].inputs);
            let mut v = ins[i].take(n, ch, &mut peaks);
            g.tracks[i].inputs = peaks;
            let (mut pk, mut sq) = (0.0f64, 0.0f64);
            for x in v.iter_mut() {
                let [lo, hi, gap] = &mut eq[i];
                let e = gap.run(hi.run(lo.run(*x * k)));
                let y = filt[i].run(e);
                *x = if scratch { y } else { e };
                pk = pk.max(x.abs());
                sq += *x * *x;
            }
            g.tracks[i].peak = pk;
            g.tracks[i].rms = (sq / n as f64).sqrt();
            tr.push(v);
        }
        wbs_mxl::write_planar(&out, &tr);
        // the FILM: the RECORD head lays every channel on, the PLAY head reads it back the offset later
        {
            let (spp, off) = (g.film.samples_per_perf(&g.fps), g.film.offset_perfs as f64);
            let delay = ((off * spp).round() as usize).min(film_len - MAX_CATCH.min(film_len / 2));
            // N tracks: the heads as wide as the amps; a new width is a new film (and a new PLAY flow)
            let want = nt.max(1);
            if want != film_ch {
                film_ch = want;
                film = vec![vec![0.0; film_len]; film_ch];
                film_out = film_flow(film_ch);
                wbs_log::info("sprockets", &format!("FILM: {film_ch}-track heads"));
            }
            g.film.tracks = film_ch;
            g.film.in_peak = tr.iter().map(|v| v.iter().fold(0.0f64, |m, x| m.max(x.abs()))).collect();
            let chans = &tr;
            let mut play = vec![vec![0.0f64; n]; film_ch];
            let mut opk = vec![0.0f64; film_ch];
            for i in 0..n {
                let w = (film_w + i) % film_len;
                let r = (w + film_len - delay) % film_len;
                for c in 0..film_ch {
                    film[c][w] = chans.get(c).map_or(0.0, |v| v[i]) as f32;
                    let v = film[c][r] as f64;
                    play[c][i] = v;
                    opk[c] = opk[c].max(v.abs());
                }
            }
            film_w = (film_w + n) % film_len;
            g.film.out_peak = opk;
            g.film.perfs_run += n as f64 / spp;
            wbs_mxl::write_planar(&film_out, &play);
        }

        // capture, sample by sample: IN and OUT, the 10-minute cuts, an arming change, the overlap's tail
        let armed = g.armed();
        for (i, s) in (t..t + n as u64).enumerate() {
            let sod = ((s as i64 + off * R as i64).rem_euclid(DAY as i64)) as u64;
            if g.mode == Mode::Wait && Some(sod) == g.tc_in {
                g.mode = Mode::Roll;
                wbs_log::info("sprockets", &format!("IN {}", tc_label(sod, &g.fps)));
            }
            if g.mode == Mode::Roll && Some(sod) == g.tc_out {
                g.mode = Mode::Off;
                wbs_log::info("sprockets", &format!("OUT {}", tc_label(sod, &g.fps)));
            }
            let roll = g.mode == Mode::Roll && !armed.is_empty();
            if !roll {
                if let Some(mut r) = cur.take() { close_file(&mut g, &tx, &mut r); }
            } else if cur.as_ref().is_none_or(|r| sod % CHUNK == 0 || r.tracks != armed) {
                // cut: the old file runs on one second, the new one starts here
                if let Some(mut r) = tail.take() { close_file(&mut g, &tx, &mut r); }
                if let Some(mut r) = cur.take() {
                    r.end = Some(s + OVERLAP);
                    tail = Some(r);
                }
                cur = Some(open_file(&mut g, &tx, next_id, s, armed.clone()));
                next_id += 1;
            }
            if tail.as_ref().is_some_and(|r| r.end.is_some_and(|e| s >= e)) {
                let mut r = tail.take().unwrap();
                close_file(&mut g, &tx, &mut r);
            }
            for r in [cur.as_mut(), tail.as_mut()].into_iter().flatten() {
                for &k in &r.tracks {
                    let v = (tr[k][i].clamp(-1.0, 1.0) * 8_388_607.0).round() as i32;
                    r.buf.extend_from_slice(&v.to_le_bytes()[..3]);
                }
            }
        }
        for r in [cur.as_mut(), tail.as_mut()].into_iter().flatten() {
            let frames = (r.buf.len() / (3 * r.tracks.len().max(1))) as u64;
            if let Some(f) = g.files.iter_mut().find(|f| f.path == r.path) {
                f.samples += frames;
            }
            if !r.buf.is_empty() {
                let _ = tx.send(Cmd::Data { id: r.id, bytes: std::mem::take(&mut r.buf) });
            }
        }
        t += n as u64;
        g.now = t;
        g.sod = ((t as i64 + off * R as i64).rem_euclid(DAY as i64)) as u64;
    }
}

fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("sprockets.json")
}

fn save() {
    if cfg!(test) {
        return;
    }
    let g = lock(state());
    let v = json!({
        "tracks": g.tracks.iter().map(|t| json!({"flow": t.flow, "ch": t.ch, "gain_db": t.gain_db, "lo_db": t.lo_db, "hi_db": t.hi_db, "gap_db": t.gap_db, "scratch": t.scratch, "arm": t.arm})).collect::<Vec<_>>(),
        "in": g.tc_in.map(|s| tc_label(s, &g.fps)), "out": g.tc_out.map(|s| tc_label(s, &g.fps)),
        "fps": g.fps, "folder": g.folder, "recent": g.recent,
        "film": {"input": g.film.input, "offset_perfs": g.film.offset_perfs},
    });
    drop(g);
    if let Err(e) = std::fs::write(file(), serde_json::to_string_pretty(&v).unwrap_or_default()) {
        wbs_log::warn("sprockets", &format!("could not save {}: {e}", file().display()));
    }
}

/// The rack as it was left; capture is never switched on by a restart.
fn restore() {
    let Ok(text) = std::fs::read_to_string(file()) else { return };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return };
    let mut g = lock(state());
    if let Some(f) = v.get("fps").and_then(Value::as_str).filter(|f| FPS.contains(f)) { g.fps = f.to_string(); }
    if let Some(f) = v.get("folder").and_then(Value::as_str).filter(|f| !f.is_empty()) { g.folder = f.to_string(); }
    if let Some(r) = v.get("recent").and_then(Value::as_array) {
        g.recent = r.iter().filter_map(Value::as_str).filter(|f| !f.is_empty()).take(RECENT).map(str::to_string).collect();
    }
    if let Some(f) = v.get("film") {
        if let Some(x) = f.get("input").and_then(Value::as_str) { g.film.input = x.to_string(); }
        if let Some(x) = f.get("offset_perfs").and_then(Value::as_u64) { g.film.offset_perfs = x as u32; }
    }
    let fps = g.fps.clone();
    g.tc_in = v.get("in").and_then(Value::as_str).and_then(|s| tc_parse(s, &fps).ok());
    g.tc_out = v.get("out").and_then(Value::as_str).and_then(|s| tc_parse(s, &fps).ok());
    if let Some(Value::Array(ts)) = v.get("tracks") {
        let blank = g.tracks[0].clone();
        g.tracks.resize(ts.len().clamp(1, MAX_TRACKS), blank);
        g.film.tracks = g.tracks.len();
        for (i, t) in ts.iter().take(MAX_TRACKS).enumerate() {
            let tr = &mut g.tracks[i];
            tr.flow = t.get("flow").and_then(Value::as_str).unwrap_or_default().to_string();
            tr.ch = t.get("ch").and_then(Value::as_u64).unwrap_or(0) as usize;
            tr.gain_db = t.get("gain_db").and_then(Value::as_f64).unwrap_or(0.0).clamp(-20.0, 20.0);
            let trim = |k: &str| t.get(k).and_then(Value::as_f64).unwrap_or(0.0).clamp(-TRIM_DB, TRIM_DB);
            (tr.lo_db, tr.hi_db, tr.gap_db) = (trim("lo_db"), trim("hi_db"), trim("gap_db").clamp(0.0, GAP_DB));
            tr.scratch = t.get("scratch").and_then(Value::as_bool).unwrap_or(false);
            tr.arm = t.get("arm").and_then(Value::as_bool).unwrap_or(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_choices_keep_now_default_recent_drives_once() {
        let d = default_folder();
        let c = folder_choices("/a", &["/b".into(), d.clone(), "/a".into()], &["/media/x/WBS Sprockets".into(), "/b".into()]);
        assert_eq!(c, vec!["/a".to_string(), d, "/b".into(), "/media/x/WBS Sprockets".into()]);
    }

    #[test]
    fn a_new_folder_puts_the_old_one_first_in_recent() {
        let mut g = Sprockets { folder: "/one".into(), recent: vec!["/two".into()], ..base() };
        set_folder(&mut g, "/two");
        assert_eq!(g.folder, "/two");
        assert_eq!(g.recent, vec!["/one".to_string()]);
        set_folder(&mut g, "");
        assert_eq!(g.folder, default_folder());
        assert_eq!(g.recent, vec!["/two".to_string(), "/one".into()]);
        assert!(g.dirty);
    }

    fn base() -> Sprockets {
        let s = state().lock().unwrap();
        Sprockets {
            tracks: Vec::new(), mode: Mode::Off, tc_in: None, tc_out: None, fps: s.fps.clone(), folder: String::new(), recent: Vec::new(),
            now: 0, sod: 0, synced: false, ntp_offset: String::new(), files: VecDeque::new(), errors: Vec::new(), dirty: false,
            film: Film { input: String::new(), input_label: String::new(), offset_perfs: 0, in_peak: Vec::new(), out_peak: Vec::new(), perfs_run: 0.0, tracks: 1 },
        }
    }

    #[test]
    fn timecode_round_trips() {
        for fps in FPS {
            for tc in ["00:00:00:00", "01:02:03:04", "10:10:00:00", "23:59:59:20"] {
                let tc = if fps == "29.97" { tc.replacen(':', ";", 3).replacen(';', ":", 2) } else if fps == "100" { tc.replacen(':', ".", 3).replacen('.', ":", 2) } else { tc.to_string() };
                let s = tc_parse(&tc, fps).unwrap();
                assert_eq!(tc_label(s, fps), tc, "{fps} fps");
            }
        }
        assert!(tc_parse("00:01:00:00", "29.97").is_err(), "drop frame skips :00 and :01");
        assert_eq!(tc_label(600 * R, "25"), "00:10:00:00");
    }

    #[test]
    fn date_and_header() {
        assert_eq!(date_of(0, 0), "1970-01-01");
        assert_eq!(date_of(1_796_342_400 * R, 0), "2026-12-04");
        let (h, at) = bwf_header(&["TRK1 a".into(), "TRK2 b".into(), "TRK3 c".into()], 12345, "2026-12-04", "00:00:00;00", "29.97");
        assert_eq!(&h[..4], b"RIFF");
        assert_eq!(&h[at as usize - 4..at as usize], b"data");
        assert_eq!(h.len() as u64, at + 4);
        let b = h.windows(4).position(|w| w == b"bext").unwrap() + 8;
        assert_eq!(u64::from_le_bytes(h[b + 338..b + 346].try_into().unwrap()), 12345, "bext TimeReference");
    }

    #[test]
    fn scratch_filter_matches_the_data_sheet() {
        let gain = |hz: f64| {
            let mut f = Scratch::new();
            let mut pk = 0.0f64;
            for i in 0..RATE as usize {
                let y = f.run((std::f64::consts::TAU * hz * i as f64 / RATE as f64).sin());
                if i > RATE as usize / 2 { pk = pk.max(y.abs()); }
            }
            20.0 * pk.log10()
        };
        assert!(gain(1000.0) > -0.5);
        assert!((gain(6000.0) + 6.0).abs() < 1.0, "−6 dB at 6 kHz: {}", gain(6000.0));
        assert!(gain(10000.0) < -17.0, "about −20 dB at 10 kHz: {}", gain(10000.0));
    }

    #[test]
    fn eq_trims_shape() {
        let gain = |shape: Shape, f0: f64, q: f64, db: f64, hz: f64| {
            let mut b = Biquad::default();
            b.tune(shape, f0, q, db);
            let mut pk = 0.0f64;
            for i in 0..RATE as usize {
                let y = b.run((std::f64::consts::TAU * hz * i as f64 / RATE as f64).sin());
                if i > RATE as usize / 2 { pk = pk.max(y.abs()); }
            }
            20.0 * pk.log10()
        };
        assert!((gain(Shape::Low, 100.0, 0.7, 6.0, 30.0) - 6.0).abs() < 0.6);
        assert!(gain(Shape::Low, 100.0, 0.7, 6.0, 5000.0).abs() < 0.3);
        assert!((gain(Shape::High, 8000.0, 0.7, -6.0, 18000.0) + 6.0).abs() < 1.0);
        assert!((gain(Shape::Peak, 12000.0, 1.4, 6.0, 12000.0) - 6.0).abs() < 0.3);
    }

    #[test]
    fn posts() {
        let mut d = Map::new();
        d.insert("track".into(), json!({"n": 3, "arm": true, "gain_db": 6, "ch": 2}));
        let v = post(&d).unwrap();
        assert_eq!(v["tracks"][2]["arm"], json!(true));
        assert_eq!(v["tracks"][2]["gain_db"], json!(6.0));
        let mut d = Map::new();
        d.insert("in".into(), json!("10:00:00:00"));
        d.insert("fps".into(), json!("25"));
        assert_eq!(post(&d).unwrap()["in"], json!("10:00:00:00"));
        let mut d = Map::new();
        d.insert("film".into(), json!({"offset_perfs": 6}));
        d.insert("tracks".into(), json!(4));
        d.insert("fps".into(), json!("24"));
        let v = post(&d).unwrap();
        assert_eq!(v["film"]["offset_frames"], json!("1+2"), "six perfs: a frame and two");
        assert_eq!(v["film"]["offset_ms"], json!(62.5), "500 samples a perf at 24 fps");
        assert_eq!(v["film"]["format"], json!("35"), "four tracks: 35 mm");
        assert_eq!(v["tracks"].as_array().unwrap().len(), 4, "an M411 a track");
        let mut d = Map::new();
        d.insert("tracks".into(), json!(24));
        let v = post(&d).unwrap();
        assert_eq!((v["film"]["format"].clone(), v["film"]["stacks"].clone()), (json!("70"), json!(2)), "24 tracks: 70 mm, odd / even stacks");
        let mut d = Map::new();
        d.insert("track".into(), json!({"n": 1, "flow": FLOW}));
        assert!(post(&d).is_err(), "no feedback through the SPROCKETS output");
    }
}

#[cfg(windows)]
extern "C" {
    /// the C runtime's mktime (UCRT and MSVCRT export it under this name; `mktime` itself is a header inline)
    fn _mktime64(tm: *mut libc::tm) -> libc::time_t;
}
