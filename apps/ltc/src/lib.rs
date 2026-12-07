// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The LTC generators (the XTM's SCIENCE ▸ LTC rack; user, 2026-12-06: "LTC generators TC24 TC25 TC29 TC30 TC59
//! TC60 TC100 … take a 1PPS from the NTP generator and create new mono transmitters … 3 generators per LTC
//! frequency: UTC, Computer time and OFFSET for the user to specify from a red list").
//!
//! Seven rates (Generators crate, `ltc::RATES`) × three references = 21 mono 48 kHz MXL flows
//! `wbs-ltc-<rate>-<utc|computer|offset>`, each with its own AES67 transmitter (aes67: on demand, groups .161 …
//! .181). The SMPTE ST 12-1 words are built by `wbs_generators::ltc`.
//!
//!   UTC       the system clock as NTP disciplines it (the "1PPS": frame 00, bit 0 of every second sits on the UTC
//!             second); TAI - 37 s
//!   COMPUTER  the computer's local wall time: UTC + the local zone's offset (daylight saving included), read once a
//!             second off the audio path (localtime_r)
//!   OFFSET    UTC + an offset picked from a red list (OFFSETS: the world's zone offsets), per rate
//!
//! Every sample is a time: sample k of the TAI media clock (k / 48000 s since the TAI epoch) carries the timecode of
//! that instant in its reference, and is written at its own ring position (wbs_mxl::write_planar_at). Nothing in
//! the writing loop blocks on I/O: the NTP state and the local offset come from a side thread through atomics.
//!
//! Each generator runs while it is active (user, 2026-12-06: "each LTC generator should start when active"): its
//! START key on the XTM. Active, its flow is made and written and its transmitter sends; stopped, both go. The
//! active ones and the offsets are kept in ltc.json, so they come back after a restart.
//!
//! GET  /api/ltc   {ntp: {synchronized, pps}, local_offset_s, offsets: [s], rates: [{key, model, fps, name, drop,
//!                  offset_s, gens: [{ref, flow_id, label, tc, locked, active}]}]}
//! POST /api/ltc   {"key": "29df", "offset_s": 19800}  (the OFFSET generator of that rate)
//!                 {"key": "29df", "ref": "utc", "active": true}  (start / stop one generator)
//!                 {"reader": {"source": "<flow id>", "channel": 0}}  (TC-R, the reader: reader.rs)

mod plugin;
mod reader;
pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use wbs_generators::ltc::{Ltc, Rate, DAY_S, RATES};
use wbs_mxl::{current_tai_ns, engine, MxlFlow, TAI_OFFSET_SEC};

pub const SAMPLE_RATE: u32 = 48_000;
const SR: u64 = SAMPLE_RATE as u64;
/// Samples the writer keeps ahead of nothing: it writes up to now, at most this much at once (a stall longer than
/// this jumps to now).
const MAX_BLOCK: u64 = SR / 10;
const RING_S: usize = 2;

/// The three references of a rate.
pub const REFS: [&str; 3] = ["utc", "computer", "offset"];

/// The zone offsets of the OFFSET red list, in minutes (UTC-12:00 … UTC+14:00, the half and three-quarter hours
/// included).
pub const OFFSETS_MIN: [i64; 38] = [
    -720, -660, -600, -570, -540, -480, -420, -360, -300, -240, -210, -180, -120, -60, 0, 60, 120, 180, 210, 240, 270,
    300, 330, 345, 360, 390, 420, 480, 525, 540, 570, 600, 630, 660, 720, 765, 780, 840,
];

pub fn flow_id(r: &Rate, rf: &str) -> String {
    format!("wbs-ltc-{}-{rf}", r.key)
}

/// "+05:30", "-03:30", "±00:00".
pub fn offset_text(s: i64) -> String {
    if s == 0 {
        return "±00:00".into();
    }
    let m = s.abs() / 60;
    format!("{}{:02}:{:02}", if s < 0 { '-' } else { '+' }, m / 60, m % 60)
}

/// The flow's label: "LTC 29.97 DF UTC", "LTC 25 COMPUTER", "LTC 30 OFFSET".
pub fn label(r: &Rate, rf: &str) -> String {
    format!("LTC {} {}", r.name(), rf.to_uppercase())
}

/// The group index (aes67) of a generator: .161 … .181, rate by rate, UTC / COMPUTER / OFFSET; TC100 TAI .182.
pub fn tx_slot(flow_id: &str) -> Option<usize> {
    (0..GENS).find(|&k| { let (i, rf) = gen_of(k); flow_id == self::flow_id(&RATES[i], rf) })
}

