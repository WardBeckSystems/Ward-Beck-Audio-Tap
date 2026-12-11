// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL ring library (a shell library, utils/mxl): the EBU DMF / MXL shared-memory ring format and its writer.
//! Domains and flows under util::shm_base() (<domain>/<flow>/), the 64-byte "MXL1" data header, planar Float32
//! channels, TAI-indexed heads. Every application and module that writes or reads a flow uses this, never the
//! MXL application (apps/mxl, the engine and its /api/mxl routes): the rule is "plugins depend only on the shell
//! and the shell libraries".
#![allow(clippy::too_many_arguments)]

mod multichannel;
pub use multichannel::SNAPSHOT_WINDOW;

use memmap2::{Mmap, MmapMut};
use serde_json::{json, Value};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
#[cfg(target_os = "linux")]
use std::os::unix::io::AsRawFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use wbs_common::{self as util};

/// ASCII 'MXL1'.
pub const HEADER_MAGIC: u32 = 0x4D58_4C31;
/// Exact 64-byte aligned header (struct `<IIIIQQIIIIII8s`).
pub const HEADER_SIZE: usize = 64;
pub use wbs_common::{current_tai_ns, TAI_OFFSET_SEC};
/// Waveform bin cache for the 10-second polar visualizer (72 bins/sec).
pub const NUM_BINS: usize = 720;
pub const WBS_TEST_SIGNALS_DOMAIN_DIR: &str = "domain-wbs-test-signals";
pub const WBS_UUID_PREFIX: &str = "25030";
pub const WBS_TEST_SIGNALS_DOMAIN_LABEL: &str = "Ward-Beck Test Signals";
/// Frames in each synthesized Test Signals grain.
pub const TEST_SIGNAL_FRAMES: usize = 19456;
pub const ENGINE_DOMAIN_ID: &str = "domain-wbs-dmf-01";
pub const DEFAULT_SOURCE: &str = "wbs_meter_tap.monitor";

// ---------------------------------------------------------------------------
// Python-compatible helpers
// ---------------------------------------------------------------------------

/// Python round(x, n) (correctly rounded, half-even on the exact binary value).
/// Flows another app writes (the FILTERS / DYNAMICS racks' module outputs): listed, metered and looked up
/// like the engine's own once registered.
#[doc(hidden)]
pub static REGISTERED: Mutex<Vec<Arc<MxlFlow>>> = Mutex::new(Vec::new());

/// Make `flow` one of the engine's flows (a flow of that id already registered is replaced).
pub fn register_flow(flow: Arc<MxlFlow>) {
    let mut r = REGISTERED.lock().unwrap_or_else(|e| e.into_inner());
    r.retain(|f| f.flow_id != flow.flow_id);
    r.push(flow);
}

/// Drop a registered flow (its writer stopped); the caller closes it.
pub fn unregister_flow(flow_id: &str) {
    REGISTERED.lock().unwrap_or_else(|e| e.into_inner()).retain(|f| f.flow_id != flow_id);
}

