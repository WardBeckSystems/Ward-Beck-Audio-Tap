// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The thread of the receiver: the sockets, the MXL (Media eXchange Layer) flows, the settings file and the status.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use socket2::{Domain, InterfaceIndexOrAddress, Protocol, Socket, Type};

use crate::engine::{Engine, Sink, RATE};
use crate::settings::Settings;

/// The name of the settings file beside the Tap's log.
const SETTINGS_FILE: &str = "transport-stream.json";
/// The longest the thread waits between two looks, when nothing comes.
const PAUSE: Duration = Duration::from_millis(2);

/// What the routes and the thread share.
#[derive(Default)]
struct Shared {
    settings: Settings,
    /// raised by each change, so the thread starts again
    generation: u64,
    status: Value,
    error: String,
    started: bool,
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
        std::thread::Builder::new().name("transport-stream".into()).spawn(run).ok();
    }
}

/// GET /api/transport-stream.
pub fn status() -> Value {
    with(|state| {
        let mut status = if state.status.is_object() { state.status.clone() } else { json!({"online": false, "programs": [], "streams": [], "cues": crate::cues::CueHistory::default().json()}) };
        status["settings"] = state.settings.json();
        status["error"] = json!(state.error);
        status
    })
}

/// POST /api/transport-stream.
pub fn post(body: &Value) -> Result<Value, String> {
    let body = body.as_object().ok_or("a JSON object")?;
    let kept = with(|state| {
        state.settings.apply(body)?;
        state.generation += 1;
        state.error.clear();
        Ok::<_, String>(state.settings.json())
    })?;
    if let Err(error) = std::fs::write(settings_path(), kept.to_string()) {
        wbs_log::information("transport-stream", &format!("settings not kept: {error}"));
    }
    Ok(status())
}

/// A socket that receives at `address`: a multicast group is joined through the profile's gate.
pub fn listen(address: SocketAddrV4, interface: Ipv4Addr) -> std::io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    let _ = socket.set_recv_buffer_size(4 << 20);
    let group = *address.ip();
    // a multicast socket takes only its group (Windows cannot bind to a group)
    let bind = if group.is_multicast() && cfg!(windows) { Ipv4Addr::UNSPECIFIED } else { group };
    socket.bind(&SocketAddr::from((bind, address.port())).into())?;
    if group.is_multicast() {
        wbs_net::join_multicast_version_4(&socket, &group, InterfaceIndexOrAddress::Address(interface))?;
    }
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

/// What a socket brings.
#[derive(Clone, Copy)]
enum Input {
    Media(usize),
    Repair,
}

/// Opens every socket that the settings ask for.
fn open(settings: &Settings) -> Result<Vec<(Input, UdpSocket)>, String> {
    let mut sockets = Vec::new();
    for (path, address) in settings.paths.iter().enumerate() {
        let Some(address) = *address else { continue };
        let mut add = |input, address: SocketAddrV4| {
            listen(address, settings.interface).map(|socket| sockets.push((input, socket))).map_err(|error| format!("{address}: {error}"))
        };
        add(Input::Media(path), address)?;
        if settings.forward_error_correction {
            for above in [2, 4] {
                add(Input::Repair, SocketAddrV4::new(*address.ip(), address.port().saturating_add(above)))?;
            }
        }
    }
    Ok(sockets)
}

/// The MXL flows of the streams.
#[derive(Default)]
struct Flows {
    flows: BTreeMap<u16, (Arc<wbs_mxl::MxlFlow>, usize)>,
}

impl Flows {
    /// The flows that were written in the last second, each with its stream's slips before the next step: a slip on
    /// them is a gap in audio that runs.
    fn running(&self, slips_of: impl Fn(u16) -> Option<u64>) -> Vec<(u16, u64, Arc<wbs_mxl::MxlFlow>)> {
        let now = wbs_common::current_tai_nanoseconds();
        let longest = (wbs_mxl::DROPOUT_MAXIMUM_SECONDS * 1e9) as u64;
        self.flows
            .iter()
            .filter(|(_, (flow, _))| now.saturating_sub(flow.header().tai_timestamp_nanoseconds) <= longest)
            .map(|(packet_identifier, (flow, _))| (*packet_identifier, slips_of(*packet_identifier).unwrap_or(0), flow.clone()))
            .collect()
    }
}

