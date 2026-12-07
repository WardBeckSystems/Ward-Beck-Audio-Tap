// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The COMS rack (the XTM's COMS tab; user, 2026-12-04: "a whole rack called COMS … the M451, the talkback, the
//! headphone interrupt, the bus slating, the coms line, the transmit, the receiver, the party bus … like talk busses
//! … an operator mic … a push button that routes to all of them … these crosspoints and send levels should be
//! adjustable"; four talk buses and four coms lines; 2026-12-04: "make it 8 coms lines").
//!
//! One engine, 48 kHz, every module a face on its crosspoints:
//!   M451 TALKBACK  (Ward-Beck 1977) OPERATOR and PRODUCER mics (MXL receivers), each heard only while its TALK key is
//!                  down (the module's muting switches); summed, compressed 5:1 over a THRESHOLD (1 ms attack, 1 s
//!                  release, 30 dB at most), the LEVEL; SLATE adds the 25 Hz slating oscillator, 20 dB under nominal.
//!                  Its keys are its crosspoints: TB 1 … 4, PARTY, ALL (every destination at once).
//!   M494 LINE ×8   (the remote line talkback / cue module) a coms line: its receiver (what comes back), TALK (the M451
//!                  down the line), CUE (PROGRAM down the line), PARTY (the line joins the party bus and hears it, less
//!                  its own voice: mix-minus).
//!   IFB ×2         the headphone interrupt: a program receiver, lowered DEPTH while the chosen bus talks, the talk over
//!                  it (down in 10 ms, back up in 0.5 s after the talk stops).
//!   MATRIX         every source × destination: on, and its send level (dB).
//!   M7880 ×8       (user, 2026-12-06: "this should be a turret as well … a rack of these in the intercoms") the
//!                  station at the far end of each line: MIC ON / OFF latch its mic (the line's receive) open or shut,
//!                  TALKBACK holds it open while pressed; SPEAKER LEVEL and HEADSET L / R set what it hears (the line's
//!                  transmit) on a three-channel flow, wbs-coms-stn1 … (1 speaker, 2 headset L, 3 headset R); its voice
//!                  (the line's receive, gated by its MIC keys) on wbs-coms-mic1 …, the P160's POD16s' default inputs.
//!                  Now the M7886 ANNOUNCER TURRET (user, 2026-12-06: "These are Announcer Turrets", "new number").
//!
//! Sources: TALK, PROGRAM, LINE1 … LINE8 (each line's receive). Destinations, each an MXL flow (mono): TB1 … TB4
//! (wbs-coms-tb1 …), LINE1 … LINE8 (what each line transmits, wbs-coms-line1 …), PARTY (wbs-coms-party). The IFBs are
//! two-channel flows, wbs-coms-ifb1 / 2.
//!
//! GET  /api/coms   everything: receivers, keys, crosspoints, levels, meters, the flows
//! POST /api/coms   {rx: {op|prod|program|line1…8|ifb1|ifb2|cue1…8: flow}} · {op_talk|prod_talk|slate: bool} ·
//!                  {threshold_db: -40…0} · {level_db: -20…10} · {xp: {src, dst, on?, db?: -60…10}} · {all: bool} ·
//!                  {ifb: {n: 1|2, order?: [5 inputs], slot?: 1…5, input?: TB1…TB4|PARTY|a source|"", depth_db?: -40…0}}
//!                  (bus?: the first of the order, as before) ·
//!                  {stn: {n: 1…8, mic?: bool, talkback?: bool, spk_db?|hs_l_db?|hs_r_db?: -60…10}}
//! Kept in coms.json beside the log.

mod plugin;
pub use plugin::plug;

use wbs_rackio::{lock, Reader, MAX_BLOCK, RING_S};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wbs_mxl::{engine, MxlFlow};

pub const RATE: u32 = 48000;
pub const SOURCES: [&str; 16] = ["TALK", "PROGRAM", "LINE1", "LINE2", "LINE3", "LINE4", "LINE5", "LINE6", "LINE7", "LINE8", "MXL67-1", "MXL67-2", "MXL67-3", "MXL67-4", "MXL67-5", "MXL67-6"];
/// The router's transmitters, sources on the matrix too (user, 2026-12-04: "a matrix that matches and includes the
/// router"): the Web Router's MXL67 columns and the flows they write.
pub const ROUTER: [(&str, &str); 6] = [
    ("MXL67-1", "wbs-flow-master-stereo"), ("MXL67-2", "wbs-flow-ref-tone"), ("MXL67-3", "wbs-flow-ref-tone-low"),
    ("MXL67-4", "wbs-flow-bit-spitter"), ("MXL67-5", "wbs-network-ams81"), ("MXL67-6", "wbs-moip-ams81"),
];
pub const DESTS: [&str; 13] = ["TB1", "TB2", "TB3", "TB4", "LINE1", "LINE2", "LINE3", "LINE4", "LINE5", "LINE6", "LINE7", "LINE8", "PARTY"];
/// the receivers: the M451's two mics, the cue feed, the eight lines' receive, the two IFBs' programs, then each
/// line's own CUE input (user, 2026-12-06: "the CUE is the input for this user's panel"): set, it is what that line's
/// CUE sends in place of PROGRAM
pub const RX: [&str; 21] = ["op", "prod", "program", "line1", "line2", "line3", "line4", "line5", "line6", "line7", "line8", "ifb1", "ifb2",
    "cue1", "cue2", "cue3", "cue4", "cue5", "cue6", "cue7", "cue8"];
