// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The browser tab, into the router (user, 2026-12-09: "i cant seem to route the browser to the other modules").
//!
//! The XTM page's "Browser Tab" input is audio only the browser has (getDisplayMedia). While the tab is routed to a
//! router output, the page sends it here in short POSTs (~40 ms each, one in flight at a time), and it becomes an MXL
//! flow like any other, `wbs-flow-browser-tab` ("BROWSER TAB", 2 ch, 48 kHz), which the router's outputs take.
//!
//! POST /api/ingest/browser-tab   body: raw little-endian Float32, interleaved L R, 48 kHz (whole frames, ≤ 1 s)
//!                                answers 204 at once (the page holds no connection open)
//! GET  /api/ingest/browser-tab   {flow, label, channels, rate, receiving, depth_ms, frames_in, underruns, dropped}
//!
//! The page's clock is not the TAP's: the chunks wait in a small queue and a writer on the TAI clock takes them out,
//! so the flow's head is always at the clock (the router's outputs run as far as their slowest input has written,
//! and a head that stood still would hold them back). Playback starts once ~40 ms is queued; the queue running dry
//! (a gap, the share stopped) writes silence and starts over from the next chunk; more than ~200 ms queued drops the
//! oldest back to ~40 ms (the live edge). The flow, once made, is written for as long as the TAP runs: silence when
//! nothing is sent, never stopped, so a router output that takes it never waits on it.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::{lock, MAX_BLOCK, RING_S};

/// The tab's flow.
pub const TAB_FLOW: &str = "wbs-flow-browser-tab";
pub const TAB_LABEL: &str = "BROWSER TAB";
pub const CHANNELS: usize = 2;
pub const RATE: u32 = 48000;
/// Queued before playing (and what an overfull queue is cut back to): 40 ms.
const TARGET: usize = 1920;
/// Most queued: 200 ms; more, the oldest goes.
const MAX_DEPTH: usize = 9600;
/// Largest body taken: one second.
const MAX_BODY: usize = RATE as usize * CHANNELS * 4;
/// The writer's tick.
const TICK: Duration = Duration::from_millis(2);
/// No chunk for this long: not receiving (the status says so; the writer writes silence anyway).
const IDLE: Duration = Duration::from_secs(2);

/// The page's chunk: raw little-endian Float32, whole interleaved frames; not a number is silence.
pub fn decode(body: &[u8]) -> Result<Vec<f32>, String> {
    if body.is_empty() || !body.len().is_multiple_of(CHANNELS * 4) {
        return Err(format!("{} bytes: whole frames of {CHANNELS} little-endian Float32", body.len()));
    }
    if body.len() > MAX_BODY {
        return Err(format!("{} bytes: at most one second ({MAX_BODY})", body.len()));
    }
    Ok(body
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .map(|v| if v.is_finite() { v } else { 0.0 })
        .collect())
}

/// The queue between the page's chunks and the clock (interleaved).
#[derive(Default)]
pub struct Queue {
    q: VecDeque<f32>,
    primed: bool,
    last: Option<Instant>,
    frames_in: u64,
    underruns: u64,
    dropped: u64,
}

impl Queue {
    fn depth(&self) -> usize {
        self.q.len() / CHANNELS
    }

    /// A chunk in (interleaved); an overfull queue goes back to the live edge.
    pub fn push(&mut self, s: &[f32]) {
        self.q.extend(s.iter().copied());
        self.frames_in += (s.len() / CHANNELS) as u64;
        self.last = Some(Instant::now());
        if self.depth() > MAX_DEPTH {
            let cut = (self.depth() - TARGET) * CHANNELS;
            self.q.drain(..cut);
            self.dropped += (cut / CHANNELS) as u64;
        }
    }

    /// `n` frames out, planar: silence until ~40 ms is queued; run dry, the rest is silence and it primes again.
    pub fn take(&mut self, n: usize) -> Vec<Vec<f64>> {
        let mut out = vec![vec![0.0f64; n]; CHANNELS];
        if !self.primed {
            if self.depth() < TARGET {
                return out;
            }
            self.primed = true;
        }
        let have = self.depth().min(n);
        for i in 0..have {
            for c in out.iter_mut() {
                c[i] = self.q.pop_front().unwrap_or(0.0) as f64;
            }
        }
        if have < n {
            self.underruns += 1;
            self.primed = false;
        }
        out
    }
}

