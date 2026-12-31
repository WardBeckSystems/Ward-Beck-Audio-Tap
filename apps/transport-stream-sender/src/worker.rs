// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The thread of the output: it reads the flows of the console, gives the samples to the engine and sends the
//! datagrams on the console's media clock. A second socket takes the outside video encoder.
//!
//! A flow that stands still, or is not there, sends silence, so the programme never stops and the streams keep their
//! places in time.

use std::collections::VecDeque;
use std::net::UdpSocket;
use std::sync::mpsc;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use wbs_transport_stream::{Demultiplexer, Destination, Protector, Sender};

use crate::engine::{ticks, Engine, RATE};
use crate::insertion::Insertion;
use crate::settings::Settings;

/// The name of the settings file beside the Tap's log.
const SETTINGS_FILE: &str = "transport-stream-output.json";
/// The longest the thread waits between two looks.
const PAUSE: Duration = Duration::from_millis(2);
/// A flow that is this many samples behind the clock gets silence; this many ahead loses samples (100 milliseconds).
const SLACK: u64 = RATE / 10;
/// The thread starts again from the clock when it is this far behind (the computer slept), samples.
const FARTHEST_BEHIND: u64 = 2 * RATE;
/// The most samples of each channel that one look at a flow reads.
const LONGEST_READ: usize = 10 * RATE as usize;
/// The most samples of all channels together that one look at a flow reads: 5 seconds of 64 channels. Why: a flow of
/// another program can have 1024 channels, and all of them are read to send a few.
const MOST_SAMPLES: usize = 5 * RATE as usize * 64;

/// A request for a splice cue that the thread has not answered within this time is not sent any more. Why: the person was
/// told that it failed, so it must not go out later.
const LONGEST_REQUEST: Duration = Duration::from_secs(1);
/// The most requests that wait. Why: the thread takes them every 2 milliseconds, so more are a fault.
const MOST_REQUESTS: usize = 16;

/// One request for a splice cue, and where its answer goes.
struct Asked {
    request: Insertion,
    asked: Instant,
    answer: mpsc::Sender<Result<Value, String>>,
}

#[derive(Default)]
struct Shared {
    settings: Settings,
    generation: u64,
    status: Value,
    error: String,
    started: bool,
    /// the output sends now, so it takes requests for splice cues
    sending: bool,
    requests: Vec<Asked>,
}

static SHARED: Mutex<Option<Shared>> = Mutex::new(None);

fn shared() -> MutexGuard<'static, Option<Shared>> {
    SHARED.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn with<Answer>(work: impl FnOnce(&mut Shared) -> Answer) -> Answer {
    work(shared().get_or_insert_with(Shared::default))
}

fn settings_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name(SETTINGS_FILE)
}

/// Reads the kept settings and starts the thread.
pub fn start() {
    let kept = std::fs::read_to_string(settings_path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok());
    let start = with(|state| {
        if let Some(Value::Object(kept)) = kept {
            if let Err(error) = state.settings.apply(&kept) {
                state.error = error;
            }
        }
        !std::mem::replace(&mut state.started, true)
    });
    if start {
        std::thread::Builder::new().name("transport-stream-out".into()).spawn(run).ok();
    }
}

fn destination(settings: &Settings) -> Option<Destination> {
    Some(Destination {
        address: settings.address?,
        real_time_protocol: settings.real_time_protocol,
        time_to_live: settings.time_to_live,
        interface: (!settings.interface.is_unspecified()).then_some(settings.interface),
    })
}

/// The audio flows that a stream can take, for the list of the face.
fn flows() -> Vec<Value> {
    let home = wbs_mxl::engine();
    home.flow_ids()
        .iter()
        .filter_map(|identifier| {
            let (label, channels) = match home.flow(identifier) {
                Some(flow) => (flow.label.clone(), flow.channel_count),
                None => home.external_flow(identifier).map(|flow| (flow.label.clone(), flow.channel_count))?,
            };
            Some(json!({"id": identifier, "label": label, "channels": channels}))
        })
        .collect()
}

/// GET /api/transport-stream-output.
pub fn status() -> Value {
    let flows = flows();
    with(|state| {
        let mut status = if state.status.is_object() { state.status.clone() } else { json!({"on_air": false, "streams": [], "cues": crate::cues::CuePass::new(0).json()}) };
        status["settings"] = state.settings.json();
        status["bits_per_second"] = json!(state.settings.rate());
        // ST 2022-1 has its own ports; the SDP (Session Description Protocol) names the stream itself.
        status["sdp"] = json!(destination(&state.settings).and_then(|destination| destination.session_description(&state.settings.name)).unwrap_or_default());
        status["error"] = json!(state.error);
        status["flows"] = json!(flows);
        status
    })
}

