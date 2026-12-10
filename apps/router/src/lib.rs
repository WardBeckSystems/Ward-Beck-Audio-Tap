// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (1@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The router's outputs (the XTM's ROUTER, its OUT 1 … OUT 12 columns; user, 2026-12-06: "more outputs", "when this
//! route is changed … it shall map as close to 0 latency … the in to the out").
//!
//! Twelve MXL flows (2026-12-08: RTR 11, 12 for the second rack), wbs-router-out-1 … -12, each its own AES67 transmitter (groups .191 … .202, apps/aes67). An output
//! is the sum of the inputs routed to it (any MXL flows, N channels: as wide as its widest input, a narrower one on
//! the first channels), unity gain.
//!
//! Zero latency: every ring is phase-locked to TAI, so a sample's place in its ring is its time. An output's samples
//! are written at the very sample index its inputs carry them at (wbs_mxl::write_planar_at): a sample leaves the
//! router with the same timestamp it came in with, and the AES67 packets carry it. In wall time the worker looks
//! every millisecond, so what an input writes is in the output within about 1 ms. A route changed is heard from the
//! next pass; nothing is buffered behind it.
//!
//! GET  /api/router   {outputs: [{out, flow, label, inputs: [flow], channels, dbfs: [..], error}], tick_ms, latency_samples}
//! POST /api/router   {out: 1…12, inputs: [flow]}          the whole list
//!                    {out: 1…12, flow, on: bool}           one crosspoint
//!                    {out: 1…12, label}                    its name (the transmitter's)
//! Kept in router.json beside the log.
//!
//! The page's browser tab comes in as a flow of its own (ingest.rs, wbs-flow-browser-tab), so it routes like any input.

pub mod ingest;
mod plugin;
pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::{lock, peaks, Reader, MAX_BLOCK, MAX_CHANNELS, RING_S};

/// How many outputs the router has.
pub const OUTS: usize = 12;
const RATE: u32 = 48000;
/// How often the worker looks, milliseconds.
pub const TICK_MS: u64 = 1;

/// Output `n` (1-based)'s flow.
pub fn out_id(n: usize) -> String {
    format!("wbs-router-out-{n}")
}

#[derive(Clone, Default)]
struct Out {
    inputs: Vec<String>,
    label: String,
    channels: usize,
    dbfs: Vec<f64>,
    error: String,
}

struct Router {
    outs: Vec<Out>,
}

fn router() -> &'static Mutex<Router> {
    static R: OnceLock<Mutex<Router>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(Router { outs: vec![Out::default(); OUTS] }))
}
static REV: AtomicU64 = AtomicU64::new(1);

fn label_of(n: usize, o: &Out) -> String {
    if o.label.is_empty() { format!("ROUTER OUT {n}") } else { o.label.clone() }
}

/// GET /api/router
pub fn status() -> Value {
    let r = lock(router());
    let outs: Vec<Value> = r
        .outs
        .iter()
        .enumerate()
        .map(|(i, o)| {
            json!({"out": i + 1, "flow": out_id(i + 1), "label": label_of(i + 1, o), "inputs": o.inputs,
                   "channels": o.channels, "dbfs": o.dbfs, "error": o.error})
        })
        .collect();
    json!({"outputs": outs, "tick_ms": TICK_MS, "latency_samples": 0})
}

/// An input the router may take: any flow but its own outputs (no feedback).
fn usable(flow: &str) -> bool {
    !flow.is_empty() && !flow.starts_with("wbs-router-")
}

/// POST /api/router
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let n = d.get("out").and_then(Value::as_u64).ok_or("out: 1 … 12")? as usize;
    if !(1..=OUTS).contains(&n) {
        return Err(format!("out: 1 … {OUTS}"));
    }
    {
        let mut r = lock(router());
        let o = &mut r.outs[n - 1];
        if let Some(list) = d.get("inputs") {
            let list = list.as_array().ok_or("inputs: a list of flow ids")?;
            let mut v: Vec<String> = Vec::new();
            for f in list {
                let f = f.as_str().ok_or("inputs: flow ids")?.to_string();
                if !usable(&f) {
                    return Err(format!("{f}: not an input (a router output cannot feed the router)"));
                }
                if !v.contains(&f) {
                    v.push(f);
                }
            }
            o.inputs = v;
        }
        if let Some(f) = d.get("flow").and_then(Value::as_str) {
            if !usable(f) {
                return Err(format!("{f}: not an input (a router output cannot feed the router)"));
            }
            let on = d.get("on").and_then(Value::as_bool).unwrap_or(true);
            o.inputs.retain(|x| x != f);
            if on {
                o.inputs.push(f.to_string());
            }
        }
        if let Some(l) = d.get("label").and_then(Value::as_str) {
            o.label = l.chars().filter(|c| !c.is_control()).take(64).collect::<String>().trim().to_string();
        }
    }
    REV.fetch_add(1, Ordering::AcqRel);
    save();
    Ok(status())
}