/// The TAI generator (user, 2026-12-06: "TAI should have an AES67 generator … LTC"): TC100 on TAI, no leap seconds,
/// the MXL clock itself; after the 21 so their transmitters keep their groups (it is .182). Always running, as TC100
/// UTC (user, 2026-12-06: "the TAI should be RUNNING all the time").
pub const TAI_GEN: usize = RATES.len() * 3;
const TAI_RATE: usize = 6;

/// A generator's rate (index into RATES) and reference.
pub fn gen_of(k: usize) -> (usize, &'static str) {
    if k == TAI_GEN { (TAI_RATE, "tai") } else { (k / 3, REFS[k % 3]) }
}

/// Shared with the writing loop.
struct Clocks {
    ntp: AtomicBool,
    pps: AtomicBool,
    /// the computer's zone offset, seconds east of UTC
    local: AtomicI64,
    /// the OFFSET generator's offset per rate, seconds
    offset: [AtomicI64; RATES.len()],
    /// which generators run (rate by rate, UTC / COMPUTER / OFFSET)
    active: [AtomicBool; GENS],
}

const GENS: usize = RATES.len() * 3 + 1;

fn clocks() -> &'static Clocks {
    static C: OnceLock<Clocks> = OnceLock::new();
    C.get_or_init(|| {
        let saved = load();
        Clocks {
            ntp: AtomicBool::new(false),
            pps: AtomicBool::new(false),
            local: AtomicI64::new(local_offset()),
            offset: std::array::from_fn(|i| AtomicI64::new(saved.0.get(RATES[i].key).copied().unwrap_or(0))),
            active: std::array::from_fn(|k| AtomicBool::new(k == ALWAYS || k == TAI_GEN || { let (i, rf) = gen_of(k); saved.1.contains(&flow_id(&RATES[i], rf)) })),
        }
    })
}

fn save_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("ltc.json")
}

/// (the OFFSET picks by rate, the active generators' flow ids) from ltc.json
fn load() -> (BTreeMap<String, i64>, Vec<String>) {
    let v = std::fs::read_to_string(save_path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null);
    let offsets = v
        .get("offsets")
        .and_then(Value::as_object)
        .map(|m| m.iter().filter_map(|(k, v)| v.as_i64().map(|s| (k.clone(), s))).collect())
        .unwrap_or_default();
    let active = v.get("active").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    (offsets, active)
}

fn save() {
    let c = clocks();
    let offsets: Map<String, Value> = RATES.iter().enumerate().map(|(i, r)| (r.key.to_string(), json!(c.offset[i].load(Ordering::Relaxed)))).collect();
    let active: Vec<String> = (0..GENS).filter(|k| c.active[*k].load(Ordering::Relaxed)).map(|k| { let (i, rf) = gen_of(k); flow_id(&RATES[i], rf) }).collect();
    let _ = std::fs::write(save_path(), json!({"offsets": offsets, "active": active}).to_string());
}

/// The local zone's offset now (seconds east of UTC, daylight saving included).
fn local_offset() -> i64 {
    #[cfg(unix)]
    // SAFETY: localtime_r writes only into `tm`
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return 0;
        }
        return tm.tm_gmtoff as i64;
    }
    #[cfg(windows)]
    // SAFETY: gmtime_s / mktime read `t` and write only into `tm`
    unsafe {
        let t = libc::time(std::ptr::null_mut());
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
    #[allow(unreachable_code)]
    0
}