/// the coms lines (M494s)
pub const LINES: usize = 8;
/// The slating oscillator: 25 Hz, 20 dB under nominal (-18 dBFS).
const SLATE_HZ: f64 = 25.0;
const SLATE_DBFS: f64 = -38.0;
/// An IFB's interrupt: talk is a peak over this, held this long.
const IFB_KEY_DBFS: f64 = -40.0;
const IFB_HOLD_S: f64 = 0.5;
/// An IFB's INTERRUPT ORDER (user, 2026-12-04: "this needs 5 inputs for interrupt order … this is a gate that opens"):
/// five inputs, each a gate open while it carries talk; the first open one in the order is the one heard.
pub const IFB_ORDER: usize = 5;
const IFB_BUSES: [&str; 5] = ["TB1", "TB2", "TB3", "TB4", "PARTY"];

/// What an IFB's interrupt can be: a talk bus, the party bus, or any source of the matrix.
fn ifb_input_ok(s: &str) -> bool {
    s.is_empty() || IFB_BUSES.contains(&s) || SOURCES.contains(&s)
}
/// The first in the order, then the other buses (an old single "bus" made into an order).
fn ifb_default(first: &str) -> [String; IFB_ORDER] {
    let mut v: Vec<String> = vec![first.to_string()];
    v.extend(IFB_BUSES.iter().filter(|b| **b != first).map(|b| b.to_string()));
    std::array::from_fn(|i| v.get(i).cloned().unwrap_or_default())
}

#[derive(Clone, Copy)]
struct Xp {
    on: bool,
    db: f64,
}

/// An M7880 station: its mic latched on (MIC ON / OFF), held open (TALKBACK), its three listening levels.
#[derive(Clone, Copy)]
struct Stn {
    mic: bool,
    talkback: bool,
    spk_db: f64,
    hs_l_db: f64,
    hs_r_db: f64,
    peak: f64,
}
impl Default for Stn {
    fn default() -> Self {
        // the mic on: a line nobody has a station for talks as it always did
        Stn { mic: true, talkback: false, spk_db: 0.0, hs_l_db: 0.0, hs_r_db: 0.0, peak: 0.0 }
    }
}
impl Stn {
    fn open(&self) -> bool { self.mic || self.talkback }
}

#[derive(Clone)]
struct Ifb {
    /// the interrupt order: five inputs, the first open gate heard ("" an empty slot)
    order: [String; IFB_ORDER],
    depth_db: f64,
    /// each gate's hold (samples left open)
    hold: [f64; IFB_ORDER],
    /// the slot being heard (0-based)
    live: Option<usize>,
    g: f64,
}

struct Coms {
    rx: BTreeMap<String, String>,
    labels: BTreeMap<String, String>,
    op_talk: bool,
    prod_talk: bool,
    slate: bool,
    threshold_db: f64,
    level_db: f64,
    xp: BTreeMap<(String, String), Xp>,
    ifb: [Ifb; 2],
    stn: [Stn; LINES],
    /// peaks of the last block (linear), sources, destinations and the IFBs
    src_peak: BTreeMap<String, f64>,
    dst_peak: BTreeMap<String, f64>,
    ifb_peak: [f64; 2],
    gr_db: f64,
    errors: Vec<String>,
    dirty: bool,
}

fn state() -> &'static Mutex<Coms> {
    static S: OnceLock<Mutex<Coms>> = OnceLock::new();
    S.get_or_init(|| {
        let ifb = Ifb { order: ifb_default("TB1"), depth_db: -24.0, hold: [0.0; IFB_ORDER], live: None, g: 1.0 };
        Mutex::new(Coms {
            rx: BTreeMap::new(),
            labels: BTreeMap::new(),
            op_talk: false,
            prod_talk: false,
            slate: false,
            threshold_db: -20.0,
            level_db: 0.0,
            xp: BTreeMap::new(),
            ifb: [ifb.clone(), Ifb { order: ifb_default("TB2"), ..ifb }],
            stn: [Stn::default(); LINES],
            src_peak: BTreeMap::new(),
            dst_peak: BTreeMap::new(),
            ifb_peak: [0.0; 2],
            gr_db: 0.0,
            errors: Vec::new(),
            dirty: true,
        })
    })
}

pub fn flow_id(dst: &str) -> String {
    format!("wbs-coms-{}", dst.to_ascii_lowercase())
}