pub fn registered_flows() -> Vec<Arc<MxlFlow>> {
    REGISTERED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Planar samples of any channel count into `flow`'s ring (the head phase-locked to TAI), as the generators write.
pub fn write_planar(flow: &MxlFlow, chans: &[Vec<f64>]) {
    if !flow.may_write() {
        return;
    }
    flow.ensure_open();
    let n = chans.iter().map(|c| c.len()).min().unwrap_or(0);
    if n == 0 || chans.is_empty() {
        return;
    }
    let _w = flow.write_lock.lock().unwrap();
    let maps = flow.maps.read().unwrap();
    let buf_len = flow.buffer_length;
    let mut head = flow.write_head.load(Ordering::Acquire);
    if flow.clock_locked.load(Ordering::Relaxed) {
        let now = clock_position(current_tai_ns(), flow.sample_rate, buf_len);
        let want = (now + buf_len - n % buf_len) % buf_len;
        let slip = (head as i64 - want as i64).rem_euclid(buf_len as i64);
        let slip = slip.min(buf_len as i64 - slip) as f64 / flow.sample_rate as f64;
        if slip > CLOCK_SLIP_MAX_S {
            head = want;
        }
    }
    for (c, data) in chans.iter().enumerate().take(flow.channel_count) {
        let data = &data[..n];
        if head + n <= buf_len {
            flow.write_seg(&maps, c, head, data);
        } else {
            let l1 = buf_len - head;
            flow.write_seg(&maps, c, head, &data[..l1]);
            flow.write_seg(&maps, c, 0, &data[l1..]);
        }
    }
    {
        let mut b = flow.bins.lock().unwrap();
        let fpb = buf_len as f64 / NUM_BINS as f64;
        let mut i = 0usize;
        while i < n {
            let pos = (head + i) % buf_len;
            let bi = ((pos as f64 / fpb) as usize) % NUM_BINS;
            let bin_end = buf_len.min(((bi + 1) as f64 * fpb) as usize);
            let run = (n - i).min((bin_end as i64 - pos as i64).max(1) as usize);
            let s0 = &chans[0][i..i + run];
            let s1 = &chans[chans.len().min(2) - 1][i..i + run];
            if bi as i64 != b.last_bin {
                b.ch0_min[bi] = 0.0;
                b.ch0_max[bi] = 0.0;
                b.ch1_min[bi] = 0.0;
                b.ch1_max[bi] = 0.0;
                b.last_bin = bi as i64;
            }
            b.ch0_min[bi] = py_round(py_min(b.ch0_min[bi], seq_min(s0)), 5);
            b.ch0_max[bi] = py_round(py_max(b.ch0_max[bi], seq_max(s0)), 5);
            b.ch1_min[bi] = py_round(py_min(b.ch1_min[bi], seq_min(s1)), 5);
            b.ch1_max[bi] = py_round(py_max(b.ch1_max[bi], seq_max(s1)), 5);
            i += run;
        }
    }
    let new_head = (head + n) % buf_len;
    flow.write_head.store(new_head, Ordering::Release);
    let seq = flow.write_seq.fetch_add(1, Ordering::AcqRel) + 1;
    let tai = current_tai_ns();
    unsafe {
        std::ptr::copy_nonoverlapping((new_head as u32).to_le_bytes().as_ptr(), maps.hdr_w.add(8), 4);
        std::ptr::copy_nonoverlapping(seq.to_le_bytes().as_ptr(), maps.hdr_w.add(16), 8);
        std::ptr::copy_nonoverlapping(tai.to_le_bytes().as_ptr(), maps.hdr_w.add(24), 8);
    }
}

/// Planar samples whose first is sample `start` of the TAI media clock (samples since the epoch at the flow's rate):
/// the head is put where they belong, so the ring position and the AES67 timestamps are their own time (the LTC
/// generators, whose every sample is a time of day).
pub fn write_planar_at(flow: &MxlFlow, start: u64, chans: &[Vec<f64>]) {
    flow.ensure_open();
    flow.write_head.store((start % flow.buffer_length as u64) as usize, Ordering::Release);
    write_planar(flow, chans);
}

/// A flow's age as the pages show it (whole seconds under 90 s, minutes under 90 min, hours under 48 h, then days),
/// so the answer changes once a minute, not every tick: the flow (/api/stream/flow) sends an answer only when it
/// changed, and a 0.1 s age made /api/mxl and /api/status (430 kB) new ten times a second (2026-12-11 HAR: 436 MB
/// in 63 s).
pub fn shown_age(s: f64) -> f64 {
    let unit = if s < 90.0 { 1.0 } else if s < 5400.0 { 60.0 } else if s < 172800.0 { 3600.0 } else { 86400.0 };
    (s / unit).floor() * unit
}

pub fn py_round(x: f64, n: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{:.*}", n, x).parse().unwrap_or(x)
}

/// Python min(a, b): returns a unless b < a.
#[doc(hidden)]
pub fn py_min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// Python max(a, b): returns a unless b > a.
#[doc(hidden)]
pub fn py_max(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

#[doc(hidden)]
pub fn seq_min(s: &[f64]) -> f64 {
    s.iter().skip(1).fold(s[0], |a, &b| py_min(a, b))
}

#[doc(hidden)]
pub fn seq_max(s: &[f64]) -> f64 {
    s.iter().skip(1).fold(s[0], |a, &b| py_max(a, b))
}

/// Linear amplitude to dBFS (Python lambda in ring_snapshot / get_flow_levels).
#[doc(hidden)]
pub fn to_db(v: f64) -> f64 {
    if v > 1e-6 { py_round(20.0 * v.log10(), 2) } else { -120.0 }
}

#[doc(hidden)]
pub fn f64v(x: f64) -> Value {
    serde_json::Number::from_f64(x).map(Value::Number).unwrap_or(Value::Null)
}

#[doc(hidden)]
pub fn f64_list(v: &[f64]) -> Value {
    Value::Array(v.iter().map(|&x| f64v(x)).collect())
}

/// Python truthiness of a JSON value (for `a or b`).
#[doc(hidden)]
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|x| x != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

pub use wbs_pyshim::json::{py_float_repr, py_json_dumps};

#[doc(hidden)]
pub fn write_json_file(path: &Path, v: &Value) -> std::io::Result<()> {
    fs::write(path, py_json_dumps(v, Some(2)))
}

#[doc(hidden)]
pub fn read_json_file(path: &Path) -> Option<Value> {
    let s = fs::read_to_string(path).ok()?;
    serde_json::from_str(&s).ok()
}

#[doc(hidden)]
pub fn is_dir(p: &Path) -> bool {
    fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false)
}

#[doc(hidden)]
pub fn is_file(p: &Path) -> bool {
    fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
}

#[doc(hidden)]
pub fn join(a: &str, b: &str) -> String {
    Path::new(a).join(b).to_string_lossy().into_owned()
}

/// Unix seconds the flow appeared: folder birth time where the filesystem keeps one (tmpfs does),
/// else flow_def.json's mtime (written once, at create).
#[doc(hidden)]
pub fn flow_started_at(flow_dir: &Path) -> Option<f64> {
    let secs = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs_f64());
    fs::metadata(flow_dir)
        .ok()
        .and_then(|m| m.created().ok())
        .and_then(secs)
        .or_else(|| fs::metadata(flow_dir.join("flow_def.json")).ok().and_then(|m| m.modified().ok()).and_then(secs))
}

#[doc(hidden)]
pub fn list_dir(p: &Path) -> Vec<String> {
    match fs::read_dir(p) {
        Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
        Err(_) => Vec::new(),
    }
}

#[doc(hidden)]
pub fn bytes_to_f32(raw: &[u8]) -> Vec<f32> {
    raw.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

// ---------------------------------------------------------------------------
// Header packing
// ---------------------------------------------------------------------------

/// Packs the 64-byte ring.header (`<IIIIQQIIIIII8s`).
#[allow(clippy::too_many_arguments)]
pub fn pack_header(
    write_head: u32,
    write_seq: u64,
    tai_ns: u64,
    overrun: u32,
    underrun: u32,
    quantum: u32,
    sample_rate: u32,
    channel_count: u32,
    buffer_length: u32,
) -> [u8; HEADER_SIZE] {
    let mut h = [0u8; HEADER_SIZE];
    h[0..4].copy_from_slice(&HEADER_MAGIC.to_le_bytes());
    h[4..8].copy_from_slice(&1u32.to_le_bytes());
    h[8..12].copy_from_slice(&write_head.to_le_bytes());
    // 12..16 reserved1 = 0
    h[16..24].copy_from_slice(&write_seq.to_le_bytes());
    h[24..32].copy_from_slice(&tai_ns.to_le_bytes());
    h[32..36].copy_from_slice(&overrun.to_le_bytes());
    h[36..40].copy_from_slice(&underrun.to_le_bytes());
    h[40..44].copy_from_slice(&quantum.to_le_bytes());
    h[44..48].copy_from_slice(&sample_rate.to_le_bytes());
    h[48..52].copy_from_slice(&channel_count.to_le_bytes());
    h[52..56].copy_from_slice(&buffer_length.to_le_bytes());
    h
}

/// Decoded ring.header fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RingHeader {
    pub magic: u32,
    pub version: u32,
    pub write_head: u32,
    pub write_seq: u64,
    pub tai_timestamp_ns: u64,
    pub overrun_count: u32,
    pub underrun_count: u32,
    pub quantum: u32,
    pub sample_rate: u32,
    pub channel_count: u32,
    pub buffer_length: u32,
}

