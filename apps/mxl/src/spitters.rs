// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Bit Spitter's own flows: 1, 2, 4, 8 and 16 channels (`wbs-flow-bit-spitter-<n>`),
//! and the odd rates (`VARIANTS`): 8 ch at 44.1 kHz, 4 ch at 88.2 kHz and 4 ch at 96 kHz
//! (`wbs-flow-bit-spitter-<key>`, key "8-44k1" …, /api/bitspitter/<key>),
//! each a bank of ABS-1 pairs (Generators crate, `spitter8::SpitterBank`) written straight
//! into its MXL flow in the engine's domain. Every pair has its own source, level, tone,
//! channel B and line fault. Each flow has its own AES67 transmitter (aes67, the Bit
//! Spitter set), where the flow itself can be made GOOD, BAD or UGLY.
//!
//! Control: GET /api/bitspitters (all five), GET / POST /api/bitspitter/<n> (plugin.rs);
//! /api/bitspitter8 is /api/bitspitter/8.
//!   {"active": bool, "pairs": [{"pattern", "level_db", "tone_hz", "ch_b", "fault"} × pairs]}
//! A POST merges: any field may be left out, and `pairs` may be shorter than the flow's
//! pairs or hold null for a pair left as it is.
//!
//! The flows are created when the engine starts (or on the first POST) so they are listed
//! with the engine's own flows; a flow's synth only runs while it is active.

use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use wbs_common as util;
use wbs_generators::spitter8::{pairs_for, Pair8, SpitterBank, SIZES};

use super::{
    clock_position, current_tai_ns, py_max, py_min, py_round, seq_max, seq_min, sleep_until, MxlFlow, CLOCK_SLIP_MAX_S,
    NUM_BINS,
};

/// The flow of the `n`-channel spitter.
pub fn flow_id(n: usize) -> String {
    format!("wbs-flow-bit-spitter-{n}")
}

/// Its label: "ABS-1 Bit Spitter (8 ch)".
pub fn label(n: usize) -> String {
    format!("ABS-1 Bit Spitter ({n} ch)")
}

/// The odd-rate spitters: (key, channels, rate). Each fits one 1500-byte packet per
/// ~1 ms (48 frames at 44.1 kHz, 96 at 88.2 and 96 kHz).
pub const VARIANTS: [(&str, usize, u32); 3] = [("8-44k1", 8, 44100), ("4-88k2", 4, 88200), ("4-96k", 4, 96000)];

/// The flow of a spitter by key ("8" or "8-44k1").
pub fn flow_id_of(key: &str) -> String {
    format!("wbs-flow-bit-spitter-{key}")
}

/// "ABS-1 Bit Spitter (8 ch, 44.1 kHz)".
fn variant_label(channels: usize, rate: u32) -> String {
    let k = rate as f64 / 1000.0;
    format!("ABS-1 Bit Spitter ({channels} ch, {} kHz)", if k.fract() == 0.0 { format!("{k:.0}") } else { format!("{k}") })
}
const SAMPLE_RATE: u32 = 48000;
const QUANTUM: usize = 256;
const RING_SECONDS: usize = 10; // like the engine's other flows

pub(crate) const PATTERNS: [&str; 8] = ["sweep", "tone", "pink", "white", "brown", "walk1s", "prbs", "minmax"];
const CH_B: [&str; 4] = ["same", "cycle", "invert", "off"];
const FAULTS: [&str; 8] = ["clean", "noise", "badeq", "jitter", "drop", "slip", "biphase", "noclock"];

struct State {
    active: bool,
    pairs: Vec<Pair8>,
}

/// One spitter and its flow.
pub struct SpitterOut {
    /// "8", or a variant key ("8-44k1").
    key: String,
    channels: usize,
    rate: u32,
    pub(crate) flow: Arc<MxlFlow>,
    state: Mutex<State>,
    run: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
}

static OUTS: OnceLock<Vec<Arc<SpitterOut>>> = OnceLock::new();

/// The process-wide spitters (one per size), their flows under the engine's base and domain.
fn outs_for(base: &str, domain_id: &str) -> &'static [Arc<SpitterOut>] {
    OUTS.get_or_init(|| {
        SIZES
            .iter()
            .map(|&n| SpitterOut::new(base, domain_id, n))
            .chain(VARIANTS.iter().map(|&(k, n, r)| SpitterOut::new_at(base, domain_id, k, n, r)))
            .collect()
    })
}

