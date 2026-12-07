// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! TC-R: the LTC reader (user, 2026-12-06: "a time code reader and decoder … an audio receiver that has a list of
//! started LTC and a few audio inputs … it can listen to LTC and decode and decipher the bits that make it work").
//!
//! One MXL receiver (any flow, the channel picked), read behind its write head fifty times a second and decoded by
//! wbs_generators::ltc::Decoder: the last word's label, its rate (the highest frame label heard + the drop-frame
//! flag), colour frame, user bits, the binary group flags, the parity, the 80 bits themselves, and the rate the bit
//! cells say. Locked while a word came in the last quarter second. The source is kept in ltc-reader.json.
//!
//! GET  /api/ltc → "reader": {source, channel, label, channels, locked, tc, rate, drop, colour, user, flags,
//!                  parity_ok, bits, fps_heard, peak_dbfs, rms_dbfs, scope: [the last 480 samples], words, error}
//! POST /api/ltc   {"reader": {"source": "<flow id>" | "", "channel": n}}

use serde_json::{json, Map, Value};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use wbs_generators::ltc::{rate_of, Decoder, Word};
use wbs_rackio::{lock, Reader};

/// Samples of raw PCM the status carries (10 ms at 48 kHz: 20 … 80 bit cells)
const SCOPE: usize = 480;

#[derive(Default)]
struct State {
    source: String,
    channel: usize,
    /// bumped on a change of source or channel: the thread opens again
    rev: u64,
    label: String,
    channels: usize,
    last: Option<Word>,
    /// (when, frame label) of the words of the last 1.5 s, for the rate
    recent: Vec<(std::time::Instant, u32)>,
    fps_heard: f64,
    peak: f32,
    /// the last SCOPE samples of the channel read (the raw PCM), and their RMS
    scope: Vec<f32>,
    rms: f32,
    words: u64,
    error: String,
}

fn st() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| {
        let (source, channel) = load();
        Mutex::new(State { source, channel, ..State::default() })
    })
}

fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("ltc-reader.json")
}

fn load() -> (String, usize) {
    let v: Value = std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    (v.get("source").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(crate::ALWAYS_FLOW).to_string(), v.get("channel").and_then(Value::as_u64).unwrap_or(0) as usize)
}

pub fn start() {
    let _ = st();
    std::thread::Builder::new().name("ltc-reader".into()).spawn(run).ok();
}

fn run() {
    let mut rev = u64::MAX;
    let mut r: Option<Reader> = None;
    let mut dec = Decoder::new(48_000);
    let mut cursor = 0usize;
    let mut ch = 0usize;
    loop {
        std::thread::sleep(Duration::from_millis(20));
        {
            let mut g = lock(st());
            if g.rev != rev || (r.is_none() && !g.source.is_empty()) {
                rev = g.rev;
                r = None;
                (g.last, g.words, g.fps_heard, g.peak, g.label, g.channels) = (None, 0, 0.0, 0.0, String::new(), 0);
                (g.rms, g.scope) = (0.0, Vec::new());
                g.recent.clear();
                g.error.clear();
                if !g.source.is_empty() {
                    match Reader::open(&g.source) {
                        Some(x) => {
                            g.label = x.label();
                            g.channels = x.channels();
                            ch = g.channel.min(x.channels().saturating_sub(1));
                            dec = Decoder::new(x.rate());
                            cursor = x.head().unwrap_or(0);
                            r = Some(x);
                        }
                        None => g.error = format!("{} not found", g.source),
                    }
                }
            }
        }
        let Some(x) = r.as_ref() else { continue };
        let Some(head) = x.head() else { continue };
        let len = x.len();
        let n = (head + len - cursor) % len;
        if n == 0 {
            continue;
        }
        let n = n.min(len / 2);
        let block = x.read(cursor, n);
        cursor = (cursor + n) % len;
        let Some(samples) = block.get(ch) else { continue };
        let words = dec.push(samples);
        let tail = &samples[samples.len().saturating_sub(SCOPE)..];
        let rms = (tail.iter().map(|v| v * v).sum::<f32>() / tail.len().max(1) as f32).sqrt();
        let now = std::time::Instant::now();
        let mut g = lock(st());
        g.peak = dec.peak();
        g.rms = rms;
        g.scope.extend_from_slice(tail);
        let over = g.scope.len().saturating_sub(SCOPE);
        g.scope.drain(..over);
        g.fps_heard = dec.fps();
        g.words += words.len() as u64;
        for w in &words {
            g.recent.push((now, w.tc.f));
        }
        g.recent.retain(|(t, _)| now.duration_since(*t) < Duration::from_millis(1500));
        if let Some(w) = words.into_iter().last() {
            g.last = Some(w);
        } else if g.recent.is_empty() {
            g.last = None; // nothing for 1.5 s: unlocked
        }
    }
}

pub fn status() -> Value {
    let g = lock(st());
    let fresh = g.recent.last().is_some_and(|(t, _)| t.elapsed() < Duration::from_millis(250));
    let max_f = g.recent.iter().map(|(_, f)| *f).max().unwrap_or(0);
    let w = g.last.as_ref();
    json!({
        "source": g.source,
        "channel": g.channel,
        "label": g.label,
        "channels": g.channels,
        "locked": fresh,
        "tc": w.map(|w| w.tc.to_string()),
        "rate": w.map(|w| rate_of(max_f, w.drop)),
        "drop": w.map(|w| w.drop),
        "colour": w.map(|w| w.colour),
        "user": w.map(|w| w.user.clone()),
        "flags": w.map(|w| w.flags.to_vec()),
        "parity_ok": w.map(|w| w.parity_ok),
        "bits": w.map(|w| w.bits.iter().map(|b| if *b { '1' } else { '0' }).collect::<String>()),
        "fps_heard": (g.fps_heard * 100.0).round() / 100.0,
        "peak_dbfs": if g.peak > 0.0 { ((20.0 * g.peak.log10()) * 10.0).round() / 10.0 } else { -120.0 },
        "rms_dbfs": if g.rms > 0.0 { ((20.0 * g.rms.log10()) * 10.0).round() / 10.0 } else { -120.0 },
        "scope": g.scope.iter().map(|v| (v * 1000.0).round() / 1000.0).collect::<Vec<f32>>(),
        "words": g.words,
        "error": g.error,
    })
}

pub fn post(m: &Map<String, Value>) -> Result<(), String> {
    let mut g = lock(st());
    if let Some(s) = m.get("source") {
        let s = s.as_str().ok_or("reader.source: a flow id, or \"\" (TC100 UTC)")?;
        // nothing picked: TC100 UTC (user, 2026-12-06: "it should always be TCR tied to TC100 UTC")
        g.source = if s.is_empty() { crate::ALWAYS_FLOW } else { s }.to_string();
    }
    if let Some(c) = m.get("channel") {
        g.channel = c.as_u64().ok_or("reader.channel: 0 …")? as usize;
    }
    g.rev += 1;
    let _ = std::fs::write(path(), json!({"source": g.source, "channel": g.channel}).to_string());
    Ok(())
}