pub fn unpack_header(h: &[u8]) -> RingHeader {
    let u32at = |o: usize| u32::from_le_bytes([h[o], h[o + 1], h[o + 2], h[o + 3]]);
    let u64at = |o: usize| {
        let mut b = [0u8; 8];
        b.copy_from_slice(&h[o..o + 8]);
        u64::from_le_bytes(b)
    };
    RingHeader {
        magic: u32at(0),
        version: u32at(4),
        write_head: u32at(8),
        write_seq: u64at(16),
        tai_timestamp_ns: u64at(24),
        overrun_count: u32at(32),
        underrun_count: u32at(36),
        quantum: u32at(40),
        sample_rate: u32at(44),
        channel_count: u32at(48),
        buffer_length: u32at(52),
    }
}

/// Parses a UUID string into its 16 big-endian bytes (Python uuid.UUID(s).bytes).
pub fn uuid_bytes(s: &str) -> Option<[u8; 16]> {
    let mut t = s.trim();
    if let Some(r) = t.strip_prefix("urn:") {
        t = r;
    }
    if let Some(r) = t.strip_prefix("uuid:") {
        t = r;
    }
    let hex: String = t.chars().filter(|c| !matches!(c, '-' | '{' | '}')).collect();
    if hex.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// Generates the standard 2064-byte MXL data header for CBC/EBU DMF compatibility.
pub fn create_mxl_data_header(
    flow_uuid: &str,
    channel_count: u32,
    sample_rate: u64,
    quantum: u32,
    buffer_length: u32,
) -> Vec<u8> {
    let mut raw = vec![0u8; 2064];
    let put = |raw: &mut Vec<u8>, off: usize, b: &[u8]| raw[off..off + b.len()].copy_from_slice(b);
    put(&mut raw, 0, &1u32.to_le_bytes());
    put(&mut raw, 4, &2048u32.to_le_bytes());
    put(&mut raw, 8, &uuid_bytes(flow_uuid).unwrap_or([0u8; 16]));
    put(&mut raw, 0x18, &2u64.to_le_bytes()); // continuous format
    put(&mut raw, 0x20, &sample_rate.to_le_bytes()); // grainRate numerator
    put(&mut raw, 0x28, &1u64.to_le_bytes()); // grainRate denominator
    put(&mut raw, 0x30, &quantum.to_le_bytes()); // maxSyncBatchSizeHint
    put(&mut raw, 0x34, &quantum.to_le_bytes()); // maxCommitBatchSizeHint
    put(&mut raw, 0x38, &0xFFFF_FFFF_0000_0000u64.to_le_bytes());
    put(&mut raw, 0x88, &channel_count.to_le_bytes());
    put(&mut raw, 0x8C, &buffer_length.to_le_bytes());
    let now_ns = current_tai_ns();
    put(&mut raw, 0xD0, &now_ns.to_le_bytes());
    put(&mut raw, 0xD8, &now_ns.to_le_bytes());
    // 0x800: write_head = 0 (u64), write_seq = 0 (u32): already zero
    raw
}

// ---------------------------------------------------------------------------
// Ward-Beck Test Signals: host IP, UUIDs, catalog, synthesis
// ---------------------------------------------------------------------------

pub use wbs_net::{wbs_host_ip, wbs_host_ipv4};

/// Ward-Beck Test Signal UUID: "25030" once, then the IPv4 octets each zero-padded
/// to 3 digits, then the zero-padded instance number (32 digits total).
/// e.g. 192.168.1.50 instance 1 -> 25030192-1680-0105-0000-000000000001
pub fn wbs_uuid(instance: u64, ip: &str) -> String {
    let mut octets: Vec<&str> = ip.split('.').collect();
    let ok = octets.len() == 4
        && octets.iter().all(|o| !o.is_empty() && o.chars().all(|c| c.is_ascii_digit()) && o.parse::<u64>().map(|v| v <= 255).unwrap_or(false));
    if !ok {
        octets = vec!["127", "0", "0", "1"];
    }
    let ip_digits: String = octets.iter().map(|o| format!("{:03}", o.parse::<u64>().unwrap_or(0))).collect();
    let tail_len = 32 - WBS_UUID_PREFIX.len() - ip_digits.len();
    let inst = format!("{:0w$}", instance, w = tail_len);
    let inst = &inst[inst.len() - tail_len..];
    let d = format!("{}{}{}", WBS_UUID_PREFIX, ip_digits, inst);
    format!("{}-{}-{}-{}-{}", &d[0..8], &d[8..12], &d[12..16], &d[16..20], &d[20..32])
}

/// Test Signals domain UUID (instance 0).
pub fn wbs_test_signals_domain_id() -> String {
    wbs_uuid(0, wbs_host_ip())
}

/// One copy of a flow: (domain key, domain id, domain label, depth, def domain_id, grouphint).

#[doc(hidden)]
pub struct Maps {
    pub hdr_w: *mut u8,
    pub data_w: *mut u8,
    pub hdr_r: *const u8,
    pub data_r: *const u8,
    pub _hold: Vec<MapHold>,
}

#[allow(dead_code)]
#[doc(hidden)]
pub enum MapHold {
    Mut(MmapMut),
    Ro(Mmap),
}

// The mappings are shared memory accessed through raw pointers; concurrent access
// is the lock-free ring contract (single writer, many readers), exactly as in Python.
unsafe impl Send for Maps {}
unsafe impl Sync for Maps {}

impl Maps {
    #[doc(hidden)]
    pub fn anon(data_size: usize) -> Maps {
        let mut h = MmapMut::map_anon(HEADER_SIZE).expect("anonymous header map");
        let mut d = MmapMut::map_anon(data_size.max(1)).expect("anonymous data map");
        let (hp, dp) = (h.as_mut_ptr(), d.as_mut_ptr());
        Maps { hdr_w: hp, data_w: dp, hdr_r: hp, data_r: dp, _hold: vec![MapHold::Mut(h), MapHold::Mut(d)] }
    }
}

#[doc(hidden)]
pub struct Bins {
    pub ch0_min: Vec<f64>,
    pub ch0_max: Vec<f64>,
    pub ch1_min: Vec<f64>,
    pub ch1_max: Vec<f64>,
    pub last_bin: i64,
}

#[doc(hidden)]
pub struct Meter {
    pub head: usize,
    pub peak: Vec<f64>,
    pub rms: Vec<f64>,
    /// a stereo flow's phase correlation, -1 … +1 (the meters' green needle), ~300 ms ballistics
    pub phase: f64,
}

/// One flow this engine writes (program bus or a declared generator).
pub struct MxlFlow {
    pub flow_id: String,
    pub label: String,
    pub kind: String,
    pub domain_id: String,
    pub sample_rate: u32,
    pub channel_count: usize,
    pub buffer_length: usize,
    pub quantum: usize,
    pub flow_dir: String,
    pub def_path: String,
    pub header_path: String,
    pub data_path: String,
    pub data_size: usize,
    pub write_head: AtomicUsize,
    pub write_seq: AtomicU64,
    pub overrun_count: AtomicU32,
    pub underrun_count: AtomicU32,
    pub maps: RwLock<Maps>,
    pub closed: AtomicBool,
    pub bins: Mutex<Bins>,
    pub meter: Mutex<Meter>,
    pub write_lock: Mutex<()>,
    /// Write head phase-locked to TAI (see `clock_position`). Off in unit tests, which
    /// count frames from 0.
    pub clock_locked: AtomicBool,
}

/// A writer that slips further than this from the clock is snapped back to it.
#[doc(hidden)]
pub const CLOCK_SLIP_MAX_S: f64 = 0.050;

/// Ring position of the sample at TAI time `tai_ns`: MXL media time, (TAI × rate) mod length.
/// With a 10 s ring the head crosses position 0 at every TAI second ending in 0, so the eye's
/// spokes 0-9 land on the downbeat of each second.
pub fn clock_position(tai_ns: u64, sample_rate: u32, buffer_length: usize) -> usize {
    let index = (tai_ns as u128 * sample_rate as u128) / 1_000_000_000u128;
    (index % buffer_length as u128) as usize
}

impl MxlFlow {
    /// Creates the flow folder under `<shm_base>/<domain_id>/<flow_id>` with flow_def.json,
    /// ring.header and ring.data, and maps them (writer RW + reader PROT_READ).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        shm_base: &str,
        domain_id: &str,
        flow_id: &str,
        label: &str,
        sample_rate: u32,
        channel_count: usize,
        buffer_length: usize,
        quantum: usize,
        kind: &str,
    ) -> MxlFlow {
        let flow_dir = join(&join(shm_base, domain_id), flow_id);
        let data_size = channel_count * buffer_length * 4;
        let f = MxlFlow {
            flow_id: flow_id.to_string(),
            label: label.to_string(),
            kind: kind.to_string(),
            domain_id: domain_id.to_string(),
            sample_rate,
            channel_count,
            buffer_length,
            quantum,
            def_path: join(&flow_dir, "flow_def.json"),
            header_path: join(&flow_dir, "ring.header"),
            data_path: join(&flow_dir, "ring.data"),
            flow_dir,
            data_size,
            write_head: AtomicUsize::new(0),
            clock_locked: AtomicBool::new(CLOCK_LOCK.load(Ordering::Relaxed)),
            write_seq: AtomicU64::new(0),
            overrun_count: AtomicU32::new(0),
            underrun_count: AtomicU32::new(0),
            maps: RwLock::new(Maps::anon(HEADER_SIZE)),
            closed: AtomicBool::new(false),
            bins: Mutex::new(Bins {
                ch0_min: vec![0.0; NUM_BINS],
                ch0_max: vec![0.0; NUM_BINS],
                ch1_min: vec![0.0; NUM_BINS],
                ch1_max: vec![0.0; NUM_BINS],
                last_bin: -1,
            }),
            meter: Mutex::new(Meter { head: 0, peak: vec![0.0; channel_count], rms: vec![0.0; channel_count], phase: 0.0 }),
            write_lock: Mutex::new(()),
        };
        let maps = match f.init_files() {
            Ok(m) => m,
            Err(e) => {
                eprintln!("[MXL] {}: shared memory unavailable ({}); using private memory", f.flow_dir, e);
                Maps::anon(data_size)
            }
        };
        *f.maps.write().unwrap() = maps;
        f
    }

    /// Folder of this flow (Python: flow.flow_dir).
    pub fn flow_dir(&self) -> &str {
        &self.flow_dir
    }

    #[doc(hidden)]
    pub fn init_files(&self) -> std::io::Result<Maps> {
        fs::create_dir_all(&self.flow_dir)?;
        // 1. flow_def.json
        let flow_def = json!({
            "domain_id": self.domain_id,
            "flow_id": self.flow_id,
            "label": self.label,
            "media_type": "audio/float32",
            "sample_rate": self.sample_rate,
            "channel_count": self.channel_count,
            "buffer_length": self.buffer_length,
            "quantum": self.quantum,
            "grain_duration_ns": ((self.quantum as f64 / self.sample_rate as f64) * 1_000_000_000.0) as u64,
            "time_epoch": "SMPTE-2059-1-TAI",
            "shm_path": self.flow_dir,
            "created_at_tai_ns": current_tai_ns(),
        });
        write_json_file(Path::new(&self.def_path), &flow_def)?;

        // 2. ring.header (64 bytes)
        let hdr = pack_header(
            self.write_head.load(Ordering::Acquire) as u32,
            self.write_seq.load(Ordering::Acquire),
            current_tai_ns(),
            self.overrun_count.load(Ordering::Relaxed),
            self.underrun_count.load(Ordering::Relaxed),
            self.quantum as u32,
            self.sample_rate,
            self.channel_count as u32,
            self.buffer_length as u32,
        );
        // Written in place, never truncated: a map of this header still alive (the flow made again, a reader) would
        // take SIGBUS on a file shrunk under it, even for an instant.
        {
            use std::io::Seek;
            let mut f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&self.header_path)?;
            f.seek(std::io::SeekFrom::Start(0))?;
            f.write_all(&hdr)?;
        }

        // 3. ring.data (channel_count * buffer_length * 4 bytes), non-sparse
        let size_ok = fs::metadata(&self.data_path).map(|m| m.len() == self.data_size as u64).unwrap_or(false);
        if !size_ok {
            // A new file of the new size renamed over the old: maps of the old one keep their own (unlinked) file,
            // where shrinking it in place would SIGBUS them.
            let tmp = format!("{}.new", self.data_path);
            let mut f = File::create(&tmp)?;
            f.set_len(self.data_size as u64)?;
            // Linux reserves the blocks up front; elsewhere writing the last byte commits the size.
            #[cfg(target_os = "linux")]
            let r = unsafe { libc::posix_fallocate(f.as_raw_fd(), 0, self.data_size as libc::off_t) };
            #[cfg(not(target_os = "linux"))]
            let r = 1;
            if r != 0 && self.data_size > 0 {
                use std::io::Seek;
                f.seek(std::io::SeekFrom::Start(self.data_size as u64 - 1))?;
                f.write_all(&[0u8])?;
            }
            drop(f);
            fs::rename(&tmp, &self.data_path)?;
        }

        // Writer maps
        let fh = OpenOptions::new().read(true).write(true).open(&self.header_path)?;
        let mut hw = unsafe { memmap2::MmapOptions::new().len(HEADER_SIZE).map_mut(&fh)? };
        let fd = OpenOptions::new().read(true).write(true).open(&self.data_path)?;
        let mut dw = unsafe { memmap2::MmapOptions::new().len(self.data_size).map_mut(&fd)? };
        // Reader maps (PROT_READ for reader isolation)
        let frh = File::open(&self.header_path)?;
        let hr = unsafe { memmap2::MmapOptions::new().len(HEADER_SIZE).map(&frh)? };
        let frd = File::open(&self.data_path)?;
        let dr = unsafe { memmap2::MmapOptions::new().len(self.data_size).map(&frd)? };
        Ok(Maps {
            hdr_w: hw.as_mut_ptr(),
            data_w: dw.as_mut_ptr(),
            hdr_r: hr.as_ptr(),
            data_r: dr.as_ptr(),
            _hold: vec![MapHold::Mut(hw), MapHold::Mut(dw), MapHold::Ro(hr), MapHold::Ro(dr)],
        })
    }

    /// Asleep (wbs_common::demand): give the ring's pages back to the system's shared memory (they stay in /dev/shm,
    /// out of this process's resident set; the next touch maps them again, contents kept). Shared file maps only.
    pub fn release_pages(&self) {
        #[cfg(target_os = "linux")]
        {
            let maps = self.maps.read().unwrap();
            if maps._hold.len() != 4 {
                return;
            }
            for p in [maps.data_w as *const u8, maps.data_r] {
                unsafe {
                    libc::madvise(p as *mut libc::c_void, self.data_size, libc::MADV_DONTNEED);
                }
            }
        }
    }

    /// Whether a write goes ahead (wbs_common::demand::may_write): asleep, the writer parks and writes nothing. The
    /// house timecode (wbs-ltc-*) is always written (TC100 UTC always on).
    pub fn may_write(&self) -> bool {
        self.flow_id.starts_with("wbs-ltc") || util::demand::may_write()
    }

    /// Re-creates the files and maps if the flow was closed (Python: ensure_open).
    pub fn ensure_open(&self) {
        if self.closed.swap(false, Ordering::AcqRel) {
            if let Ok(m) = self.init_files() {
                *self.maps.write().unwrap() = m;
            }
        }
    }

    /// Marks the maps closed; the next access re-initialises them (Python: close()).
    /// The mappings themselves stay alive so concurrent readers never fault.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    /// Phase-lock the write head to TAI (on by default outside tests).
    pub fn set_clock_locked(&self, on: bool) {
        self.clock_locked.store(on, Ordering::Relaxed);
    }

    pub fn write_head(&self) -> usize {
        self.write_head.load(Ordering::Acquire)
    }

    pub fn write_seq(&self) -> u64 {
        self.write_seq.load(Ordering::Acquire)
    }

    /// Reads `count` frames of channel `ch` from frame `start` (wrapping) through the PROT_READ map.
    #[doc(hidden)]
    pub fn read_channel(&self, maps: &Maps, ch: usize, start: usize, count: usize) -> Vec<f32> {
        let l = self.buffer_length;
        let base = ch * l * 4;
        let mut out = Vec::with_capacity(count);
        let mut pos = start % l.max(1);
        let mut left = count;
        while left > 0 {
            let take = left.min(l - pos);
            let mut raw = vec![0u8; take * 4];
            unsafe {
                std::ptr::copy_nonoverlapping(maps.data_r.add(base + pos * 4), raw.as_mut_ptr(), take * 4);
            }
            out.extend(bytes_to_f32(&raw));
            left -= take;
            pos = 0;
        }
        out
    }

    #[doc(hidden)]
    pub fn read_raw(&self, maps: &Maps, ch: usize, start: usize, count: usize, out: &mut Vec<u8>) {
        let l = self.buffer_length;
        let base = ch * l * 4;
        let mut pos = start % l.max(1);
        let mut left = count;
        while left > 0 {
            let take = left.min(l - pos);
            let at = out.len();
            out.resize(at + take * 4, 0);
            unsafe {
                std::ptr::copy_nonoverlapping(maps.data_r.add(base + pos * 4), out.as_mut_ptr().add(at), take * 4);
            }
            left -= take;
            pos = 0;
        }
    }

    /// Planar frames [start, start+count) of the ring (wrapping), one Vec per channel,
    /// read through the read-only mapping (Python: flow._reader_mm slices).
    pub fn read_planar(&self, start: usize, count: usize) -> Vec<Vec<f32>> {
        self.ensure_open();
        let count = count.min(self.buffer_length);
        let maps = self.maps.read().unwrap();
        (0..self.channel_count).map(|c| self.read_channel(&maps, c, start, count)).collect()
    }

    #[doc(hidden)]
    pub fn write_seg(&self, maps: &Maps, ch: usize, pos: usize, vals: &[f64]) {
        let mut raw = Vec::with_capacity(vals.len() * 4);
        for &v in vals {
            raw.extend_from_slice(&(v as f32).to_le_bytes());
        }
        let off = ch * self.buffer_length * 4 + pos * 4;
        unsafe {
            std::ptr::copy_nonoverlapping(raw.as_ptr(), maps.data_w.add(off), raw.len());
        }
    }

    /// Writes de-interleaved samples (converted to Float32) into the circular ring,
    /// updates the 720 min/max bins, advances the write head and stamps the header.
    pub fn write_frames(&self, ch0: &[f64], ch1: &[f64]) {
        if !self.may_write() {
            return;
        }
        self.ensure_open();
        let n = ch0.len().min(ch1.len());
        if n == 0 {
            return;
        }
        let _w = self.write_lock.lock().unwrap();
        let maps = self.maps.read().unwrap();
        let mut head = self.write_head.load(Ordering::Acquire);
        let buf_len = self.buffer_length;
        if self.clock_locked.load(Ordering::Relaxed) {
            // These n frames end now: they belong just behind the clock's ring position.
            let now = clock_position(current_tai_ns(), self.sample_rate, buf_len);
            let want = (now + buf_len - n % buf_len) % buf_len;
            let slip = (head as i64 - want as i64).rem_euclid(buf_len as i64);
            let slip = slip.min(buf_len as i64 - slip) as f64 / self.sample_rate as f64;
            if slip > CLOCK_SLIP_MAX_S {
                head = want;
            }
        }
        let chans = [&ch0[..n], &ch1[..n]];
        for (c, data) in chans.iter().enumerate().take(self.channel_count) {
            if head + n <= buf_len {
                self.write_seg(&maps, c, head, data);
            } else {
                let l1 = buf_len - head;
                self.write_seg(&maps, c, head, &data[..l1]);
                self.write_seg(&maps, c, 0, &data[l1..]);
            }
        }

        // A bin is reset the first time the write head enters it, so each bin always
        // holds the newest ~13.9 ms of ring data at that buffer position.
        {
            let mut b = self.bins.lock().unwrap();
            let fpb = buf_len as f64 / NUM_BINS as f64;
            let mut i = 0usize;
            while i < n {
                let pos = (head + i) % buf_len;
                let bi = ((pos as f64 / fpb) as usize) % NUM_BINS;
                let bin_end = buf_len.min(((bi + 1) as f64 * fpb) as usize);
                let run = (n - i).min((bin_end as i64 - pos as i64).max(1) as usize);
                let s0 = &ch0[i..i + run];
                let s1 = &ch1[i..i + run];
                if bi as i64 != b.last_bin {
                    b.ch0_min[bi] = 0.0;
                    b.ch0_max[bi] = 0.0;
                    b.ch1_min[bi] = 0.0;
                    b.ch1_max[bi] = 0.0;
                    b.last_bin = bi as i64;
                }
                b.ch0_min[bi] = py_round(py_min(b.ch0_min[bi], seq_min(s0)), 5);
                b.ch0_max[bi] = py_round(py_max(b.ch0_max[bi], seq_max(s0)), 5);
                b.ch1_min[bi] = py_round(py_min(b.ch1_min[bi], seq_min(s1)), 5);
                b.ch1_max[bi] = py_round(py_max(b.ch1_max[bi], seq_max(s1)), 5);
                i += run;
            }
        }

        let new_head = (head + n) % buf_len;
        self.write_head.store(new_head, Ordering::Release);
        let seq = self.write_seq.fetch_add(1, Ordering::AcqRel) + 1;
        let tai = current_tai_ns();
        unsafe {
            std::ptr::copy_nonoverlapping((new_head as u32).to_le_bytes().as_ptr(), maps.hdr_w.add(8), 4);
            std::ptr::copy_nonoverlapping(seq.to_le_bytes().as_ptr(), maps.hdr_w.add(16), 8);
            std::ptr::copy_nonoverlapping(tai.to_le_bytes().as_ptr(), maps.hdr_w.add(24), 8);
        }
    }

    /// Silences the ring: zeroes the shared-memory data, waveform bins and meters.
    pub fn clear(&self) {
        self.ensure_open();
        let _w = self.write_lock.lock().unwrap();
        {
            let maps = self.maps.read().unwrap();
            unsafe { std::ptr::write_bytes(maps.data_w, 0, self.data_size) };
        }
        let mut guard = self.bins.lock().unwrap();
        let b = &mut *guard;
        for v in [&mut b.ch0_min, &mut b.ch0_max, &mut b.ch1_min, &mut b.ch1_max] {
            v.iter_mut().for_each(|x| *x = 0.0);
        }
        b.last_bin = -1;
        let mut m = self.meter.lock().unwrap();
        m.head = self.write_head();
        m.peak = vec![0.0; self.channel_count];
        m.rms = vec![0.0; self.channel_count];
    }

    /// Reads current ring state from the PROT_READ header map.
    pub fn header(&self) -> RingHeader {
        self.ensure_open();
        let maps = self.maps.read().unwrap();
        let mut h = [0u8; HEADER_SIZE];
        unsafe { std::ptr::copy_nonoverlapping(maps.hdr_r, h.as_mut_ptr(), HEADER_SIZE) };
        unpack_header(&h)
    }

    /// Python read_header() dict.
    pub fn read_header(&self) -> Value {
        let h = self.header();
        json!({
            "magic": format!("{:#x}", h.magic),
            "version": h.version,
            "write_head": h.write_head,
            "write_seq": h.write_seq,
            "tai_timestamp_ns": h.tai_timestamp_ns,
            "overrun_count": h.overrun_count,
            "underrun_count": h.underrun_count,
            "quantum": h.quantum,
            "sample_rate": h.sample_rate,
            "channel_count": h.channel_count,
            "buffer_length": h.buffer_length,
        })
    }

    /// 720-bin radial waveform of the 10-second ring, phase-aligned to NTP and TAI.
    pub fn get_waveform_bins(&self) -> Value {
        let tai_now = current_tai_ns();
        let ntp_sec = util::now_f64();
        let hdr = self.header();
        let b = self.bins.lock().unwrap();
        json!({
            "flow_id": self.flow_id,
            "sample_rate": self.sample_rate,
            "channel_count": self.channel_count,
            "buffer_length": self.buffer_length,
            "duration_sec": f64v(self.buffer_length as f64 / self.sample_rate as f64),
            "write_head": hdr.write_head,
            "write_seq": hdr.write_seq,
            "tai_timestamp_ns": tai_now,
            "ntp_sec": f64v(ntp_sec),
            "second_of_10": f64v(py_round(ntp_sec % 10.0, 4)),
            "head_sec": f64v(py_round(hdr.write_head as f64 / self.sample_rate as f64, 4)),
            "bins": NUM_BINS,
            "ch0_min": f64_list(&b.ch0_min),
            "ch0_max": f64_list(&b.ch0_max),
            "ch1_min": f64_list(&b.ch1_min),
            "ch1_max": f64_list(&b.ch1_max),
        })
    }

    /// Advances the meter reader cursor toward the write head, reading the ring
    /// through the PROT_READ mapping and integrating per-channel peak / RMS.
    pub fn meter_read(&self, max_frames: usize) {
        self.ensure_open();
        let w = self.write_head();
        let buf_len = self.buffer_length;
        let mut m = self.meter.lock().unwrap();
        let mut avail = (w + buf_len - m.head % buf_len) % buf_len;
        if avail == 0 {
            return;
        }
        if avail > max_frames {
            m.head = (w + buf_len - max_frames % buf_len) % buf_len;
            avail = max_frames;
        }
        let start = m.head;
        let maps = self.maps.read().unwrap();
        let mut pair: Vec<Vec<f32>> = Vec::new();
        for ch in 0..self.channel_count {
            let vals = self.read_channel(&maps, ch, start, avail);
            if self.channel_count == 2 {
                pair.push(vals.clone());
            }
            let mut pk = f64::NEG_INFINITY;
            let mut sq = 0.0f64;
            for &v in &vals {
                let v = v as f64;
                pk = py_max(pk, v.abs());
                sq += v * v;
            }
            let rms = (sq / avail as f64).sqrt();
            // Peak: instant attack, ~1.5 s fall-back; RMS: ~300 ms ballistics
            m.peak[ch] = py_max(pk, m.peak[ch] * 0.92);
            m.rms[ch] += (rms - m.rms[ch]) * 0.35;
        }
        if let [l, r] = &pair[..] {
            // Pearson correlation of L and R over the block: +1 mono, 0 unrelated, -1 out of phase
            let (mut lr, mut ll, mut rr) = (0.0f64, 0.0f64, 0.0f64);
            for (&a, &b) in l.iter().zip(r.iter()) {
                let (a, b) = (a as f64, b as f64);
                lr += a * b;
                ll += a * a;
                rr += b * b;
            }
            let c = if ll > 1e-9 && rr > 1e-9 { (lr / (ll * rr).sqrt()).clamp(-1.0, 1.0) } else { 0.0 };
            m.phase += (c - m.phase) * 0.35;
        }
        m.head = (start + avail) % buf_len;
    }

    /// Current meter (peak, rms) linear values per channel.
    pub fn meter_levels(&self) -> (Vec<f64>, Vec<f64>) {
        let m = self.meter.lock().unwrap();
        (m.peak.clone(), m.rms.clone())
    }

    /// Real ring state for the radial view: heads, meters and min/max bins per channel.
    pub fn ring_snapshot(&self, bins: usize) -> Value {
        let step = (NUM_BINS / bins.max(1)).max(1);
        let down = |mins: &[f64], maxs: &[f64]| {
            let mut lo = Vec::new();
            let mut hi = Vec::new();
            let mut i = 0;
            while i < NUM_BINS {
                let e = (i + step).min(NUM_BINS);
                lo.push(seq_min(&mins[i..e]));
                hi.push(seq_max(&maxs[i..e]));
                i += step;
            }
            (lo, hi)
        };
        let b = self.bins.lock().unwrap();
        let (peak, rms, meter_head, phase) = {
            let m = self.meter.lock().unwrap();
            (m.peak.clone(), m.rms.clone(), m.head, m.phase)
        };
        let pairs = [(&b.ch0_min, &b.ch0_max), (&b.ch1_min, &b.ch1_max)];
        let mut ch = Vec::new();
        for (c, (mins, maxs)) in pairs.iter().enumerate().take(self.channel_count) {
            let (lo, hi) = down(mins, maxs);
            ch.push(json!({
                "min": f64_list(&lo),
                "max": f64_list(&hi),
                "peak_db": f64v(to_db(peak[c])),
                "rms_db": f64v(to_db(rms[c])),
            }));
        }
        ch.extend(self.extra_channel_snapshots(step, &peak, &rms));
        json!({
            "flow_id": self.flow_id,
            "label": self.label,
            "kind": self.kind,
            "sample_rate": self.sample_rate,
            "channel_count": self.channel_count,
            "buffer_length": self.buffer_length,
            "write_head": self.write_head(),
            "meter_head": meter_head,
            "phase": if self.channel_count == 2 { f64v(py_round(phase, 3)) } else { Value::Null },
            "write_seq": self.write_seq(),
            "channels": ch,
        })
    }

    /// mxlFlowReaderGetSamples(): an mxlWrappedMultiBufferSlice, split in two at the seam.
    pub fn get_samples(&self, tail_index: i64, count: usize) -> Value {
        let hdr = self.header();
        let w_head = hdr.write_head as usize;
        let buf_len = self.buffer_length;
        let tail = tail_index.rem_euclid(buf_len as i64) as usize;
        let count = count.min(buf_len);
        let lead_frames = (w_head + buf_len - tail) % buf_len;
        let is_wrapped = tail + count > buf_len;
        let (s1_len, s2_len) = if is_wrapped { (buf_len - tail, count - (buf_len - tail)) } else { (count, 0) };
        let (ch0, ch1) = {
            let maps = self.maps.read().unwrap();
            (self.read_channel(&maps, 0, tail, count), self.read_channel(&maps, 1, tail, count))
        };
        let to_list = |v: &[f32]| Value::Array(v.iter().map(|&x| f64v(x as f64)).collect());
        json!({
            "flow_id": self.flow_id,
            "sample_rate": self.sample_rate,
            "channel_count": self.channel_count,
            "buffer_length": self.buffer_length,
            "quantum": self.quantum,
            "write_head": w_head,
            "tail_index": tail,
            "requested_count": count,
            "lead_frames": lead_frames,
            "lead_ms": f64v(py_round((lead_frames as f64 / self.sample_rate as f64) * 1000.0, 2)),
            "is_wrapped": is_wrapped,
            "slice1": {"start": tail, "length": s1_len},
            "slice2": if is_wrapped { json!({"start": 0, "length": s2_len}) } else { Value::Null },
            "samples_ch0": to_list(&ch0),
            "samples_ch1": to_list(&ch1),
            "tai_timestamp_ns": hdr.tai_timestamp_ns,
        })
    }
}