/// POST /api/transport-stream-output.
pub fn post(body: &Value) -> Result<Value, String> {
    let body = body.as_object().ok_or("a JSON object")?;
    let kept = with(|state| {
        let mut next = state.settings.clone();
        next.apply(body)?;
        if next.enabled {
            if let Some(reason) = wbs_common::profile::refuse_transmit() {
                return Err(reason);
            }
        }
        state.settings = next;
        state.generation += 1;
        state.error.clear();
        Ok::<_, String>(state.settings.json())
    })?;
    if let Err(error) = std::fs::write(settings_path(), kept.to_string()) {
        wbs_log::information("transport-stream-output", &format!("settings not kept: {error}"));
    }
    Ok(status())
}

/// POST /api/transport-stream-output/cue: sends one splice cue. The answer tells when it went out and when it splices.
pub fn insert_cue(body: &Value) -> Result<Value, String> {
    let request = Insertion::read(body)?;
    let (answer, answered) = mpsc::channel();
    with(|state| {
        if let Some(reason) = wbs_common::profile::refuse_transmit() {
            return Err(reason);
        }
        if !state.settings.insert_cues {
            return Err("splice cues are not inserted: set \"insert_cues\" first".into());
        }
        if !state.sending {
            return Err("the output does not send".into());
        }
        if state.requests.len() >= MOST_REQUESTS {
            return Err("too many requests wait".into());
        }
        state.requests.push(Asked { request, asked: Instant::now(), answer });
        Ok(())
    })?;
    answered.recv_timeout(LONGEST_REQUEST * 2).map_err(|_| String::from("the output stopped: the cue was not sent"))?
}

/// Marks the output as sending while it lives. Why: a request must never wait for a later run, on any way out of `send`.
struct Sending;

impl Sending {
    fn start() -> Self {
        with(|state| state.sending = true);
        Self
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        // the answers of the requests that are thrown away here tell that the output stopped
        let _requests = with(|state| {
            state.sending = false;
            std::mem::take(&mut state.requests)
        });
    }
}

/// Sends the splice cues that were asked for, and writes the new lines of the log.
fn answer_requests(engine: &mut Engine) {
    for asked in with(|state| std::mem::take(&mut state.requests)) {
        let answer = if asked.asked.elapsed() > LONGEST_REQUEST { Err("the output was too slow: the cue was not sent".into()) } else { engine.insert_cue(&asked.request) };
        let _ = asked.answer.send(answer);
    }
    for line in engine.cues.take_lines() {
        wbs_log::information("transport-stream-output", &line);
    }
}

/// The transport stream of the outside encoder: its socket and what is read from it.
struct Outside {
    socket: UdpSocket,
    demultiplexer: Demultiplexer,
    datagram: Vec<u8>,
    /// datagrams that came
    count: u64,
}

impl Outside {
    fn open(settings: &Settings) -> Result<Option<Self>, String> {
        let Some(address) = settings.video_input else { return Ok(None) };
        let socket = wbs_transport_stream_receiver::worker::listen(address, settings.interface).map_err(|error| format!("video input {address}: {error}"))?;
        let mut demultiplexer = Demultiplexer::new();
        demultiplexer.choose(Some(Default::default()));
        demultiplexer.collect_video();
        demultiplexer.collect_cues();
        Ok(Some(Self { socket, demultiplexer, datagram: vec![0; 65536], count: 0 }))
    }

    /// Gives the engine the pictures and the splice cues that came.
    fn read(&mut self, engine: &mut Engine) {
        for _ in 0..512 {
            let Ok(length) = self.socket.recv(&mut self.datagram) else { break };
            self.count += 1;
            // an RTP (Real-time Transport Protocol) header (version 2) of 12 bytes before whole packets is taken off
            let skip = if length % 188 == 12 && self.datagram[0] >> 6 == 2 { 12 } else { 0 };
            for unit in self.demultiplexer.push(&self.datagram[skip..length]) {
                engine.video(&unit);
            }
        }
        engine.pass_cues(self.demultiplexer.take_cues(), &self.demultiplexer.programs());
    }
}