fn outs() -> &'static [Arc<SpitterOut>] {
    let e = super::engine();
    outs_for(&e.shm_base_dir(), &e.domain_id())
}

fn out(key: &str) -> Result<&'static Arc<SpitterOut>, String> {
    outs().iter().find(|o| o.key == key).ok_or_else(|| {
        let v: Vec<&str> = VARIANTS.iter().map(|v| v.0).collect();
        format!("no Bit Spitter {key} (sizes: 1, 2, 4, 8, 16; rates: {})", v.join(", "))
    })
}

/// Hook: the flows, once they exist (engine lookups, flow lists, rings).
pub fn live_flows() -> Vec<Arc<MxlFlow>> {
    let mut v: Vec<Arc<MxlFlow>> = OUTS.get().map(|v| v.iter().map(|o| o.flow.clone()).collect()).unwrap_or_default();
    v.extend(super::arpeggio::live_flow());
    v.extend(super::batch::live_flows());
    v.extend(super::registered_flows());
    v
}

/// Hook: the engine started. Make the flows and play on the spitters that were active.
pub fn on_engine_start(base: &str, domain_id: &str) {
    super::arpeggio::on_engine_start(base, domain_id);
    super::batch::on_engine_start(base, domain_id);
    for o in outs_for(base, domain_id) {
        o.flow.ensure_open();
        if o.state.lock().unwrap().active {
            o.clone().start_worker();
        }
    }
}

/// Would this POST body (arpeggio or Bit Spitter) start a synth? Only `active: true`.
pub fn would_start(body: &Map<String, Value>) -> bool {
    body.get("active").and_then(Value::as_bool) == Some(true)
}

/// The install profile switched transmit: off stops every synth (arpeggio and Bit Spitters, `active` kept), on plays
/// again the ones left active.
pub fn on_transmit(allowed: bool) {
    super::arpeggio::on_transmit(allowed);
    for o in OUTS.get().map(|v| v.as_slice()).unwrap_or_default() {
        if !allowed {
            o.stop_worker();
            o.flow.clear();
        } else if o.state.lock().unwrap().active {
            o.flow.ensure_open();
            o.clone().start_worker();
        }
    }
}

/// Hook: the engine stopped. The synths stop; `active` is kept for the next start.
pub fn on_engine_stop() {
    super::arpeggio::on_engine_stop();
    super::batch::on_engine_stop();
    for o in OUTS.get().map(|v| v.as_slice()).unwrap_or_default() {
        o.stop_worker();
        o.flow.close();
    }
}

/// GET /api/bitspitters
pub fn status_all() -> Value {
    // "spitters" stays the 48 kHz sizes (panels key them by channel count); the odd rates
    // are listed apart.
    let (sizes, odd): (Vec<_>, Vec<_>) = outs().iter().partition(|o| o.rate == SAMPLE_RATE && o.key == o.channels.to_string());
    json!({
        "sizes": SIZES,
        "spitters": sizes.iter().map(|o| o.status()).collect::<Vec<_>>(),
        "variants": odd.iter().map(|o| o.status()).collect::<Vec<_>>(),
    })
}

/// GET /api/bitspitter/<key>
pub fn status(key: &str) -> Result<Value, String> {
    Ok(out(key)?.status())
}

/// POST /api/bitspitter/<key>
pub fn post(key: &str, body: &Map<String, Value>) -> Result<Value, String> {
    let o = out(key)?;
    o.apply(body)?;
    Ok(o.status())
}

impl SpitterOut {
    fn new(base: &str, domain_id: &str, channels: usize) -> Arc<SpitterOut> {
        Self::build(base, domain_id, channels.to_string(), &flow_id(channels), &label(channels), channels, SAMPLE_RATE, RING_SECONDS, None)
    }

    fn new_at(base: &str, domain_id: &str, key: &str, channels: usize, rate: u32) -> Arc<SpitterOut> {
        Self::build(base, domain_id, key.to_string(), &flow_id_of(key), &variant_label(channels, rate), channels, rate, RING_SECONDS, None)
    }