fn dbfs(v: f64) -> f64 {
    if v > 1e-6 { (20.0 * v.log10() * 10.0).round() / 10.0 } else { -120.0 }
}
fn lin(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

impl Coms {
    fn xp(&self, s: &str, d: &str) -> Xp {
        self.xp.get(&(s.to_string(), d.to_string())).copied().unwrap_or(Xp { on: false, db: 0.0 })
    }
    fn json(&self) -> Value {
        let xp: Map<String, Value> = SOURCES
            .iter()
            .flat_map(|s| DESTS.iter().map(move |d| (*s, *d)))
            .map(|(s, d)| { let x = self.xp(s, d); (format!("{s}>{d}"), json!({"on": x.on, "db": x.db})) })
            .collect();
        let rx: Map<String, Value> = RX
            .iter()
            .map(|k| (k.to_string(), json!({"flow": self.rx.get(*k).cloned().unwrap_or_default(), "label": self.labels.get(*k).cloned().unwrap_or_default()})))
            .collect();
        let m = |p: &BTreeMap<String, f64>, keys: &[&str]| keys.iter().map(|k| (k.to_string(), json!(dbfs(*p.get(*k).unwrap_or(&0.0))))).collect::<Map<String, Value>>();
        json!({
            "sources": SOURCES, "dests": DESTS, "rx_slots": RX, "hw_inputs": hw_inputs(),
            "rx": rx, "op_talk": self.op_talk, "prod_talk": self.prod_talk, "slate": self.slate,
            "threshold_db": self.threshold_db, "level_db": self.level_db, "gr_db": (self.gr_db * 10.0).round() / 10.0,
            "xp": xp,
            "ifb_inputs": IFB_BUSES.iter().chain(SOURCES.iter()).collect::<Vec<_>>(),
            "ifb": self.ifb.iter().enumerate().map(|(i, f)| json!({"n": i + 1, "bus": f.order[0], "order": f.order, "depth_db": f.depth_db,
                "open": f.hold.iter().map(|h| *h > 0.0).collect::<Vec<_>>(), "live": f.live.map(|j| j + 1), "keyed": f.live.is_some(),
                "flow": flow_id(&format!("ifb{}", i + 1)), "dbfs": dbfs(self.ifb_peak[i])})).collect::<Vec<_>>(),
            "stn": self.stn.iter().enumerate().map(|(i, t)| json!({"n": i + 1, "mic": t.mic, "talkback": t.talkback, "open": t.open(),
                "spk_db": t.spk_db, "hs_l_db": t.hs_l_db, "hs_r_db": t.hs_r_db, "flow": flow_id(&format!("stn{}", i + 1)), "dbfs": dbfs(t.peak)})).collect::<Vec<_>>(),
            "src_dbfs": m(&self.src_peak, &SOURCES), "dst_dbfs": m(&self.dst_peak, &DESTS),
            "router": ROUTER.iter().map(|(k, f)| (k.to_string(), json!(f))).collect::<Map<String, Value>>(),
            "flows": DESTS.iter().map(|d| (d.to_string(), json!(flow_id(d)))).collect::<Map<String, Value>>(),
            "error": self.errors.join("; "),
        })
    }
}

pub fn status() -> Value {
    lock(state()).json()
}

fn f(d: &Value, lo: f64, hi: f64, what: &str) -> Result<f64, String> {
    d.as_f64().map(|v| v.clamp(lo, hi)).ok_or(format!("{what} must be a number"))
}

pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let mut g = lock(state());
    if let Some(Value::Object(rx)) = d.get("rx") {
        for (k, v) in rx {
            if !RX.contains(&k.as_str()) {
                return Err(format!("no receiver '{k}' ({})", RX.join(", ")));
            }
            let v = v.as_str().unwrap_or_default().trim().to_string();
            if v.starts_with("wbs-coms-") {
                return Err("a COMS receiver cannot take a COMS output (it would feed back)".into());
            }
            g.rx.insert(k.clone(), v);
            g.labels.remove(k);
        }
        g.dirty = true;
    }
    for (k, slot) in [("op_talk", 0), ("prod_talk", 1), ("slate", 2)] {
        if let Some(v) = d.get(k) {
            let b = wbs_pyshim::truthy(v);
            match slot { 0 => g.op_talk = b, 1 => g.prod_talk = b, _ => g.slate = b }
        }
    }
    if let Some(v) = d.get("threshold_db") {
        g.threshold_db = f(v, -40.0, 0.0, "threshold_db")?;
    }
    if let Some(v) = d.get("level_db") {
        g.level_db = f(v, -20.0, 10.0, "level_db")?;
    }
    if let Some(Value::Object(x)) = d.get("xp") {
        let s = x.get("src").and_then(Value::as_str).unwrap_or_default().to_ascii_uppercase();
        let t = x.get("dst").and_then(Value::as_str).unwrap_or_default().to_ascii_uppercase();
        if !SOURCES.contains(&s.as_str()) || !DESTS.contains(&t.as_str()) {
            return Err(format!("xp needs src ({}) and dst ({})", SOURCES.join(", "), DESTS.join(", ")));
        }
        if s == t {
            return Err(format!("{s} cannot feed itself"));
        }
        let mut cur = g.xp(&s, &t);
        if let Some(v) = x.get("on") {
            cur.on = wbs_pyshim::truthy(v);
        }
        if let Some(v) = x.get("db") {
            cur.db = f(v, -60.0, 10.0, "db")?;
        }
        g.xp.insert((s, t), cur);
    }
    if let Some(v) = d.get("all") {
        // the M451's ALL key: the talk to every talk bus and the party bus at once
        let on = wbs_pyshim::truthy(v);
        for t in ["TB1", "TB2", "TB3", "TB4", "PARTY"] {
            let mut cur = g.xp("TALK", t);
            cur.on = on;
            g.xp.insert(("TALK".into(), t.into()), cur);
        }
    }
    if let Some(Value::Object(i)) = d.get("ifb") {
        let n = i.get("n").and_then(Value::as_u64).filter(|n| *n == 1 || *n == 2).ok_or("ifb.n must be 1 or 2")? as usize - 1;
        let input = |v: &Value| -> Result<String, String> {
            let s = v.as_str().unwrap_or_default().trim().to_ascii_uppercase();
            if ifb_input_ok(&s) { Ok(s) } else { Err(format!("an IFB input is TB1 … TB4, PARTY or a source ({}), or empty", SOURCES.join(", "))) }
        };
        if let Some(Value::Array(o)) = i.get("order") {
            let mut order: [String; IFB_ORDER] = Default::default();
            for (j, v) in o.iter().take(IFB_ORDER).enumerate() {
                order[j] = input(v)?;
            }
            g.ifb[n].order = order;
        }
        if let Some(v) = i.get("input") {
            let j = i.get("slot").and_then(Value::as_u64).filter(|j| (1..=IFB_ORDER as u64).contains(j)).ok_or(format!("ifb.slot must be 1 … {IFB_ORDER}"))? as usize - 1;
            g.ifb[n].order[j] = input(v)?;
        }
        if let Some(v) = i.get("bus") {
            g.ifb[n].order[0] = input(v)?;
        }
        if let Some(v) = i.get("depth_db") {
            g.ifb[n].depth_db = f(v, -40.0, 0.0, "depth_db")?;
        }
    }
    if let Some(Value::Object(t)) = d.get("stn") {
        let n = t.get("n").and_then(Value::as_u64).filter(|n| (1..=LINES as u64).contains(n)).ok_or(format!("stn.n must be 1 … {LINES}"))? as usize - 1;
        let st = &mut g.stn[n];
        if let Some(v) = t.get("mic") { st.mic = wbs_pyshim::truthy(v); }
        if let Some(v) = t.get("talkback") { st.talkback = wbs_pyshim::truthy(v); }
        if let Some(v) = t.get("spk_db") { st.spk_db = f(v, -60.0, 10.0, "spk_db")?; }
        if let Some(v) = t.get("hs_l_db") { st.hs_l_db = f(v, -60.0, 10.0, "hs_l_db")?; }
        if let Some(v) = t.get("hs_r_db") { st.hs_r_db = f(v, -60.0, 10.0, "hs_r_db")?; }
    }
    let v = g.json();
    drop(g);
    save();
    Ok(v)
}