/// One flow being followed: where its writer was at the last look, and the samples not yet given to the engine.
struct Follow {
    last: Option<usize>,
    waiting: Vec<VecDeque<f32>>,
    present: bool,
}

/// Gives the ring position and the count of the samples from `last` to `head`, at most LONGEST_READ (the newest ones),
/// and at most MOST_SAMPLES in all `channel_count` channels.
///
/// Why: the length of the ring of another program can be anything, and what is read is memory. More than that is too far
/// behind the clock to send in any case.
fn span(last: usize, head: usize, length: usize, channel_count: usize) -> (usize, usize) {
    let (last, head) = (last % length, head % length);
    let count = if head >= last { head - last } else { length - last + head };
    let taken = count.min(LONGEST_READ).min(MOST_SAMPLES / channel_count.max(1));
    (if head >= taken { head - taken } else { length - (taken - head) }, taken)
}

/// The new samples of a flow since the last look, from its own engine or from another writer.
fn read(flow: &str, first_channel: usize, channels: usize, follow: &mut Follow) -> Result<(), String> {
    let (head, length, rate, channel_count, read): (usize, usize, u32, usize, Box<dyn Fn(usize, usize) -> Vec<Vec<f32>>>) = if let Some(own) = wbs_mxl::engine().flow(flow) {
        (own.write_head(), own.buffer_length, own.sample_rate, own.channel_count, Box::new(move |start, count| own.read_planar(start, count)))
    } else if let Some(other) = wbs_mxl::engine().external_flow(flow) {
        let Some(head) = other.write_head() else { return Err(format!("{flow}: no audio yet")) };
        (head, other.buffer_length, other.sample_rate, other.channel_count, Box::new(move |start, count| other.read_planar(start, count)))
    } else {
        return Err(format!("{flow}: no such flow"));
    };
    if u64::from(rate) != RATE || length == 0 {
        return Err(format!("{flow}: not a flow of 48000 samples a second"));
    }
    let last = follow.last.replace(head % length).unwrap_or(head % length);
    let (start, count) = span(last, head, length, channel_count);
    // the read also asks the writer of an unborn flow for its audio
    let planar = read(start, count);
    for (channel, waiting) in follow.waiting.iter_mut().enumerate().take(channels) {
        match planar.get(first_channel + channel) {
            Some(samples) if samples.len() == count => waiting.extend(samples),
            _ => waiting.extend(std::iter::repeat_n(0.0, count)),
        }
    }
    Ok(())
}

/// Gives the engine the samples of one stream up to about `expected` samples in all.
fn feed(engine: &mut Engine, number: usize, follow: &mut Follow, expected: u64) {
    let taken = engine.streams[number].samples;
    let have = follow.waiting.first().map_or(0, VecDeque::len) as u64;
    // too far ahead of the clock: the oldest go
    let excess = (taken + have).saturating_sub(expected + SLACK) as usize;
    for waiting in &mut follow.waiting {
        waiting.drain(..excess.min(waiting.len()));
    }
    let have = follow.waiting.first().map_or(0, VecDeque::len);
    let mut planar: Vec<Vec<f32>> = follow.waiting.iter_mut().map(|waiting| waiting.drain(..have).collect()).collect();
    let after = taken + have as u64;
    if after + SLACK < expected {
        let silence = (expected - SLACK / 2 - after) as usize;
        for channel in &mut planar {
            channel.extend(std::iter::repeat_n(0.0, silence));
        }
    }
    engine.feed(number, &planar);
}

fn run() {
    loop {
        let (settings, generation) = with(|state| {
            state.status = Value::Null;
            (state.settings.clone(), state.generation)
        });
        let changed = || with(|state| state.generation != generation);
        let wait = || {
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(100));
                if changed() {
                    break;
                }
            }
        };
        if !settings.enabled || wbs_common::profile::refuse_transmit().is_some() {
            wait();
            continue;
        }
        if let Err(error) = send(&settings, &changed) {
            with(|state| state.error = error);
            wait();
        }
    }
}