    /// Any spitter: its own flow id, label, ring length (seconds) and first settings
    /// (None: every pair at the default). The batch (batch.rs) makes its flows this way.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build(
        base: &str, domain_id: &str, key: String, flow_id: &str, label: &str, channels: usize, rate: u32, ring_s: usize, pairs: Option<Vec<Pair8>>,
    ) -> Arc<SpitterOut> {
        Arc::new(SpitterOut {
            flow: Arc::new(MxlFlow::new(base, domain_id, flow_id, label, rate, channels, rate as usize * ring_s, QUANTUM, "generator")),
            key,
            channels,
            rate,
            state: Mutex::new(State { active: false, pairs: pairs.unwrap_or_else(|| vec![Pair8::default(); pairs_for(channels)]) }),
            run: AtomicBool::new(false),
            thread: Mutex::new(None),
        })
    }

    pub(crate) fn running(&self) -> bool {
        self.thread.lock().unwrap().as_ref().map(|h| !h.is_finished()).unwrap_or(false)
    }

    pub(crate) fn status(&self) -> Value {
        let st = self.state.lock().unwrap();
        json!({
            "active": st.active,
            "running": self.running(),
            "refused": wbs_common::profile::refuse_transmit(),
            "flow_id": self.flow.flow_id,
            "label": self.flow.label,
            "key": self.key,
            "channel_count": self.channels,
            "sample_rate": self.rate,
            "pairs": st.pairs.iter().map(pair_json).collect::<Vec<_>>(),
        })
    }

    /// Merge a POST body into the settings, then start / stop the synth.
    pub(crate) fn apply(self: &Arc<Self>, body: &Map<String, Value>) -> Result<(), String> {
        let active = {
            let mut st = self.state.lock().unwrap();
            let mut pairs = st.pairs.clone();
            match body.get("pairs") {
                None | Some(Value::Null) => {}
                Some(Value::Array(a)) => {
                    if a.len() > pairs.len() {
                        return Err(format!("pairs: at most {}", pairs.len()));
                    }
                    for (i, v) in a.iter().enumerate() {
                        match v {
                            Value::Null => {}
                            Value::Object(m) => merge_pair(&mut pairs[i], m).map_err(|e| format!("pairs[{i}].{e}"))?,
                            _ => return Err(format!("pairs[{i}]: not an object")),
                        }
                    }
                }
                Some(_) => return Err("pairs: not a list".into()),
            }
            match body.get("active") {
                None | Some(Value::Null) => {}
                Some(Value::Bool(b)) => st.active = *b,
                Some(_) => return Err("active: not true / false".into()),
            }
            st.pairs = pairs;
            st.active
        };
        if active {
            self.flow.ensure_open();
            self.clone().start_worker();
        } else if self.running() {
            self.stop_worker();
            self.flow.clear();
        }
        Ok(())
    }

    pub(crate) fn start_worker(self: Arc<Self>) {
        // the install profile's backstop (restores and wake() included): `active` is kept, played when allowed
        if wbs_common::profile::refuse_transmit().is_some() {
            return;
        }
        let mut slot = self.thread.lock().unwrap();
        if slot.as_ref().map(|h| !h.is_finished()).unwrap_or(false) {
            return;
        }
        self.run.store(true, Ordering::Release);
        let me = self.clone();
        *slot = Some(std::thread::spawn(move || me.worker()));
    }

    pub(crate) fn stop_worker(&self) {
        self.run.store(false, Ordering::Release);
        let h = self.thread.lock().unwrap().take();
        if let Some(h) = h {
            let _ = h.join();
        }
    }

    fn worker(&self) {
        let mut pairs = self.state.lock().unwrap().pairs.clone();
        let mut synth = SpitterBank::new(&pairs, self.channels, self.rate as f64);
        let mut buf: Vec<Vec<f64>> = Vec::new();
        let interval = QUANTUM as f64 / self.rate as f64;
        let mut start = Instant::now();
        let mut k = 0u64;
        while self.run.load(Ordering::Acquire) && !util::is_shutting_down() {
            {
                let st = self.state.lock().unwrap();
                for (i, p) in st.pairs.iter().enumerate() {
                    if *p != pairs[i] {
                        synth.set_pair(i, p);
                        pairs[i] = p.clone();
                    }
                }
            }
            synth.fill(&mut buf, QUANTUM);
            write_planar(&self.flow, &buf);
            self.flow.meter_read(4800);
            k += 1;
            sleep_until(&mut start, &mut k, interval);
        }
    }
}