// ---------------------------------------------------------------------------
// MxlEngine
// ---------------------------------------------------------------------------

/// A flow another writer owns (CBC MXL continuous layout): `data` header + planar `channels` ring.
#[derive(Clone, Debug)]
pub struct ExtFlow {
    pub flow_id: String,
    pub label: String,
    pub domain_id: String,
    pub channel_count: usize,
    pub sample_rate: u32,
    pub quantum: usize,
    pub buffer_length: usize,
    pub dir: std::path::PathBuf,
}

impl ExtFlow {
    /// The writer's absolute head index (u64 at 0xC8 of `data`); None once the flow is gone.
    pub fn write_index(&self) -> Option<u64> {
        use std::io::{Seek, SeekFrom};
        let mut f = File::open(self.dir.join("data")).ok()?;
        f.seek(SeekFrom::Start(0xC8)).ok()?;
        let mut b = [0u8; 8];
        f.read_exact(&mut b).ok()?;
        Some(u64::from_le_bytes(b))
    }

    /// Ring position of the writer's head: the absolute head index modulo the ring.
    pub fn write_head(&self) -> Option<usize> {
        Some((self.write_index()? % self.buffer_length as u64) as usize)
    }

    /// `count` frames per channel from ring position `start` (wrapping), planar.
    pub fn read_planar(&self, start: usize, count: usize) -> Vec<Vec<f32>> {
        use std::io::{Seek, SeekFrom};
        let l = self.buffer_length;
        let Ok(mut f) = File::open(self.dir.join("channels")) else { return Vec::new() };
        (0..self.channel_count)
            .map(|ch| {
                let mut out = Vec::with_capacity(count);
                let (mut pos, mut left) = (start % l, count.min(l));
                while left > 0 {
                    let take = left.min(l - pos);
                    let mut raw = vec![0u8; take * 4];
                    let ok = f.seek(SeekFrom::Start(((ch * l + pos) * 4) as u64)).is_ok() && f.read_exact(&mut raw).is_ok();
                    if !ok {
                        raw.iter_mut().for_each(|b| *b = 0);
                    }
                    out.extend(bytes_to_f32(&raw));
                    left -= take;
                    pos = 0;
                }
                out
            })
            .collect()
    }
}