/// Sends until `changed` says so.
fn send(settings: &Settings, changed: &impl Fn() -> bool) -> Result<(), String> {
    let destination = destination(settings).ok_or("no address")?;
    let mut sender = Sender::new(destination).map_err(|error| error.to_string())?;
    if settings.forward_error_correction {
        sender.protect(Protector::new(settings.columns, settings.rows)?)?;
    }
    let mut outside = Outside::open(settings)?;
    let mut engine = Engine::new(settings)?;
    let _sending = Sending::start();
    let mut follows: Vec<Follow> = settings.streams.iter().map(|stream| Follow { last: None, waiting: vec![VecDeque::new(); stream.channels], present: false }).collect();
    // the first sample position of this run
    let start = wbs_mxl::media_now(RATE as u32);
    let mut published = Instant::now();
    let mut send_errors = 0u64;
    let mut peaks = vec![(wbs_transport_stream::loudness::FLOOR, wbs_transport_stream::loudness::FLOOR); settings.streams.len()];
    while !changed() {
        let elapsed = wbs_mxl::media_now(RATE as u32).saturating_sub(start);
        if engine.streams.first().is_some_and(|stream| elapsed > stream.samples + FARTHEST_BEHIND) {
            return Ok(()); // a jump of the clock: the run starts again, with new coders and counters
        }
        for (number, (stream, follow)) in settings.streams.iter().zip(&mut follows).enumerate() {
            match read(&stream.flow, stream.first_channel, stream.channels, follow) {
                Ok(()) => {
                    follow.present = true;
                    engine.streams[number].error.clear();
                }
                Err(error) => {
                    follow.present = false;
                    follow.last = None;
                    engine.streams[number].error = error;
                }
            }
            feed(&mut engine, number, follow, elapsed);
        }
        engine.collect();
        if let Some(outside) = &mut outside {
            outside.read(&mut engine);
        }
        answer_requests(&mut engine);
        // the datagrams whose time on the console clock has come
        while engine.multiplexer.clock() <= ticks(elapsed) {
            match sender.send_now(&mut engine.multiplexer) {
                Ok(()) => {}
                // the adapter is local only (wbs-net): the run ends with the reason, and `run` tries again
                Err(error) if error.kind() == std::io::ErrorKind::Unsupported => return Err(error.to_string()),
                Err(_) => send_errors += 1,
            }
        }
        if published.elapsed() >= Duration::from_millis(100) {
            published = Instant::now();
            let counters = engine.multiplexer.counters();
            let streams: Vec<Value> = engine
                .streams
                .iter_mut()
                .zip(&settings.streams)
                .zip(follows.iter().zip(&mut peaks))
                .map(|((stream, setting), (follow, peak))| {
                    *peak = stream.meters.take_peaks();
                    json!({
                        "packet_identifier": stream.packet_identifier, "flow": setting.flow, "coding": setting.coding.name(),
                        "language": setting.language, "channels": setting.channels, "present": follow.present, "error": stream.error,
                        "peak_decibels": peak.0, "true_peak_decibels": peak.1, "momentary": stream.meters.momentary(),
                        "short_term": stream.meters.short_term(), "integrated": stream.meters.integrated(),
                    })
                })
                .collect();
            let status = json!({
                "on_air": send_errors == 0 || counters.packets > send_errors * 7,
                "streams": streams,
                "video": {"datagrams": outside.as_ref().map_or(0, |outside| outside.count)},
                "cues": engine.cues.json(),
                "counters": {
                    "packets": counters.packets, "null_packets": counters.null_packets, "late_units": counters.late_units,
                    "dropped_units": counters.dropped_units, "refused_units": engine.refused_units, "send_errors": send_errors,
                },
            });
            with(|state| state.status = status);
        }
        std::thread::sleep(PAUSE);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_reads_the_newest_samples_up_to_its_limit() {
        assert_eq!(span(10, 30, 100, 2), (10, 20));
        assert_eq!(span(90, 10, 100, 2), (90, 20));
        assert_eq!(span(5, 5, 100, 2), (5, 0));
        let huge = usize::MAX - 7;
        assert_eq!(span(0, huge - 1, huge, 2), (huge - 1 - LONGEST_READ, LONGEST_READ));
        assert_eq!(span(200, 100, huge, 2), (huge - (LONGEST_READ - 100), LONGEST_READ));
    }

    /// A flow with many channels is read for a shorter time, the newest samples first.
    #[test]
    fn a_look_at_many_channels_reads_no_more_memory() {
        let ring = 120 * RATE as usize;
        let (start, count) = span(0, ring - 1, ring, 1024);
        assert!(count * 1024 <= MOST_SAMPLES, "{count}");
        assert_eq!(start + count, ring - 1);
    }
}