/// Is the system clock disciplined (NTP synchronized)?
fn ntp_synchronized() -> bool {
    std::process::Command::new("timedatectl")
        .args(["show", "-p", "NTPSynchronized", "--value"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "yes")
        .unwrap_or(false)
}

/// The side thread: the zone offset every second, the NTP state every ten.
fn watch_clocks() {
    let c = clocks();
    let mut n = 0u64;
    loop {
        c.local.store(local_offset(), Ordering::Relaxed);
        if n % 10 == 0 {
            c.ntp.store(ntp_synchronized(), Ordering::Relaxed);
            c.pps.store(std::path::Path::new("/dev/pps0").exists(), Ordering::Relaxed);
        }
        n += 1;
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// A reference's shift from UTC, seconds.
fn shift(i: usize, rf: &str) -> i64 {
    let c = clocks();
    match rf {
        "computer" => c.local.load(Ordering::Relaxed),
        "offset" => c.offset[i].load(Ordering::Relaxed),
        "tai" => TAI_OFFSET_SEC as i64,
        _ => 0,
    }
}

/// Sample `k` of the TAI media clock as a sample of the day in a reference `shift` seconds from UTC.
fn day_sample(k: u64, shift: i64) -> u64 {
    let day = (DAY_S * SR) as i128;
    let utc = k as i128 - (TAI_OFFSET_SEC as i128) * SR as i128;
    (utc + shift as i128 * SR as i128).rem_euclid(day) as u64
}

/// The TAI media clock now, in samples.
fn now_sample() -> u64 {
    (current_tai_ns() as u128 * SR as u128 / 1_000_000_000) as u64
}

struct Gen {
    k: usize,
    rate_i: usize,
    rf: &'static str,
    ltc: Ltc,
    /// while active: its flow (registered, its transmitter sending)
    flow: Option<Arc<MxlFlow>>,
}

/// Switch generator `g` on (its flow made and registered, then its transmitter) or off (the transmitter, then the
/// flow). Off the hot path: only when a START key changed.
fn switch(g: &mut Gen, on: bool) {
    let r = RATES[g.rate_i];
    let id = flow_id(&r, g.rf);
    let tx = |enabled: bool| {
        let mut b = Map::new();
        b.insert("flow_id".into(), json!(id));
        b.insert("enabled".into(), json!(enabled));
        if let Err(e) = wbs_plugin::services::aes67().control(&b) {
            wbs_log::warn("ltc", &format!("{id}: transmitter {}: {e}", if enabled { "on" } else { "off" }));
        }
    };
    if on {
        let e = engine();
        let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), &id, &label(&r, g.rf), SAMPLE_RATE, 1, SR as usize * RING_S, 256, "generator"));
        f.ensure_open();
        wbs_mxl::register_flow(f.clone());
        g.flow = Some(f);
        tx(true);
        wbs_log::info("ltc", &format!("{} {} started ({id})", r.model, g.rf.to_uppercase()));
    } else if let Some(f) = g.flow.take() {
        tx(false);
        wbs_mxl::unregister_flow(&id);
        f.close();
        wbs_log::info("ltc", &format!("{} {} stopped", r.model, g.rf.to_uppercase()));
    }
}

static STARTED: AtomicBool = AtomicBool::new(false);
static LAST_ERR: Mutex<String> = Mutex::new(String::new());

/// Start the clocks' side thread and the writer (once).
pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = clocks();
    std::thread::Builder::new().name("ltc-clocks".into()).spawn(watch_clocks).ok();
    std::thread::Builder::new().name("ltc".into()).spawn(write_loop).ok();
    reader::start();
}