// ---------------------------------------------------------------------------
// New flows lock their head to the TAI clock; a writer's unit tests build this library with the feature
// `unlocked-clock` (a dev-dependency) so their samples land where they put them.
static CLOCK_LOCK: AtomicBool = AtomicBool::new(!cfg!(any(test, feature = "unlocked-clock")));

// ---------------------------------------------------------------------------
// The home domain: where this Tap's flows live, and how a plugin finds a flow by id. The MXL application provides
// the finder (`provide_home`) when it plugs in; without it a plugin still gets the default home (the shm base and
// the engine's domain) and the flows registered here, so no plugin ever depends on the MXL application.
// ---------------------------------------------------------------------------

/// What the MXL application answers for the home domain.
pub trait Locate: Send + Sync {
    fn shm_base_dir(&self) -> String;
    fn domain_id(&self) -> String;
    /// One of the engine's own flows (or a registered one).
    fn flow(&self, flow_id: &str) -> Option<Arc<MxlFlow>>;
    /// A flow another writer owns (another domain, another process).
    fn external_flow(&self, flow_id: &str) -> Option<ExtFlow>;
    /// Every domain and flow under the shm base (/api/mxl's scan).
    fn scan_all_domains(&self) -> Value;
    /// The ids of the engine's own flows.
    fn flow_ids(&self) -> Vec<String>;
}