/// Counts a new slip of a stream on its flow, where the slips of each flow are read (XTM.WBSps.ca#280). `running` is
/// what `Flows::running` gave before the step.
fn count_slips(running: Vec<(u16, u64, Arc<wbs_mxl::MxlFlow>)>, slips_of: impl Fn(u16) -> Option<u64>) {
    for (packet_identifier, slips, flow) in running {
        if slips_of(packet_identifier).is_some_and(|now| now > slips) {
            flow.count_underrun();
        }
    }
}

/// The flow identifier of a stream.
pub fn flow_identifier(packet_identifier: u16) -> String {
    format!("wbs-transport-stream-{packet_identifier}")
}

impl Sink for Flows {
    fn write(&mut self, packet_identifier: u16, language: Option<&str>, position: u64, planar: &[Vec<f32>]) {
        let channel_count = planar.len();
        if self.flows.get(&packet_identifier).is_none_or(|(_, channels)| *channels != channel_count) {
            self.close(packet_identifier);
            let engine = wbs_mxl::engine();
            let label = format!("TRANSPORT STREAM PID {packet_identifier} {}", language.unwrap_or_default()).trim().to_string();
            let flow = Arc::new(wbs_mxl::MxlFlow::new(&engine.shared_memory_base_folder(), &engine.domain_id(), &flow_identifier(packet_identifier), &label, RATE as u32, channel_count, RATE as usize * 2, 256, "receiver"));
            flow.ensure_open();
            wbs_mxl::register_flow(flow.clone());
            self.flows.insert(packet_identifier, (flow, channel_count));
        }
        let Some((flow, _)) = self.flows.get(&packet_identifier) else { return };
        let channels: Vec<Vec<f64>> = planar.iter().map(|channel| channel.iter().map(|sample| f64::from(*sample)).collect()).collect();
        wbs_mxl::write_planar_at(flow, position, &channels);
    }

    fn close(&mut self, packet_identifier: u16) {
        if let Some((flow, _)) = self.flows.remove(&packet_identifier) {
            wbs_mxl::unregister_flow(&flow.flow_id);
            flow.close();
        }
    }
}

/// The status of a running engine.
fn status_of(engine: &mut Engine, now: f64, peaks: &mut BTreeMap<u16, (f64, f64)>) -> Value {
    let counters = engine.demultiplexer.counters();
    let protection = engine.receiver.counters();
    let monitor = engine.monitor.counters();
    let programs: Vec<Value> = engine
        .demultiplexer
        .programs()
        .iter()
        .map(|program| {
            json!({"number": program.number, "cue_registration": program.cue_registration, "streams": program.streams.iter().map(|stream| json!({
                "packet_identifier": stream.packet_identifier, "stream_type": stream.stream_type,
                "coding": stream.audio.map(|coding| format!("{coding:?}")), "language": stream.language, "cues": stream.cues,
            })).collect::<Vec<_>>()})
        })
        .collect();
    peaks.retain(|packet_identifier, _| engine.streams.contains_key(packet_identifier));
    let streams: Vec<Value> = engine
        .streams
        .iter_mut()
        .map(|(packet_identifier, stream)| {
            let held = peaks.entry(*packet_identifier).or_insert((crate::loudness::FLOOR, crate::loudness::FLOOR));
            *held = stream.meters.take_peaks();
            json!({
                "packet_identifier": packet_identifier, "coding": format!("{:?}", stream.coding), "language": stream.language,
                "channels": stream.channels, "flow": flow_identifier(*packet_identifier), "error": stream.error, "lost_samples": stream.lost_frames,
                "peak_decibels": held.0, "true_peak_decibels": held.1, "momentary": stream.meters.momentary(),
                "short_term": stream.meters.short_term(), "integrated": stream.meters.integrated(),
            })
        })
        .collect();
    json!({
        "online": engine.online(now),
        "locked": engine.online(now) && !programs.is_empty(),
        "programs": programs,
        "streams": streams,
        "cues": engine.cues.json(),
        "counters": {
            "packets": counters.packets, "synchronisation_losses": counters.synchronisation_losses,
            "synchronisation_byte_errors": monitor.synchronisation_byte_errors, "program_association_errors": monitor.program_association_errors,
            "continuity_errors": counters.continuity_errors, "program_map_errors": monitor.program_map_errors,
            "packet_identifier_errors": monitor.packet_identifier_errors, "transport_errors": counters.transport_errors,
            "checksum_errors": counters.checksum_errors, "clock_errors": monitor.clock_errors,
            "presentation_time_errors": monitor.presentation_time_errors, "scrambled_packets": counters.scrambled_packets,
            "damaged_units": counters.damaged_units, "slips": engine.slips,
        },
        "protection": {
            "path_one_datagrams": protection.path_datagrams[0], "path_two_datagrams": protection.path_datagrams[1],
            "path_one_missing": protection.path_missing[0], "path_two_missing": protection.path_missing[1],
            "duplicates": protection.duplicates, "recovered": protection.recovered, "lost": protection.lost,
            "repair_datagrams": protection.repair_datagrams, "malformed": protection.malformed,
        },
    })
}