fn write_loop() {
    let mut gens: Vec<Gen> = (0..GENS)
        .map(|k| { let (i, rf) = gen_of(k); Gen { k, rate_i: i, rf, ltc: Ltc::new(RATES[i], SAMPLE_RATE), flow: None } })
        .collect();
    wbs_log::info("ltc", "LTC generators ready (48 kHz mono; each runs while its START is on)");
    let mut cursor = now_sample().saturating_sub(SR / 100);
    let mut buf = vec![0.0f64; MAX_BLOCK as usize];
    loop {
        let now = now_sample();
        if now <= cursor || now - cursor > MAX_BLOCK * 4 {
            // the clock stepped (back, or far ahead): start again from now
            if now.abs_diff(cursor) > MAX_BLOCK * 4 {
                *LAST_ERR.lock().unwrap_or_else(|e| e.into_inner()) = format!("clock stepped {} ms", (now as i64 - cursor as i64) * 1000 / SR as i64);
                cursor = now.saturating_sub(SR / 100);
            }
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        let n = (now - cursor).min(MAX_BLOCK) as usize;
        let c = clocks();
        for g in gens.iter_mut() {
            let on = c.active[g.k].load(Ordering::Relaxed);
            if on != g.flow.is_some() {
                switch(g, on);
            }
            let Some(f) = g.flow.as_ref() else { continue };
            let out = &mut buf[..n];
            g.ltc.fill(day_sample(cursor, shift(g.rate_i, g.rf)), out);
            wbs_mxl::write_planar_at(f, cursor, &[out.to_vec()]);
        }
        cursor += n as u64;
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// GET /api/ltc
pub fn status() -> Value {
    let c = clocks();
    let now = now_sample();
    let ntp = c.ntp.load(Ordering::Relaxed);
    let rates: Vec<Value> = RATES
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let gen = Ltc::new(*r, SAMPLE_RATE);
            let refs: Vec<&str> = REFS.iter().copied().chain((i == TAI_RATE).then_some("tai")).collect();
            let gens: Vec<Value> = refs
                .into_iter()
                .map(|rf| {
                    let s = shift(i, rf);
                    json!({
                        "ref": rf,
                        "flow_id": flow_id(r, rf),
                        "label": label(r, rf),
                        "tc": gen.label_at(day_sample(now, s)).to_string(),
                        "shift_s": s,
                        "locked": ntp,
                        "active": c.active[if rf == "tai" { TAI_GEN } else { i * 3 + REFS.iter().position(|x| *x == rf).unwrap() }].load(Ordering::Relaxed),
                    })
                })
                .collect();
            json!({
                "key": r.key, "model": r.model, "fps": r.fps(), "name": r.name(), "drop": r.drop,
                "offset_s": c.offset[i].load(Ordering::Relaxed),
                "gens": gens,
            })
        })
        .collect();
    json!({
        "running": STARTED.load(Ordering::Acquire),
        "ntp": {"synchronized": ntp, "pps": c.pps.load(Ordering::Relaxed)},
        "local_offset_s": c.local.load(Ordering::Relaxed),
        "offsets": OFFSETS_MIN.iter().map(|m| json!({"s": m * 60, "label": offset_text(m * 60)})).collect::<Vec<_>>(),
        "error": LAST_ERR.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        "rates": rates,
        "reader": reader::status(),
    })
}

/// POST /api/ltc {"key", "offset_s"}
/// TC100 UTC (100 fps, UTC) always runs and cannot be stopped (user, 2026-12-06: "TC100UTC must always be on … it
/// cannot be shut off"); TC-R reads it unless told otherwise.
pub const ALWAYS: usize = 6 * 3;
pub const ALWAYS_FLOW: &str = "wbs-ltc-100-utc";

pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    if let Some(r) = d.get("reader") {
        reader::post(r.as_object().ok_or("reader: {source, channel}")?)?;
        if !d.contains_key("key") {
            return Ok(status());
        }
    }
    let key = d.get("key").and_then(Value::as_str).ok_or("key: one of 24, 25, 29df, 30, 59df, 60, 100")?;
    let i = RATES.iter().position(|r| r.key == key).ok_or_else(|| format!("no LTC rate {key}"))?;
    if let Some(on) = d.get("active") {
        let on = on.as_bool().ok_or("active: true | false")?;
        let rf = d.get("ref").and_then(Value::as_str).ok_or("ref: utc | computer | offset")?;
        let k = if rf == "tai" && i == TAI_RATE {
            TAI_GEN
        } else {
            i * 3 + REFS.iter().position(|x| *x == rf).ok_or_else(|| format!("ref: {rf} is not utc | computer | offset (tai: key 100 only)"))?
        };
        if (k == ALWAYS || k == TAI_GEN) && !on {
            return Err(format!("{} is always on: it cannot be stopped", if k == ALWAYS { "TC100 UTC" } else { "TC100 TAI" }));
        }
        clocks().active[k].store(on, Ordering::Relaxed);
        save();
    }
    if let Some(s) = d.get("offset_s") {
        let s = s.as_i64().ok_or("offset_s: whole seconds")?;
        if !OFFSETS_MIN.contains(&(s / 60)) || s % 60 != 0 {
            return Err(format!("offset_s: one of the list ({})", offset_text(s)));
        }
        clocks().offset[i].store(s, Ordering::Relaxed);
        save();
        wbs_log::info("ltc", &format!("{} OFFSET = UTC {}", RATES[i].model, offset_text(s)));
    }
    Ok(status())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_samples_and_slots() {
        // TAI 37 s past a UTC midnight is sample 0 of the UTC day; +05:30 is 19800 s on
        let k = (DAY_S * 20_000 + 37) * SR;
        assert_eq!(day_sample(k, 0), 0);
        assert_eq!(day_sample(k, 19_800), 19_800 * SR);
        assert_eq!(day_sample(k, -3_600), (DAY_S - 3_600) * SR);
        assert_eq!(tx_slot("wbs-ltc-24-utc"), Some(0));
        assert_eq!(tx_slot("wbs-ltc-100-offset"), Some(20));
        assert_eq!(offset_text(-12_600), "-03:30");
        assert_eq!(offset_text(20_700), "+05:45");
    }
}

#[cfg(test)]
mod always {
    #[test]
    fn tai_is_last() {
        assert_eq!(super::gen_of(super::TAI_GEN), (6, "tai"));
        assert_eq!(super::tx_slot("wbs-ltc-100-tai"), Some(21));
        assert_eq!(super::tx_slot("wbs-ltc-24-utc"), Some(0));
    }

    #[test]
    fn always_is_tc100_utc() {
        assert_eq!(super::flow_id(&super::RATES[super::ALWAYS / 3], super::REFS[super::ALWAYS % 3]), super::ALWAYS_FLOW);
    }
}

#[cfg(windows)]
extern "C" {
    /// the C runtime's mktime (UCRT and MSVCRT export it under this name; `mktime` itself is a header inline)
    fn _mktime64(tm: *mut libc::tm) -> libc::time_t;
}
