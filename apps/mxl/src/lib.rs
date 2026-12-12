// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Port of mxl_engine.py: MXL (EBU DMF) domains and flows in POSIX shared memory.
//! CONTRACT: the pub items below are used by other modules; keep their signatures.
//! The on-disk layout under util::shm_base() must stay byte-identical to the Python
//! (domain_def.json, flow_def.json, 64-byte "MXL1" data header, planar Float32 channels).
//!
//! - Domain & Flow hierarchy in POSIX shared memory (<shm_base>/<domain>/<flow>/)
//! - De-interleaved circular ring buffers for continuous Float32 audio (audio/float32)
//! - SMPTE 2059-1 (TAI) nanosecond timestamp indexing
//! - Lock-free ring buffer writes, read-only (PROT_READ) mappings for consumers
//! - Wrap-around slice mechanics (wrappedMultiBufferSlice)
//! - Live PipeWire/ALSA edge ingestion (parec) into MXL shared memory

// Plugged into the host: routes, services and start-up (plugin.rs).
pub mod plugin;
pub use plugin::plug;
// The 8-channel ID and diagonal generator flows.
mod multichannel;
// The Bit Spitter's own flows, 1 / 2 / 4 / 8 / 16 channels (GET / POST /api/bitspitter/<n>).
pub mod arpeggio;
pub mod spitters;
pub mod batch;
/// The POD-33's four REFs, each its own flow.
pub mod reftones;


// the ring library (utils/mxl, a shell library): MxlFlow, the ring format, the flow registry, the writers
pub use wbs_mxl::*;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use wbs_common::{self as util, PcmChunk};


/// One copy of a flow: (domain key, domain id, domain label, depth, def domain_id, grouphint).
type FlowCopy = (String, String, String, u64, String, String);

/// A flow published in several domains (the Tap cross-publishes its Test Signals into domain_1,
/// CBC containers nest domains) is marked once as home. Each copy gets `home`; the home copy gets
/// `also_in` (the other domain labels), the others `home_domain`. The home domain is, in order:
/// 1. the domain whose UUID shares the flow UUID's namespace (first four groups: 25030044-0440-4415-8000-…
///    flows belong to the 25030044-0440-4415-8000-000000000000 Ward-Beck Test Signals domain);
/// 2. the one domain whose id / label a copy's own flow_def domain_id / grouphint names;
/// 3. the least nested copy (ties: domain label order).
fn mark_home_domains(domains: &mut Map<String, Value>) {
    let s = |v: Option<&Value>| v.and_then(|x| x.as_str()).unwrap_or("").to_string();
    // flow_id -> [(domain key, domain id, domain label, depth, def domain_id, grouphint)]
    let mut copies: std::collections::HashMap<String, Vec<FlowCopy>> = std::collections::HashMap::new();
    for (key, dom) in domains.iter() {
        for f in dom.get("flows").and_then(|v| v.as_array()).into_iter().flatten() {
            let fid = match f.get("flow_id") {
                Some(Value::String(x)) => x.clone(),
                Some(other) => py_json_dumps(other, None),
                None => continue,
            };
            copies.entry(fid).or_default().push((
                key.clone(),
                s(dom.get("id")),
                s(dom.get("label")),
                f.get("_depth").and_then(|v| v.as_u64()).unwrap_or(0),
                s(f.get("_def_domain_id")),
                s(f.get("grouphint")),
            ));
        }
    }
    let ns = |u: &str| (u.len() == 36 && u.as_bytes().get(23) == Some(&b'-')).then(|| u[..24].to_lowercase());
    let mut home: std::collections::HashMap<String, (String, Vec<String>)> = std::collections::HashMap::new();
    for (fid, c) in &copies {
        let pick = ns(fid)
            .and_then(|n| c.iter().find(|d| ns(&d.1).as_deref() == Some(n.as_str()) && d.1 != *fid))
            .or_else(|| {
                let named: Vec<_> = c
                    .iter()
                    .filter(|d| c.iter().any(|o| (!o.4.is_empty() && o.4 == d.1) || (!o.5.is_empty() && o.5 == d.2)))
                    .collect();
                (named.len() == 1).then(|| named[0])
            })
            .or_else(|| c.iter().min_by(|a, b| a.3.cmp(&b.3).then_with(|| a.0.cmp(&b.0))))
            .map(|d| d.0.clone())
            .unwrap_or_default();
        let others = c.iter().filter(|d| d.0 != pick).map(|d| d.2.clone()).collect();
        home.insert(fid.clone(), (pick, others));
    }
    for (key, dom) in domains.iter_mut() {
        let Some(Value::Array(flows)) = dom.get_mut("flows") else { continue };
        for f in flows.iter_mut() {
            let Some(o) = f.as_object_mut() else { continue };
            o.remove("_def_domain_id");
            o.remove("_depth");
            let fid = match o.get("flow_id") {
                Some(Value::String(x)) => x.clone(),
                Some(other) => py_json_dumps(other, None),
                None => continue,
            };
            let Some((h, others)) = home.get(&fid) else { continue };
            o.insert("home".into(), json!(h == key));
            if h == key {
                if !others.is_empty() {
                    o.insert("also_in".into(), json!(others));
                }
            } else {
                o.insert("home_domain".into(), json!(h));
            }
        }
    }
}

/// True while some writer (this TAP included: flock is per open file) holds the lock on a
/// flow's `data` file, which is how libmxl / mxl-info tell an Active flow.
fn writer_holds_lock(data: &Path) -> bool {
    let Ok(f) = OpenOptions::new().read(true).open(data) else { return false };
    if wbs_sys::try_lock_exclusive(&f) {
        wbs_sys::unlock(&f);
        false
    } else {
        true
    }
}

/// One entry of WBS_TEST_SIGNALS_CATALOG.
#[derive(Debug, Clone)]
pub struct TestSignalFlow {
    pub uuid: String,
    pub flow_id: &'static str,
    pub label: &'static str,
    pub grouphint: &'static str,
    pub desc: &'static str,
    pub signal_type: &'static str,
}

const CATALOG_SRC: [(&str, &str, &str, &str, &str); 9] = [
    ("wbs-abb1-bit-spitter", "ABB-1-Bit-Spitter", "Ward-Beck:Bit-Spitter",
     "Ward-Beck ABB-1 Audio Bit Buddy & ABP-1 Bit Spitter (Walking 1s / PRBS-15 / Polarity)", "bitbuddy"),
    ("wbs-pod33-1k-cal", "POD-33-1kHz-Reference", "Ward-Beck:POD-33",
     "Ward-Beck POD-33 Calibrated 1 kHz Reference Tone (0 VU / -18 dBFS EBU / -20 dBFS SMPTE)", "sine_1000"),
    ("wbs-pod33-400-tone", "POD-33-400Hz-Alignment", "Ward-Beck:POD-33",
     "Ward-Beck POD-33 400 Hz Console Alignment Tone", "sine_400"),
    ("wbs-pod33-100-tone", "POD-33-100Hz-LowEnd", "Ward-Beck:POD-33",
     "Ward-Beck POD-33 100 Hz Low Frequency Reference Tone", "sine_100"),
    ("wbs-pod33-dars-silence", "POD-33-DARS-Silence", "Ward-Beck:POD-33",
     "Ward-Beck POD-33 DARS Digital Audio Reference Word Clock Silence", "silence"),
    ("wbs-pink-noise", "WBS-Pink-Noise", "Ward-Beck:Acoustic",
     "Ward-Beck Equal-Energy Per Octave Pink Noise Calibration Reference", "pink_noise"),
    ("wbs-frequency-sweep", "WBS-Frequency-Sweep", "Ward-Beck:Acoustic",
     "Ward-Beck 20 Hz to 20 kHz Logarithmic Precision Frequency Sweep", "sweep"),
    ("wbs-master-program", "WBS-Master-Audio", "Ward-Beck:Master",
     "Ward-Beck Systems Console Master Audio Program Flow", "master"),
    ("wbs-signal-tap", "WBS-Signal-Tap", "Ward-Beck:Demarc",
     "Ward-Beck Demarcation Signal Tap Point (Physical HW Tap)", "demarc"),
];

/// The catalog with UUIDs for the given host IP.
pub fn test_signals_catalog_for(ip: &str) -> Vec<TestSignalFlow> {
    CATALOG_SRC
        .iter()
        .enumerate()
        .map(|(i, &(flow_id, label, grouphint, desc, signal_type))| TestSignalFlow {
            uuid: wbs_uuid(i as u64 + 1, ip),
            flow_id,
            label,
            grouphint,
            desc,
            signal_type,
        })
        .collect()
}

/// WBS_TEST_SIGNALS_CATALOG (UUIDs from the host IP resolved at startup).
pub fn test_signals_catalog() -> &'static [TestSignalFlow] {
    static CAT: OnceLock<Vec<TestSignalFlow>> = OnceLock::new();
    CAT.get_or_init(|| test_signals_catalog_for(wbs_host_ip()))
}

/// Test Signals grains (sine, pink noise, sweep, PRBS-15, silence) come from the
/// Ward-Beck Generators crate (Generators/ submodule).
pub use wbs_generators::synthesize_test_signal_buffer;

// ---------------------------------------------------------------------------
// MxlFlow
// ---------------------------------------------------------------------------

/// Raw pointers into the four mappings (writer header/data, PROT_READ header/data).
/// The owning mappings live in `_hold`; pointers stay valid while this struct lives.
struct ExtEntry {
    at: f64,
    label: Value,
    sr: u64,
    nch: usize,
    chans: Arc<Vec<Vec<f32>>>,
}

struct Inner {
    base: String,
    domain_id: String,
    flows: Vec<Arc<MxlFlow>>, // master, tone, bit spitter
    tone_enabled: AtomicBool,
    bit_enabled: AtomicBool,
    tone_thread: Mutex<Option<JoinHandle<()>>>,
    bit_thread: Mutex<Option<JoinHandle<()>>>,
    bridge_thread: Mutex<Option<JoinHandle<()>>>,
    meter_thread: Mutex<Option<JoinHandle<()>>>,
    bridge_child: Mutex<Option<Child>>,
    shutdown: AtomicBool,
    active_source: Mutex<String>,
    lock_fds: Mutex<Vec<File>>,
    ext_cache: Mutex<HashMap<String, ExtEntry>>,
    ext_flows: Mutex<HashMap<String, (f64, ExtFlow)>>,
    multi: multichannel::Generators,
}

pub struct MxlEngine {
    inner: Arc<Inner>,
}

/// The process-wide engine (Python: MXL_ENGINE = MxlEngine()).
pub fn engine() -> &'static MxlEngine {
    static ENGINE: OnceLock<MxlEngine> = OnceLock::new();
    ENGINE.get_or_init(|| MxlEngine::with_base(ENGINE_DOMAIN_ID, &util::shm_base()))
}

