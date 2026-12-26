// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sender thread of one transmitter: it reads the ring into a queue and sends one packet each packet time, on
//! its own socket or through GStreamer (ipMXL-67-30-gst).
//!
//! Why a separate file: the sender is one job (pace and send). control.rs starts `sender` in a thread for each
//! running transmitter.

use crate::quality::{ImpairmentCounts, Impairment, Quality};
use crate::transmitters::{Source, Specification};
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
    Gst(GstreamerWire),
}

/// The GStreamer leg of a twin.
///
/// Why: the sender starts the pipeline again when the quality mode changes (GOOD: GStreamer packs the RTP (Real-time Transport Protocol); BAD /
/// UGLY: the Tap packs and impairs, and GStreamer sends), when the stamps get a new anchor, and after a failure
/// (5 s later, so that the sender does not try a missing GStreamer again and again).
struct GstreamerWire {
    pipe: Option<services::GstreamerPipe>,
    stream: bool,
    retry_at: Instant,
}

/// Gives the interleaved samples of `channels` channels from planar f32 LE (`channel_count` channels × `frame_count` frames), from
/// channel `first`. A channel that the chunk does not have is silent.
///
/// Why: the ring gives planar audio; a packet needs interleaved samples of only the sent channels. It is an iterator, so
/// that the queue takes the samples with no allocation for each frame (Ward-Beck-Audio-Tap#38).
pub fn pick_frames(payload: &[u8], channel_count: usize, frame_count: usize, first: usize, channels: usize) -> impl Iterator<Item = f32> + '_ {
    let sample_at = move |channel: usize, frame_index: usize| {
        if channel >= channel_count {
            return 0.0;
        }
        let offset = (channel * frame_count + frame_index) * 4;
        payload.get(offset..offset + 4).map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])).unwrap_or(0.0)
    };
    (0..frame_count).flat_map(move |frame_index| (first..first + channels).map(move |channel| sample_at(channel, frame_index)))
}

/// Repeats the first frame of the interleaved queue (`channels` samples). Why: the frame slip of a slow writer.
fn repeat_first_frame(queue: &mut VecDeque<f32>, channels: usize) {
    // The last channel of the first frame goes in front each time; after `channels` times the whole frame is there twice.
    for _ in 0..channels {
        let sample = queue[channels - 1];
        queue.push_front(sample);
    }
}

/// The shared counters and settings of one transmitter. Why: the sender writes them, and the API (Application Programming Interface) reads them.
pub(crate) struct Counters {
    pub(crate) running: Arc<AtomicBool>,
    /// The transmitter is on and sends no packets, because its source gave no audio for IDLE_AFTER (`reads_idle`).
    pub(crate) idle: Arc<AtomicBool>,
    pub(crate) packets: Arc<AtomicU64>,
    pub(crate) underruns: Arc<AtomicU64>,
    pub(crate) trims: Arc<AtomicU64>,
    pub(crate) rate: Arc<AtomicU64>,
    pub(crate) error: Arc<Mutex<Option<String>>>,
    pub(crate) quality: Arc<AtomicU8>,
    pub(crate) impairments: Arc<ImpairmentCounts>,
}

/// How long a sending transmitter waits with no audio from its source before it idles. Why: a source that stopped
/// (unrouted, its writer gone or stalled) must not keep a 1 millisecond send loop of silence running (Ward-Beck-Audio-Tap#38).
pub(crate) const IDLE_AFTER: Duration = Duration::from_secs(2);
/// The look of an idle (or not yet primed) transmitter whose queue is empty. Why: 50 looks a second, not 1000.
pub(crate) const IDLE_LOOK: Duration = Duration::from_millis(20);
/// The look while the pre-roll fills from a source that writes. Why: the pre-roll is 40 milliseconds; it starts on time.
pub(crate) const FILL_LOOK: Duration = Duration::from_millis(1);