/// One receiver: its reader (mono: the mean of its first two channels) and where it has been read to.
#[derive(Default)]
struct In {
    src: String,
    r: Option<Reader>,
    cursor: usize,
    /// a sound card input (`hw:<source>`): what parec has captured, mono, not yet taken
    hw: Option<Hw>,
}

/// A sound card input captured by parec (user, 2026-12-06: "it could be the windows sound card … or anything as a tx
/// input"): mono (the mean of two channels) at 48 kHz into a short queue the engine takes from.
struct Hw {
    q: Arc<Mutex<std::collections::VecDeque<f64>>>,
    child: std::process::Child,
}

impl Drop for Hw {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Hw {
    fn open(source: &str) -> Option<Hw> {
        use std::io::Read;
        let mut child = std::process::Command::new("parec")
            .args([format!("--device={source}"), "--format=s16le".into(), "--rate=48000".into(), "--channels=2".into(), "--latency-msec=20".into()])
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null())
            .spawn().ok()?;
        let mut out = child.stdout.take()?;
        let q: Arc<Mutex<std::collections::VecDeque<f64>>> = Arc::default();
        let w = q.clone();
        std::thread::Builder::new().name("coms-hw".into()).spawn(move || {
            let mut buf = [0u8; 1024];
            while out.read_exact(&mut buf).is_ok() {
                let mut q = lock(&w);
                for f in buf.chunks_exact(4) {
                    let l = i16::from_le_bytes([f[0], f[1]]) as f64 / 32768.0;
                    let r = i16::from_le_bytes([f[2], f[3]]) as f64 / 32768.0;
                    q.push_back((l + r) * 0.5);
                }
                // never more than 100 ms behind
                let over = q.len().saturating_sub(RATE as usize / 10);
                q.drain(..over);
            }
        }).ok()?;
        Some(Hw { q, child })
    }
}