/// The thread: one run for each set of settings.
fn run() {
    loop {
        let (settings, generation) = with(|state| {
            state.status = Value::Null;
            (state.settings.clone(), state.generation)
        });
        let changed = || with(|state| state.generation != generation);
        if !settings.enabled || !wbs_common::profile::receive() {
            if settings.enabled {
                with(|state| state.error = "this install profile does not receive".into());
            }
            while !changed() {
                std::thread::sleep(Duration::from_millis(100));
            }
            continue;
        }
        let sockets = match open(&settings) {
            Ok(sockets) => sockets,
            Err(error) => {
                with(|state| state.error = error);
                for _ in 0..20 {
                    std::thread::sleep(Duration::from_millis(100));
                    if changed() {
                        break;
                    }
                }
                continue;
            }
        };
        receive(settings, &sockets, changed);
    }
}

/// Receives until `changed` says so.
fn receive(settings: Settings, sockets: &[(Input, UdpSocket)], changed: impl Fn() -> bool) {
    let video = settings.video_output.and_then(|address| UdpSocket::bind("0.0.0.0:0").ok().map(|socket| (socket, address)));
    let mut engine = Engine::new(settings);
    let mut flows = Flows::default();
    let mut peaks = BTreeMap::new();
    let start = Instant::now();
    let mut published = 0.0;
    let mut datagram = vec![0u8; 65536];
    while !changed() {
        let now = start.elapsed().as_secs_f64();
        let mut heard = false;
        for (input, socket) in sockets {
            // at most a burst from one socket, so that the others and the flows have their turn
            for _ in 0..256 {
                let Ok(length) = socket.recv(&mut datagram) else { break };
                heard = true;
                match input {
                    Input::Media(path) => engine.media(*path, &datagram[..length], now),
                    Input::Repair => engine.receiver.repair_datagram(&datagram[..length], now),
                }
            }
        }
        let running = flows.running(|packet_identifier| engine.streams.get(&packet_identifier).map(|stream| stream.slips));
        for ordered in engine.step(now, wbs_mxl::media_now(RATE as u32), &mut flows) {
            if let Some((socket, address)) = &video {
                let _ = socket.send_to(&ordered, address);
            }
        }
        for line in engine.cues.take_lines() {
            wbs_log::information("transport-stream", &line);
        }
        count_slips(running, |packet_identifier| engine.streams.get(&packet_identifier).map(|stream| stream.slips));
        if now - published >= 0.1 {
            published = now;
            let status = status_of(&mut engine, now, &mut peaks);
            with(|state| state.status = status);
        }
        if !heard {
            std::thread::sleep(PAUSE);
        }
    }
    engine.close(&mut flows);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slip_of_a_stream_counts_on_its_own_flow_while_it_is_written() {
        let mut flows = Flows::default();
        for packet_identifier in [0x102, 0x202] {
            flows.write(packet_identifier, None, wbs_mxl::media_now(RATE as u32) - 480, &[vec![0.25; 480]]);
        }
        let underruns = |flows: &Flows| flows.flows.values().map(|(flow, _)| flow.header().underrun_count).collect::<Vec<_>>();
        let before = underruns(&flows);
        let running = flows.running(|_| Some(3));
        assert_eq!(running.iter().map(|(packet_identifier, slips, _)| (*packet_identifier, *slips)).collect::<Vec<_>>(), [(0x102, 3), (0x202, 3)]);
        count_slips(running, |packet_identifier| Some(if packet_identifier == 0x102 { 4 } else { 3 }));
        assert_eq!(underruns(&flows), [before[0] + 1, before[1]]);
        count_slips(flows.running(|_| Some(4)), |_| None);
        assert_eq!(underruns(&flows), [before[0] + 1, before[1]], "a stream that is gone");
        std::thread::sleep(Duration::from_secs_f64(wbs_mxl::DROPOUT_MAXIMUM_SECONDS + 0.1));
        assert!(flows.running(|_| Some(4)).is_empty(), "a flow that stands still has no gap to count");
    }
}