/// Tells if a sending transmitter idles now: its source gave no audio for IDLE_AFTER and the queue is empty (every
/// frame it had is sent). Why: see IDLE_AFTER; it primes again (a new pre-roll, new stamps) when audio comes.
pub(crate) fn starved(queue_empty: bool, since_audio: Duration) -> bool {
    queue_empty && since_audio >= IDLE_AFTER
}

/// Tells if the status reads idle: the transmitter does not send, and its source gave no audio for IDLE_AFTER.
///
/// Why: a transmitter that is on but sends no packets must say so, or its "running" reads as a fault on the receivers
/// (Ward-Beck-Audio-Tap#123). It covers a source that stopped and a source that never wrote. The pre-roll of a source
/// that writes is not idle.
pub(crate) fn reads_idle(sending: bool, since_audio: Duration) -> bool {
    !sending && since_audio >= IDLE_AFTER
}

/// Gives the look of a transmitter that is not sending: IDLE_LOOK with nothing in the queue (no source, or a source
/// that writes nothing), FILL_LOOK while the pre-roll fills. Why: see IDLE_LOOK.
pub(crate) fn look(queue_empty: bool) -> Duration {
    if queue_empty { IDLE_LOOK } else { FILL_LOOK }
}

/// Sets the error of the transmitter. Why: the status shows the last error.
fn set_error(error: &Mutex<Option<String>>, message: Option<String>) {
    *error.lock().unwrap() = message;
}