/// The sound card inputs this machine has (PipeWire / PulseAudio sources that are not monitors or the TAP's own),
/// as receiver values `hw:<name>` with their descriptions.
pub fn hw_inputs() -> Vec<Value> {
    static CACHE: OnceLock<Mutex<(Instant, Vec<Value>)>> = OnceLock::new();
    let c = CACHE.get_or_init(|| Mutex::new((Instant::now() - Duration::from_secs(60), Vec::new())));
    let mut c = lock(c);
    if c.0.elapsed() < Duration::from_secs(5) {
        return c.1.clone();
    }
    let out = std::process::Command::new("pactl").args(["-f", "json", "list", "sources"]).output().ok();
    let list: Vec<Value> = out.and_then(|o| serde_json::from_slice(&o.stdout).ok()).unwrap_or_default();
    c.1 = list.iter().filter_map(|s| {
        let n = s.get("name")?.as_str()?;
        if n.ends_with(".monitor") || n.starts_with("wbs_") { return None; }
        let d = s.get("description").and_then(Value::as_str).unwrap_or(n);
        Some(json!({"id": format!("hw:{n}"), "label": d}))
    }).collect();
    c.0 = Instant::now();
    c.1.clone()
}

impl In {
    /// `n` samples, as many as it has (the rest silence); two channels kept apart when `stereo`.
    fn take(&mut self, n: usize, stereo: bool) -> [Vec<f64>; 2] {
        let mut out = [vec![0.0; n], vec![0.0; n]];
        if let Some(h) = &self.hw {
            let mut q = lock(&h.q);
            let a = q.len().min(n);
            for (i, v) in q.drain(..a).enumerate() {
                out[0][i] = v;
                out[1][i] = v;
            }
            return out;
        }
        let Some(r) = &self.r else { return out };
        let Some(head) = r.head() else {
            self.r = None;
            return out;
        };
        let len = r.len().max(1);
        let mut a = (head + len - self.cursor) % len;
        if a > MAX_BLOCK {
            self.cursor = (head + len - MAX_BLOCK) % len;
            a = MAX_BLOCK;
        }
        let a = a.min(n);
        if a == 0 {
            return out;
        }
        let c = r.read(self.cursor, a);
        self.cursor = (self.cursor + a) % len;
        let ch = c.len();
        for i in 0..a {
            let l = c.first().and_then(|v| v.get(i)).copied().unwrap_or(0.0) as f64;
            let rr = if ch > 1 { c[1].get(i).copied().unwrap_or(0.0) as f64 } else { l };
            if stereo {
                out[0][i] = l;
                out[1][i] = rr;
            } else {
                out[0][i] = (l + rr) * 0.5;
            }
        }
        out
    }
}

fn open(id: &str, label: &str, ch: usize) -> Arc<MxlFlow> {
    let e = engine();
    let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), &flow_id(id), label, RATE, ch, RATE as usize * RING_S, 256, "rack"));
    wbs_mxl::register_flow(f.clone());
    f
}

/// The engine: started once; clocked by this machine at 48 kHz.
pub fn start() {
    restore();
    std::thread::Builder::new().name("coms".into()).spawn(worker).ok();
}

