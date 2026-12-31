// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sender thread of one transmitter: it reads the ring into a queue and sends one packet each packet time, on
//! its own socket or through GStreamer (ipMXL-67-30-gst).
//!
//! A transmitter that is on sends from its start until it stops (Ward-Beck-Audio-Tap#123): the source audio, or paced
//! silence on the same sequence numbers and media clock while the source gives none.
//!
//! Why a separate file: the sender is one job (pace and send). control.rs starts `sender` in a thread for each
//! running transmitter.

use crate::quality::{ImpairmentCounts, Impairment, Quality};
use crate::transmitters::{Source, Specification};
use crate::wire::{linear_24_payload, multicast_socket, rtp_packet, SEND_MODULE};
use crate::{dry_run, fnv, groups, host_ip_version_4, is_loop, ttl, Engine, LOOP_ERROR, MAXIMUM_QUEUE_FRAMES, PAYLOAD_TYPE};
use crate::PREROLL_FRAMES;
use wbs_net::{GatedSocket, SendGate, Traffic};
use std::collections::VecDeque;
use std::io::Write;
use std::net::SocketAddrV4;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wbs_common::current_tai_nanoseconds;
use wbs_plugin::services;

/// Where the packets of a transmitter go: a socket of its own, or an ipMXL-67-30-gst pipeline.
/// Why: the native transmitter and its twin share the sender.
enum Wire {
    Native(Option<GatedSocket>),
    Gst(GstreamerWire),
}

/// The GStreamer leg of a twin.
///
/// Why: the sender starts the pipeline again when the quality mode changes (GOOD: GStreamer packs the RTP (Real-time Transport Protocol); BAD /
/// UGLY: the Tap packs and impairs, and GStreamer sends), when the stamps get a new anchor, and after a failure
/// (5 s later, so that the sender does not try a missing GStreamer again and again).
struct GstreamerWire {
    /// Why: the pipeline has a socket of its own, so the gate is asked here for each packet.
    gate: SendGate,
    pipe: Option<services::GstreamerPipe>,
    stream: bool,
    retry_at: Instant,
}

impl GstreamerWire {
    /// Ends the pipeline when its adapter became local only. `transmit` then gives the reason.
    fn close_when_refused(&mut self, destination: SocketAddrV4) {
        if self.pipe.is_some() && self.gate.refusal((*destination.ip()).into()).is_some() {
            self.pipe = None;
        }
    }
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
    /// The transmitter sends silence, because its source gave no audio for IDLE_AFTER (`reads_idle`).
    pub(crate) idle: Arc<AtomicBool>,
    /// The last packet did not leave: a loop, no GStreamer pipeline, or a send error.
    pub(crate) blocked: Arc<AtomicBool>,
    pub(crate) packets: Arc<AtomicU64>,
    pub(crate) underruns: Arc<AtomicU64>,
    pub(crate) trims: Arc<AtomicU64>,
    pub(crate) rate: Arc<AtomicU64>,
    pub(crate) error: Arc<Mutex<Option<String>>>,
    pub(crate) quality: Arc<AtomicU8>,
    pub(crate) impairments: Arc<ImpairmentCounts>,
}

/// How long a transmitter waits with no audio from its source before it reads idle and holds its queue until a new
/// pre-roll is there. Why: a shorter gap is a late writer; a longer one is a source that stopped (unrouted, its writer
/// gone or stalled).
pub(crate) const IDLE_AFTER: Duration = Duration::from_secs(2);
/// The time between two reads of the source of an idle transmitter. Why: 50 reads a second, not 1000; the packets of
/// silence go on at their own pace (Ward-Beck-Audio-Tap#38).
pub(crate) const IDLE_LOOK: Duration = Duration::from_millis(20);

/// Tells if the source audio that plays ran out now: it gave no audio for IDLE_AFTER and the queue is empty (every
/// frame it had is sent). Why: see IDLE_AFTER; the queue fills a new pre-roll before it plays again.
pub(crate) fn starved(queue_empty: bool, since_audio: Duration) -> bool {
    queue_empty && since_audio >= IDLE_AFTER
}