fn alive(slot: &Mutex<Option<JoinHandle<()>>>) -> bool {
    slot.lock().unwrap().as_ref().map(|h| !h.is_finished()).unwrap_or(false)
}

fn terminate(child: &Child) {
    wbs_sys::kill(child.id(), wbs_sys::SIGTERM);
}

/// SIGTERM, then reap (SIGKILL after 1 s) so no zombie parec is left behind.
fn terminate_and_reap(mut child: Child) {
    terminate(&child);
    let t0 = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return,
            Ok(None) if t0.elapsed() > Duration::from_secs(1) => {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// Pace a generator: block `k` is due `k * interval` after `start`. Asleep (wbs_common::demand), it waits for a want
/// and starts its clock again there, rather than racing to catch up.
fn sleep_until(start: &mut Instant, k: &mut u64, interval: f64) {
    if util::demand::wait_awake() {
        *start = Instant::now();
        *k = 0;
        return;
    }
    let (start, k) = (*start, *k);
    let target = start + Duration::from_secs_f64(interval * k as f64);
    let now = Instant::now();
    if target > now {
        std::thread::sleep(target - now);
    }
}

fn release_locks(fds: &mut Vec<File>) {
    for f in fds.drain(..) {
        wbs_sys::unlock(&f);
    }
}

impl Inner {
    fn running(&self) -> bool {
        !self.shutdown.load(Ordering::Acquire) && !util::is_shutting_down()
    }

    fn master(&self) -> &Arc<MxlFlow> {
        &self.flows[0]
    }

    fn tone(&self) -> &Arc<MxlFlow> {
        &self.flows[1]
    }

    /// POD-33 400 / 100 Hz (the router's MXL67-3), written with the 1 kHz tone.
    fn low_tone(&self) -> &Arc<MxlFlow> {
        &self.flows[2]
    }

    fn bit_spitter(&self) -> &Arc<MxlFlow> {
        &self.flows[3]
    }

    /// The edge bridge: the selected source into the master flows. A 5.1 point (the meter tap) is read whole: all
    /// six into wbs-flow-master-51, its fold-down into the stereo master; any other source as stereo, on L / R.
    fn edge_bridge_worker(self: Arc<Self>) {
        const QUANTUM: usize = 256;
        while self.running() {
            // asleep (wbs_common::demand): no capture, no parec, until something wants the Tap
            util::demand::wait_awake();
            if !self.running() {
                break;
            }
            let src = self.active_source.lock().unwrap().clone();
            // Windows: what the computer plays, by WASAPI loopback (wbs_sys::loopback), stereo; elsewhere parec
            #[cfg(windows)]
            let ch = {
                let _ = &src;
                2usize
            };
            #[cfg(not(windows))]
            let ch = source_channels(&src);
            #[cfg(windows)]
            let opened: Option<(Box<dyn Read>, Option<Child>)> =
                wbs_sys::loopback::open(ch).map(|l| (Box::new(l) as Box<dyn Read>, None));
            #[cfg(not(windows))]
            let opened: Option<(Box<dyn Read>, Option<Child>)> = {
                let mut cmd = Command::new("parec");
                cmd.arg(format!("--device={}", src))
                    .arg("--format=s16le")
                    .arg("--rate=48000")
                    .arg(format!("--channels={ch}"));
                if ch == 6 {
                    cmd.arg(format!("--channel-map={}", wbs_plugin::buses::MAP_51));
                }
                cmd
                    // 10 ms here would pin the whole PipeWire graph to a 256-sample cycle and
                    // underrun the speakers; 40 ms only batches the 256-frame reads below.
                    .arg("--latency-msec=40")
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .ok()
                    .and_then(|mut child| child.stdout.take().map(|o| (Box::new(o) as Box<dyn Read>, Some(child))))
            };
            if let Some((out, child)) = opened {
                let mut out = Some(out);
                *self.bridge_child.lock().unwrap() = child;
                if let Some(out) = out.as_mut() {
                    let mut buf = vec![0u8; QUANTUM * 2 * ch];
                    let mut six = vec![vec![0.0f64; QUANTUM]; 6];
                    let (mut ch0, mut ch1) = (vec![0.0f64; QUANTUM], vec![0.0f64; QUANTUM]);
                    while self.running() && util::demand::awake() {
                        if out.read_exact(&mut buf).is_err() {
                            break;
                        }
                        for i in 0..QUANTUM {
                            for (c, v) in six.iter_mut().enumerate() {
                                v[i] = if c < ch {
                                    let o = (i * ch + c) * 2;
                                    i16::from_le_bytes([buf[o], buf[o + 1]]) as f64 / 32768.0
                                } else {
                                    0.0
                                };
                            }
                            let (l, r) = fold_51(six[0][i], six[1][i], six[2][i], six[4][i], six[5][i]);
                            ch0[i] = l;
                            ch1[i] = r;
                        }
                        write_planar(self.master(), &six);
                    }
                }
                drop(out);
                let child = self.bridge_child.lock().unwrap().take();
                if let Some(c) = child {
                    terminate_and_reap(c);
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// The POD-33's four REFs, each its own setting into its own flow (reftones.rs: REF 1 the tone flow, REF 2 … 4
    /// the flows after the Bit Spitter's), and the 400 / 100 Hz low tone.
    fn tone_worker(self: Arc<Self>) {
        const QUANTUM: usize = 256;
        let sample_rate = 48000.0f64;
        let mut gens: Vec<reftones::Gen> = (0..reftones::REFS).map(|_| reftones::Gen::new()).collect();
        let (mut l, mut r) = (vec![0.0f64; QUANTUM], vec![0.0f64; QUANTUM]);
        let mut low_hz = low_tone_hz();
        let mut low = wbs_generators::Tone::new(low_hz as f64, -18.0, sample_rate);
        let interval = QUANTUM as f64 / sample_rate;
        let mut start = Instant::now();
        let mut k = 0u64;
        let mut lo = vec![0.0f64; QUANTUM];
        while self.running() && self.tone_enabled.load(Ordering::Acquire) {
            for (n, g) in gens.iter_mut().enumerate() {
                g.fill(n, &mut l, &mut r);
                // a 5.1 chain lined up in one go: L on L C Ls, R on R LFE Rs
                let six = vec![l.clone(), r.clone(), l.clone(), r.clone(), l.clone(), r.clone()];
                let flow = if n == 0 { Some(self.tone()) } else { self.flows.get(3 + n) };
                if let Some(f) = flow { write_planar(f, &six); }
            }
            if low_tone_hz() != low_hz {
                low_hz = low_tone_hz();
                low = wbs_generators::Tone::new(low_hz as f64, -18.0, sample_rate);
            }
            low.fill(&mut lo);
            write_planar(self.low_tone(), &vec![lo.clone(); 6]);
            k += 1;
            sleep_until(&mut start, &mut k, interval);
        }
    }

    /// ABP-1 walking 1s (Ward-Beck Generators crate): one bit per second, 1 kHz bipolar
    /// square at that bit's weight (-6, -12 ... -60 dBFS), steps locked to ring position.
    fn bit_spitter_worker(self: Arc<Self>) {
        const QUANTUM: usize = 256;
        let sample_rate = 48000usize;
        let mut walk = wbs_generators::WalkingOnes::new(sample_rate, 10);
        let interval = QUANTUM as f64 / sample_rate as f64;
        let mut start = Instant::now();
        let mut k = 0u64;
        let mut ch = vec![0.0f64; QUANTUM];
        let flow = self.bit_spitter().clone();
        while self.running() && self.bit_enabled.load(Ordering::Acquire) {
            walk.fill(&mut ch, flow.write_head(), flow.buffer_length);
            write_planar(&flow, &vec![ch.clone(); 6]);
            k += 1;
            sleep_until(&mut start, &mut k, interval);
        }
    }

    fn meter_worker(self: Arc<Self>) {
        while self.running() {
            // asleep: no ring is written, nothing to meter; the rings' pages go back (twice: a pass may have been
            // writing as the Tap fell asleep)
            if !util::demand::awake() {
                for round in 0..2 {
                    for f in self.flows.iter().chain(registered_flows().iter()).chain(spitters::live_flows().iter()).chain(batch::live_flows().iter()) {
                        if !f.flow_id.starts_with("wbs-ltc") {
                            f.release_pages();
                        }
                    }
                    if round == 0 {
                        std::thread::sleep(Duration::from_secs(3));
                    }
                }
                util::demand::wait_awake();
            }
            for f in self.flows.iter().chain(registered_flows().iter()) {
                f.meter_read(4800);
            }
            std::thread::sleep(Duration::from_secs_f64(1.0 / 30.0));
        }
    }
}


/// How many channels the bridge reads from a source: six from the TAP's 5.1 points, else two.
pub fn source_channels(src: &str) -> usize {
    wbs_plugin::buses::bus_channels(src)
}

/// The ITU fold-down of 5.1 to stereo (wbs_plugin::buses).
pub use wbs_plugin::buses::fold_51;

static LOW_TONE_HZ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(400);

/// The POD-33 low tone flow's frequency (400 or 100 Hz, the router's MXL67-3 switch).
pub fn low_tone_hz() -> u32 {
    LOW_TONE_HZ.load(Ordering::Relaxed)
}

pub fn set_low_tone_hz(hz: u32) -> Result<u32, String> {
    if hz != 400 && hz != 100 {
        return Err("hz must be 400 or 100".into());
    }
    LOW_TONE_HZ.store(hz, Ordering::Relaxed);
    Ok(hz)
}

impl MxlEngine {
    /// Builds an engine rooted at `shm_base` (Python: MxlEngine(domain_id) with SHM_BASE_DIR),
    /// creating the three engine flows and publishing the Ward-Beck Test Signals domain.
    pub fn with_base(domain_id: &str, shm_base: &str) -> MxlEngine {
        // The router's transmitters MXL67-1 … 4 are 5.1 (user, 2026-12-04: "make them 6-ch"; ids kept for the
        // readers that know them): L R C LFE Ls Rs, a stereo source on L / R.
        let mk = |id: &str, label: &str, kind: &str| {
            Arc::new(MxlFlow::new(shm_base, domain_id, id, label, 48000, 6, 480000, 256, kind))
        };
        let mut flows = vec![
            mk("wbs-flow-master-stereo", "Ward-Beck Master Bus (Float32 5.1)", "program"),
            mk("wbs-flow-ref-tone", "Ward-Beck POD-33 Precision Tone Flow (Float32 5.1)", "generator"),
            // The router's transmitters in order (MXL67-1 … 4): AES67 groups .1 … .4 follow this list
            mk("wbs-flow-ref-tone-low", "Ward-Beck POD-33 400 / 100 Hz Tone Flow (Float32 5.1)", "generator"),
            mk(
                "wbs-flow-bit-spitter",
                "Ward-Beck ABB-1 Audio Bit Buddy & ABP-1 Bit Spitter Flow (Float32 5.1)",
                "generator",
            ),
        ];
        // the POD-33's REF 2 … 4, each its own flow (reftones.rs; REF 1 is wbs-flow-ref-tone above)
        flows.extend((1..reftones::REFS).map(|n| mk(&reftones::flow_id(n), &reftones::label(n), "generator")));
        flows.extend(multichannel::flows(shm_base, domain_id));
        let e = MxlEngine {
            inner: Arc::new(Inner {
                base: shm_base.to_string(),
                domain_id: domain_id.to_string(),
                flows,
                tone_enabled: AtomicBool::new(true),
                bit_enabled: AtomicBool::new(true),
                tone_thread: Mutex::new(None),
                bit_thread: Mutex::new(None),
                bridge_thread: Mutex::new(None),
                meter_thread: Mutex::new(None),
                bridge_child: Mutex::new(None),
                shutdown: AtomicBool::new(false),
                active_source: Mutex::new(DEFAULT_SOURCE.to_string()),
                lock_fds: Mutex::new(Vec::new()),
                ext_cache: Mutex::new(HashMap::new()),
                ext_flows: Mutex::new(HashMap::new()),
                multi: multichannel::Generators::new(),
            }),
        };
        e.publish_wbs_test_signals_domain();
        e
    }

    pub fn domain_id(&self) -> String {
        self.inner.domain_id.clone()
    }

    /// Shared-memory root this engine writes under.
    pub fn shm_base_dir(&self) -> String {
        self.inner.base.clone()
    }

    pub fn active_source(&self) -> String {
        self.inner.active_source.lock().unwrap().clone()
    }

    /// Python generators_enabled: [("tone", on), ("bit_spitter", on)], then the 8-channel ones.
    pub fn generators_enabled(&self) -> Vec<(String, bool)> {
        let mut g = vec![
            ("tone".into(), self.inner.tone_enabled.load(Ordering::Acquire)),
            ("bit_spitter".into(), self.inner.bit_enabled.load(Ordering::Acquire)),
        ];
        g.extend(multichannel::generators_enabled(&self.inner));
        g
    }

    /// The engine's generators as devices (GET /api/plugins): REF 1 … 4, the 400 / 100 Hz tone, the walking-1s Bit
    /// Spitter, the two 8-channel ones, then the Bit Spitters, the arpeggio and the batch. Cheap: flags and thread
    /// handles, nothing made.
    pub fn devices(&self) -> Vec<wbs_plugin::Device> {
        let i = &self.inner;
        let tone = i.tone_enabled.load(Ordering::Acquire) && alive(&i.tone_thread);
        let bit = i.bit_enabled.load(Ordering::Acquire) && alive(&i.bit_thread);
        let dev = |f: &Arc<MxlFlow>, on: bool, endpoints: Vec<String>| wbs_plugin::Device {
            id: f.flow_id.trim_start_matches("wbs-flow-").to_string(),
            label: f.label.clone(),
            kind: "generator".into(),
            on,
            writes: vec![f.flow_id.clone()],
            endpoints,
            extra: json!({"channels": f.channel_count, "rate": f.sample_rate}),
            ..Default::default()
        };
        // REF 1 is flows[1], REF 2 … 4 flows[4 …]
        let mut v: Vec<wbs_plugin::Device> = (0..reftones::REFS)
            .filter_map(|n| i.flows.get(if n == 0 { 1 } else { 3 + n }).map(|f| dev(f, tone && reftones::is_on(n), vec![])))
            .collect();
        v.push(dev(i.low_tone(), tone, vec!["/api/mxl/low_tone".into()]));
        v.push(dev(i.bit_spitter(), bit, vec![]));
        let first_8ch = 3 + reftones::REFS;
        v.extend(i.flows.iter().skip(first_8ch).enumerate().map(|(k, f)| dev(f, multichannel::running(i, k), vec![])));
        v.extend(spitters::devices());
        v.push(arpeggio::device());
        v.extend(batch::devices());
        v
    }

    pub fn flow(&self, flow_id: &str) -> Option<Arc<MxlFlow>> {
        self.inner.flows.iter().find(|f| f.flow_id == flow_id).cloned()
            .or_else(|| spitters::live_flows().into_iter().find(|f| f.flow_id == flow_id))
    }

    pub fn master_flow(&self) -> Arc<MxlFlow> {
        self.inner.master().clone()
    }

    pub fn tone_flow(&self) -> Arc<MxlFlow> {
        self.inner.tone().clone()
    }

    pub fn bit_spitter_flow(&self) -> Arc<MxlFlow> {
        self.inner.bit_spitter().clone()
    }

    pub fn flow_ids(&self) -> Vec<String> {
        self.inner.flows.iter().chain(spitters::live_flows().iter()).map(|f| f.flow_id.clone()).collect()
    }

    /// Creates and populates the 'Ward-Beck Test Signals' MXL domain (domain_def.json,
    /// options.json, flow_def.json + 2064-byte data header + channels per catalog flow),
    /// cross-publishes into the CBC domain_1 (and nested) when present, and takes an
    /// advisory flock on each data file so libmxl / mxl-info report the flows Active.
    pub fn publish_wbs_test_signals_domain(&self) {
        let inner = &self.inner;
        let mut fds = inner.lock_fds.lock().unwrap();
        release_locks(&mut fds);

        let base = inner.base.as_str();
        let wbs_domain_dir = join(base, WBS_TEST_SIGNALS_DOMAIN_DIR);
        let _ = fs::create_dir_all(&wbs_domain_dir);

        let dom_id = wbs_test_signals_domain_id();
        let dom_def = json!({
            "id": dom_id,
            "label": WBS_TEST_SIGNALS_DOMAIN_LABEL,
            "description": "Ward-Beck Systems Broadcast Calibration & Precision Test Signal Domain (POD-33, ABB-1 Bit Spitter, Sweep, Noise, DARS)",
        });
        let options_def = json!({
            "urn:x-mxl:option:history_duration/v1.0":
                ((TEST_SIGNAL_FRAMES as f64 / 48000.0) * 1_000_000_000.0) as u64,
        });
        let write_domain = |d: &str| {
            let _ = write_json_file(&Path::new(d).join("domain_def.json"), &dom_def)
                .and_then(|_| write_json_file(&Path::new(d).join("options.json"), &options_def));
        };
        write_domain(&wbs_domain_dir);

        // Convenience symlink: <base>/wbs-test-signals -> domain-wbs-test-signals
        let symlink_path = join(base, "wbs-test-signals");
        if fs::metadata(&symlink_path).is_err() {
            let _ = wbs_sys::symlink(WBS_TEST_SIGNALS_DOMAIN_DIR, &symlink_path);
        }

        let mut targets: Vec<(String, Value, Value)> =
            vec![(wbs_domain_dir.clone(), dom_def["id"].clone(), dom_def["label"].clone())];
        let cbc_domain_dir = join(base, "domain_1");
        if is_dir(Path::new(&cbc_domain_dir)) {
            let mut cbc_id = json!("61ef9b5c-98c1-4f98-9def-1d61ee9a4fdb");
            let mut cbc_label = json!("exercise-4");
            let cdef_path = join(&cbc_domain_dir, "domain_def.json");
            if is_file(Path::new(&cdef_path)) {
                if let Some(Value::Object(c)) = read_json_file(Path::new(&cdef_path)) {
                    if let Some(v) = c.get("id") {
                        cbc_id = v.clone();
                    }
                    if let Some(v) = c.get("label") {
                        cbc_label = v.clone();
                    }
                }
            }
            targets.push((cbc_domain_dir.clone(), cbc_id, cbc_label));
            let nested = join(&cbc_domain_dir, WBS_TEST_SIGNALS_DOMAIN_DIR);
            let _ = fs::create_dir_all(&nested);
            write_domain(&nested);
            targets.push((nested, dom_def["id"].clone(), dom_def["label"].clone()));
        }

        // Remove stale Ward-Beck flow folders (legacy e4a78120-* or 25030* from another IP).
        let catalog = test_signals_catalog();
        let current: Vec<String> = catalog.iter().map(|f| format!("{}.mxl-flow", f.uuid)).collect();
        for (dir, _, _) in &targets {
            for name in list_dir(Path::new(dir)) {
                if name.ends_with(".mxl-flow")
                    && (name.starts_with("e4a78120-") || name.starts_with(WBS_UUID_PREFIX))
                    && !current.contains(&name)
                {
                    let _ = fs::remove_dir_all(Path::new(dir).join(&name));
                }
            }
        }

        for flw in catalog {
            let audio = synthesize_test_signal_buffer(flw.signal_type, TEST_SIGNAL_FRAMES, 48000);
            for (dir, tdom_id, tdom_label) in &targets {
                let flw_dir = Path::new(dir).join(format!("{}.mxl-flow", flw.uuid));
                let _ = fs::create_dir_all(&flw_dir);
                let fdef = json!({
                    "id": flw.uuid,
                    "description": flw.desc,
                    "tags": {"urn:x-nmos:tag:grouphint/v1.0": [flw.grouphint]},
                    "format": "urn:x-nmos:format:audio",
                    "label": flw.label,
                    "parents": [],
                    "media_type": "audio/float32",
                    "sample_rate": {"numerator": 48000, "denominator": 1},
                    "channel_count": 2,
                    "bit_depth": 32,
                    "domain_id": tdom_id,
                    "domain_label": tdom_label,
                });
                let _ = write_json_file(&flw_dir.join("flow_def.json"), &fdef);
                let data_file = flw_dir.join("data");
                let _ = fs::write(&data_file, create_mxl_data_header(&flw.uuid, 2, 48000, 480, TEST_SIGNAL_FRAMES as u32));
                let _ = fs::write(flw_dir.join("channels"), &audio);
                if let Ok(f) = OpenOptions::new().read(true).write(true).open(&data_file) {
                    if wbs_sys::try_lock_exclusive(&f) {
                        fds.push(f);
                    }
                }
            }
        }
    }

    pub fn start(&self, source_device: &str) {
        let inner = &self.inner;
        *inner.active_source.lock().unwrap() = source_device.to_string();
        inner.shutdown.store(false, Ordering::Release);
        for f in &inner.flows {
            f.ensure_open();
        }
        self.publish_wbs_test_signals_domain();

        if !alive(&inner.bridge_thread) {
            let i = inner.clone();
            *inner.bridge_thread.lock().unwrap() = Some(std::thread::spawn(move || i.edge_bridge_worker()));
        }
        for (name, on) in self.generators_enabled() {
            if on {
                self.start_generator(&name);
            }
        }
        if !alive(&inner.meter_thread) {
            let i = inner.clone();
            *inner.meter_thread.lock().unwrap() = Some(std::thread::spawn(move || i.meter_worker()));
        }
        spitters::on_engine_start(&inner.base, &inner.domain_id);
    }

    /// Stops all workers, terminates the parec bridge, closes the flows and releases flocks.
    pub fn stop(&self) {
        let inner = &self.inner;
        inner.shutdown.store(true, Ordering::Release);
        if let Some(c) = inner.bridge_child.lock().unwrap().as_ref() {
            terminate(c);
        }
        for f in &inner.flows {
            f.close();
        }
        spitters::on_engine_stop();
        release_locks(&mut inner.lock_fds.lock().unwrap());
    }

    /// Restarts the parec bridge on a new source device.
    pub fn set_source(&self, source_device: &str) {
        let mut cur = self.inner.active_source.lock().unwrap();
        if *cur != source_device {
            *cur = source_device.to_string();
            drop(cur);
            if let Some(c) = self.inner.bridge_child.lock().unwrap().as_ref() {
                terminate(c);
            }
        }
    }

    /// (Re-)engages an internal ring generator ('tone' or 'bit_spitter').
    pub fn start_generator(&self, name: &str) {
        let inner = &self.inner;
        let (flag, slot): (&AtomicBool, &Mutex<Option<JoinHandle<()>>>) = match name {
            "tone" => (&inner.tone_enabled, &inner.tone_thread),
            "bit_spitter" => (&inner.bit_enabled, &inner.bit_thread),
            _ => return multichannel::start_generator(inner, name),
        };
        flag.store(true, Ordering::Release);
        if alive(slot) {
            return;
        }
        let i = inner.clone();
        let h = if name == "tone" {
            std::thread::spawn(move || i.tone_worker())
        } else {
            std::thread::spawn(move || i.bit_spitter_worker())
        };
        *slot.lock().unwrap() = Some(h);
    }

    /// Kills every internal ring generator and silences its ring. Returns the flows cleared.
    pub fn stop_generators(&self) -> Vec<String> {
        let inner = &self.inner;
        inner.tone_enabled.store(false, Ordering::Release);
        inner.bit_enabled.store(false, Ordering::Release);
        for slot in [&inner.tone_thread, &inner.bit_thread] {
            let t0 = Instant::now();
            while alive(slot) && t0.elapsed() < Duration::from_secs(1) {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        let mut cleared = Vec::new();
        for f in [inner.tone(), inner.bit_spitter(), inner.low_tone()].into_iter().chain(inner.flows.iter().skip(4).take(reftones::REFS - 1)) {
            f.clear();
            cleared.push(f.flow_id.clone());
        }
        cleared.extend(multichannel::stop_generators(inner));
        cleared
    }

    /// Ring snapshot of every flow this engine writes (program + declared generators).
    pub fn get_rings(&self, bins: usize) -> Value {
        json!({
            "tai_ns": current_tai_ns(),
            "ntp_sec": f64v(util::now_f64()),
            "flows": self.inner.flows.iter().chain(spitters::live_flows().iter()).map(|f| f.ring_snapshot(bins)).collect::<Vec<_>>(),
        })
    }

    /// Structured MXL layer status across all registered flows.
    pub fn get_telemetry(&self) -> Value {
        let flows_info: Vec<Value> = self
            .inner
            .flows
            .iter()
            .map(|f| {
                let h = f.header();
                json!({
                    "flow_id": f.flow_id,
                    "label": f.label,
                    "media_type": "audio/float32",
                    "sample_rate": f.sample_rate,
                    "channel_count": f.channel_count,
                    "buffer_length": f.buffer_length,
                    "quantum": f.quantum,
                    "write_head": h.write_head,
                    "write_seq": h.write_seq,
                    "tai_timestamp_ns": h.tai_timestamp_ns,
                    "overrun_count": h.overrun_count,
                    "underrun_count": h.underrun_count,
                    "shm_path": f.flow_dir,
                })
            })
            .collect();
        let domains = self.scan_all_domains();
        let tai = current_tai_ns();
        let ntp_now = util::now_f64();
        json!({
            "domain_id": self.inner.domain_id,
            "shm_base_dir": self.inner.base,
            "active_source": self.active_source(),
            "flows": flows_info,
            "domains": domains,
            "tai_epoch_ns": tai,
            "ntp_sec": f64v(ntp_now),
            "second_of_10": f64v(py_round(ntp_now % 10.0, 4)),
            "buffer_duration_sec": 10.0,
        })
    }

    /// {domain_label: {id, label, path, description?, flows: [flow_def + domain_label, domain_id, folder, path, flow_id]}}
    pub fn scan_all_domains(&self) -> Value {
        let mut domains = Map::new();
        let base = Path::new(&self.inner.base);
        if !is_dir(base) {
            return Value::Object(domains);
        }
        // Walk every domain under base, nested ones too (base/<domain>/<domain>/…, up to 4 deep): CBC containers
        // mount domain_1 as their MXL root, so a domain they pick (e.g. Ward-Beck Test Signals) lands
        // in /dev/shm/mxl/domain_1/domain-wbs-test-signals/. Same-label domains merge (flows deduped by id).
        let mut queue: Vec<(std::path::PathBuf, String, usize)> =
            list_dir(base).into_iter().map(|e| (base.join(&e), e, 0)).collect();
        while let Some((dom_path, entry, depth)) = queue.pop() {
            if !is_dir(&dom_path) || entry.ends_with(".mxl-flow") {
                continue;
            }
            if depth < 4 {
                for sub in list_dir(&dom_path) {
                    let sp = dom_path.join(&sub);
                    if !sub.ends_with(".mxl-flow") && is_dir(&sp) {
                        queue.insert(0, (sp, sub, depth + 1));
                    }
                }
            }
            let dom_path_s = dom_path.to_string_lossy().into_owned();
            let mut meta = Map::new();
            meta.insert("id".into(), json!(entry));
            meta.insert("label".into(), json!(entry));
            meta.insert("path".into(), json!(dom_path_s));
            meta.insert("flows".into(), json!([]));
            let ddp = dom_path.join("domain_def.json");
            if is_file(&ddp) {
                if let Some(Value::Object(d)) = read_json_file(&ddp) {
                    meta.insert("id".into(), d.get("id").cloned().unwrap_or_else(|| json!(entry)));
                    meta.insert("label".into(), d.get("label").cloned().unwrap_or_else(|| json!(entry)));
                    meta.insert("description".into(), d.get("description").cloned().unwrap_or_else(|| json!("")));
                }
            }
            let mut flows = Vec::new();
            for item in list_dir(&dom_path) {
                let item_path = dom_path.join(&item);
                if !is_dir(&item_path) {
                    continue;
                }
                let fdp = item_path.join("flow_def.json");
                if !is_file(&fdp) {
                    continue;
                }
                if let Some(Value::Object(mut fdef)) = read_json_file(&fdp) {
                    // the domain the flow_def itself names, for mark_home_domains (dropped after)
                    let own = fdef.get("domain_id").cloned().unwrap_or(Value::Null);
                    fdef.insert("_def_domain_id".into(), own);
                    fdef.insert("_depth".into(), json!(depth));
                    fdef.insert("domain_label".into(), meta["label"].clone());
                    fdef.insert("domain_id".into(), meta["id"].clone());
                    fdef.insert("folder".into(), json!(item));
                    fdef.insert("path".into(), json!(item_path.to_string_lossy()));
                    // MXL convention: a flow is Active while its writer holds the lock on `data`
                    fdef.insert("active".into(), json!(writer_holds_lock(&item_path.join("data"))));
                    // when the writer created the flow (folder birth time, else flow_def.json mtime) and its age
                    if let Some(t) = flow_started_at(&item_path) {
                        fdef.insert("started_at".into(), f64v(py_round(t, 3)));
                        fdef.insert("age_sec".into(), f64v(shown_age((util::now_f64() - t).max(0.0))));
                    }
                    let fid = [fdef.get("id"), fdef.get("flow_id")]
                        .into_iter()
                        .flatten()
                        .find(|v| truthy(v))
                        .cloned()
                        .unwrap_or_else(|| json!(item.replace(".mxl-flow", "")));
                    fdef.insert("flow_id".into(), fid);
                    flows.push(Value::Object(fdef));
                }
            }
            if flows.is_empty() && !is_file(&ddp) {
                continue; // a plain folder, not a domain
            }
            let key = match &meta["label"] {
                Value::String(s) => s.clone(),
                other => py_json_dumps(other, None),
            };
            if let Some(Value::Object(existing)) = domains.get_mut(&key) {
                if let Some(Value::Array(have)) = existing.get_mut("flows") {
                    for f in flows {
                        if !have.iter().any(|h| h.get("flow_id") == f.get("flow_id")) {
                            have.push(f);
                        }
                    }
                }
                continue;
            }
            meta.insert("flows".into(), Value::Array(flows));
            domains.insert(key, Value::Object(meta));
        }
        mark_home_domains(&mut domains);
        Value::Object(domains)
    }

    /// A flow in any other domain (CBC MXL continuous layout), for the receivers: ring length and
    /// batch size from its `data` header, the rest from flow_def.json. Cached 5 s per flow id.
    pub fn external_flow(&self, flow_id: &str) -> Option<ExtFlow> {
        {
            let c = self.inner.ext_flows.lock().unwrap();
            if let Some((at, f)) = c.get(flow_id) {
                // a flow whose writer removed it is looked up afresh (its ring may differ on return)
                if util::now_f64() - at < 5.0 && f.dir.join("data").exists() {
                    return Some(f.clone());
                }
            }
        }
        let t = self.find_external(flow_id)?;
        let dir = std::path::PathBuf::from(t.get("path")?.as_str()?);
        let mut hdr = vec![0u8; 0x90];
        File::open(dir.join("data")).ok()?.read_exact(&mut hdr).ok()?;
        let u32_at = |o: usize| u32::from_le_bytes([hdr[o], hdr[o + 1], hdr[o + 2], hdr[o + 3]]) as usize;
        let num = |v: Option<&Value>| v.and_then(|x| x.as_u64().or_else(|| x.get("numerator").and_then(|n| n.as_u64())));
        let channel_count = num(t.get("channel_count")).map(|n| n as usize).unwrap_or_else(|| u32_at(0x88)).max(1);
        let f = ExtFlow {
            flow_id: flow_id.to_string(),
            label: t.get("label").and_then(|v| v.as_str()).unwrap_or(flow_id).to_string(),
            domain_id: t.get("domain_label").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            channel_count,
            sample_rate: num(t.get("sample_rate")).unwrap_or(48000) as u32,
            quantum: u32_at(0x30).clamp(1, 48000),
            buffer_length: u32_at(0x8C),
            dir,
        };
        if f.buffer_length == 0 {
            return None;
        }
        self.inner.ext_flows.lock().unwrap().insert(flow_id.to_string(), (util::now_f64(), f.clone()));
        Some(f)
    }

    fn find_external(&self, flow_id: &str) -> Option<Value> {
        let mut other_copy = None; // a copy outside the flow's home domain, if that is all there is
        if let Value::Object(domains) = self.scan_all_domains() {
            for dom in domains.values() {
                if let Some(Value::Array(flows)) = dom.get("flows") {
                    for f in flows {
                        let hit = ["flow_id", "id", "folder"]
                            .iter()
                            .any(|k| f.get(*k).and_then(|v| v.as_str()) == Some(flow_id));
                        if hit && f.get("home") != Some(&Value::Bool(false)) {
                            return Some(f.clone());
                        }
                        if hit && other_copy.is_none() {
                            other_copy = Some(f.clone());
                        }
                    }
                }
            }
        }
        other_copy
    }

    /// New audio of one flow since the caller's cursor, planar little-endian Float32.
    /// Engine flows read their ring behind the write head; Test Signals grains play on a
    /// wall clock (cursor = absolute frame count). since < 0 starts at "now" with no frames.
    pub fn get_flow_pcm(&self, flow_id: &str, since: i64, max_frames: usize) -> Option<PcmChunk> {
        let max_frames = max_frames.clamp(256, 48000);
        if let Some(f) = self.flow(flow_id) {
            f.ensure_open();
            let l = f.buffer_length as i64;
            let w = f.write_head() as i64;
            let nch = f.channel_count;
            if since < 0 {
                return Some(PcmChunk { payload: Vec::new(), cursor: w, channels: nch, sample_rate: f.sample_rate, frames: 0 });
            }
            let mut since = since.rem_euclid(l);
            let mut avail = (w - since).rem_euclid(l);
            if avail > max_frames as i64 {
                since = (w - max_frames as i64).rem_euclid(l);
                avail = max_frames as i64;
            }
            let mut out = Vec::with_capacity(nch * avail as usize * 4);
            {
                let maps = f.maps.read().unwrap();
                for c in 0..nch {
                    f.read_raw(&maps, c, since as usize, avail as usize, &mut out);
                }
            }
            return Some(PcmChunk { payload: out, cursor: w, channels: nch, sample_rate: f.sample_rate, frames: avail as usize });
        }

        self.get_flow_levels(flow_id); // fills / refreshes the grain cache
        let (sr, chans) = {
            let cache = self.inner.ext_cache.lock().unwrap();
            let e = cache.get(flow_id)?;
            (e.sr, e.chans.clone())
        };
        if chans.is_empty() || chans.iter().any(|c| c.is_empty()) {
            return None;
        }
        let now = (util::now_f64() * sr as f64) as i64;
        let empty = PcmChunk { payload: Vec::new(), cursor: now, channels: chans.len(), sample_rate: sr as u32, frames: 0 };
        if since < 0 {
            return Some(empty);
        }
        let mut since = since;
        let mut avail = now - since;
        if avail <= 0 {
            return Some(empty);
        }
        if avail > max_frames as i64 {
            since = now - max_frames as i64;
            avail = max_frames as i64;
        }
        let avail = avail as usize;
        let mut out = Vec::with_capacity(chans.len() * avail * 4);
        for ch in chans.iter() {
            let n = ch.len();
            let mut start = since.rem_euclid(n as i64) as usize;
            let mut got = 0;
            while got < avail {
                let take = (avail - got).min(n - start);
                for v in &ch[start..start + take] {
                    out.extend_from_slice(&v.to_le_bytes());
                }
                got += take;
                start = 0;
            }
        }
        Some(PcmChunk { payload: out, cursor: now, channels: chans.len(), sample_rate: sr as u32, frames: avail })
    }

    /// Per-channel peak / RMS (dBFS) of one MXL flow. Engine flows report their meter
    /// read head; external flows (Test Signals grains) are metered over a 100 ms window
    /// that walks the flow's channels buffer in real time.
    pub fn get_flow_levels(&self, flow_id: &str) -> Value {
        if let Some(f) = self.flow(flow_id) {
            let (peak, rms) = f.meter_levels();
            return json!({
                "flow_id": flow_id,
                "label": f.label,
                "channel_count": f.channel_count,
                "peak_db": peak.iter().map(|&v| f64v(to_db(v))).collect::<Vec<_>>(),
                "rms_db": rms.iter().map(|&v| f64v(to_db(v))).collect::<Vec<_>>(),
            });
        }

        let fresh = {
            let cache = self.inner.ext_cache.lock().unwrap();
            cache.get(flow_id).map(|e| util::now_f64() - e.at <= 5.0).unwrap_or(false)
        };
        if !fresh {
            let target = match self.find_external(flow_id) {
                Some(t) => t,
                None => {
                    return json!({"flow_id": flow_id, "error": "flow not found", "channel_count": 0, "peak_db": [], "rms_db": []})
                }
            };
            let num_u64 = |v: &Value| v.as_u64().or_else(|| v.as_f64().map(|x| x as u64));
            let sr = match target.get("sample_rate") {
                Some(Value::Object(o)) => o.get("numerator").and_then(num_u64).unwrap_or(48000),
                Some(v) if truthy(v) => num_u64(v).unwrap_or(48000),
                _ => 48000,
            };
            let nch = target
                .get("channel_count")
                .filter(|v| truthy(v))
                .and_then(num_u64)
                .unwrap_or(2)
                .max(1) as usize;
            let mut chans: Vec<Vec<f32>> = Vec::new();
            if let Some(p) = target.get("path").and_then(|v| v.as_str()) {
                let path = Path::new(p).join("channels");
                if is_file(&path) {
                    if let Ok(raw) = fs::read(&path) {
                        if raw.len() % 4 == 0 {
                            let floats = bytes_to_f32(&raw);
                            let n = floats.len() / nch;
                            chans = (0..nch).map(|c| floats[c * n..(c + 1) * n].to_vec()).collect();
                        }
                    }
                }
            }
            let entry = ExtEntry {
                at: util::now_f64(),
                label: target.get("label").cloned().unwrap_or_else(|| json!(flow_id)),
                sr,
                nch,
                chans: Arc::new(chans),
            };
            self.inner.ext_cache.lock().unwrap().insert(flow_id.to_string(), entry);
        }

        let cache = self.inner.ext_cache.lock().unwrap();
        let e = match cache.get(flow_id) {
            Some(e) => e,
            None => return json!({"flow_id": flow_id, "error": "flow not found", "channel_count": 0, "peak_db": [], "rms_db": []}),
        };
        let mut peaks = Vec::new();
        let mut rmss = Vec::new();
        for ch in e.chans.iter() {
            let n = ch.len();
            let win = n.min((e.sr / 10) as usize);
            if n == 0 || win == 0 {
                peaks.push(f64v(-120.0));
                rmss.push(f64v(-120.0));
                continue;
            }
            // MXL media time is TAI (index = TAI × rate, as clock_position and libmxl writers keep it), not UTC
            let start = ((current_tai_ns() as u128 * e.sr as u128 / 1_000_000_000u128) % n as u128) as usize;
            let mut pk = f64::NEG_INFINITY;
            let mut sq = 0.0f64;
            for k in 0..win {
                let v = ch[(start + k) % n] as f64;
                pk = py_max(pk, v.abs());
                sq += v * v;
            }
            peaks.push(f64v(to_db(pk)));
            rmss.push(f64v(to_db((sq / win as f64).sqrt())));
        }
        json!({
            "flow_id": flow_id,
            "label": e.label,
            "channel_count": e.nch,
            "peak_db": peaks,
            "rms_db": rmss,
        })
    }

    /// Reads the circular audio buffer of an external MXL flow (e.g. CBC Test-Audio-1).
    pub fn get_external_flow_waveform(&self, flow_id: &str) -> Value {
        let tai_now = current_tai_ns();
        let ntp_sec = util::now_f64();
        let bins = NUM_BINS;
        let mut ch0_min = vec![0.0f64; bins];
        let mut ch0_max = vec![0.0f64; bins];
        let mut ch1_min = vec![0.0f64; bins];
        let mut ch1_max = vec![0.0f64; bins];
        let mut buf_len = TEST_SIGNAL_FRAMES;
        let mut srate: u64 = 48000;
        if let Some(t) = self.find_external(flow_id) {
            if let Some(Value::Object(o)) = t.get("sample_rate") {
                srate = o.get("numerator").and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|x| x as u64))).unwrap_or(48000);
            }
            if let Some(p) = t.get("path").and_then(|v| v.as_str()) {
                let cf = Path::new(p).join("channels");
                if is_file(&cf) {
                    if let Ok(raw) = fs::read(&cf) {
                        if raw.len() % 4 == 0 {
                            let floats: Vec<f64> = bytes_to_f32(&raw).into_iter().map(|v| v as f64).collect();
                            let n = floats.len() / 2;
                            buf_len = if n > 0 { n } else { TEST_SIGNAL_FRAMES };
                            let ch0 = &floats[..n];
                            let ch1 = &floats[n..];
                            let chunk = (n / bins).max(1);
                            let sl = |v: &[f64], b: usize| -> (usize, usize) {
                                let s = (b * chunk).min(v.len());
                                (s, ((b + 1) * chunk).min(v.len()))
                            };
                            for b in 0..bins {
                                let (a, z) = sl(ch0, b);
                                if z > a {
                                    ch0_min[b] = py_round(seq_min(&ch0[a..z]), 4);
                                    ch0_max[b] = py_round(seq_max(&ch0[a..z]), 4);
                                }
                                let (a, z) = sl(ch1, b);
                                if z > a {
                                    ch1_min[b] = py_round(seq_min(&ch1[a..z]), 4);
                                    ch1_max[b] = py_round(seq_max(&ch1[a..z]), 4);
                                }
                            }
                        }
                    }
                }
            }
        }
        let sr = if srate == 0 { 1.0 } else { srate as f64 };
        json!({
            "flow_id": flow_id,
            "sample_rate": srate,
            "channel_count": 2,
            "buffer_length": buf_len,
            "duration_sec": f64v(py_round(buf_len as f64 / sr, 3)),
            "write_head": buf_len,
            "write_seq": 1,
            "tai_timestamp_ns": tai_now,
            "ntp_sec": f64v(ntp_sec),
            "second_of_10": f64v(py_round(ntp_sec % 10.0, 4)),
            "head_sec": f64v(py_round(buf_len as f64 / sr, 4)),
            "bins": bins,
            "ch0_min": f64_list(&ch0_min),
            "ch0_max": f64_list(&ch0_max),
            "ch1_min": f64_list(&ch1_min),
            "ch1_max": f64_list(&ch1_max),
        })
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    /// The same path whichever separator built it (Windows joins with '\\', the tests' format! with '/').
    fn same_path(v: &serde_json::Value, want: &str) -> bool {
        v.as_str().map(|p| p.replace('\\', "/") == want.replace('\\', "/")).unwrap_or(false)
    }
    use super::*;

    #[test]
    fn shown_age_steps_in_the_unit_shown() {
        assert_eq!((shown_age(12.7), shown_age(89.9)), (12.0, 89.0));
        assert_eq!((shown_age(90.0), shown_age(4004.1), shown_age(4019.9)), (60.0, 3960.0, 3960.0));
        assert_eq!((shown_age(5400.0), shown_age(7199.0)), (3600.0, 3600.0));
        assert_eq!(shown_age(200000.0), 172800.0);
    }

    #[test]
    fn devices_every_generator() {
        let base = scratch("devices");
        let e = MxlEngine::with_base("domain-wbs-dmf-01", &base);
        let d = e.devices();
        let ids: Vec<&str> = d.iter().map(|x| x.id.as_str()).collect();
        let mut want = vec!["ref-tone", "ref-tone-2", "ref-tone-3", "ref-tone-4", "ref-tone-low", "bit-spitter", "8ch-id", "8ch-diagonal"];
        want.extend(["bit-spitter-1", "bit-spitter-2", "bit-spitter-4", "bit-spitter-8", "bit-spitter-16", "bit-spitter-8-44k1", "bit-spitter-4-88k2", "bit-spitter-4-96k", "bit-spitter-arp"]);
        assert_eq!(&ids[..want.len()], &want[..]);
        assert_eq!(ids.len(), want.len() + wbs_plugin::batch::FLOWS.len());
        assert!(ids[want.len()..].iter().all(|i| i.starts_with("batch-")));
        assert!(d.iter().all(|x| x.kind == "generator" && x.writes.len() == 1 && !x.on), "nothing runs before start()");
        assert_eq!(d[0].writes, ["wbs-flow-ref-tone"]);
        let _ = fs::remove_dir_all(&base);
    }

    pub(crate) fn scratch(name: &str) -> String {
        let root = std::env::var("WBS_TEST_SCRATCH").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
        let p = Path::new(&root).join(format!("mxl-unit-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn header_packing() {
        let h = pack_header(7936, 22531, 0x18ea_8926_2f5b_5000, 0, 0, 256, 48000, 2, 480000);
        assert_eq!(h.len(), 64);
        assert_eq!(&h[0..4], b"1LXM");
        // bytes captured from the Python ring.header
        let want: [u8; 56] = [
            0x31, 0x4c, 0x58, 0x4d, 0x01, 0, 0, 0, 0x00, 0x1f, 0, 0, 0, 0, 0, 0, 0x03, 0x58, 0, 0, 0, 0, 0, 0, 0x00, 0x50,
            0x5b, 0x2f, 0x26, 0x89, 0xea, 0x18, 0, 0, 0, 0, 0, 0, 0, 0, 0x00, 0x01, 0, 0, 0x80, 0xbb, 0, 0, 0x02, 0, 0, 0,
            0x00, 0x53, 0x07, 0x00,
        ];
        assert_eq!(&h[..56], &want[..]);
        assert_eq!(&h[56..], &[0u8; 8]);
        let u = unpack_header(&h);
        assert_eq!(u.magic, HEADER_MAGIC);
        assert_eq!(u.write_head, 7936);
        assert_eq!(u.write_seq, 22531);
        assert_eq!(u.buffer_length, 480000);
    }

    #[test]
    fn data_header_layout() {
        let d = create_mxl_data_header("25030044-0440-4416-8000-000000000001", 2, 48000, 480, 19456);
        assert_eq!(d.len(), 2064);
        assert_eq!(&d[0..8], &[1, 0, 0, 0, 0, 8, 0, 0]);
        assert_eq!(&d[8..24], &[0x25, 0x03, 0x00, 0x44, 0x04, 0x40, 0x44, 0x16, 0x80, 0, 0, 0, 0, 0, 0, 1]);
        assert_eq!(&d[0x18..0x20], &2u64.to_le_bytes());
        assert_eq!(&d[0x20..0x30], &[0x80, 0xbb, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&d[0x30..0x40], &[0xe0, 1, 0, 0, 0xe0, 1, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]);
        assert_eq!(&d[0x88..0x90], &[2, 0, 0, 0, 0, 0x4c, 0, 0]);
        assert_eq!(&d[0xd0..0xd8], &d[0xd8..0xe0]);
        assert!(d[0x800..].iter().all(|&b| b == 0));
    }

    #[test]
    fn uuid_format() {
        assert_eq!(wbs_uuid(1, "192.168.1.50"), "25030192-1680-0105-0000-000000000001");
        assert_eq!(wbs_uuid(0, "44.44.44.8"), "25030044-0440-4400-8000-000000000000");
        assert_eq!(wbs_uuid(9, "bogus"), "25030127-0000-0000-1000-000000000009");
        assert_eq!(wbs_uuid(3, "1.2.3.256"), wbs_uuid(3, "127.0.0.1"));
        let cat = test_signals_catalog_for("44.44.16.8");
        assert_eq!(cat.len(), 9);
        assert_eq!(cat[7].uuid, "25030044-0440-1600-8000-000000000008");
        assert_eq!(cat[0].flow_id, "wbs-abb1-bit-spitter");
    }

    #[test]
    fn test_signal_synthesis() {
        let n = TEST_SIGNAL_FRAMES;
        for t in ["sine_1000", "sine_400", "sine_100", "silence", "pink_noise", "sweep", "bitbuddy", "master", "demarc"] {
            let b = synthesize_test_signal_buffer(t, n, 48000);
            assert_eq!(b.len(), 155_648, "{}", t);
            let f = bytes_to_f32(&b);
            // interleaved stereo, both channels identical
            assert!(f.chunks(2).all(|p| p[0].to_bits() == p[1].to_bits()), "{}", t);
            assert!(f.iter().all(|v| v.abs() <= 0.1 + 1e-6), "{}", t);
        }
        let s = bytes_to_f32(&synthesize_test_signal_buffer("sine_1000", 64, 48000));
        assert_eq!(s[0], 0.0);
        assert_eq!(s[2], (0.1 * (2.0 * std::f64::consts::PI * 1000.0 / 48000.0).sin()) as f32);
        let bb = bytes_to_f32(&synthesize_test_signal_buffer("bitbuddy", 4, 48000));
        // lfsr 0x7ACE: bit0^bit1 = 0^1 = 1 -> +amp
        assert_eq!(bb[0], 0.1f32);
        // matches the Python-written grain on this host when present
        let py = "/dev/shm/mxl/domain-wbs-test-signals";
        for (i, t) in [(1, "bitbuddy"), (2, "sine_1000"), (7, "sweep"), (5, "silence")] {
            if let Ok(rd) = fs::read_dir(py) {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name.ends_with(&format!("{:015}.mxl-flow", i)) {
                        let got = fs::read(e.path().join("channels")).unwrap();
                        assert_eq!(got, synthesize_test_signal_buffer(t, n, 48000), "{}", t);
                    }
                }
            }
        }
    }

    #[test]
    fn python_formatting() {
        assert_eq!(py_float_repr(0.0), "0.0");
        assert_eq!(py_float_repr(-0.0), "-0.0");
        assert_eq!(py_float_repr(10.0), "10.0");
        assert_eq!(py_float_repr(1e-5), "1e-05");
        assert_eq!(py_float_repr(0.0001), "0.0001");
        assert_eq!(py_float_repr(1e16), "1e+16");
        assert_eq!(py_float_repr(1795398043.5198543), "1795398043.5198543");
        assert_eq!(py_float_repr(-0.10902614146471024), "-0.10902614146471024");
        assert_eq!(py_round(0.125, 2), 0.12);
        assert_eq!(py_round(-0.00001, 4).to_bits(), (-0.0f64).to_bits());
        assert_eq!(py_round(2.6453333, 4), 2.6453);
        let v = json!({"a": [1, 2.5, "x\u{b7}"], "b": {}, "c": []});
        assert_eq!(py_json_dumps(&v, None), "{\"a\": [1, 2.5, \"x\\u00b7\"], \"b\": {}, \"c\": []}");
        assert_eq!(py_json_dumps(&json!({"k": [1]}), Some(2)), "{\n  \"k\": [\n    1\n  ]\n}");
    }

    #[test]
    fn flow_ring_bins_and_slices() {
        let base = scratch("flow");
        let f = MxlFlow::new(&base, "dom", "fl", "Flow", 48000, 2, 4800, 256, "program");
        assert_eq!(fs::metadata(format!("{}/dom/fl/ring.data", base)).unwrap().len(), 38400);
        assert_eq!(fs::read(format!("{}/dom/fl/ring.header", base)).unwrap().len(), 64);
        let def: Value = serde_json::from_str(&fs::read_to_string(format!("{}/dom/fl/flow_def.json", base)).unwrap()).unwrap();
        assert_eq!(def["grain_duration_ns"], 5333333);
        let keys: Vec<_> = def.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys[0], "domain_id");
        assert_eq!(keys[11], "created_at_tai_ns");

        let ch0: Vec<f64> = (0..4000).map(|i| (i as f64) / 8000.0).collect();
        let ch1: Vec<f64> = ch0.iter().map(|v| -v).collect();
        f.write_frames(&ch0, &ch1);
        f.write_frames(&ch0[..1000], &ch1[..1000]); // wraps: head 4000 -> 200
        assert_eq!(f.write_head(), 200);
        assert_eq!(f.write_seq(), 2);
        let h = f.header();
        assert_eq!((h.write_head, h.write_seq), (200, 2));

        // Planar wrap read: frames 4790..4810 -> ch0[790..800] of 2nd write then ch0[800..810]
        let p = f.read_planar(4790, 20);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0][0], (790.0f64 / 8000.0) as f32);
        assert_eq!(p[0][10], (800.0f64 / 8000.0) as f32);
        assert_eq!(p[1][10], (-800.0f64 / 8000.0) as f32);

        let s = f.get_samples(4790, 20);
        assert_eq!(s["is_wrapped"], true);
        assert_eq!(s["slice1"], json!({"start": 4790, "length": 10}));
        assert_eq!(s["slice2"], json!({"start": 0, "length": 10}));
        assert_eq!(s["lead_frames"], 210);
        let s = f.get_samples(-10, 5);
        assert_eq!(s["tail_index"], 4790);
        assert_eq!(s["slice2"], Value::Null);

        // waveform bins: frames_per_bin = 6.666..; bin 0 last refreshed by the wrap write
        let wf = f.get_waveform_bins();
        assert_eq!(wf["bins"], 720);
        assert_eq!(wf["duration_sec"].as_f64(), Some(0.1));
        let max0 = wf["ch0_max"].as_array().unwrap();
        assert_eq!(max0[0].as_f64(), Some(py_round(806.0 / 8000.0, 5)));
        assert_eq!(wf["ch1_max"][0].as_f64(), Some(0.0));

        // meter reader integrates the newest window
        f.meter_read(4800);
        let (pk, _) = f.meter_levels();
        assert!(pk[0] > 0.12 && pk[0] < 0.126);
        let rs = f.ring_snapshot(60);
        assert_eq!(rs["channels"][0]["min"].as_array().unwrap().len(), 60);
        assert_eq!(rs["meter_head"], 200);

        f.clear();
        assert!(f.read_planar(0, 4800)[0].iter().all(|&v| v == 0.0));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn engine_publish_and_pcm_cursor() {
        let base = scratch("engine");
        fs::create_dir_all(format!("{}/domain_1", base)).unwrap();
        fs::write(format!("{}/domain_1/domain_def.json", base), "{\"id\":\"x-id\",\"label\":\"exercise-4\"}").unwrap();
        let e = MxlEngine::with_base("domain-wbs-dmf-01", &base);
        let dom = format!("{}/{}", base, WBS_TEST_SIGNALS_DOMAIN_DIR);
        assert_eq!(fs::read_to_string(format!("{}/options.json", dom)).unwrap(),
                   "{\n  \"urn:x-mxl:option:history_duration/v1.0\": 405333333\n}");
        let uuid1 = &test_signals_catalog()[0].uuid;
        for d in [dom.clone(), format!("{}/domain_1", base), format!("{}/domain_1/{}", base, WBS_TEST_SIGNALS_DOMAIN_DIR)] {
            let fd = format!("{}/{}.mxl-flow", d, uuid1);
            assert_eq!(fs::metadata(format!("{}/data", fd)).unwrap().len(), 2064);
            assert_eq!(fs::metadata(format!("{}/channels", fd)).unwrap().len(), 155_648);
        }
        let cbc: Value = serde_json::from_str(&fs::read_to_string(format!("{}/domain_1/{}.mxl-flow/flow_def.json", base, uuid1)).unwrap()).unwrap();
        assert_eq!(cbc["domain_id"], "x-id");

        // a CBC container (MXL root = domain_1) writing into the nested test-signals domain
        let clip = format!("{}/domain_1/{}/d72362ef-aec9-5b0f-a18d-91210871703d.mxl-flow", base, WBS_TEST_SIGNALS_DOMAIN_DIR);
        fs::create_dir_all(&clip).unwrap();
        fs::write(format!("{}/flow_def.json", clip),
                  "{\"id\":\"d72362ef-aec9-5b0f-a18d-91210871703d\",\"label\":\"clip-player-audio\",\"format\":\"urn:x-nmos:format:audio\",\"channel_count\":1}").unwrap();

        let doms = e.scan_all_domains();
        assert!(doms.get("Ward-Beck Test Signals").is_some());
        let tsf = doms["Ward-Beck Test Signals"]["flows"].as_array().unwrap();
        assert!(tsf.iter().any(|f| f["flow_id"] == "d72362ef-aec9-5b0f-a18d-91210871703d" && same_path(&f["path"], &clip)));
        assert_eq!(tsf.iter().filter(|f| f["flow_id"] == uuid1.as_str()).count(), 1);
        assert!(doms.get("exercise-4").is_some());
        // cross-published Test Signals: home is the Test Signals domain, the domain_1 copy points there
        let home = tsf.iter().find(|f| f["flow_id"] == uuid1.as_str()).unwrap();
        assert_eq!(home["home"], true);
        assert_eq!(home["also_in"], json!(["exercise-4"]));
        assert!(home.get("_depth").is_none() && home.get("_def_domain_id").is_none());
        let ex = doms["exercise-4"]["flows"].as_array().unwrap();
        let away = ex.iter().find(|f| f["flow_id"] == uuid1.as_str()).unwrap();
        assert_eq!((away["home"].clone(), away["home_domain"].clone()), (json!(false), json!("Ward-Beck Test Signals")));
        assert!(ex.iter().all(|f| f["home"] == false));
        assert_eq!(e.find_external(uuid1).unwrap()["domain_label"], "Ward-Beck Test Signals");
        assert_eq!(doms["domain-wbs-dmf-01"]["flows"].as_array().unwrap().len(), e.flow_ids().len());

        // engine flow cursor maths
        let m = e.master_flow();
        let c = e.get_flow_pcm("wbs-flow-master-stereo", -1, 9600).unwrap();
        assert_eq!((c.cursor, c.frames, c.payload.len()), (0, 0, 0));
        let ch: Vec<f64> = (0..1000).map(|i| i as f64 / 1000.0).collect();
        m.write_frames(&ch, &ch);
        let c = e.get_flow_pcm("wbs-flow-master-stereo", 0, 9600).unwrap();
        assert_eq!((c.cursor, c.frames, c.channels, c.payload.len()), (1000, 1000, 6, 24000), "MXL67-1 is 5.1");
        assert_eq!(&c.payload[4..8], &(0.001f64 as f32).to_le_bytes());
        let c = e.get_flow_pcm("wbs-flow-master-stereo", 1000, 9600).unwrap();
        assert_eq!(c.frames, 0);
        let c = e.get_flow_pcm("wbs-flow-master-stereo", 0, 10).unwrap(); // max clamps to 256
        assert_eq!(c.frames, 256);
        assert_eq!(&c.payload[0..4], &(0.744f64 as f32).to_le_bytes());

        // Test Signals: wall-clock absolute-frame cursor
        let id = test_signals_catalog()[1].uuid.clone();
        let c = e.get_flow_pcm(&id, -1, 9600).unwrap();
        assert_eq!(c.frames, 0);
        assert!(c.cursor > 0);
        let c2 = e.get_flow_pcm(&id, c.cursor - 480, 9600).unwrap();
        assert!(c2.frames >= 480 && c2.frames < 9600);
        assert_eq!(c2.payload.len(), c2.frames * 2 * 4);
        let c3 = e.get_flow_pcm(&id, c.cursor - 1_000_000, 9600).unwrap();
        assert_eq!(c3.frames, 9600);
        let c4 = e.get_flow_pcm(&id, c.cursor + 100_000, 9600).unwrap();
        assert_eq!(c4.frames, 0);
        assert!(e.get_flow_pcm("nope", 0, 9600).is_none());

        let lv = e.get_flow_levels(&id);
        assert_eq!(lv["label"], "POD-33-1kHz-Reference");
        assert_eq!(lv["channel_count"], 2);
        let wf = e.get_external_flow_waveform(&id);
        assert_eq!(wf["buffer_length"], 19456);
        assert_eq!(wf["duration_sec"].as_f64(), Some(0.405));
        assert_eq!(e.get_flow_levels("nope")["error"], "flow not found");

        let t = e.get_telemetry();
        let keys: Vec<_> = t.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["domain_id", "shm_base_dir", "active_source", "flows", "domains", "tai_epoch_ns", "ntp_sec", "second_of_10", "buffer_duration_sec"]);
        let r = e.get_rings(60);
        assert_eq!(r["flows"].as_array().unwrap().len(), e.flow_ids().len());
        assert_eq!(e.stop_generators()[..2], ["wbs-flow-ref-tone", "wbs-flow-bit-spitter"]);
        e.stop();
        let _ = fs::remove_dir_all(&base);
    }

    /// Manual: WBS_SHM_BASE=<dir> cargo test --lib mxl::tests::live_engine -- --ignored
    /// Runs the real engine (without parec if unavailable) for 2 s for file comparison.
    #[test]
    #[ignore]
    fn live_engine() {
        let e = engine();
        e.start("wbs_meter_tap.monitor");
        std::thread::sleep(Duration::from_secs(2));
        println!("{}", py_json_dumps(&e.get_rings(4), None));
        println!("{}", py_json_dumps(&e.get_flow_levels("wbs-flow-ref-tone"), None));
        e.stop();
        std::thread::sleep(Duration::from_millis(700));
    }

    #[test]
    fn a_flow_in_several_domains_has_one_home() {
        let fl = |id: &str, def: &str, gh: &str, depth: u64| {
            json!({"flow_id": id, "_def_domain_id": def, "grouphint": gh, "_depth": depth})
        };
        let mut d = Map::new();
        d.insert("exercise-4".into(), json!({"id": "61ef9b5c-98c1-4f98-9def-1d61ee9a4fdb", "label": "exercise-4", "flows": [
            fl("25030044-0440-4415-8000-000000000002", "61ef9b5c-98c1-4f98-9def-1d61ee9a4fdb", "", 0),
            fl("aaaaaaaa-0000-0000-0000-000000000001", "61ef9b5c-98c1-4f98-9def-1d61ee9a4fdb", "", 0),
            fl("named", "", "Studio B", 0),
            fl("only-here", "", "", 0),
        ]}));
        d.insert("Studio B".into(), json!({"id": "b", "label": "Studio B", "flows": [
            fl("aaaaaaaa-0000-0000-0000-000000000001", "b", "", 1),
            fl("named", "", "Studio B", 0),
        ]}));
        d.insert("Ward-Beck Test Signals".into(), json!({"id": "25030044-0440-4415-8000-000000000000", "label": "Ward-Beck Test Signals", "flows": [
            fl("25030044-0440-4415-8000-000000000002", "25030044-0440-4415-8000-000000000000", "", 0),
        ]}));
        mark_home_domains(&mut d);
        let get = |dom: &str, id: &str| d[dom]["flows"].as_array().unwrap().iter().find(|f| f["flow_id"] == id).unwrap().clone();
        // 1. UUID namespace
        let w = "25030044-0440-4415-8000-000000000002";
        assert_eq!(get("Ward-Beck Test Signals", w)["home"], true);
        assert_eq!(get("Ward-Beck Test Signals", w)["also_in"], json!(["exercise-4"]));
        assert_eq!(get("exercise-4", w)["home_domain"], "Ward-Beck Test Signals");
        // 2. grouphint names one domain
        assert_eq!(get("Studio B", "named")["home"], true);
        assert_eq!(get("exercise-4", "named")["home"], false);
        // 3. each copy names its own domain: the least nested wins
        let a = "aaaaaaaa-0000-0000-0000-000000000001";
        assert_eq!(get("exercise-4", a)["home"], true);
        assert_eq!(get("Studio B", a)["home_domain"], "exercise-4");
        // a flow in one domain is simply home, nothing else added
        let o = get("exercise-4", "only-here");
        assert_eq!(o["home"], true);
        assert!(o.get("also_in").is_none() && o.get("_depth").is_none());
    }

    #[test]
    fn the_write_head_is_phase_locked_to_tai() {
        // 10 s ring at 48 kHz: TAI ...0.000 s is position 0, ...3.5 s is 3.5 × 48000.
        assert_eq!(clock_position(1_700_000_000_000_000_000, 48000, 480_000), 0);
        assert_eq!(clock_position(1_700_000_003_500_000_000, 48000, 480_000), 168_000);
        let base = scratch("clock");
        let f = MxlFlow::new(&base, "dom", "fl", "Flow", 48000, 2, 480_000, 256, "program");
        f.set_clock_locked(true);
        let ch = vec![0.0f64; 480];
        f.write_frames(&ch, &ch);
        let now = clock_position(current_tai_ns(), 48000, 480_000);
        let off = (f.write_head() as i64 - now as i64).rem_euclid(480_000);
        assert!(off.min(480_000 - off) < 2400, "head {} vs clock {}", f.write_head(), now);
    }

    /// A CBC MXL continuous flow another writer owns: `<dom>/<id>.mxl-flow/{flow_def.json, data, channels}`.
    /// `channels` is planar float32, ch × len + i holds ch·10000 + i (exact in f32).
    /// The writer's absolute head index (u64 at 0xC8) is poked to `head_abs`.
    pub(crate) fn fake_cbc_flow(dom: &Path, id: &str, flow_def: &str, hdr_channels: u32, len: u32, head_abs: u64) -> std::path::PathBuf {
        let fd = dom.join(format!("{}.mxl-flow", id));
        fs::create_dir_all(&fd).unwrap();
        fs::write(fd.join("flow_def.json"), flow_def).unwrap();
        let mut data = create_mxl_data_header(id, hdr_channels, 48000, 480, len);
        assert_eq!(data.len(), 2064);
        data[0xC8..0xD0].copy_from_slice(&head_abs.to_le_bytes());
        fs::write(fd.join("data"), data).unwrap();
        let mut ch = Vec::with_capacity(hdr_channels as usize * len as usize * 4);
        for c in 0..hdr_channels {
            for i in 0..len {
                ch.extend_from_slice(&((c * 10000 + i) as f32).to_le_bytes());
            }
        }
        fs::write(fd.join("channels"), ch).unwrap();
        fd
    }

    const CBC_ID: &str = "d72362ef-aec9-5b0f-a18d-91210871703d";

    #[test]
    fn ext_flow_head_and_wrapping_planar_reads() {
        let base = scratch("extflow");
        let dom = Path::new(&base).join("cbc-dom");
        fs::create_dir_all(&dom).unwrap();
        fs::write(dom.join("domain_def.json"), "{\"id\":\"cbc-id\",\"label\":\"CBC\"}").unwrap();
        let def = format!("{{\"id\":\"{}\",\"label\":\"clip-player-audio\",\"channel_count\":2,\"sample_rate\":{{\"numerator\":44100,\"denominator\":1}}}}", CBC_ID);
        let fd = fake_cbc_flow(&dom, CBC_ID, &def, 2, 1000, 7 * 1000 + 250);
        let e = MxlEngine::with_base("domain-wbs-dmf-01", &base);

        let f = e.external_flow(CBC_ID).expect("external flow");
        assert_eq!((f.channel_count, f.sample_rate, f.quantum, f.buffer_length), (2, 44100, 480, 1000));
        assert_eq!((f.label.as_str(), f.domain_id.as_str()), ("clip-player-audio", "CBC"));
        assert_eq!(f.dir, fd);
        assert_eq!(f.write_head(), Some(250)); // absolute 7250 mod 1000

        // plain read
        let p = f.read_planar(10, 5);
        assert_eq!(p, vec![vec![10.0, 11.0, 12.0, 13.0, 14.0], vec![10010.0, 10011.0, 10012.0, 10013.0, 10014.0]]);
        // wrap: 990..1000 then 0..10
        let p = f.read_planar(990, 20);
        assert_eq!(p.len(), 2);
        let want0: Vec<f32> = (990..1000).chain(0..10).map(|i| i as f32).collect();
        let want1: Vec<f32> = want0.iter().map(|v| v + 10000.0).collect();
        assert_eq!(p[0], want0);
        assert_eq!(p[1], want1);
        // start beyond the ring wraps too; count clamps to the ring
        assert_eq!(f.read_planar(1990, 20)[0], want0);
        let all = f.read_planar(500, 5000);
        assert_eq!(all[0].len(), 1000);
        assert_eq!((all[0][0], all[0][499], all[0][500], all[0][999]), (500.0, 999.0, 0.0, 499.0));

        // the head moves: the next read sees it (no caching of the head itself)
        let mut data = fs::read(fd.join("data")).unwrap();
        data[0xC8..0xD0].copy_from_slice(&(8u64 * 1000 + 999).to_le_bytes());
        fs::write(fd.join("data"), &data).unwrap();
        assert_eq!(f.write_head(), Some(999));

        // the descriptor is cached 5 s: a changed header is not re-read while the flow stays
        let mut data = fs::read(fd.join("data")).unwrap();
        data[0x8C..0x90].copy_from_slice(&500u32.to_le_bytes());
        fs::write(fd.join("data"), &data).unwrap();
        assert_eq!(e.external_flow(CBC_ID).unwrap().buffer_length, 1000);
        // a flow its writer removed is looked up afresh (gone), and a held descriptor reads nothing
        fs::remove_dir_all(&fd).unwrap();
        assert!(e.external_flow(CBC_ID).is_none());
        assert_eq!(f.write_head(), None);
        assert!(f.read_planar(0, 10).is_empty());
        assert!(e.external_flow("no-such-flow").is_none());
        e.stop();
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn ext_flow_header_fallbacks() {
        let base = scratch("extflow-hdr");
        let dom = Path::new(&base).join("cbc-dom");
        fs::create_dir_all(&dom).unwrap();
        // no channel_count / sample_rate in flow_def: channels from 0x88, 48 kHz default
        fake_cbc_flow(&dom, "flow-a", "{\"id\":\"flow-a\",\"label\":\"A\"}", 3, 64, 64 + 5);
        // buffer_length 0 is not a usable ring
        fake_cbc_flow(&dom, "flow-z", "{\"id\":\"flow-z\"}", 2, 0, 0);
        // a flow folder without a `data` header (our own ring.* layout) is not an external flow
        let nod = dom.join("flow-n.mxl-flow");
        fs::create_dir_all(&nod).unwrap();
        fs::write(nod.join("flow_def.json"), "{\"id\":\"flow-n\"}").unwrap();
        let e = MxlEngine::with_base("domain-wbs-dmf-01", &base);
        let a = e.external_flow("flow-a").unwrap();
        assert_eq!((a.channel_count, a.sample_rate, a.quantum, a.buffer_length), (3, 48000, 480, 64));
        assert_eq!(a.write_head(), Some(5));
        let p = a.read_planar(62, 4);
        assert_eq!(p, vec![vec![62.0, 63.0, 0.0, 1.0], vec![10062.0, 10063.0, 10000.0, 10001.0], vec![20062.0, 20063.0, 20000.0, 20001.0]]);
        assert_eq!(a.domain_id, "cbc-dom"); // no domain_def.json: the folder name labels it
        assert!(e.external_flow("flow-z").is_none());
        assert!(e.external_flow("flow-n").is_none());
        // found by folder name too
        assert!(e.external_flow("flow-a.mxl-flow").is_some());
        e.stop();
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn scan_walks_nested_domains_and_merges_labels() {
        let base = scratch("scan");
        let b = Path::new(&base);
        let def = |id: &str| format!("{{\"id\":\"{}\",\"label\":\"{}\"}}", id, id);
        // nested 4 deep through plain folders (no domain_def.json, no flows)
        let deep = b.join("p0/p1/p2/p3/deep-dom");
        fake_cbc_flow(&deep, "deep-flow", &def("deep-flow"), 1, 16, 0);
        // one more level is past the walk
        let too_deep = b.join("q0/q1/q2/q3/q4/too-deep-dom");
        fake_cbc_flow(&too_deep, "too-deep-flow", &def("too-deep-flow"), 1, 16, 0);
        // two folders labelled the same domain: merged, the shared flow once
        for (d, own) in [("cbc-a", "only-a"), ("x/cbc-b", "only-b")] {
            let dp = b.join(d);
            fs::create_dir_all(&dp).unwrap();
            fs::write(dp.join("domain_def.json"), "{\"id\":\"cbc\",\"label\":\"CBC Shared\"}").unwrap();
            fake_cbc_flow(&dp, "shared-flow", &def("shared-flow"), 1, 16, 0);
            fake_cbc_flow(&dp, own, &def(own), 1, 16, 0);
        }
        // an empty domain still counts when it has a domain_def.json
        fs::create_dir_all(b.join("empty-dom")).unwrap();
        fs::write(b.join("empty-dom/domain_def.json"), "{\"label\":\"Empty\"}").unwrap();
        fs::create_dir_all(b.join("just-a-folder/sub")).unwrap();

        let e = MxlEngine::with_base("domain-wbs-dmf-01", &base);
        let doms = e.scan_all_domains();
        let o = doms.as_object().unwrap();
        for plain in ["p0", "p1", "p2", "p3", "q0", "x", "just-a-folder", "sub", "too-deep-dom"] {
            assert!(o.get(plain).is_none(), "{} should be skipped", plain);
        }
        assert!(o.get("Empty").is_some());
        assert_eq!(o["Empty"]["flows"].as_array().unwrap().len(), 0);
        let d = &o["deep-dom"];
        assert!(same_path(&d["path"], &deep.to_string_lossy()), "{} vs {}", d["path"], deep.display());
        let df = &d["flows"][0];
        assert_eq!((df["flow_id"].as_str(), df["folder"].as_str()), (Some("deep-flow"), Some("deep-flow.mxl-flow")));
        assert_eq!(df["active"], false);
        assert!(df["started_at"].as_f64().unwrap() > 1.6e9);
        let age = df["age_sec"].as_f64().unwrap();
        assert!((0.0..60.0).contains(&age), "age {}", age);
        assert!(e.external_flow("deep-flow").is_some());
        assert!(e.external_flow("too-deep-flow").is_none());

        let shared = o["CBC Shared"]["flows"].as_array().unwrap();
        let ids: Vec<&str> = shared.iter().filter_map(|f| f["flow_id"].as_str()).collect();
        assert_eq!(ids.iter().filter(|i| **i == "shared-flow").count(), 1, "{:?}", ids);
        assert!(ids.contains(&"only-a") && ids.contains(&"only-b"), "{:?}", ids);
        assert_eq!(ids.len(), 3);
        assert!(shared.iter().all(|f| f["domain_id"] == "cbc" && f["domain_label"] == "CBC Shared"));
        e.stop();
        let _ = fs::remove_dir_all(&base);
    }


    #[test]
    fn master_51_twin_and_fold() {
        use super::*;
        assert_eq!(source_channels("wbs_meter_tap.monitor"), 6);
        assert_eq!(source_channels("alsa_input.usb.monitor"), 2);
        assert_eq!(fold_51(0.5, -0.25, 0.0, 0.0, 0.0), (0.5, -0.25));
        let (l, r) = fold_51(0.0, 0.0, 0.5, 0.0, 0.5);
        assert!((l - 0.3536).abs() < 1e-3 && (r - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-3);
    }
}
