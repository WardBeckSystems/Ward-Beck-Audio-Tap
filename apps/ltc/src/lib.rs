// Copyright (c) 2026 Ward-Beck Systems (Ward-Beck.com - Ward-Beck.ca). All rights reserved.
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
//! GET  /api/ltc   {ntp: {synchronized, pps}, local_offset_s, offsets: [s], rates: [{key, model, fps, name, drop,
//!                  offset_s, gens: [{ref, flow_id, label, tc, locked}]}]}
//! POST /api/ltc   {"key": "29df", "offset_s": 19800}  (the OFFSET generator of that rate; kept in ltc.json)

mod plugin;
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

/// The group index (aes67) of a generator: .161 … .181, rate by rate, UTC / COMPUTER / OFFSET.
pub fn tx_slot(flow_id: &str) -> Option<usize> {
    RATES.iter().enumerate().find_map(|(i, r)| REFS.iter().position(|rf| flow_id == self::flow_id(r, rf)).map(|j| i * 3 + j))
}

/// Shared with the writing loop.
struct Clocks {
    ntp: AtomicBool,
    pps: AtomicBool,
    /// the computer's zone offset, seconds east of UTC
    local: AtomicI64,
    /// the OFFSET generator's offset per rate, seconds
    offset: [AtomicI64; RATES.len()],
}

fn clocks() -> &'static Clocks {
    static C: OnceLock<Clocks> = OnceLock::new();
    C.get_or_init(|| {
        let saved = load();
        Clocks {
            ntp: AtomicBool::new(false),
            pps: AtomicBool::new(false),
            local: AtomicI64::new(local_offset()),
            offset: std::array::from_fn(|i| AtomicI64::new(saved.get(RATES[i].key).copied().unwrap_or(0))),
        }
    })
}

fn save_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("ltc.json")
}

fn load() -> BTreeMap<String, i64> {
    std::fs::read_to_string(save_path())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .map(|m| m.into_iter().filter_map(|(k, v)| v.as_i64().map(|s| (k, s))).collect())
        .unwrap_or_default()
}

fn save() {
    let c = clocks();
    let m: Map<String, Value> = RATES.iter().enumerate().map(|(i, r)| (r.key.to_string(), json!(c.offset[i].load(Ordering::Relaxed)))).collect();
    let _ = std::fs::write(save_path(), Value::Object(m).to_string());
}

/// The local zone's offset now (seconds east of UTC, daylight saving included).
fn local_offset() -> i64 {
    // SAFETY: localtime_r writes only into `tm`
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return 0;
        }
        tm.tm_gmtoff
    }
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
    rate_i: usize,
    rf: &'static str,
    ltc: Ltc,
    flow: Arc<MxlFlow>,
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
}

fn write_loop() {
    let e = engine();
    let mut gens: Vec<Gen> = RATES
        .iter()
        .enumerate()
        .flat_map(|(i, r)| REFS.iter().map(move |rf| (i, *r, *rf)))
        .map(|(i, r, rf)| {
            let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), &flow_id(&r, rf), &label(&r, rf), SAMPLE_RATE, 1, SR as usize * RING_S, 256, "generator"));
            wbs_mxl::register_flow(f.clone());
            Gen { rate_i: i, rf, ltc: Ltc::new(r, SAMPLE_RATE), flow: f }
        })
        .collect();
    wbs_log::info("ltc", &format!("{} LTC generators writing (48 kHz mono)", gens.len()));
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
        for g in gens.iter_mut() {
            let out = &mut buf[..n];
            g.ltc.fill(day_sample(cursor, shift(g.rate_i, g.rf)), out);
            wbs_mxl::write_planar_at(&g.flow, cursor, &[out.to_vec()]);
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
            let gens: Vec<Value> = REFS
                .iter()
                .map(|rf| {
                    let s = shift(i, rf);
                    json!({
                        "ref": rf,
                        "flow_id": flow_id(r, rf),
                        "label": label(r, rf),
                        "tc": gen.label_at(day_sample(now, s)).to_string(),
                        "shift_s": s,
                        "locked": ntp,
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
    })
}

/// POST /api/ltc {"key", "offset_s"}
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let key = d.get("key").and_then(Value::as_str).ok_or("key: one of 24, 25, 29df, 30, 59df, 60, 100")?;
    let i = RATES.iter().position(|r| r.key == key).ok_or_else(|| format!("no LTC rate {key}"))?;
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