static LOCATE: OnceLock<Box<dyn Locate>> = OnceLock::new();

/// The MXL application gives the finder (once, as it plugs in).
pub fn provide_home(l: Box<dyn Locate>) {
    let _ = LOCATE.set(l);
}

/// The home domain, as every plugin asks for it: `wbs_mxl::engine().domain_id()`, `.flow(id)` …
pub struct Home;

/// The home domain (a shell-library handle: the MXL application answers behind it when it is in the build).
pub fn engine() -> &'static Home {
    &Home
}

impl Home {
    pub fn shm_base_dir(&self) -> String {
        LOCATE.get().map(|l| l.shm_base_dir()).unwrap_or_else(util::shm_base)
    }
    pub fn domain_id(&self) -> String {
        LOCATE.get().map(|l| l.domain_id()).unwrap_or_else(|| ENGINE_DOMAIN_ID.to_string())
    }
    pub fn flow(&self, flow_id: &str) -> Option<Arc<MxlFlow>> {
        match LOCATE.get() {
            Some(l) => l.flow(flow_id),
            None => registered_flows().into_iter().find(|f| f.flow_id == flow_id),
        }
    }
    pub fn external_flow(&self, flow_id: &str) -> Option<ExtFlow> {
        LOCATE.get().and_then(|l| l.external_flow(flow_id))
    }
    pub fn flow_ids(&self) -> Vec<String> {
        match LOCATE.get() {
            Some(l) => l.flow_ids(),
            None => registered_flows().iter().map(|f| f.flow_id.clone()).collect(),
        }
    }
    pub fn scan_all_domains(&self) -> Value {
        LOCATE.get().map(|l| l.scan_all_domains()).unwrap_or(Value::Null)
    }
}