fn queue() -> &'static Mutex<Queue> {
    static Q: OnceLock<Mutex<Queue>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(Queue::default()))
}

/// POST /api/ingest/browser-tab: queue the chunk (the writer starts with the first).
pub fn post(body: &[u8]) -> Result<(), String> {
    let s = decode(body)?;
    lock(queue()).push(&s);
    start();
    Ok(())
}

/// GET /api/ingest/browser-tab
pub fn status() -> Value {
    let q = lock(queue());
    let receiving = q.last.is_some_and(|t| t.elapsed() < IDLE);
    json!({"flow": TAB_FLOW, "label": TAB_LABEL, "channels": CHANNELS, "rate": RATE, "receiving": receiving,
           "depth_ms": (q.depth() as f64 * 1000.0 / RATE as f64).round(), "frames_in": q.frames_in,
           "underruns": q.underruns, "dropped": q.dropped, "writing": STARTED.get().is_some()})
}

static STARTED: OnceLock<()> = OnceLock::new();

/// The flow and its writer, made once (with the first chunk).
fn start() {
    if STARTED.set(()).is_err() {
        return;
    }
    std::thread::Builder::new().name("ingest-tab".into()).spawn(writer).ok();
}

fn writer() {
    let e = engine();
    let flow = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), TAB_FLOW, TAB_LABEL, RATE, CHANNELS, RATE as usize * RING_S, 256, "browser"));
    wbs_mxl::register_flow(flow.clone());
    wbs_log::info("router", &format!("writing {TAB_FLOW} (the page's browser tab, {CHANNELS} ch)"));
    let mut next = 0u64;
    loop {
        let now = ((wbs_common::current_tai_ns() as u128 * RATE as u128) / 1_000_000_000u128) as u64;
        if next == 0 || next > now || now - next > MAX_BLOCK as u64 {
            next = now; // a start, or a stall: from the live edge
        } else if now > next {
            let n = (now - next) as usize;
            let planar = lock(queue()).take(n);
            wbs_mxl::write_planar_at(&flow, next, &planar);
            next = now;
        }
        std::thread::sleep(TICK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    #[test]
    fn decodes_whole_frames() {
        assert_eq!(decode(&bytes(&[0.5, -0.25, 1.0, f32::NAN])).unwrap(), vec![0.5, -0.25, 1.0, 0.0]);
        assert!(decode(&[]).is_err());
        assert!(decode(&bytes(&[0.5])).is_err(), "half a frame");
        assert!(decode(&[0u8; 9]).is_err());
        assert!(decode(&vec![0u8; MAX_BODY + 8]).is_err(), "over a second");
    }

    #[test]
    fn primes_plays_and_runs_dry() {
        let mut q = Queue::default();
        let chunk: Vec<f32> = (0..TARGET).flat_map(|i| [i as f32, -(i as f32)]).collect();
        q.push(&chunk[..chunk.len() / 2]);
        assert!(q.take(10).iter().all(|c| c.iter().all(|v| *v == 0.0)), "silence until 40 ms queued");
        q.push(&chunk[chunk.len() / 2..]);
        let out = q.take(4);
        assert_eq!(out[0], vec![0.0, 1.0, 2.0, 3.0], "left, de-interleaved, in order");
        assert_eq!(out[1], vec![0.0, -1.0, -2.0, -3.0]);
        let rest = q.take(TARGET); // 4 short: the tail is silence and it primes again
        assert_eq!(rest[0][TARGET - 5], (TARGET - 1) as f32 as f64);
        assert_eq!(rest[0][TARGET - 4], 0.0);
        assert_eq!(q.underruns, 1);
        assert!(!q.primed);
    }

    #[test]
    fn an_overfull_queue_goes_to_the_live_edge() {
        let mut q = Queue::default();
        let frames = MAX_DEPTH + 100;
        let s: Vec<f32> = (0..frames).flat_map(|i| [i as f32, 0.0]).collect();
        q.push(&s);
        assert_eq!(q.depth(), TARGET);
        assert_eq!(q.dropped as usize, frames - TARGET);
        assert_eq!(q.take(1)[0][0], (frames - TARGET) as f64, "the newest 40 ms kept");
    }
}