fn worker() {
    let outs: Vec<Arc<MxlFlow>> = DESTS
        .iter()
        .map(|d| {
            let label = match *d { "PARTY" => "COMS Party Bus".to_string(), d if d.starts_with("TB") => format!("COMS Talk Bus {}", &d[2..]), d => format!("COMS Line {} Transmit", &d[4..]) };
            open(d, &label, 1)
        })
        .collect();
    let ifb_out = [open("ifb1", "COMS IFB 1", 2), open("ifb2", "COMS IFB 2", 2)];
    let stn_out: Vec<Arc<MxlFlow>> = (1..=LINES).map(|i| open(&format!("stn{i}"), &format!("M7886 Announcer {i} (speaker, headset L, R)"), 3)).collect();
    // each announcer's voice on its own (user, 2026-12-06: "all the announcers should feed this by default", the P160's
    // POD16s, apps/pods start): its line's receive while MIC ON is latched or TALKBACK held, wbs-coms-mic1 … 8
    let mic_out: Vec<Arc<MxlFlow>> = (1..=LINES).map(|i| open(&format!("mic{i}"), &format!("M7886 Announcer {i} Mic"), 1)).collect();
    wbs_log::info("coms", "COMS: talk buses, lines, party bus and IFBs transmitting");
    let mut ins: BTreeMap<&str, In> = RX.iter().map(|k| (*k, In::default())).collect();
    // the router's transmitters: always listened to (a missing one is silence, not an error)
    let mut rtr: Vec<In> = ROUTER.iter().map(|(_, f)| In { src: f.to_string(), ..In::default() }).collect();
    let mut clock = Instant::now();
    let mut tries = Instant::now() - Duration::from_secs(10);
    let (mut env, mut phase) = (0.0f64, 0.0f64);
    let (atk, rel) = (1.0 - (-1.0 / (0.001 * RATE as f64)).exp(), 1.0 - (-1.0 / (1.0 * RATE as f64)).exp());
    loop {
        std::thread::sleep(Duration::from_millis(5));
        // (re)open the receivers as they are set, every second
        {
            let mut g = lock(state());
            if g.dirty || tries.elapsed() >= Duration::from_secs(1) {
                g.dirty = false;
                tries = Instant::now();
                let mut errs = Vec::new();
                for k in RX {
                    let want = g.rx.get(k).cloned().unwrap_or_default();
                    let i = ins.get_mut(k).unwrap();
                    if i.src != want {
                        *i = In { src: want.clone(), ..In::default() };
                    }
                    if let Some(dev) = want.strip_prefix("hw:") {
                        if i.hw.is_none() {
                            match Hw::open(dev) {
                                Some(h) => { i.hw = Some(h); }
                                None => errs.push(format!("{k}: {dev}: no parec")),
                            }
                        }
                        let label = hw_inputs().iter().find(|x| x["id"] == want.as_str()).and_then(|x| x["label"].as_str().map(String::from)).unwrap_or_else(|| dev.to_string());
                        g.labels.insert(k.to_string(), label);
                    } else if !want.is_empty() && i.r.is_none() {
                        match Reader::open(&want) {
                            Some(r) => {
                                i.cursor = r.head().unwrap_or(0);
                                if r.rate() != RATE {
                                    errs.push(format!("{k}: {} Hz (COMS runs at {RATE})", r.rate()));
                                }
                                g.labels.insert(k.to_string(), r.label());
                                i.r = Some(r);
                            }
                            None => errs.push(format!("{k}: {want} not found")),
                        }
                    }
                }
                g.errors = errs;
                for i in rtr.iter_mut().filter(|i| i.r.is_none()) {
                    if let Some(r) = Reader::open(&i.src) {
                        i.cursor = r.head().unwrap_or(0);
                        i.r = Some(r);
                    }
                }
            }
        }
        let n = ((clock.elapsed().as_secs_f64() * RATE as f64) as usize).min(MAX_BLOCK);
        if n == 0 {
            continue;
        }
        clock += Duration::from_secs_f64(n as f64 / RATE as f64);
        let mut take = |k: &str, st: bool| ins.get_mut(k).unwrap().take(n, st);
        let (op, prod, pgm) = (take("op", false), take("prod", false), take("program", false));
        let mut lines: Vec<[Vec<f64>; 2]> = (1..=LINES).map(|i| take(&format!("line{i}"), false)).collect();
        let ifb_pgm = [take("ifb1", true), take("ifb2", true)];
        let cues: Vec<[Vec<f64>; 2]> = (1..=LINES).map(|i| take(&format!("cue{i}"), false)).collect();
        let routed: Vec<Vec<f64>> = rtr.iter_mut().map(|i| { let [m, _] = i.take(n, false); m }).collect();

        let mut g = lock(state());
        // each station's mic: the line's receive heard only while MIC ON is latched or TALKBACK held
        for (l, t) in lines.iter_mut().zip(g.stn.iter()) {
            if !t.open() { l[0].fill(0.0); }
        }
        for (o, l) in mic_out.iter().zip(lines.iter()) {
            wbs_mxl::write_planar(o, &[l[0].clone()]);
        }
        // the M451: the talking mics, the compressor, the level, the slate
        let (thr, lvl) = (g.threshold_db, lin(g.level_db));
        let mut talk = vec![0.0f64; n];
        let mut gr_max = 0.0f64;
        for i in 0..n {
            let mut v = 0.0;
            if g.op_talk { v += op[0][i]; }
            if g.prod_talk { v += prod[0][i]; }
            let a = v.abs();
            env += (a - env) * if a > env { atk } else { rel };
            let over = 20.0 * env.max(1e-9).log10() - thr;
            let gr = if over > 0.0 { (over * (1.0 - 1.0 / 5.0)).min(30.0) } else { 0.0 };
            gr_max = gr_max.max(gr);
            let mut s = v * lin(-gr) * lvl;
            if g.slate {
                phase = (phase + SLATE_HZ / RATE as f64) % 1.0;
                s += lin(SLATE_DBFS) * (std::f64::consts::TAU * phase).sin();
            }
            talk[i] = s;
        }
        g.gr_db = gr_max;
        let src: BTreeMap<&str, &Vec<f64>> = [("TALK", &talk), ("PROGRAM", &pgm[0])].into_iter()
            .chain(SOURCES[2..2 + LINES].iter().zip(&lines).map(|(k, l)| (*k, &l[0])))
            .chain(ROUTER.iter().zip(&routed).map(|((k, _), v)| (*k, v))).collect();
        let peak = |v: &[f64]| v.iter().fold(0.0f64, |m, x| m.max(x.abs()));
        for (k, v) in &src {
            g.src_peak.insert(k.to_string(), peak(v));
        }
        // every destination: its crosspoints, each at its send level
        let mut mix: BTreeMap<&str, Vec<f64>> = DESTS.iter().map(|d| (*d, vec![0.0; n])).collect();
        for d in DESTS {
            for s in SOURCES {
                let x = g.xp(s, d);
                if !x.on || s == d {
                    continue;
                }
                let k = lin(x.db);
                // a line's own CUE input, when it has one, in place of PROGRAM
                let own_cue = (s == "PROGRAM" && d.starts_with("LINE"))
                    .then(|| d[4..].parse::<usize>().ok()).flatten()
                    .filter(|i| g.rx.get(&format!("cue{i}")).is_some_and(|f| !f.is_empty()))
                    .map(|i| &cues[i - 1][0]);
                let m = mix.get_mut(d).unwrap();
                for (o, v) in m.iter_mut().zip(own_cue.unwrap_or(src[s]).iter()) {
                    *o += k * v;
                }
            }
        }
        // the party line: a line on it hears the party less its own voice (mix-minus)
        let party = mix["PARTY"].clone();
        for l in &SOURCES[2..2 + LINES] {
            let x = g.xp(l, "PARTY");
            if !x.on {
                continue;
            }
            let k = lin(x.db);
            let own = src[l].clone();
            let m = mix.get_mut(l).unwrap();
            for i in 0..n {
                m[i] += party[i] - k * own[i];
            }
        }
        for (j, d) in DESTS.iter().enumerate() {
            g.dst_peak.insert(d.to_string(), peak(&mix[d]));
            wbs_mxl::write_planar(&outs[j], &[mix[d].clone()]);
        }
        // each station hears its line's transmit: the speaker and the headset sides at their levels
        for (i, o) in stn_out.iter().enumerate() {
            let line = &mix[DESTS[4 + i]];
            let t = g.stn[i];
            let out: Vec<Vec<f64>> = [t.spk_db, t.hs_l_db, t.hs_r_db].iter().map(|db| { let k = lin(*db); line.iter().map(|v| v * k).collect() }).collect();
            g.stn[i].peak = out.iter().map(|c| peak(c)).fold(0.0, f64::max);
            wbs_mxl::write_planar(o, &out);
        }
        // the IFBs: each input of the order a gate, open while it talks; the first open one is heard over the
        // program, which is lowered while any is
        let (down, up) = (1.0 / (0.01 * RATE as f64), 1.0 / (0.5 * RATE as f64));
        let silent = vec![0.0f64; n];
        for k in 0..2 {
            let low = lin(g.ifb[k].depth_db);
            let sigs: Vec<&Vec<f64>> = g.ifb[k].order.iter().map(|o| {
                let o = o.as_str();
                if IFB_BUSES.contains(&o) { &mix[o] } else { src.get(o).copied().unwrap_or(&silent) }
            }).collect();
            let hot: Vec<bool> = sigs.iter().map(|v| peak(v) > lin(IFB_KEY_DBFS)).collect();
            let f = &mut g.ifb[k];
            for j in 0..IFB_ORDER {
                f.hold[j] = if hot[j] && !f.order[j].is_empty() { IFB_HOLD_S * RATE as f64 } else { (f.hold[j] - n as f64).max(0.0) };
            }
            f.live = (0..IFB_ORDER).find(|j| f.hold[*j] > 0.0);
            let talk: &Vec<f64> = f.live.map(|j| sigs[j]).unwrap_or(&silent);
            let target = if f.live.is_some() { low } else { 1.0 };
            let mut out = [vec![0.0; n], vec![0.0; n]];
            for i in 0..n {
                f.g = if f.g > target { (f.g - down).max(target) } else { (f.g + up).min(target) };
                for c in 0..2 {
                    out[c][i] = ifb_pgm[k][c][i] * f.g + talk[i];
                }
            }
            g.ifb_peak[k] = peak(&out[0]).max(peak(&out[1]));
            wbs_mxl::write_planar(&ifb_out[k], &out);
        }
    }
}

fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("coms.json")
}

fn save() {
    if cfg!(test) {
        return; // the tests leave the saved rack alone
    }
    let g = lock(state());
    let xp: Map<String, Value> = g.xp.iter().map(|((s, d), x)| (format!("{s}>{d}"), json!({"on": x.on, "db": x.db}))).collect();
    let v = json!({
        "rx": g.rx, "threshold_db": g.threshold_db, "level_db": g.level_db, "xp": xp,
        "ifb": g.ifb.iter().map(|f| json!({"order": f.order, "depth_db": f.depth_db})).collect::<Vec<_>>(),
        "stn": g.stn.iter().map(|t| json!({"mic": t.mic, "spk_db": t.spk_db, "hs_l_db": t.hs_l_db, "hs_r_db": t.hs_r_db})).collect::<Vec<_>>(),
    });
    drop(g);
    if let Err(e) = std::fs::write(file(), serde_json::to_string_pretty(&v).unwrap_or_default()) {
        wbs_log::warn("coms", &format!("could not save {}: {e}", file().display()));
    }
}

fn restore() {
    let Ok(text) = std::fs::read_to_string(file()) else { return };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return };
    let mut g = lock(state());
    if let Some(Value::Object(rx)) = v.get("rx") {
        for (k, f) in rx {
            if RX.contains(&k.as_str()) {
                g.rx.insert(k.clone(), f.as_str().unwrap_or_default().to_string());
            }
        }
    }
    if let Some(t) = v.get("threshold_db").and_then(Value::as_f64) { g.threshold_db = t.clamp(-40.0, 0.0); }
    if let Some(t) = v.get("level_db").and_then(Value::as_f64) { g.level_db = t.clamp(-20.0, 10.0); }
    if let Some(Value::Object(xp)) = v.get("xp") {
        for (k, x) in xp {
            let Some((s, d)) = k.split_once('>') else { continue };
            if SOURCES.contains(&s) && DESTS.contains(&d) {
                let on = x.get("on").and_then(Value::as_bool).unwrap_or(false);
                let db = x.get("db").and_then(Value::as_f64).unwrap_or(0.0).clamp(-60.0, 10.0);
                g.xp.insert((s.into(), d.into()), Xp { on, db });
            }
        }
    }
    if let Some(Value::Array(ifb)) = v.get("ifb") {
        for (i, f) in ifb.iter().take(2).enumerate() {
            if let Some(Value::Array(o)) = f.get("order") {
                for (j, v) in o.iter().take(IFB_ORDER).enumerate() {
                    let s = v.as_str().unwrap_or_default().to_string();
                    if ifb_input_ok(&s) { g.ifb[i].order[j] = s; }
                }
            } else if let Some(b) = f.get("bus").and_then(Value::as_str).filter(|b| ifb_input_ok(b)) {
                g.ifb[i].order = ifb_default(b);
            }
            if let Some(d) = f.get("depth_db").and_then(Value::as_f64) { g.ifb[i].depth_db = d.clamp(-40.0, 0.0); }
        }
    }
    if let Some(Value::Array(st)) = v.get("stn") {
        for (i, t) in st.iter().take(LINES).enumerate() {
            let s = &mut g.stn[i];
            if let Some(b) = t.get("mic").and_then(Value::as_bool) { s.mic = b; }
            for (k, x) in [("spk_db", &mut s.spk_db), ("hs_l_db", &mut s.hs_l_db), ("hs_r_db", &mut s.hs_r_db)] {
                if let Some(d) = t.get(k).and_then(Value::as_f64) { *x = d.clamp(-60.0, 10.0); }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crosspoints_and_keys() {
        let mut d = Map::new();
        d.insert("xp".into(), json!({"src": "talk", "dst": "tb3", "on": true, "db": -6}));
        let v = post(&d).unwrap();
        assert_eq!(v["xp"]["TALK>TB3"], json!({"on": true, "db": -6.0}));
        let mut d = Map::new();
        d.insert("all".into(), json!(true));
        let v = post(&d).unwrap();
        for t in ["TB1", "TB2", "TB3", "TB4", "PARTY"] {
            assert_eq!(v["xp"][format!("TALK>{t}")]["on"], json!(true));
        }
        let mut d = Map::new();
        d.insert("xp".into(), json!({"src": "LINE1", "dst": "LINE1", "on": true}));
        assert!(post(&d).is_err(), "a line cannot feed itself");
        let mut d = Map::new();
        d.insert("xp".into(), json!({"src": "LINE8", "dst": "PARTY", "on": true}));
        assert_eq!(post(&d).unwrap()["xp"]["LINE8>PARTY"]["on"], json!(true), "eight coms lines");
        let mut d = Map::new();
        d.insert("rx".into(), json!({"op": "wbs-coms-tb1"}));
        assert!(post(&d).is_err(), "no feedback through a COMS output");
    }

    #[test]
    fn ifb_interrupt_order() {
        let mut d = Map::new();
        d.insert("ifb".into(), json!({"n": 2, "order": ["line3", "TB1", "", "PARTY", "MXL67-2"]}));
        let v = post(&d).unwrap();
        assert_eq!(v["ifb"][1]["order"], json!(["LINE3", "TB1", "", "PARTY", "MXL67-2"]));
        assert_eq!(v["ifb"][1]["bus"], json!("LINE3"), "bus is the first of the order");
        let mut d = Map::new();
        d.insert("ifb".into(), json!({"n": 2, "slot": 3, "input": "TB4"}));
        assert_eq!(post(&d).unwrap()["ifb"][1]["order"][2], json!("TB4"));
        let mut d = Map::new();
        d.insert("ifb".into(), json!({"n": 2, "slot": 6, "input": "TB4"}));
        assert!(post(&d).is_err(), "five inputs");
        let mut d = Map::new();
        d.insert("ifb".into(), json!({"n": 1, "slot": 1, "input": "nowhere"}));
        assert!(post(&d).is_err(), "only buses and sources");
        assert_eq!(ifb_default("TB2"), ["TB2", "TB1", "TB3", "TB4", "PARTY"].map(String::from));
    }

    #[test]
    fn m7880_station() {
        let mut d = Map::new();
        d.insert("stn".into(), json!({"n": 5, "mic": false, "spk_db": -6, "hs_l_db": 20}));
        let v = post(&d).unwrap();
        let t = &v["stn"][4];
        assert_eq!((t["mic"].clone(), t["open"].clone()), (json!(false), json!(false)), "MIC OFF shuts the line's mic");
        assert_eq!(t["hs_l_db"], json!(10.0), "levels top out at +10");
        assert_eq!(t["flow"], json!("wbs-coms-stn5"));
        let mut d = Map::new();
        d.insert("stn".into(), json!({"n": 5, "talkback": true}));
        assert_eq!(post(&d).unwrap()["stn"][4]["open"], json!(true), "TALKBACK holds it open");
        let mut d = Map::new();
        d.insert("stn".into(), json!({"n": 9}));
        assert!(post(&d).is_err(), "eight stations");
    }
}
