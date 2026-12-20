// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sender thread of one transmitter: it reads the ring into a queue and sends one packet each packet time, on
//! its own socket or through GStreamer (ipMXL-67-30-gst).
//!
//! Why a separate file: the sender is one job (pace and send). control.rs starts `sender` in a thread for each
//! running transmitter.

use crate::quality::{ImpairmentCounts, Impairment, Quality};
use crate::transmitters::{Source, Spec};
use crate::wire::{linear_24_payload, multicast_socket, rtp_packet};
use crate::{dry_run, fnv, groups, host_v4, is_loop, port, ttl, Engine, LOOP_ERROR, MAXIMUM_QUEUE_FRAMES, PAYLOAD_TYPE};
use crate::PREROLL_FRAMES;
use socket2::{SockAddr, Socket};
use std::collections::VecDeque;
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wbs_common::current_tai_ns;
use wbs_plugin::services;

/// Where the packets of a transmitter go: a socket of its own, or an ipMXL-67-30-gst pipeline.
/// Why: the native transmitter and its twin share the sender.
enum Wire {
    Native(Option<Socket>),
    Gst(GstWire),
}

/// The GStreamer leg of a twin.
///
/// Why: the sender starts the pipeline again when the quality mode changes (GOOD: GStreamer packs the RTP; BAD /
/// UGLY: the Tap packs and impairs, and GStreamer sends), when the stamps get a new anchor, and after a failure
/// (5 s later, so that the sender does not try a missing GStreamer again and again).
struct GstWire {
    pipe: Option<services::GstPipe>,
    stream: bool,
    retry_at: Instant,
}

/// Gives interleaved frames of `channels` channels from planar f32 LE (`nch` channels × `n` frames), from channel
/// `first`. A channel that the chunk does not have is silent.
///
/// Why: the ring gives planar audio; a packet needs interleaved frames of only the sent channels.
pub fn pick_frames(payload: &[u8], nch: usize, n: usize, first: usize, channels: usize) -> Vec<Vec<f32>> {
    let at = |c: usize, i: usize| {
        if c >= nch {
            return 0.0;
        }
        let o = (c * n + i) * 4;
        payload.get(o..o + 4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).unwrap_or(0.0)
    };
    (0..n).map(|i| (first..first + channels).map(|c| at(c, i)).collect()).collect()
}

/// The shared counters and settings of one transmitter. Why: the sender writes them, and the API reads them.
pub(crate) struct Counters {
    pub(crate) running: Arc<AtomicBool>,
    pub(crate) packets: Arc<AtomicU64>,
    pub(crate) underruns: Arc<AtomicU64>,
    pub(crate) trims: Arc<AtomicU64>,
    pub(crate) rate: Arc<AtomicU64>,
    pub(crate) error: Arc<Mutex<Option<String>>>,
    pub(crate) quality: Arc<AtomicU8>,
    pub(crate) impair: Arc<ImpairmentCounts>,
}

/// How long a sending transmitter waits with no audio from its source before it idles. Why: a source that stopped
/// (unrouted, its writer gone or stalled) must not keep a 1 ms send loop of silence running (Ward-Beck-Audio-Tap#38).
pub(crate) const IDLE_AFTER: Duration = Duration::from_secs(2);
/// The look of an idle (or not yet primed) transmitter whose queue is empty. Why: 50 looks a second, not 1000.
pub(crate) const IDLE_LOOK: Duration = Duration::from_millis(20);
/// The look while the pre-roll fills from a source that writes. Why: the pre-roll is 40 ms; it starts on time.
pub(crate) const FILL_LOOK: Duration = Duration::from_millis(1);

/// Tells if a sending transmitter idles now: its source gave no audio for IDLE_AFTER and the queue is empty (every
/// frame it had is sent). Why: see IDLE_AFTER; it primes again (a new pre-roll, new stamps) when audio comes.
pub(crate) fn starved(queue_empty: bool, since_audio: Duration) -> bool {
    queue_empty && since_audio >= IDLE_AFTER
}

/// Gives the look of a transmitter that is not sending: IDLE_LOOK with nothing in the queue (no source, or a source
/// that writes nothing), FILL_LOOK while the pre-roll fills. Why: see IDLE_LOOK.
pub(crate) fn look(queue_empty: bool) -> Duration {
    if queue_empty { IDLE_LOOK } else { FILL_LOOK }
}