/// Runs the sender of one transmitter until it stops: it sends one packet each packet time (1 millisecond, 125 µs,
/// 1.088 milliseconds …) from a queue that the ring fills.
///
/// Why: AES67 needs packets at the exact media clock rate, while the ring writer runs on its own clock.
pub(crate) fn sender(specification: Specification, group: Ipv4Addr, counters: Counters) {
    // Real-time first: a 1 millisecond loop must not wait behind the load (Ward-Beck-Audio-Tap#34).
    let _ = wbs_common::rt::promote(wbs_common::rt::PRIO);
    let Counters { running, idle, packets, underruns, trims, rate, error, quality, impairments } = counters;
    let (flow_id, source, sample_rate, frames_per_packet) = (specification.flow.clone(), specification.source, specification.sample_rate.max(1), specification.frames.max(1));
    let mut wire = match specification.engine {
        Engine::Native if dry_run() => Wire::Native(None),
        Engine::Native => match multicast_socket() {
            Ok(socket) => Wire::Native(Some(socket)),
            Err(socket_error) => {
                set_error(&error, Some(format!("socket: {socket_error}")));
                running.store(false, Ordering::Release);
                return;
            }
        },
        Engine::Gst => Wire::Gst(GstreamerWire { pipe: None, stream: false, retry_at: Instant::now() }),
    };
    let destination = SockAddr::from(SocketAddrV4::new(group, port()));
    let ssrc = fnv(&specification.id);
    let mut impairment = Impairment::new(ssrc as u64 ^ current_tai_ns()).with_frames(frames_per_packet);
    let engine = services::mxl();
    let fetch = |since: i64, maximum_frames: usize| match source {
        Source::Engine => engine.flow_pcm(&flow_id, since, maximum_frames),
        Source::LoopOut => services::receivers().pcm(&flow_id, since, maximum_frames).flatten(),
    };
    // A loop out starts without an anchor (-1): its receiver can be stopped.
    let mut cursor: i64 = match source {
        Source::Engine => fetch(-1, 256).map(|chunk| chunk.cursor).unwrap_or(0),
        Source::LoopOut => fetch(-1, 256).map(|chunk| chunk.cursor).unwrap_or(-1),
    };
    let ours = groups();
    let mut looped = false;
    let mut loop_check = Instant::now();
    // The queue limits are in time, so that each rate works the same: 40 milliseconds pre-roll, 200 milliseconds maximum,
    // ±10 milliseconds before a frame slip.
    let preroll = (sample_rate as usize * PREROLL_FRAMES / 48000).max(frames_per_packet * 2);
    let maximum_queue = sample_rate as usize * MAXIMUM_QUEUE_FRAMES / 48000;
    let band = sample_rate as f64 / 100.0;
    let channel_count = specification.channels.max(1);
    // Interleaved samples, `channel_count` for each frame, and one packet buffer that each send fills again: no
    // allocation for each frame (Ward-Beck-Audio-Tap#38).
    let mut queue: VecDeque<f32> = VecDeque::with_capacity(maximum_queue * 2 * channel_count);
    let packet_length = frames_per_packet * channel_count;
    let mut samples: Vec<f32> = Vec::with_capacity(packet_length);
    let mut sequence_number: u16 = (ssrc & 0xffff) as u16;
    // The AES67 media clock: RTP timestamp = TAI (International Atomic Time) x sample rate (mediaclk:direct=0). The packet rate is exactly that
    // clock. A receiver plays each packet at its timestamp + its link offset (Dante: 1-10 milliseconds). Thus the receiver drops
    // a stamp that is behind the wire as late. The ring's writer runs on its own clock (parec follows the sound card,
    // 1-2 % off). The queue absorbs the difference: it skips or repeats single frames. It never changes the packet
    // rate or the timestamps.
    let media_now = || ((current_tai_ns() as u128 * sample_rate as u128 / 1_000_000_000) & 0xffff_ffff) as u32;
    let mut timestamp: u32 = 0;
    let mut primed = false;
    // The last audio from the source. Why: a transmitter with no audio for IDLE_AFTER idles (`starved`).
    let mut last_audio = Instant::now();
    let target = preroll as f64;
    let mut fill = target;
    // Packet k goes out at t0 + k × frames / rate (exact, for each packet time).
    let mut start = Instant::now();
    let mut packet_index: u64 = 0;
    let due = |start: Instant, packet_index: u64| start + Duration::from_nanos((packet_index as u128 * frames_per_packet as u128 * 1_000_000_000 / sample_rate as u128) as u64);

    while running.load(Ordering::Acquire) && !wbs_common::is_shutting_down() {
        // Loop outputs: do not send while the receiver takes one of our own groups.
        if source == Source::LoopOut && loop_check.elapsed() >= Duration::from_millis(250) {
            loop_check = Instant::now();
            let now_looped = is_loop(services::receivers().source_group(&flow_id).as_deref(), &ours);
            if now_looped != looped {
                looped = now_looped;
                let mut error_text = error.lock().unwrap();
                if looped {
                    *error_text = Some(LOOP_ERROR.into());
                    println!("[AES67] TX {}: {LOOP_ERROR}, not sending", specification.id);
                } else if error_text.as_deref() == Some(LOOP_ERROR) {
                    *error_text = None;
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
            let frame_count = if chunk.sample_rate != sample_rate {
                set_error(&error, Some(format!("receiver at {} Hz: this transmitter sends {sample_rate} Hz only", chunk.sample_rate)));
                0
            } else {
                let mut error_text = error.lock().unwrap();
                if error_text.as_deref().is_some_and(|message| message.starts_with("receiver at ")) {
                    *error_text = None;
                }
                chunk.frames
            };
            if frame_count > 0 {
                queue.extend(pick_frames(&chunk.payload, chunk.channels.max(1), frame_count, specification.channel_first, channel_count));
                last_audio = Instant::now();
            }
        }
        if queue.len() / channel_count > maximum_queue {
            let drop = queue.len() / channel_count - preroll;
            queue.drain(..drop * channel_count);
            trims.fetch_add(1, Ordering::Relaxed);
        }
        // A sending transmitter whose source gave nothing for IDLE_AFTER, with all its frames sent: it idles. No
        // packets of silence each 1 millisecond; it primes again when audio comes (Ward-Beck-Audio-Tap#38).
        if primed && starved(queue.is_empty(), last_audio.elapsed()) {
            primed = false;
            if let Wire::Gst(gstreamer) = &mut wire {
                // GStreamer counts its stamps from its start: a new pipeline after the idle.
                gstreamer.pipe = None;
            }
            println!("[AES67] TX {}: no audio from {} for {} s: idle until it comes", specification.id, flow_id, IDLE_AFTER.as_secs());
        }
        if !primed {
            idle.store(reads_idle(primed, last_audio.elapsed()), Ordering::Relaxed);
            if queue.len() / channel_count < preroll {
                // No source, or a source that writes nothing (unrouted, stalled): 20 milliseconds between looks, not 1 millisecond. The 4
                // idle senders took about 15 % of one core (Ward-Beck-Audio-Tap#38). A source that writes fills the
                // pre-roll at the 1 millisecond pace as before.
                std::thread::sleep(look(queue.is_empty()));
                continue;
            }
            primed = true;
            idle.store(false, Ordering::Relaxed);
            start = Instant::now();
            packet_index = 0;
            timestamp = media_now(); // The stamp of the first send, after the pre-roll.
        }

        // Send each packet that is due (this catches up after a late wake-up).
        let now = Instant::now();
        while due(start, packet_index) <= now {
            // Frame slip: a fast writer -> skip one frame; a slow writer -> repeat one frame.
            if fill > target + band && queue.len() / channel_count > frames_per_packet + 1 {
                queue.drain(..channel_count);
            } else if fill < target - band && queue.len() >= packet_length {
                repeat_first_frame(&mut queue, channel_count);
            }
            samples.clear();
            if queue.len() >= packet_length {
                samples.extend(queue.drain(..packet_length));
            } else {
                underruns.fetch_add(1, Ordering::Relaxed);
                samples.extend(queue.drain(..));
                samples.resize(packet_length, 0.0);
            }
            let packet_quality = Quality::from_number(quality.load(Ordering::Relaxed));
            match &mut wire {
                Wire::Native(socket) => {
                    for packet in impairment.step(packet_quality, rtp_packet(sequence_number, timestamp, ssrc, &samples), &impairments) {
                        if let Some(socket) = socket.as_ref().filter(|_| !looped) {
                            if let Err(send_error) = socket.send_to(&packet, &destination) {
                                set_error(&error, Some(format!("send: {send_error}")));
                            }
                        }
                    }
                }
                Wire::Gst(gstreamer) => {
                    let stream = packet_quality != Quality::Good;
                    if gstreamer.pipe.is_some() && gstreamer.stream != stream {
                        gstreamer.pipe = None; // GOOD <-> BAD / UGLY: the other pipeline.
                        gstreamer.retry_at = Instant::now();
                    }
                    if gstreamer.pipe.is_none() && Instant::now() >= gstreamer.retry_at && !dry_run() {
                        let parameters = services::GstreamerTransmitParameters {
                            label: specification.id.clone(),
                            group,
                            port: port(),
                            ttl: ttl(),
                            host: host_v4(),
                            sample_rate,
                            channels: channel_count,
                            frames: frames_per_packet,
                            payload_type: PAYLOAD_TYPE,
                            ssrc,
                            sequence: sequence_number,
                            timestamp,
                            rtp_stream: stream,
                        };
                        match services::ipmxl().transmit(&parameters) {
                            Ok(pipe) => {
                                gstreamer.pipe = Some(pipe);
                                gstreamer.stream = stream;
                                let mut error_text = error.lock().unwrap();
                                if error_text.as_deref().is_some_and(|message| message.starts_with("gst")) {
                                    *error_text = None;
                                }
                            }
                            Err(pipeline_error) => {
                                wbs_log::log_limited(wbs_log::Level::Warn, "AES67", &specification.id, Duration::from_secs(300), &format!("TX {}: {pipeline_error}", specification.id));
                                set_error(&error, Some(format!("gst: {pipeline_error}")));
                                gstreamer.retry_at = Instant::now() + Duration::from_secs(5);
                            }
                        }
                    }
                    if let Some(pipe) = gstreamer.pipe.as_mut() {
                        let mut bytes = Vec::new();
                        if stream {
                            for packet in impairment.step(packet_quality, rtp_packet(sequence_number, timestamp, ssrc, &samples), &impairments) {
                                bytes.extend_from_slice(&(packet.len() as u16).to_be_bytes());
                                bytes.extend_from_slice(&packet);
                            }
                        } else {
                            bytes = linear_24_payload(&samples);
                        }
                        // A loop out that would loop writes nothing to the pipeline.
                        let written = if looped { Ok(()) } else { pipe.stdin.as_mut().map(|written| written.write_all(&bytes)).unwrap_or(Ok(())) };
                        if let Err(write_error) = written {
                            let tail = pipe.stderr_tail.lock().map(|tail| tail.clone()).unwrap_or_default();
                            set_error(&error, Some(format!("gst: pipeline ended ({write_error}){}", if tail.is_empty() { String::new() } else { format!(": {tail}") })));
                            gstreamer.pipe = None;
                            gstreamer.retry_at = Instant::now() + Duration::from_secs(1);
                        }
                    }
                }
            }
            sequence_number = sequence_number.wrapping_add(1);
            timestamp = timestamp.wrapping_add(frames_per_packet as u32);
            packets.fetch_add(1, Ordering::Relaxed);
            fill = 0.998 * fill + 0.002 * (queue.len() / channel_count) as f64;
            // The status gives it as rate_ppm: how far the writer's clock is from the media clock.
            let factor = (1.0 + 0.5 * (fill - target) / target).clamp(0.9, 1.1);
            rate.store(factor.to_bits(), Ordering::Relaxed);
            packet_index += 1;
            // Keep the stamps on TAI: anchor again when the system clock moved more than 10 milliseconds away from the
            // monotonic pacing clock (a step or a slew).
            let drift = media_now().wrapping_sub(timestamp) as i32;
            if drift.unsigned_abs() as f64 > band {
                timestamp = media_now();
                if let Wire::Gst(gstreamer) = &mut wire {
                    // GStreamer counts its own stamps from the offset that it started with.
                    if !gstreamer.stream {
                        gstreamer.pipe = None;
                    }
                }
            }
        }
        let wait = due(start, packet_index).saturating_duration_since(Instant::now());
        std::thread::sleep(wait.min(Duration::from_millis(1)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Why: the frame slip of a slow writer must keep the channels in their places.
    #[test]
    fn a_frame_slip_repeats_the_whole_first_frame() {
        let mut queue: VecDeque<f32> = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0].into();
        repeat_first_frame(&mut queue, 3);
        assert_eq!(queue, [1.0, 2.0, 3.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    }

    /// Why: Ward-Beck-Audio-Tap#38. A sending transmitter idles only when its source gave nothing for IDLE_AFTER and it
    /// sent every frame it had; a transmitter that does not send looks each 20 milliseconds with an empty queue, each
    /// 1 millisecond while its pre-roll fills.
    #[test]
    fn a_transmitter_with_no_audio_idles() {
        assert!(!starved(true, Duration::from_millis(500)), "a short gap keeps sending (an underrun, not an idle)");
        assert!(!starved(false, Duration::from_secs(10)), "frames still queued are sent first");
        assert!(starved(true, IDLE_AFTER));
        assert_eq!(look(true), IDLE_LOOK);
        assert_eq!(look(false), FILL_LOOK);
        assert!(IDLE_LOOK.as_millis() * 48 < crate::PREROLL_FRAMES as u128, "one idle look is shorter than the pre-roll");
    }

    /// The flow that only the fake engine has.
    const STALL_FLOW: &str = "test-flow-that-stalls";
    /// The fake source writes audio while this is true; while it is false, its writer is stalled.
    static SOURCE_WRITES: AtomicBool = AtomicBool::new(true);

    /// An engine with one flow, written at 48 kilohertz from the first read on. Why: the sender needs a source that the
    /// test can stall. It answers no other flow, so that the other tests of the crate see the inert engine.
    struct StallingEngine {
        read_at: Mutex<Instant>,
    }

    impl services::Mxl for StallingEngine {
        fn flow_pcm(&self, flow_id: &str, since: i64, maximum_frames: usize) -> Option<wbs_common::PcmChunk> {
            if flow_id != STALL_FLOW {
                return None;
            }
            let mut read_at = self.read_at.lock().unwrap();
            let frames = if SOURCE_WRITES.load(Ordering::Acquire) {
                let frames = ((read_at.elapsed().as_secs_f64() * 48000.0) as usize).min(maximum_frames);
                if frames > 0 {
                    *read_at = Instant::now();
                }
                frames
            } else {
                *read_at = Instant::now();
                0
            };
            Some(wbs_common::PcmChunk { payload: vec![0; frames * 4], cursor: since.max(0) + frames as i64, channels: 1, sample_rate: 48000, frames })
        }
    }

    /// Waits until `done` is true, at most `limit`. Why: the sender runs on its own thread.
    fn wait_for(limit: Duration, done: impl Fn() -> bool) -> bool {
        let start = Instant::now();
        while !done() {
            if start.elapsed() > limit {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }

    /// With its source stalled, a transmitter that is on reads idle within three seconds and sends no packets; with
    /// audio again it sends and reads not idle. It runs the real sender thread as a GStreamer twin with no GStreamer
    /// service, so that nothing goes on the network. Why: Ward-Beck-Audio-Tap#123.
    #[test]
    fn a_stalled_source_reads_idle_within_three_seconds() {
        assert!(!reads_idle(true, Duration::from_secs(10)), "a transmitter that sends is not idle");
        assert!(!reads_idle(false, Duration::from_millis(500)), "a pre-roll that fills is not idle");
        assert!(reads_idle(false, IDLE_AFTER));
        services::provide_mxl(Box::new(StallingEngine { read_at: Mutex::new(Instant::now()) }));
        let specification = Specification {
            index: 0,
            id: STALL_FLOW.into(),
            flow: STALL_FLOW.into(),
            label: "Stall".into(),
            channel_first: 0,
            channels: 1,
            sample_rate: 48000,
            frames: 48,
            source: Source::Engine,
            engine: Engine::Gst,
            group: None,
        };
        let (running, idle, packets) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
        let counters = Counters {
            running: running.clone(),
            idle: idle.clone(),
            packets: packets.clone(),
            underruns: Arc::default(),
            trims: Arc::default(),
            rate: Arc::default(),
            error: Arc::default(),
            quality: Arc::default(),
            impairments: Arc::default(),
        };
        let thread = std::thread::spawn(move || sender(specification, Ipv4Addr::LOCALHOST, counters));
        let sent = || packets.load(Ordering::Relaxed);
        assert!(wait_for(Duration::from_secs(1), || sent() > 100), "it sends while the source writes");
        assert!(!idle.load(Ordering::Relaxed));

        SOURCE_WRITES.store(false, Ordering::Release);
        assert!(wait_for(Duration::from_secs(3), || idle.load(Ordering::Relaxed)), "idle within three seconds of the stall");
        let sent_when_idle = sent();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(sent(), sent_when_idle, "an idle transmitter sends nothing");

        SOURCE_WRITES.store(true, Ordering::Release);
        assert!(wait_for(Duration::from_secs(1), || sent() > sent_when_idle + 100), "it sends again");
        assert!(!idle.load(Ordering::Relaxed));

        running.store(false, Ordering::Release);
        thread.join().unwrap();
    }
}