/// The absolute sample index (TAI, at `rate`) of a ring's write head: a ring's position is its time, so the head is
/// as far behind now as its position is behind the clock's.
fn head_abs(now_abs: u64, rd: &Reader) -> Option<u64> {
    let len = rd.len().max(1) as u64;
    let h = rd.head()? as u64;
    let behind = (now_abs % len + len - h) % len;
    // a head ahead of the clock (a writer stamping the future) is taken as now
    Some(now_abs - if behind > len / 2 { 0 } else { behind })
}

struct Flowing {
    flow: Option<Arc<MxlFlow>>,
    /// the next sample index to write (0: not started)
    next: u64,
    held: Vec<f32>,
}

fn ensure_out(n: usize, ch: usize, label: &str, cur: &mut Option<Arc<MxlFlow>>) -> Arc<MxlFlow> {
    if let Some(f) = cur {
        if f.channel_count == ch {
            return f.clone();
        }
        wbs_mxl::unregister_flow(&f.flow_id);
        f.close();
    }
    let e = engine();
    let id = out_id(n);
    let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), &id, label, RATE, ch, RATE as usize * RING_S, 256, "router"));
    wbs_mxl::register_flow(f.clone());
    wbs_log::info("router", &format!("writing {id} ({ch} ch)"));
    *cur = Some(f.clone());
    f
}

fn worker() {
    let mut rev = 0u64;
    let mut cfg: Vec<Out> = Vec::new();
    let mut readers: HashMap<String, Reader> = HashMap::new();
    let mut tried: HashMap<String, Instant> = HashMap::new();
    let mut flows: Vec<Flowing> = (0..OUTS).map(|_| Flowing { flow: None, next: 0, held: Vec::new() }).collect();
    loop {
        let now_rev = REV.load(Ordering::Acquire);
        if now_rev != rev {
            rev = now_rev;
            cfg = lock(router()).outs.clone();
            let want: Vec<&String> = cfg.iter().flat_map(|o| o.inputs.iter()).collect();
            readers.retain(|k, _| want.contains(&k));
        }
        // open what is routed and not open yet (once a second each)
        let mut errs: Vec<Vec<String>> = vec![Vec::new(); OUTS];
        for (i, o) in cfg.iter().enumerate() {
            for f in &o.inputs {
                if readers.contains_key(f) {
                    continue;
                }
                if tried.get(f).is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
                    errs[i].push(format!("{f} not found"));
                    continue;
                }
                tried.insert(f.clone(), Instant::now());
                match Reader::open(f) {
                    Some(rd) if rd.rate() != RATE => errs[i].push(format!("{f}: {} Hz (the router runs at 48 kHz)", rd.rate())),
                    Some(rd) if !(1..=MAX_CHANNELS).contains(&rd.channels()) => errs[i].push(format!("{f}: {} channels", rd.channels())),
                    Some(rd) => {
                        readers.insert(f.clone(), rd);
                    }
                    None => errs[i].push(format!("{f} not found")),
                }
            }
        }
        let now_abs = ((wbs_common::current_tai_ns() as u128 * RATE as u128) / 1_000_000_000u128) as u64;
        let mut heads: HashMap<&str, u64> = HashMap::new();
        let mut gone: Vec<String> = Vec::new();
        for (k, rd) in &readers {
            match head_abs(now_abs, rd) {
                Some(h) => {
                    heads.insert(k.as_str(), h);
                }
                None => gone.push(k.clone()),
            }
        }
        for (i, o) in cfg.iter().enumerate() {
            let ins: Vec<&str> = o.inputs.iter().map(String::as_str).filter(|f| heads.contains_key(f)).collect();
            // the output runs as far as the slowest of its inputs has written (silence on the clock with none)
            let end = ins.iter().map(|f| heads[f]).min().unwrap_or(now_abs);
            let width = ins.iter().map(|f| readers[*f].channels()).max().unwrap_or(1).clamp(1, MAX_CHANNELS);
            let fl = &mut flows[i];
            let out = ensure_out(i + 1, width, &label_of(i + 1, o), &mut fl.flow);
            if fl.next == 0 || fl.next > end || end - fl.next > MAX_BLOCK as u64 {
                fl.next = end; // a start, or a stall: from the live edge
                continue;
            }
            let n = (end - fl.next) as usize;
            if n == 0 {
                continue;
            }
            let mut buf = vec![vec![0.0f64; n]; width];
            for f in &ins {
                let rd = &readers[*f];
                let pos = (fl.next % rd.len().max(1) as u64) as usize;
                for (d, s) in buf.iter_mut().zip(rd.read(pos, n)) {
                    for (o, v) in d.iter_mut().zip(s) {
                        *o += v as f64;
                    }
                }
            }
            let pk: Vec<Vec<f32>> = buf.iter().map(|c| c.iter().map(|v| *v as f32).collect()).collect();
            peaks(&pk, &mut fl.held);
            wbs_mxl::write_planar_at(&out, fl.next, &buf);
            fl.next = end;
        }
        for k in gone {
            readers.remove(&k);
        }
        {
            let mut r = lock(router());
            for (i, o) in r.outs.iter_mut().enumerate() {
                o.channels = flows[i].flow.as_ref().map_or(0, |f| f.channel_count);
                o.dbfs = flows[i].held.iter().map(|p| if *p > 0.0 { (20.0 * (*p as f64).log10() * 10.0).round() / 10.0 } else { -120.0 }).collect();
                o.error = errs[i].join("; ");
            }
        }
        std::thread::sleep(Duration::from_millis(TICK_MS));
    }
}

fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("router.json")
}

fn save() {
    let r = lock(router());
    let v: Vec<Value> = r.outs.iter().map(|o| json!({"inputs": o.inputs, "label": o.label})).collect();
    drop(r);
    if let Err(e) = std::fs::write(file(), serde_json::to_string_pretty(&json!({"outputs": v})).unwrap_or_default()) {
        wbs_log::info("router", &format!("router.json not saved: {e}"));
    }
}

fn restore() {
    let Ok(s) = std::fs::read_to_string(file()) else { return };
    let Ok(v) = serde_json::from_str::<Value>(&s) else { return };
    let mut r = lock(router());
    for (o, j) in r.outs.iter_mut().zip(v["outputs"].as_array().into_iter().flatten()) {
        o.inputs = j["inputs"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|f| usable(f)).map(String::from).collect();
        o.label = j["label"].as_str().unwrap_or("").to_string();
    }
}

/// Start the router (once the MXL engine is up).
pub fn start() {
    static ONCE: OnceLock<()> = OnceLock::new();
    if ONCE.set(()).is_err() {
        return;
    }
    restore();
    REV.fetch_add(1, Ordering::AcqRel);
    std::thread::Builder::new().name("router".into()).spawn(worker).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flows() {
        assert_eq!(out_id(1), "wbs-router-out-1");
        assert_eq!(out_id(OUTS), "wbs-router-out-12");
        assert!(!usable("wbs-router-out-3") && !usable("") && usable("wbs-flow-ref-tone"));
    }

    #[test]
    fn crosspoints() {
        let mut d = Map::new();
        d.insert("out".into(), json!(2));
        d.insert("flow".into(), json!("wbs-flow-ref-tone"));
        post(&d).unwrap();
        assert_eq!(lock(router()).outs[1].inputs, ["wbs-flow-ref-tone"]);
        d.insert("on".into(), json!(false));
        post(&d).unwrap();
        assert!(lock(router()).outs[1].inputs.is_empty());
        d.remove("flow");
        d.insert("inputs".into(), json!(["wbs-router-out-1"]));
        assert!(post(&d).is_err(), "no feedback");
        d.insert("out".into(), json!(11));
        assert!(post(&d).is_err());
    }
}
