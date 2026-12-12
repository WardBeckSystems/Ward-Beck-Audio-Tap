// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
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
//! The INSERT RETURNS (user, 2026-12-10: "if it's routed there to that input in the input section, this is the way";
//! "each insert return is a destination in the INPUTS router, whatever you route there comes back in"): 56 more
//! destinations after the twelve, out 13 … 60 = INS CH 1 … 48 (wbs-router-ins-ch-<n>, the FADERS strips' insert
//! returns; 25 … 48 since 2026-12-12) and out 61 … 68 = INS SG 1 … 8 (wbs-router-ins-sg-<n>, the M473 sub-groups'). Summed the same way, but a
//! return's flow exists only while something is routed to it (none: no flow, so the insert passes dry), and it is no
//! transmitter of its own.
//!
//! GET  /api/router   {outputs: [{out, flow, label, kind: "out"|"ins_ch"|"ins_sg", n, inputs: [flow], channels,
//!                    dbfs: [..], error}] ×44, tick_ms, latency_samples}
//! POST /api/router   {out: 1…44, inputs: [flow]}          the whole list
//!                    {out: 1…44, flow, on: bool}           one crosspoint
//!                    {out: 1…44, label}                    its name (the transmitter's)
//!                    {ins_ch: 1…48, …} / {ins_sg: 1…8, …}  an insert return by name, in place of `out`
//! Kept in router.json beside the log.
//!
//! The page's browser tab comes in as a flow of its own (wbs-flow-browser-tab), so it routes like any input: since
//! 2026-12-12 that ingest, and the browser's microphone beside it, are the BROWSER module's (XTM #83,
//! XTM.WBSps.ca/Browser.WBSps.ca rust/, crate wbs-browser), no longer this crate's.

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

/// The insert returns: one per FADERS strip (48: 25 … 48 the user's own, user 2026-12-12), one per M473 sub-group.
/// A return is written only while something is routed to it, so the unused ones cost nothing.
pub const INS_CH: usize = 48;
/// INS_CH before 2026-12-12: router.json written then has its sub-group returns right after CH 24's
const INS_CH_WAS: usize = 24;
pub const INS_SG: usize = 8;
/// Every destination: the twelve outputs, then the insert returns.
pub const DESTS: usize = OUTS + INS_CH + INS_SG;

/// What destination `n` (1-based) is: ("out", n), ("ins_ch", strip), ("ins_sg", group).
pub fn dest_kind(n: usize) -> (&'static str, usize) {
    if n <= OUTS {
        ("out", n)
    } else if n <= OUTS + INS_CH {
        ("ins_ch", n - OUTS)
    } else {
        ("ins_sg", n - OUTS - INS_CH)
    }
}
/// An insert return: written only while something is routed to it.
fn is_return(n: usize) -> bool {
    n > OUTS
}

/// Destination `n` (1-based)'s flow.
pub fn out_id(n: usize) -> String {
    match dest_kind(n) {
        ("out", k) => format!("wbs-router-out-{k}"),
        ("ins_ch", k) => format!("wbs-router-ins-ch-{k}"),
        (_, k) => format!("wbs-router-ins-sg-{k}"),
    }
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
    R.get_or_init(|| Mutex::new(Router { outs: vec![Out::default(); DESTS] }))
}
static REV: AtomicU64 = AtomicU64::new(1);

fn label_of(n: usize, o: &Out) -> String {
    if !o.label.is_empty() {
        return o.label.clone();
    }
    match dest_kind(n) {
        ("out", k) => format!("ROUTER OUT {k}"),
        ("ins_ch", k) => format!("INS CH {k}"),
        (_, k) => format!("INS SG {k}"),
    }
}

/// GET /api/router
pub fn status() -> Value {
    let r = lock(router());
    let outs: Vec<Value> = r
        .outs
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let (kind, k) = dest_kind(i + 1);
            json!({"out": i + 1, "flow": out_id(i + 1), "label": label_of(i + 1, o), "kind": kind, "n": k, "inputs": o.inputs,
                   "channels": o.channels, "dbfs": o.dbfs, "error": o.error})
        })
        .collect();
    json!({"outputs": outs, "tick_ms": TICK_MS, "latency_samples": 0})
}