/// Tells if the status reads idle: the transmitter does not play its source, and its source gave no audio for
/// IDLE_AFTER.
///
/// Why: silence from a source that stopped sounds like a quiet source at the receiver, so the status must say which it
/// is (Ward-Beck-Audio-Tap#123). It covers a source that stopped and a source that never wrote. The pre-roll of a
/// source that writes is not idle.
pub(crate) fn reads_idle(playing: bool, since_audio: Duration) -> bool {
    !playing && since_audio >= IDLE_AFTER
}

/// Sets the error of the transmitter. Why: the status shows the last error.
fn set_error(error: &Mutex<Option<String>>, message: Option<String>) {
    *error.lock().unwrap() = message;
}

/// Sends one packet, and gives false when it did not go; the reason is then the error of the transmitter. `refused`: the
/// last packet was refused by its adapter.
///
/// Why: a refusal ends when a person opens the adapter, or when the packets have another way, and its error must end too.
fn send_packet(socket: &GatedSocket, packet: &[u8], destination: SocketAddrV4, refused: &mut bool, error: &Mutex<Option<String>>) -> bool {
    match socket.send_to(packet, destination) {
        Ok(_) => {
            if std::mem::take(refused) {
                set_error(error, None);
            }
            true
        }
        Err(send_error) => {
            *refused = send_error.kind() == std::io::ErrorKind::Unsupported;
            set_error(error, Some(format!("send: {send_error}")));
            false
        }
    }
}

/// Gives the packets and the bytes that a transmitter of this format sends each second, with the headers of each packet.
/// Why: the send budget of an adapter is asked before the first packet (wbs_net::refuse_rate).
pub(crate) fn send_rate(specification: &Specification) -> (f64, f64) {
    /// The bytes of the RTP (Real-time Transport Protocol) header and of one sample of 24 bits.
    const RTP_HEADER_BYTES: usize = 12;
    const SAMPLE_BYTES: usize = 3;
    let frames = specification.frames.max(1);
    let packets = f64::from(specification.sample_rate.max(1)) / frames as f64;
    let packet_bytes = wbs_net::HEADER_BYTES + RTP_HEADER_BYTES + frames * specification.channels.max(1) * SAMPLE_BYTES;
    (packets, packets * packet_bytes as f64)
}