/// Sets the error of the transmitter. Why: the status shows the last error.
fn set_error(error: &Mutex<Option<String>>, msg: Option<String>) {
    *error.lock().unwrap() = msg;
}

/// Runs the sender of one transmitter until it stops: it sends one packet each packet time (1 ms, 125 µs,
/// 1.088 ms …) from a queue that the ring fills.
///
/// Why: AES67 needs packets at the exact media clock rate, while the ring writer runs on its own clock.
pub(crate) fn sender(spec: Spec, group: Ipv4Addr, c: Counters) {
    // Real-time first: a 1 ms loop must not wait behind the load (Ward-Beck-Audio-Tap#34).
    let _ = wbs_common::rt::promote(wbs_common::rt::PRIO);
    let Counters { running, packets, underruns, trims, rate, error, quality, impair } = c;
    let (flow_id, source, sample_rate, frames_pp) = (spec.flow.clone(), spec.source, spec.sample_rate.max(1), spec.frames.max(1));
    let mut wire = match spec.engine {
        Engine::Native if dry_run() => Wire::Native(None),
        Engine::Native => match multicast_socket() {
            Ok(s) => Wire::Native(Some(s)),
            Err(e) => {
                set_error(&error, Some(format!("socket: {e}")));
                running.store(false, Ordering::Release);
                return;
            }
        },
        Engine::Gst => Wire::Gst(GstWire { pipe: None, stream: false, retry_at: Instant::now() }),
    };
    let dest = SockAddr::from(SocketAddrV4::new(group, port()));
    let ssrc = fnv(&spec.id);
    let mut net = Impairment::new(ssrc as u64 ^ current_tai_ns()).with_frames(frames_pp);
    let eng = services::mxl();
    let fetch = |since: i64, max: usize| match source {
        Source::Engine => eng.flow_pcm(&flow_id, since, max),
        Source::LoopOut => services::receivers().pcm(&flow_id, since, max).flatten(),
    };
    // A loop out starts without an anchor (-1): its receiver can be stopped.
    let mut cursor: i64 = match source {
        Source::Engine => fetch(-1, 256).map(|c| c.cursor).unwrap_or(0),
        Source::LoopOut => fetch(-1, 256).map(|c| c.cursor).unwrap_or(-1),
    };
    let ours = groups();
    let mut looped = false;
    let mut loop_check = Instant::now();
    // The queue limits are in time, so that each rate works the same: 40 ms pre-roll, 200 ms maximum,
    // ±10 ms before a frame slip.
    let preroll = (sample_rate as usize * PREROLL_FRAMES / 48000).max(frames_pp * 2);
    let max_queue = sample_rate as usize * MAXIMUM_QUEUE_FRAMES / 48000;
    let band = sample_rate as f64 / 100.0;
    let nch = spec.channels.max(1);
    let mut queue: VecDeque<Vec<f32>> = VecDeque::with_capacity(max_queue * 2);
    let mut seq: u16 = (ssrc & 0xffff) as u16;
    // The AES67 media clock: RTP timestamp = TAI x sample rate (mediaclk:direct=0). The packet rate is exactly that
    // clock. A receiver plays each packet at its timestamp + its link offset (Dante: 1-10 ms). Thus the receiver drops
    // a stamp that is behind the wire as late. The ring's writer runs on its own clock (parec follows the sound card,
    // 1-2 % off). The queue absorbs the difference: it skips or repeats single frames. It never changes the packet
    // rate or the timestamps.
    let media_now = || ((current_tai_ns() as u128 * sample_rate as u128 / 1_000_000_000) & 0xffff_ffff) as u32;
    let mut ts: u32 = 0;
    let mut primed = false;
    // The last audio from the source. Why: a transmitter with no audio for IDLE_AFTER idles (`starved`).
    let mut last_audio = Instant::now();
    let target = preroll as f64;
    let mut fill = target;
    // Packet k goes out at t0 + k × frames / rate (exact, for each packet time).
    let mut t0 = Instant::now();
    let mut k: u64 = 0;
    let due = |t0: Instant, k: u64| t0 + Duration::from_nanos((k as u128 * frames_pp as u128 * 1_000_000_000 / sample_rate as u128) as u64);

    while running.load(Ordering::Acquire) && !wbs_common::is_shutting_down() {
        // Loop outs: do not send while the receiver takes one of our own groups.
        if source == Source::LoopOut && loop_check.elapsed() >= Duration::from_millis(250) {
            loop_check = Instant::now();
            let now_looped = is_loop(services::receivers().source_group(&flow_id).as_deref(), &ours);
            if now_looped != looped {
                looped = now_looped;
                let mut e = error.lock().unwrap();
                if looped {
                    *e = Some(LOOP_ERROR.into());
                    println!("[AES67] TX {}: {LOOP_ERROR}, not sending", spec.id);
                } else if e.as_deref() == Some(LOOP_ERROR) {
                    *e = None;
                }
            }
        }
        // Read all that the ring wrote since the last pass (planar f32 LE).
        let got = fetch(cursor, 4800);
        if got.is_none() && source == Source::LoopOut {
            cursor = -1; // The receiver stopped: anchor again on its next ring.
        }
        if let Some(chunk) = got {
            cursor = chunk.cursor;
            let n = if chunk.sample_rate != sample_rate {
                set_error(&error, Some(format!("receiver at {} Hz: this transmitter sends {sample_rate} Hz only", chunk.sample_rate)));
                0
            } else {
                let mut e = error.lock().unwrap();
                if e.as_deref().is_some_and(|m| m.starts_with("receiver at ")) {
                    *e = None;
                }
                chunk.frames
            };
            if n > 0 {
                queue.extend(pick_frames(&chunk.payload, chunk.channels.max(1), n, spec.channel_first, nch));
                last_audio = Instant::now();
            }
        }
        if queue.len() > max_queue {
            let drop = queue.len() - preroll;
            queue.drain(..drop);
            trims.fetch_add(1, Ordering::Relaxed);
        }
        // A sending transmitter whose source gave nothing for IDLE_AFTER, with all its frames sent: it idles. No
        // packets of silence each 1 ms; it primes again when audio comes (Ward-Beck-Audio-Tap#38).
        if primed && starved(queue.is_empty(), last_audio.elapsed()) {
            primed = false;
            if let Wire::Gst(g) = &mut wire {
                // GStreamer counts its stamps from its start: a new pipeline after the idle.
                g.pipe = None;
            }
            println!("[AES67] TX {}: no audio from {} for {} s: idle until it comes", spec.id, flow_id, IDLE_AFTER.as_secs());
        }
        if !primed {
            if queue.len() < preroll {
                // No source, or a source that writes nothing (unrouted, stalled): 20 ms between looks, not 1 ms. The 4
                // idle senders took approx. 15 % of one core (Ward-Beck-Audio-Tap#38). A source that writes fills the
                // pre-roll at the 1 ms pace as before.
                std::thread::sleep(look(queue.is_empty()));
                continue;
            }
            primed = true;
            t0 = Instant::now();
            k = 0;
            ts = media_now(); // The stamp of the first send, after the pre-roll.
        }

        // Send each packet that is due (this catches up after a late wake-up).
        let now = Instant::now();
        while due(t0, k) <= now {
            // Frame slip: a fast writer -> skip one frame; a slow writer -> repeat one frame.
            if fill > target + band && queue.len() > frames_pp + 1 {
                queue.pop_front();
            } else if fill < target - band && queue.len() >= frames_pp {
                if let Some(f) = queue.front().cloned() {
                    queue.push_front(f);
                }
            }
            let frames: Vec<Vec<f32>> = if queue.len() >= frames_pp {
                queue.drain(..frames_pp).collect()
            } else {
                underruns.fetch_add(1, Ordering::Relaxed);
                let mut f: Vec<Vec<f32>> = queue.drain(..).collect();
                f.resize(frames_pp, vec![0.0; nch]);
                f
            };
            let q = Quality::from_number(quality.load(Ordering::Relaxed));
            match &mut wire {
                Wire::Native(sock) => {
                    for pkt in net.step(q, rtp_packet(seq, ts, ssrc, &frames), &impair) {
                        if let Some(s) = sock.as_ref().filter(|_| !looped) {
                            if let Err(e) = s.send_to(&pkt, &dest) {
                                set_error(&error, Some(format!("send: {e}")));
                            }
                        }
                    }
                }
                Wire::Gst(g) => {
                    let stream = q != Quality::Good;
                    if g.pipe.is_some() && g.stream != stream {
                        g.pipe = None; // GOOD <-> BAD / UGLY: the other pipeline.
                        g.retry_at = Instant::now();
                    }
                    if g.pipe.is_none() && Instant::now() >= g.retry_at && !dry_run() {
                        let p = services::GstTxParams {
                            label: spec.id.clone(),
                            group,
                            port: port(),
                            ttl: ttl(),
                            host: host_v4(),
                            sample_rate,
                            channels: nch,
                            frames: frames_pp,
                            payload_type: PAYLOAD_TYPE,
                            ssrc,
                            seq,
                            timestamp: ts,
                            rtp_stream: stream,
                        };
                        match services::ipmxl().tx(&p) {
                            Ok(pipe) => {
                                g.pipe = Some(pipe);
                                g.stream = stream;
                                let mut e = error.lock().unwrap();
                                if e.as_deref().is_some_and(|m| m.starts_with("gst")) {
                                    *e = None;
                                }
                            }
                            Err(e) => {
                                wbs_log::log_limited(wbs_log::Level::Warn, "AES67", &spec.id, Duration::from_secs(300), &format!("TX {}: {e}", spec.id));
                                set_error(&error, Some(format!("gst: {e}")));
                                g.retry_at = Instant::now() + Duration::from_secs(5);
                            }
                        }
                    }
                    if let Some(pipe) = g.pipe.as_mut() {
                        let mut bytes = Vec::new();
                        if stream {
                            for pkt in net.step(q, rtp_packet(seq, ts, ssrc, &frames), &impair) {
                                bytes.extend_from_slice(&(pkt.len() as u16).to_be_bytes());
                                bytes.extend_from_slice(&pkt);
                            }
                        } else {
                            bytes = linear_24_payload(&frames);
                        }
                        // A loop out that would loop writes nothing to the pipeline.
                        let w = if looped { Ok(()) } else { pipe.stdin.as_mut().map(|w| w.write_all(&bytes)).unwrap_or(Ok(())) };
                        if let Err(e) = w {
                            let tail = pipe.stderr_tail.lock().map(|t| t.clone()).unwrap_or_default();
                            set_error(&error, Some(format!("gst: pipeline ended ({e}){}", if tail.is_empty() { String::new() } else { format!(": {tail}") })));
                            g.pipe = None;
                            g.retry_at = Instant::now() + Duration::from_secs(1);
                        }
                    }
                }
            }
            seq = seq.wrapping_add(1);
            ts = ts.wrapping_add(frames_pp as u32);
            packets.fetch_add(1, Ordering::Relaxed);
            fill = 0.998 * fill + 0.002 * queue.len() as f64;
            // The status gives it as rate_ppm: how far the writer's clock is from the media clock.
            let factor = (1.0 + 0.5 * (fill - target) / target).clamp(0.9, 1.1);
            rate.store(factor.to_bits(), Ordering::Relaxed);
            k += 1;
            // Keep the stamps on TAI: anchor again when the system clock moved more than 10 ms away from the
            // monotonic pacing clock (a step or a slew).
            let drift = media_now().wrapping_sub(ts) as i32;
            if drift.unsigned_abs() as f64 > band {
                ts = media_now();
                if let Wire::Gst(g) = &mut wire {
                    // GStreamer counts its own stamps from the offset that it started with.
                    if !g.stream {
                        g.pipe = None;
                    }
                }
            }
        }
        let wait = due(t0, k).saturating_duration_since(Instant::now());
        std::thread::sleep(wait.min(Duration::from_millis(1)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sending transmitter idles only when its source gave nothing for IDLE_AFTER and it sent every frame it had;
    /// a transmitter that does not send looks each 20 ms with an empty queue, each 1 ms while its pre-roll fills.
    /// Why: Ward-Beck-Audio-Tap#38.
    #[test]
    fn a_transmitter_with_no_audio_idles() {
        assert!(!starved(true, Duration::from_millis(500)), "a short gap keeps sending (an underrun, not an idle)");
        assert!(!starved(false, Duration::from_secs(10)), "frames still queued are sent first");
        assert!(starved(true, IDLE_AFTER));
        assert_eq!(look(true), IDLE_LOOK);
        assert_eq!(look(false), FILL_LOOK);
        assert!(IDLE_LOOK.as_millis() * 48 < crate::PREROLL_FRAMES as u128, "one idle look is shorter than the pre-roll");
    }
}