/// The router's devices (GET /api/plugins): its twelve outputs (RTR 1 … 12, kind "router-output"), and each insert
/// return while something is routed to it (kind "insert-return"). Read under the router's lock; no I/O.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let r = lock(router());
    r.outs
        .iter()
        .enumerate()
        .filter(|(i, o)| !is_return(i + 1) || !o.inputs.is_empty())
        .map(|(i, o)| {
            let n = i + 1;
            let (kind, k) = dest_kind(n);
            let (id, dkind, ep) = match kind {
                "out" => (format!("rtr{k}"), "router-output", format!("/api/router#out={n}")),
                "ins_ch" => (format!("ins-ch-{k}"), "insert-return", format!("/api/router#ins_ch={k}")),
                _ => (format!("ins-sg-{k}"), "insert-return", format!("/api/router#ins_sg={k}")),
            };
            wbs_plugin::Device {
                id,
                label: label_of(n, o),
                kind: dkind.into(),
                on: !o.inputs.is_empty(),
                writes: vec![out_id(n)],
                reads: o.inputs.clone(),
                endpoints: vec![ep],
                extra: json!({"out": n, "channels": o.channels, "error": o.error}),
            }
        })
        .collect()
}

/// An input the router may take: any flow but its own outputs (no feedback).
fn usable(flow: &str) -> bool {
    !flow.is_empty() && !flow.starts_with("wbs-router-")
}