fn pair_json(p: &Pair8) -> Value {
    json!({
        "pattern": p.pattern,
        "level_db": p.level_db,
        "tone_hz": p.tone_hz,
        "ch_b": p.ch_b,
        "fault": p.fault,
    })
}

fn merge_pair(p: &mut Pair8, m: &Map<String, Value>) -> Result<(), String> {
    let pick = |k: &str, allowed: &[&str]| -> Result<Option<String>, String> {
        match m.get(k) {
            None => Ok(None),
            Some(Value::String(s)) if allowed.contains(&s.as_str()) => Ok(Some(s.clone())),
            Some(v) => Err(format!("{k}: {v} is not one of {}", allowed.join(" | "))),
        }
    };
    if let Some(s) = pick("pattern", &PATTERNS)? {
        p.pattern = s;
    }
    if let Some(s) = pick("ch_b", &CH_B)? {
        p.ch_b = s;
    }
    if let Some(s) = pick("fault", &FAULTS)? {
        p.fault = s;
    }
    match m.get("level_db") {
        None => {}
        Some(Value::Null) => p.level_db = None,
        Some(v) => p.level_db = Some(v.as_f64().ok_or("level_db: not a number or null")?.clamp(-100.0, 0.0)),
    }
    if let Some(v) = m.get("tone_hz") {
        p.tone_hz = v.as_f64().ok_or("tone_hz: not a number")?.clamp(10.0, 20_000.0);
    }
    Ok(())
}