/// Runs the sender of one transmitter until it stops: it sends one packet each packet time (1 millisecond, 125 µs,
/// 1.088 milliseconds …) to `destination`, from a queue that the ring fills, or of silence while it has no audio.
///
/// Why: AES67 needs packets at the exact media clock rate, while the ring writer runs on its own clock.
pub(crate) fn sender(specification: Specification, destination: SocketAddrV4, counters: Counters) {
    // Real-time first: a 1 millisecond loop must not wait behind the load (Ward-Beck-Audio-Tap#34).
    let _ = wbs_common::real_time::promote(wbs_common::real_time::PRIORITY);
    let Counters { running, idle, blocked, packets, underruns, trims, rate, error, quality, impairments } = counters;
    let (flow_id, source, sample_rate, frames_per_packet) = (specification.flow.clone(), specification.source, specification.sample_rate.max(1), specification.frames.max(1));
    // A transmitter that does not fit in the send budget of its adapter does not start (Ward-Beck-Audio-Tap#183).
    let (packets_each_second, bytes_each_second) = send_rate(&specification);
    let host = host_ip_version_4();
    let interface = (!host.is_loopback()).then_some(host);
    if let Some(refusal) = wbs_net::refuse_rate(SEND_MODULE, interface, (*destination.ip()).into(), packets_each_second, bytes_each_second).filter(|_| !dry_run()) {
        set_error(&error, Some(format!("send: {refusal}")));
        running.store(false, Ordering::Release);
        return;
    }
    let mut wire = match specification.engine {
        // A dry run keeps the packets on the host; a destination on the host already does.
        Engine::Native if dry_run() && !destination.ip().is_loopback() => Wire::Native(None),
        Engine::Native => match multicast_socket(Traffic::Media) {
            Ok(socket) => Wire::Native(Some(socket)),
            Err(socket_error) => {
                set_error(&error, Some(format!("socket: {socket_error}")));
                running.store(false, Ordering::Release);
                return;
            }
        },
        Engine::Gst => Wire::Gst(GstreamerWire { gate: SendGate::new(Some(host_ip_version_4())), pipe: None, stream: false, retry_at: Instant::now() }),
    };
    let ssrc = fnv(&specification.id);
    let mut impairment = Impairment::new(ssrc as u64 ^ current_tai_nanoseconds()).with_frames(frames_per_packet);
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
    // The last packet was refused, because its adapter is local only (wbs-net, Ward-Beck-Audio-Tap#183).
    let mut refused = false;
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
    let media_now = || ((current_tai_nanoseconds() as u128 * sample_rate as u128 / 1_000_000_000) & 0xffff_ffff) as u32;
    let mut timestamp: u32;
    // The queue plays: a pre-roll of source audio was there. Else the packets carry silence.
    let mut playing = false;
    // The last audio from the source. Why: see IDLE_AFTER.
    let mut last_audio = Instant::now();
    let mut last_look = Instant::now();
    let target = preroll as f64;
    let mut fill = target;
    // Packet k goes out at t0 + k × frames / rate (exact, for each packet time). The clock starts at once: silence
    // goes out before the first audio.
    let start = Instant::now();
    let mut packet_index: u64 = 0;
    timestamp = media_now();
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
        // Read all that the ring wrote since the last pass (planar f32 LE). An idle transmitter reads less often.
        if !reads_idle(playing, last_audio.elapsed()) || last_look.elapsed() >= IDLE_LOOK {
            last_look = Instant::now();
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
        }
        if queue.len() / channel_count > maximum_queue {
            let drop = queue.len() / channel_count - preroll;
            queue.drain(..drop * channel_count);
            trims.fetch_add(1, Ordering::Relaxed);
        }
        if playing && starved(queue.is_empty(), last_audio.elapsed()) {
            playing = false;
            rate.store(1.0f64.to_bits(), Ordering::Relaxed);
            println!("[AES67] TX {}: no audio from {} for {} s: sending silence until it comes", specification.id, flow_id, IDLE_AFTER.as_secs());
        }
        if !playing {
            if reads_idle(playing, last_audio.elapsed()) {
                // A part of a pre-roll from a source that stopped is old audio: it must not go out later.
                queue.clear();
            } else if queue.len() / channel_count >= preroll {
                playing = true;
                // The average of the queue depth starts again: the silence before is not a slow writer.
                fill = target;
            }
        }
        idle.store(reads_idle(playing, last_audio.elapsed()), Ordering::Relaxed);

        // Send each packet that is due (this catches up after a late wake-up).
        let now = Instant::now();
        while due(start, packet_index) <= now {
            samples.clear();
            if playing {
                // Frame slip: a fast writer -> skip one frame; a slow writer -> repeat one frame.
                if fill > target + band && queue.len() / channel_count > frames_per_packet + 1 {
                    queue.drain(..channel_count);
                } else if fill < target - band && queue.len() >= packet_length {
                    repeat_first_frame(&mut queue, channel_count);
                }
                if queue.len() >= packet_length {
                    samples.extend(queue.drain(..packet_length));
                } else {
                    underruns.fetch_add(1, Ordering::Relaxed);
                    samples.extend(queue.drain(..));
                }
            }
            // Silence for what the queue does not have.
            samples.resize(packet_length, 0.0);
            let packet_quality = Quality::from_number(quality.load(Ordering::Relaxed));
            // The packet was handed to the socket or the pipeline. A dry run opens neither and counts as handed.
            let mut handed = !looped;
            match &mut wire {
                Wire::Native(socket) => {
                    for packet in impairment.step(packet_quality, rtp_packet(sequence_number, timestamp, ssrc, &samples), &impairments) {
                        if let Some(socket) = socket.as_ref().filter(|_| !looped) {
                            handed &= send_packet(socket, &packet, destination, &mut refused, &error);
                        }
                    }
                }
                Wire::Gst(gstreamer) => {
                    let stream = packet_quality != Quality::Good;
                    gstreamer.close_when_refused(destination);
                    if gstreamer.pipe.is_some() && gstreamer.stream != stream {
                        gstreamer.pipe = None; // GOOD <-> BAD / UGLY: the other pipeline.
                        gstreamer.retry_at = Instant::now();
                    }
                    if gstreamer.pipe.is_none() && Instant::now() >= gstreamer.retry_at && !dry_run() {
                        let parameters = services::GstreamerTransmitParameters {
                            label: specification.id.clone(),
                            group: *destination.ip(),
                            port: destination.port(),
                            ttl: ttl(),
                            host: host_ip_version_4(),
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
                            handed = false;
                        }
                    } else if !dry_run() {
                        handed = false;
                    }
                }
            }
            sequence_number = sequence_number.wrapping_add(1);
            timestamp = timestamp.wrapping_add(frames_per_packet as u32);
            if handed {
                packets.fetch_add(1, Ordering::Relaxed);
            }
            blocked.store(!handed, Ordering::Relaxed);
            if playing {
                fill = 0.998 * fill + 0.002 * (queue.len() / channel_count) as f64;
                // The status gives it as rate_ppm: how far the writer's clock is from the media clock.
                let factor = (1.0 + 0.5 * (fill - target) / target).clamp(0.9, 1.1);
                rate.store(factor.to_bits(), Ordering::Relaxed);
            }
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

    /// Why: the queue holds again only when the source gave nothing for IDLE_AFTER and every frame it had is sent; one
    /// idle read of the source is shorter than the pre-roll.
    #[test]
    fn a_source_that_stops_is_starved_and_then_reads_idle() {
        assert!(!starved(true, Duration::from_millis(500)), "a short gap keeps playing (an underrun)");
        assert!(!starved(false, Duration::from_secs(10)), "frames still queued are sent first");
        assert!(starved(true, IDLE_AFTER));
        assert!(!reads_idle(true, Duration::from_secs(10)), "a transmitter that plays is not idle");
        assert!(!reads_idle(false, Duration::from_millis(500)), "a pre-roll that fills is not idle");
        assert!(reads_idle(false, IDLE_AFTER));
        assert!(IDLE_LOOK.as_millis() * 48 < crate::PREROLL_FRAMES as u128);
    }

    /// The flows that only the fake engine has start with this.
    const FAKE_FLOW: &str = "test-flow-fake-";

    /// One fake source: a writer at 48 kilohertz, in blocks of 256 frames, of a ramp that counts its frames (1, 2, 3 …
    /// as L24 values), so that a repeated or skipped frame shows on the wire.
    struct FakeSource {
        /// The writer writes audio while this is true; while it is false, it is stalled.
        writes: bool,
        /// The writer stops by itself after this many frames.
        limit: u64,
        since: Instant,
        written_since: u64,
        frames: u64,
    }

    /// Gives the fake sources. Why: each test stalls its own.
    fn fake_sources() -> &'static Mutex<std::collections::HashMap<String, FakeSource>> {
        static SOURCES: std::sync::OnceLock<Mutex<std::collections::HashMap<String, FakeSource>>> = std::sync::OnceLock::new();
        SOURCES.get_or_init(Default::default)
    }

    /// An engine with the fake flows only. It answers no other flow, so that the other tests of the crate see the
    /// inert engine.
    struct FakeEngine;

    impl services::Mxl for FakeEngine {
        fn flow_pcm(&self, flow_id: &str, since: i64, maximum_frames: usize) -> Option<wbs_common::PcmChunk> {
            let mut sources = fake_sources().lock().unwrap();
            let source = sources.get_mut(flow_id)?;
            let mut frames = 0;
            if source.writes {
                let due = (source.since.elapsed().as_secs_f64() * 48000.0) as u64;
                frames = ((due - source.written_since) / 256 * 256).min(maximum_frames as u64).min(source.limit - source.frames);
                source.written_since += frames;
            } else {
                (source.since, source.written_since) = (Instant::now(), 0);
            }
            let payload = (source.frames + 1..=source.frames + frames).flat_map(|frame| (frame as f32 / 8_388_607.0).to_le_bytes()).collect();
            source.frames += frames;
            Some(wbs_common::PcmChunk { payload, cursor: since.max(0) + frames as i64, channels: 1, sample_rate: 48000, frames: frames as usize })
        }
    }

    /// Makes the fake source `name`. Why: each test has its own flow.
    fn fake_source(name: &str, writes: bool, limit: u64) -> String {
        static PROVIDED: std::sync::Once = std::sync::Once::new();
        PROVIDED.call_once(|| services::provide_mxl(Box::new(FakeEngine)));
        let flow = format!("{FAKE_FLOW}{name}");
        fake_sources().lock().unwrap().insert(flow.clone(), FakeSource { writes, limit, since: Instant::now(), written_since: 0, frames: 0 });
        flow
    }

    /// Stalls the writer of `flow`, or lets it write again.
    fn set_writes(flow: &str, writes: bool) {
        let mut sources = fake_sources().lock().unwrap();
        let source = sources.get_mut(flow).unwrap();
        (source.writes, source.since, source.written_since, source.limit) = (writes, Instant::now(), 0, u64::MAX);
    }

    /// One packet as the loopback receiver got it: its sequence number, time stamp and first sample.
    struct Received {
        sequence_number: u16,
        timestamp: u32,
        value: u32,
    }

    /// A real sender thread of one mono flow, with its counters.
    struct Running {
        running: Arc<AtomicBool>,
        idle: Arc<AtomicBool>,
        blocked: Arc<AtomicBool>,
        packets: Arc<AtomicU64>,
        underruns: Arc<AtomicU64>,
        error: Arc<Mutex<Option<String>>>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for Running {
        fn drop(&mut self) {
            self.running.store(false, Ordering::Release);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// Starts the sender of `flow` to `destination`.
    fn start(flow: &str, engine: Engine, destination: SocketAddrV4) -> Running {
        let specification = Specification {
            index: 0,
            id: flow.into(),
            flow: flow.into(),
            label: "Test".into(),
            channel_first: 0,
            channels: 1,
            sample_rate: 48000,
            frames: 48,
            source: Source::Engine,
            engine,
            group: None,
        };
        let mut sender_state = Running {
            running: Arc::new(AtomicBool::new(true)),
            idle: Arc::default(),
            blocked: Arc::default(),
            packets: Arc::default(),
            underruns: Arc::default(),
            error: Arc::default(),
            thread: None,
        };
        let counters = Counters {
            running: sender_state.running.clone(),
            idle: sender_state.idle.clone(),
            blocked: sender_state.blocked.clone(),
            packets: sender_state.packets.clone(),
            underruns: sender_state.underruns.clone(),
            trims: Arc::default(),
            rate: Arc::default(),
            error: sender_state.error.clone(),
            quality: Arc::default(),
            impairments: Arc::default(),
        };
        sender_state.thread = Some(std::thread::spawn(move || sender(specification, destination, counters)));
        sender_state
    }

    /// Opens a receiver on the loopback interface. Why: the tests send nothing to the network.
    fn loopback() -> (std::net::UdpSocket, SocketAddrV4) {
        let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        let port = socket.local_addr().unwrap().port();
        (socket, SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, port))
    }

    /// Takes packets for `duration`.
    fn receive(socket: &std::net::UdpSocket, duration: Duration) -> Vec<Received> {
        let start = Instant::now();
        let mut received = Vec::new();
        let mut packet = [0u8; 2048];
        while start.elapsed() < duration {
            let Ok(length) = socket.recv(&mut packet) else { continue };
            assert_eq!(length, 12 + 48 * 3);
            received.push(Received {
                sequence_number: u16::from_be_bytes([packet[2], packet[3]]),
                timestamp: u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]),
                value: u32::from_be_bytes([0, packet[12], packet[13], packet[14]]),
            });
        }
        received
    }

    /// Checks that the sequence numbers have no jump and the time stamps follow the media clock.
    fn assert_one_stream(received: &[Received]) {
        for pair in received.windows(2) {
            assert_eq!(pair[1].sequence_number, pair[0].sequence_number.wrapping_add(1), "a sequence number is missing");
            assert_eq!(pair[1].timestamp, pair[0].timestamp.wrapping_add(48), "the time stamp left the media clock");
        }
    }

    /// A transmitter whose adapter is wireless stays on, sends nothing and says why. Why: Ward-Beck-Audio-Tap#183. The
    /// gate refuses each packet, so nothing goes to a real interface.
    #[test]
    fn a_wireless_adapter_blocks_the_transmitter_with_its_reason() {
        use wbs_net::{set_adapters_for_test, Medium, NetworkAdapter};
        let _serial = wbs_common::profile::serial();
        let host = host_ip_version_4();
        if host.is_loopback() {
            return; // this machine has no network: its packets have no way out to refuse
        }
        set_adapters_for_test(Some(vec![NetworkAdapter::new(900, "wlp2s0", Medium::Wireless, &[host])]));
        // A dry run opens no socket, so its sender never reads blocked, and another test (remembered.rs) leaves it on.
        let dry_run_before = std::env::var_os("WBS_DRY_RUN");
        std::env::set_var("WBS_DRY_RUN", "0");
        let flow = fake_source("wireless", true, u64::MAX);
        let sender_state = start(&flow, Engine::Native, SocketAddrV4::new(std::net::Ipv4Addr::new(239, 255, 83, 3), 5004));
        std::thread::sleep(Duration::from_millis(300));
        let error = sender_state.error.lock().unwrap().clone().unwrap_or_default();
        let (running, blocked) = (sender_state.running.load(Ordering::Relaxed), sender_state.blocked.load(Ordering::Relaxed));
        drop(sender_state); // its thread ends before the adapters of this machine come back
        set_adapters_for_test(None);
        match dry_run_before {
            Some(value) => std::env::set_var("WBS_DRY_RUN", value),
            None => std::env::remove_var("WBS_DRY_RUN"),
        }
        assert!(running && blocked, "on, and blocked");
        assert_eq!(error, "send: adapter wlp2s0 is wireless: local only (\"adapters\" in tap.json changes it)");
    }

    /// A transmitter that needs more than the send budget of its adapter does not start, and says why. Why:
    /// Ward-Beck-Audio-Tap#183: a person opened a wireless adapter, and one stream must not become two.
    #[test]
    fn a_transmitter_over_the_send_budget_does_not_start() {
        use wbs_net::{set_adapters_for_test, AdapterPolicy, Budget, Medium, NetworkAdapter};
        let _serial = wbs_common::profile::serial();
        let host = host_ip_version_4();
        if host.is_loopback() {
            return; // this machine has no network: its packets leave by no adapter
        }
        // one packet of 1 millisecond of one channel is 28 + 12 + 144 bytes: 1,000 packets and 184,000 bytes each second
        let mut radio = NetworkAdapter::new(900, "wlp2s0", Medium::Wireless, &[host]);
        (radio.policy, radio.send_budget) = (AdapterPolicy::Full, Some(Budget { packets: 500, bytes: 400_000 }));
        set_adapters_for_test(Some(vec![radio]));
        let dry_run_before = std::env::var_os("WBS_DRY_RUN");
        std::env::set_var("WBS_DRY_RUN", "0");
        let flow = fake_source("budget", true, u64::MAX);
        let sender_state = start(&flow, Engine::Native, SocketAddrV4::new(std::net::Ipv4Addr::new(239, 255, 83, 4), 5004));
        std::thread::sleep(Duration::from_millis(300));
        let error = sender_state.error.lock().unwrap().clone().unwrap_or_default();
        let (running, packets) = (sender_state.running.load(Ordering::Relaxed), sender_state.packets.load(Ordering::Relaxed));
        drop(sender_state);
        set_adapters_for_test(None);
        match dry_run_before {
            Some(value) => std::env::set_var("WBS_DRY_RUN", value),
            None => std::env::remove_var("WBS_DRY_RUN"),
        }
        assert!(!running && packets == 0, "not started: running {running}, {packets} packets");
        assert!(error.starts_with("send: 1000 packets and 184000 bytes each second from aes67 are more than the send budget of adapter wlp2s0 (500 packets and 400000 bytes each second"), "{error}");
    }

    /// The rate of the format: a stereo stream of 1 millisecond packets is 1,000 packets of 328 bytes each second.
    #[test]
    fn the_send_rate_follows_the_format() {
        let stereo = Specification { index: 0, id: "rate".into(), flow: "rate".into(), label: "Rate".into(), channel_first: 0, channels: 2, sample_rate: 48000, frames: 48, source: Source::Engine, engine: Engine::Native, group: None };
        assert_eq!(send_rate(&stereo), (1_000.0, 328_000.0));
        let short = Specification { frames: 6, channels: 8, ..stereo };
        assert_eq!(send_rate(&short), (8_000.0, 8_000.0 * (28.0 + 12.0 + 144.0)));
    }

    /// With its source stalled, a transmitter that is on keeps sending one packet each packet time, all silence, and
    /// reads idle within three seconds; with audio again it plays it with no repeated or skipped frame. It runs the
    /// real sender thread to a loopback socket. Why: Ward-Beck-Audio-Tap#123.
    #[test]
    fn a_stalled_source_is_sent_as_paced_silence() {
        let flow = fake_source("stall", true, u64::MAX);
        let (socket, destination) = loopback();
        let sender_state = start(&flow, Engine::Native, destination);
        let mut received = receive(&socket, Duration::from_millis(500));
        assert!(received.iter().any(|packet| packet.value != 0), "it sends the source audio");
        assert!(!sender_state.idle.load(Ordering::Relaxed));

        set_writes(&flow, false);
        received.extend(receive(&socket, Duration::from_millis(2900)));
        assert!(sender_state.idle.load(Ordering::Relaxed), "idle within three seconds of the stall");
        let underruns = sender_state.underruns.load(Ordering::Relaxed);
        let silence = receive(&socket, Duration::from_millis(1000));
        assert!(silence.len() > 900, "one packet each millisecond goes on: {}", silence.len());
        assert!(silence.iter().all(|packet| packet.value == 0));
        assert_eq!(sender_state.underruns.load(Ordering::Relaxed), underruns, "silence is not an underrun");
        received.extend(silence);

        set_writes(&flow, true);
        let resumed = receive(&socket, Duration::from_millis(1200));
        assert!(!sender_state.idle.load(Ordering::Relaxed));
        // The first value of each packet: 48 frames after the one before.
        let audio: Vec<u32> = resumed.iter().map(|packet| packet.value).skip_while(|value| *value == 0).collect();
        assert!(audio.len() > 900, "audio came back: {}", audio.len());
        for pair in audio.windows(2) {
            assert_eq!(pair[1], pair[0] + 48, "a frame was repeated or skipped after the stall");
        }
        received.extend(resumed);
        assert_one_stream(&received);
        assert!(!sender_state.blocked.load(Ordering::Relaxed));
    }

    /// A source that never writes gives silence from the start and reads idle. Why: Ward-Beck-Audio-Tap#123.
    #[test]
    fn a_source_that_never_writes_is_sent_as_silence_from_the_start() {
        let flow = fake_source("never", false, u64::MAX);
        let (socket, destination) = loopback();
        let sender_state = start(&flow, Engine::Native, destination);
        let early = receive(&socket, Duration::from_millis(500));
        assert!(early.len() > 400, "the clock starts at once: {}", early.len());
        assert!(!sender_state.idle.load(Ordering::Relaxed));
        let later = receive(&socket, Duration::from_millis(2000));
        assert!(later.iter().all(|packet| packet.value == 0));
        assert!(sender_state.idle.load(Ordering::Relaxed));
        assert_eq!(sender_state.underruns.load(Ordering::Relaxed), 0);
    }

    /// Frames of a source that stopped before its pre-roll was full do not go out when it writes again. Why: they are
    /// old audio (Ward-Beck-Audio-Tap#123).
    #[test]
    fn old_frames_of_a_source_that_stopped_early_are_dropped() {
        let flow = fake_source("part", true, 1024);
        let (socket, destination) = loopback();
        let _sender_state = start(&flow, Engine::Native, destination);
        assert!(receive(&socket, Duration::from_millis(2500)).iter().all(|packet| packet.value == 0));
        set_writes(&flow, true);
        let first = receive(&socket, Duration::from_millis(300)).into_iter().find(|packet| packet.value != 0).expect("audio");
        assert_eq!(first.value, 1025, "the 1024 old frames are gone");
    }

    /// A send that fails (port 0 takes no packet) reads blocked and counts no packet. Why: the status must not say
    /// that it sends while nothing reaches the wire (Ward-Beck-Audio-Tap#123).
    #[test]
    fn a_send_that_fails_reads_blocked_and_counts_no_packets() {
        let flow = fake_source("blocked", true, u64::MAX);
        let sender_state = start(&flow, Engine::Native, SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 0));
        std::thread::sleep(Duration::from_millis(300));
        assert!(sender_state.blocked.load(Ordering::Relaxed));
        assert_eq!(sender_state.packets.load(Ordering::Relaxed), 0);
    }

    /// Gives the processor time of this process (user and system), in seconds. Linux only: from /proc/self/stat, in
    /// ticks of 10 milliseconds.
    #[cfg(target_os = "linux")]
    fn processor_seconds() -> f64 {
        let status = std::fs::read_to_string("/proc/self/stat").unwrap();
        let fields: Vec<&str> = status.rsplit_once(") ").unwrap().1.split(' ').collect();
        (fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap()) as f64 / 100.0
    }

    /// Measures the processor load of 1, 8 and 40 transmitters, stalled and live, on loopback. Run it alone and
    /// optimised: `cargo test -p wbs-aes67 --release -- --ignored --nocapture measure`. Why: paced silence costs
    /// processor time for each stalled transmitter (Ward-Beck-Audio-Tap#38).
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "a measurement, not a check"]
    fn measure_the_processor_load_of_stalled_transmitters() {
        let (_socket, destination) = loopback();
        for writes in [false, true] {
            for count in [1, 8, 40] {
                let senders: Vec<Running> = (0..count).map(|number| start(&fake_source(&format!("load-{number}"), writes, u64::MAX), Engine::Native, destination)).collect();
                std::thread::sleep(Duration::from_secs(4));
                let (before, packets_before) = (processor_seconds(), senders.iter().map(|sender_state| sender_state.packets.load(Ordering::Relaxed)).sum::<u64>());
                std::thread::sleep(Duration::from_secs(20));
                let load = (processor_seconds() - before) / 20.0 * 100.0;
                let rate = (senders.iter().map(|sender_state| sender_state.packets.load(Ordering::Relaxed)).sum::<u64>() - packets_before) as f64 / 20.0 / count as f64;
                println!("{count} {} transmitters: {load:.1} % of one core, {:.2} % each, {rate:.0} packets each second each", if writes { "live" } else { "stalled" }, load / count as f64);
            }
        }
    }
}