/// POST /api/router
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let n = if let Some(k) = d.get("ins_ch") {
        let k = k.as_u64().filter(|k| (1..=INS_CH as u64).contains(k)).ok_or(format!("ins_ch: 1 … {INS_CH}"))? as usize;
        OUTS + k
    } else if let Some(k) = d.get("ins_sg") {
        let k = k.as_u64().filter(|k| (1..=INS_SG as u64).contains(k)).ok_or(format!("ins_sg: 1 … {INS_SG}"))? as usize;
        OUTS + INS_CH + k
    } else {
        d.get("out").and_then(Value::as_u64).ok_or(format!("out: 1 … {DESTS}"))? as usize
    };
    if !(1..=DESTS).contains(&n) {
        return Err(format!("out: 1 … {DESTS}"));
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
    let mut flows: Vec<Flowing> = (0..DESTS).map(|_| Flowing { flow: None, next: 0, held: Vec::new() }).collect();
    loop {
        let now_rev = REV.load(Ordering::Acquire);
        if now_rev != rev {
            rev = now_rev;
            cfg = lock(router()).outs.clone();
            let want: Vec<&String> = cfg.iter().flat_map(|o| o.inputs.iter()).collect();
            readers.retain(|k, _| want.contains(&k));
        }
        // open what is routed and not open yet (once a second each)
        let mut errs: Vec<Vec<String>> = vec![Vec::new(); DESTS];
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
            // an insert return with nothing (open) routed to it: no flow at all, so the insert passes dry
            if is_return(i + 1) && ins.is_empty() {
                if let Some(f) = fl.flow.take() {
                    wbs_mxl::unregister_flow(&f.flow_id);
                    f.close();
                    wbs_log::info("router", &format!("{} closed (nothing routed to it)", f.flow_id));
                }
                fl.next = 0;
                fl.held.clear();
                continue;
            }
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
    // each destination by what it is too ({kind, n}), so a router.json survives the destinations growing again
    let v: Vec<Value> = r.outs.iter().enumerate().map(|(i, o)| { let (kind, n) = dest_kind(i + 1); json!({"kind": kind, "n": n, "inputs": o.inputs, "label": o.label}) }).collect();
    drop(r);
    if let Err(e) = std::fs::write(file(), serde_json::to_string_pretty(&json!({"outputs": v})).unwrap_or_default()) {
        wbs_log::info("router", &format!("router.json not saved: {e}"));
    }
}

fn restore() {
    let Ok(s) = std::fs::read_to_string(file()) else { return };
    let Ok(v) = serde_json::from_str::<Value>(&s) else { return };
    let saved = v["outputs"].as_array().cloned().unwrap_or_default();
    let mut r = lock(router());
    for (i, j) in saved.iter().enumerate() {
        let Some(n) = saved_dest(i, saved.len(), j) else { continue };
        let o = &mut r.outs[n - 1];
        o.inputs = j["inputs"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|f| usable(f)).map(String::from).collect();
        o.label = j["label"].as_str().unwrap_or("").to_string();
    }
}

/// The destination (1-based) saved entry `i` of `len` is: by its {kind, n}, else by its place, a file from before the
/// 48 channels (OUTS + 24 + INS_SG entries) moving its sub-group returns past the new channels.
fn saved_dest(i: usize, len: usize, j: &Value) -> Option<usize> {
    let n = if let (Some(kind), Some(k)) = (j["kind"].as_str(), j["n"].as_u64().map(|k| k as usize)) {
        match kind {
            "out" if (1..=OUTS).contains(&k) => k,
            "ins_ch" if (1..=INS_CH).contains(&k) => OUTS + k,
            "ins_sg" if (1..=INS_SG).contains(&k) => OUTS + INS_CH + k,
            _ => return None,
        }
    } else if len == OUTS + INS_CH_WAS + INS_SG && i >= OUTS + INS_CH_WAS {
        i + 1 + INS_CH - INS_CH_WAS
    } else {
        i + 1
    };
    (1..=DESTS).contains(&n).then_some(n)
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
    #[test]
    fn an_older_router_json_keeps_its_places() {
        use super::*;
        let old = OUTS + INS_CH_WAS + INS_SG;
        let e = json!({"inputs": []});
        assert_eq!(saved_dest(0, old, &e), Some(1), "OUT 1");
        assert_eq!(saved_dest(OUTS + 23, old, &e), Some(OUTS + 24), "INS CH 24");
        assert_eq!(saved_dest(OUTS + 24, old, &e), Some(OUTS + INS_CH + 1), "INS SG 1 past the new channels");
        assert_eq!(saved_dest(old - 1, old, &e), Some(DESTS), "INS SG 8");
        assert_eq!(saved_dest(5, DESTS, &json!({"kind": "ins_sg", "n": 8})), Some(DESTS), "by kind");
        assert_eq!(saved_dest(5, DESTS, &json!({"kind": "ins_ch", "n": 30})), Some(OUTS + 30));
        assert_eq!(saved_dest(OUTS + 24, DESTS, &e), Some(OUTS + 25), "a new file by place");
    }

    use super::*;

    #[test]
    fn the_flows() {
        assert_eq!(out_id(1), "wbs-router-out-1");
        assert_eq!(out_id(OUTS), "wbs-router-out-12");
        assert!(!usable("wbs-router-out-3") && !usable("") && usable("wbs-flow-ref-tone"));
        // the insert returns after the twelve
        assert_eq!(out_id(13), "wbs-router-ins-ch-1");
        assert_eq!(out_id(OUTS + INS_CH), "wbs-router-ins-ch-48");
        assert_eq!(out_id(OUTS + 24), "wbs-router-ins-ch-24");
        assert_eq!(out_id(OUTS + INS_CH + 1), "wbs-router-ins-sg-1");
        assert_eq!(out_id(DESTS), "wbs-router-ins-sg-8");
        assert_eq!(DESTS, 68);
        assert!(!is_return(12) && is_return(13) && !usable("wbs-router-ins-ch-1"), "a return never feeds the router");
        assert_eq!(label_of(14, &Out::default()), "INS CH 2");
        assert_eq!(label_of(68, &Out::default()), "INS SG 8");
    }

    #[test]
    fn insert_returns_by_name() {
        let mut d = Map::new();
        d.insert("ins_ch".into(), json!(3));
        d.insert("inputs".into(), json!(["wbs-rack-m404"]));
        post(&d).unwrap();
        assert_eq!(lock(router()).outs[OUTS + 2].inputs, ["wbs-rack-m404"]);
        let st = status();
        assert_eq!(st["outputs"][OUTS + 2]["flow"], "wbs-router-ins-ch-3");
        assert_eq!(st["outputs"][OUTS + 2]["kind"], "ins_ch");
        let mut d = Map::new();
        d.insert("ins_sg".into(), json!(8));
        d.insert("flow".into(), json!("wbs-faders-gins-8"));
        post(&d).unwrap();
        assert_eq!(lock(router()).outs[DESTS - 1].inputs, ["wbs-faders-gins-8"]);
        d.insert("ins_sg".into(), json!(9));
        assert!(post(&d).is_err());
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