/// `MxlFlow::write_frames` for any number of channels: planar samples into the ring,
/// the first two channels into the waveform bins (a 1-channel flow: its channel in both),
/// then the write head and the header.
pub(crate) fn write_planar(flow: &MxlFlow, chans: &[Vec<f64>]) {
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

/// The pattern's words on the panel.
pub(crate) fn pattern_words(p: &Pair8) -> String {
    match p.pattern.as_str() {
        "sweep" => "Sweep 20 Hz-20 kHz".into(),
        "tone" => format!("Tone {} Hz", p.tone_hz),
        "pink" => "Pink noise".into(),
        "white" => "White noise".into(),
        "brown" => "Brown noise".into(),
        "walk1s" => "Walking 1s".into(),
        "prbs" => "PRBS-15".into(),
        "minmax" => "Min/Max".into(),
        o => o.to_string(),
    }
}

pub(crate) fn fault_words(f: &str) -> &str {
    match f {
        "clean" => "Clean",
        "noise" => "Noise",
        "badeq" => "Bad EQ",
        "jitter" => "Jitter",
        "drop" => "Dropouts",
        "slip" => "Slips",
        "biphase" => "Bi-phase",
        "noclock" => "No clock",
        o => o,
    }
}

/// A spitter's flow described pair by pair: A and B of each AES pair, with its pattern, level,
/// channel B and line fault (the SDP's a=label / a=track-name / a=i / a=synth-info).
pub(crate) fn describe_pairs(source: String, channels: usize, pairs: &[Pair8]) -> wbs_plugin::services::FlowDesc {
    use wbs_plugin::services::{ChannelDesc, FlowDesc};
    let slug = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' }).collect::<String>();
    let mut chans = Vec::new();
    for ch in 0..channels {
        let Some(p) = pairs.get(ch / 2) else { break };
        let (a, b) = (2 * (ch / 2) + 1, 2 * (ch / 2) + 2);
        let side = if channels == 1 { "" } else if ch % 2 == 0 { " A" } else { " B" };
        let pair = if channels == 1 { "AES 1".to_string() } else { format!("AES {a}/{b}") };
        let level = p.level_db.map(|l| format!("{l} dBFS")).unwrap_or_else(|| "Off".into());
        let b_words = match p.ch_b.as_str() {
            "same" => "same as A",
            "cycle" => "cycle",
            "invert" => "Ø 180°",
            "off" => "muted",
            o => o,
        };
        let what = pattern_words(p);
        let mut info = if p.level_db.is_none() { format!("{what}, level Off") } else { format!("{what} at {level}") };
        if ch % 2 == 1 {
            info.push_str(&format!(", channel B {b_words}"));
        }
        info.push_str(&format!(", line fault {}", fault_words(&p.fault)));
        chans.push(ChannelDesc {
            label: format!("{pair}{side}"),
            track: slug(&format!("{pair}{side} {}", p.pattern)).replace("__", "_"),
            info,
            params: format!(
                "Pattern={}; Level={}; Tone={} Hz; ChB={}; Fault={}",
                p.pattern, level, p.tone_hz, p.ch_b, p.fault
            ),
        });
    }
    let faults: Vec<&str> = pairs.iter().map(|p| p.fault.as_str()).collect();
    let fault = if faults.iter().all(|f| *f == faults[0]) {
        faults.first().map(|f| fault_words(f).to_string()).unwrap_or_default()
    } else {
        pairs.iter().enumerate().filter(|(_, p)| p.fault != "clean").map(|(i, p)| format!("{} on AES {}/{}", fault_words(&p.fault), 2 * i + 1, 2 * i + 2)).collect::<Vec<_>>().join(", ")
    };
    FlowDesc { source, fault, channels: chans }
}

/// The spitter that writes `flow_id`, described (None: not a spitter flow).
/// A transmitter of this spitter's flow was switched on: start the synth if it is off (the kit test found a
/// "running" Bit Spitter transmitter sending nothing behind a stopped synth).
pub fn wake(flow_id: &str) {
    let Some(o) = OUTS.get().and_then(|v| v.iter().find(|o| o.flow.flow_id == flow_id)) else { return };
    let mut on = Map::new();
    on.insert("active".into(), Value::Bool(true));
    if let Err(e) = o.apply(&on) {
        eprintln!("[SPITTER] {flow_id}: could not start for its transmitter: {e}");
    }
}

pub fn describe(flow_id: &str) -> Option<wbs_plugin::services::FlowDesc> {
    let o = OUTS.get()?.iter().find(|o| o.flow.flow_id == flow_id)?;
    o.describe()
}

impl SpitterOut {
    /// Its flow, pair by pair.
    pub(crate) fn describe(&self) -> Option<wbs_plugin::services::FlowDesc> {
        let st = self.state.lock().ok()?;
        Some(describe_pairs(self.flow.label.clone(), self.channels, &st.pairs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A scratch folder (never /dev/shm/mxl).
    fn scratch(name: &str) -> String {
        let root = std::env::var("WBS_TEST_SCRATCH").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
        let p = std::path::Path::new(&root).join(format!("mxl-spitters-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn only_active_true_is_a_start() {
        assert!(would_start(&obj(json!({"active": true}))));
        assert!(would_start(&obj(json!({"active": true, "bpm": 120}))));
        assert!(!would_start(&obj(json!({"active": false}))));
        assert!(!would_start(&obj(json!({"bpm": 120}))));
        assert!(!would_start(&obj(json!({"pairs": [{"pattern": "sine"}]}))));
    }

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn eight_channels_into_the_ring() {
        let base = scratch("ring");
        let o = SpitterOut::new(&base, "dom", 8);
        let chans: Vec<Vec<f64>> = (0..8).map(|c| vec![(c + 1) as f64 / 10.0; 300]).collect();
        write_planar(&o.flow, &chans);
        assert_eq!(o.flow.write_head(), 300);
        let planar = o.flow.read_planar(0, 300);
        assert_eq!(planar.len(), 8);
        for (c, ch) in planar.iter().enumerate() {
            assert!(ch.iter().all(|&v| v == ((c + 1) as f64 / 10.0) as f32), "channel {c}");
        }
        let def: Value = serde_json::from_str(&std::fs::read_to_string(format!("{base}/dom/{}/flow_def.json", flow_id(8))).unwrap()).unwrap();
        assert_eq!((def["channel_count"].as_u64(), def["label"].as_str()), (Some(8), Some(label(8).as_str())));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn post_merges_and_checks() {
        let base = scratch("post");
        let o = SpitterOut::new(&base, "dom", 8);
        o.apply(&obj(json!({"pairs": [null, {"pattern": "tone", "level_db": null, "tone_hz": 400, "ch_b": "invert", "fault": "jitter"}]})))
            .unwrap();
        let s = o.status();
        assert_eq!(s["active"], false);
        assert_eq!(s["pairs"].as_array().unwrap().len(), 4);
        assert_eq!(s["pairs"][0]["pattern"], Pair8::default().pattern.as_str());
        assert_eq!(s["pairs"][1], json!({"pattern": "tone", "level_db": null, "tone_hz": 400.0, "ch_b": "invert", "fault": "jitter"}));
        assert!(o.apply(&obj(json!({"pairs": [{"pattern": "file"}]}))).is_err());
        assert!(o.apply(&obj(json!({"pairs": [{}, {}, {}, {}, {}]}))).is_err());
        assert!(o.apply(&obj(json!({"active": "yes"}))).is_err());
        assert!(o.apply(&obj(json!({"pairs": [{"level_db": 6}]}))).is_ok());
        assert_eq!(o.status()["pairs"][0]["level_db"], 0.0, "clamped to 0 dBFS");
        assert_eq!(o.status()["pairs"][1]["tone_hz"], 400.0, "a bad POST changes nothing");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn activate_plays_and_deactivate_silences() {
        let base = scratch("run");
        let o = SpitterOut::new(&base, "dom", 8);
        let tone = json!({"pattern": "tone", "level_db": 0, "tone_hz": 1000, "ch_b": "same", "fault": "clean"});
        let off = json!({"pattern": "tone", "level_db": null});
        o.apply(&obj(json!({"active": true, "pairs": [tone, off, tone, {"ch_b": "off", "pattern": "minmax"}]}))).unwrap();
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(o.status()["running"], true);
        let w = o.flow.write_head();
        assert!(w >= 2 * QUANTUM, "write head {w}");
        let p = o.flow.read_planar(0, w);
        let peak = |c: usize| p[c].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak(0) > 0.99 && peak(1) > 0.99 && peak(4) > 0.99, "tone at 0 dBFS");
        assert_eq!(peak(2) + peak(3), 0.0, "AES 3/4 level OFF");
        assert!((peak(6) - 0.95).abs() < 1e-6 && peak(7) == 0.0, "AES 7/8 min/max, B off");
        o.apply(&obj(json!({"active": false}))).unwrap();
        assert_eq!(o.status()["running"], false);
        assert!(o.flow.read_planar(0, w).iter().all(|c| c.iter().all(|&v| v == 0.0)), "ring cleared");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn every_size_has_its_own_flow() {
        let base = scratch("sizes");
        for &n in &SIZES {
            let o = SpitterOut::new(&base, "dom", n);
            let tone = json!({"pattern": "tone", "level_db": 0, "tone_hz": 1000, "ch_b": "same", "fault": "clean"});
            let pairs: Vec<Value> = (0..pairs_for(n)).map(|_| tone.clone()).collect();
            o.apply(&obj(json!({"active": true, "pairs": pairs}))).unwrap();
            std::thread::sleep(Duration::from_millis(60));
            let s = o.status();
            assert_eq!((s["channel_count"].as_u64(), s["pairs"].as_array().unwrap().len()), (Some(n as u64), pairs_for(n)));
            assert_eq!(s["flow_id"], format!("wbs-flow-bit-spitter-{n}"));
            let w = o.flow.write_head();
            let p = o.flow.read_planar(0, w);
            assert_eq!(p.len(), n);
            assert!(p.iter().all(|c| c.iter().fold(0f32, |m, v| m.max(v.abs())) > 0.99), "{n} ch: every channel plays");
            let too_many: Vec<Value> = (0..pairs_for(n) + 1).map(|_| json!({})).collect();
            assert!(o.apply(&obj(json!({"pairs": too_many}))).is_err());
            o.apply(&obj(json!({"active": false}))).unwrap();
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn odd_rates_play_at_their_rate() {
        let base = scratch("rates");
        for &(k, n, r) in &VARIANTS {
            let o = SpitterOut::new_at(&base, "dom", k, n, r);
            let s = o.status();
            assert_eq!((s["key"].as_str(), s["sample_rate"].as_u64(), s["channel_count"].as_u64()), (Some(k), Some(r as u64), Some(n as u64)));
            assert_eq!(s["flow_id"], format!("wbs-flow-bit-spitter-{k}"));
            assert_eq!(o.flow.sample_rate, r);
            assert_eq!(o.flow.buffer_length, r as usize * 10);
        }
        assert_eq!(variant_label(8, 44100), "ABS-1 Bit Spitter (8 ch, 44.1 kHz)");
        assert_eq!(variant_label(4, 96000), "ABS-1 Bit Spitter (4 ch, 96 kHz)");
        let _ = std::fs::remove_dir_all(&base);
    }
}
