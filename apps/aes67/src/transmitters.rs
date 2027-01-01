// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The table of the transmitters: what each one sends (`Specification`), its live state (`Transmitter`), the table (`State`) and the
//! transmitters of the on-demand flows.
//!
//! Why a separate file: the table is one job: it holds the transmitters that control.rs, sap.rs, information.rs and
//! ravenna.rs read and change.
//!
//! Lock order: the table is the last lock for a reader. A status, the SAP announcer, the RTSP responder and the watch
//! of the SDP information copy what they need (`Describer`) and release the table before they ask another plugin
//! (wbs_plugin::path) or the MXL engine. Only a start, a stop and a rename of one transmitter still ask with the table
//! held; so a signal path hop of a plugin must never call `services::aes67()`.

use crate::information::sdp_information;
use crate::quality::{ImpairmentCounts, Quality};
use crate::sdp::{reference_clock, SdpInformation, SessionDescription};
use crate::{fnv, frames_for, group_for, host_ip_version_4, ltc_slot, on_demand, port, ptime_text, router_slot, receiver_fold_flow, receiver_fold_index};
use crate::{on_demand_indexes, BATCH, BATCH_INDEX, ENGINE_FLOWS, EXTRA_INDEX, TWIN_OFFSET, TWIN_SUFFIX, LOOP_OUTPUTS};
use crate::{Engine, LTC_INDEX, LTC_COUNT, PTIME_FRAMES, ROUTER_INDEX, ROUTER_COUNT, RECEIVER_FOLD_OUTPUTS, SPITTER_EXTRA};
use crate::{ttl, PAYLOAD_TYPE, SPITTER_FLOWS, SPITTER_INDEX};
use serde_json::{json, Value};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use wbs_plugin::{path, services};

/// Where the audio of a transmitter comes from. Why: the sender reads an engine ring or a receiver fold-down ring.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Source {
    /// An MXL (Media eXchange Layer) engine ring (services::mxl).
    Engine,
    /// A receiver's fold-down ring (services::receivers).
    LoopOut,
}

/// What a transmitter sends. It is fixed when the transmitter is made.
///
/// Why: the sender thread takes a copy, so that it needs no lock on the table.
#[derive(Clone, Debug)]
pub(crate) struct Specification {
    /// The group index: group .index+1, RTSP (Real Time Streaming Protocol) by-id index+1.
    pub(crate) index: usize,
    /// The unique id of the transmitter (the key in POST /api/aes67): the flow id for the originals,
    /// "<flow>@125us" / "<flow>:1-8" for the wide ones, + ".gst" for the twins.
    pub(crate) id: String,
    /// The MXL flow (or receiver fold-down) that the transmitter reads.
    pub(crate) flow: String,
    pub(crate) label: String,
    pub(crate) channel_first: usize,
    pub(crate) channels: usize,
    pub(crate) sample_rate: u32,
    /// The frames in each packet.
    pub(crate) frames: usize,
    pub(crate) source: Source,
    pub(crate) engine: Engine,
    /// A group of its own (the batch). None = group_for(index).
    pub(crate) group: Option<Ipv4Addr>,
}

impl Specification {
    /// Gives the ipMXL-67-30-gst twin of a native transmitter. Why: `specs` adds a twin for each native one.
    fn twin(&self) -> Specification {
        Specification {
            index: self.index + TWIN_OFFSET,
            id: format!("{}{TWIN_SUFFIX}", self.id),
            label: format!("{} (gst)", self.label),
            engine: Engine::Gst,
            ..self.clone()
        }
    }
}

/// One transmitter: its specification, name, version, group, quality, counters, thread and the SDP (Session Description Protocol) last shown.
///
/// Why: the table holds one for each transmitter. The sender thread shares the counters through `Arc`s.
pub(crate) struct Transmitter {
    pub(crate) specification: Specification,
    /// The s= of the SDP (and the Bonjour instance name). It is the label until a rename.
    pub(crate) name: String,
    /// The o= version of the SDP. It increases at each rename.
    pub(crate) version: u32,
    /// The Bonjour full name while the record is registered.
    pub(crate) mdns: Option<String>,
    pub(crate) group: Ipv4Addr,
    /// The quality as a u8 (the Quality::ALL index). The sender reads it for each packet.
    pub(crate) quality: Arc<AtomicU8>,
    pub(crate) impairments: Arc<ImpairmentCounts>,
    pub(crate) running: Arc<AtomicBool>,
    /// The sender sends silence: the source gives no audio. It has a meaning only while `running` (`is_idle`).
    pub(crate) idle: Arc<AtomicBool>,
    /// The packets do not leave. It has a meaning only while `running` (`is_blocked`).
    pub(crate) blocked: Arc<AtomicBool>,
    pub(crate) packets: Arc<AtomicU64>,
    pub(crate) underruns: Arc<AtomicU64>,
    pub(crate) trims: Arc<AtomicU64>,
    pub(crate) rate: Arc<AtomicU64>,
    pub(crate) started_at: Option<f64>,
    pub(crate) error: Arc<Mutex<Option<String>>>,
    pub(crate) thread: Option<JoinHandle<()>>,
    /// The SDP information last announced. A change announces again with a new version.
    pub(crate) information: SdpInformation,
    /// The SDP and the signal path as GET /api/aes67 shows them, kept for two seconds (`Describer::described`).
    pub(crate) shown: Arc<Mutex<Option<Shown>>>,
}

/// A copy of what the SDP and the signal path of one transmitter are made from, taken under the lock of the table and
/// used after it.
///
/// Why: to make them, the Tap asks each plugin on the way back to the sources (wbs_plugin::path) and the MXL engine.
/// Those take their own locks and can be slow, so the table must not be held meanwhile: a one-process Tap did not
/// finish its start while one reader held the table for the descriptions of every transmitter
/// (WardBeckSystems/WBSps.ca-Site-building-tools#64).
pub(crate) struct Describer {
    specification: Specification,
    name: String,
    version: u32,
    quality_number: u8,
    group: Ipv4Addr,
    shown: Arc<Mutex<Option<Shown>>>,
}

impl Describer {
    /// Gives the id of the transmitter.
    pub(crate) fn id(&self) -> &str {
        &self.specification.id
    }

    /// Gives the version of the SDP at the time of the copy.
    pub(crate) fn version(&self) -> u32 {
        self.version
    }

    /// Tells if `transmitter` still has the version and the quality of the copy. Why: the watch changes a transmitter
    /// only with information that was made for what it is now.
    pub(crate) fn is_of(&self, transmitter: &Transmitter) -> bool {
        transmitter.version == self.version && transmitter.quality.load(Ordering::Relaxed) == self.quality_number
    }

    /// Gives the SDP information now, for the quality at the time of the copy. Why: the watch compares it with the
    /// one last announced.
    pub(crate) fn information(&self) -> SdpInformation {
        sdp_information(&self.specification, Quality::from_number(self.quality_number))
    }

    /// Gives the SDP now, with the information of the quality at the time of the copy. Why: SAP and RTSP.
    pub(crate) fn sdp(&self) -> String {
        self.sdp_with(&self.information())
    }

    /// Gives the SDP with the information `information`.
    pub(crate) fn sdp_with(&self, information: &SdpInformation) -> String {
        session_description(&self.specification, &self.name, self.version, self.group, information)
    }

    /// Gives the SDP and the signal path text (source to wire). It makes them at most each two seconds for the same
    /// name, version and quality.
    ///
    /// Why: GET /api/aes67 shows them for each transmitter (see `Shown`).
    pub(crate) fn described(&self) -> (String, String) {
        let key = (self.name.clone(), self.version, self.quality_number);
        let mut shown_guard = self.shown.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(shown) = shown_guard.as_ref().filter(|shown| shown.key == key && shown.at.elapsed() < SHOWN_FOR) {
            return (shown.sdp.clone(), shown.path.clone());
        }
        let good = sdp_information(&self.specification, Quality::Good);
        let now = Quality::from_number(self.quality_number);
        let sdp = if now == Quality::Good { self.sdp_with(&good) } else { self.sdp_with(&sdp_information(&self.specification, now)) };
        let mut path_steps = good.path;
        path_steps.push(format!("Sent as AES67 to {}:{}", self.group, port()));
        let path = path_steps.iter().map(|step| path::text_of(step)).collect::<Vec<_>>().join(" → ");
        *shown_guard = Some(Shown { at: Instant::now(), key, sdp: sdp.clone(), path: path.clone() });
        (sdp, path)
    }
}

/// Gives the SDP text of a transmitter. Why: `Transmitter` and `Describer` make the same text.
fn session_description(specification: &Specification, name: &str, version: u32, group: Ipv4Addr, information: &SdpInformation) -> String {
    SessionDescription::new(&specification.id, &specification.flow, group)
        .engine(specification.engine)
        .name(name)
        .version(version)
        .audio_format(specification.channels, specification.sample_rate, specification.frames)
        .reference_clock(&reference_clock(services::aoip().ptp_leader()))
        .information(information)
        .text()
}

/// The SDP and the signal path text of a transmitter, made at `at` for this name, version and quality.
///
/// Why: to make them, the Tap goes through each hop back to the sources (4 … 40 milliseconds for each transmitter). A hundred
/// transmitters for each poller, under the one state lock, made each other caller wait for seconds (XTM (Ward-Beck XTM console) #4, the
/// Windows smoke run).
pub(crate) struct Shown {
    at: Instant,
    key: (String, u32, u8),
    sdp: String,
    path: String,
}

/// The time that the shown SDP and path of a transmitter are kept. Why: see `Shown`.
const SHOWN_FOR: Duration = Duration::from_secs(2);

impl Transmitter {
    /// Makes a stopped transmitter of `specification`, named by its label. Why: `state` and `adopt`.
    pub(crate) fn new(specification: Specification) -> Transmitter {
        Transmitter {
            name: specification.label.clone(),
            group: specification.group.unwrap_or_else(|| group_for(specification.index)),
            specification,
            version: 0,
            mdns: None,
            quality: Arc::new(AtomicU8::new(0)),
            impairments: Arc::new(ImpairmentCounts::default()),
            running: Arc::new(AtomicBool::new(false)),
            idle: Arc::new(AtomicBool::new(false)),
            blocked: Arc::new(AtomicBool::new(false)),
            packets: Arc::new(AtomicU64::new(0)),
            underruns: Arc::new(AtomicU64::new(0)),
            trims: Arc::new(AtomicU64::new(0)),
            rate: Arc::new(AtomicU64::new(1.0f64.to_bits())),
            started_at: None,
            error: Arc::new(Mutex::new(None)),
            thread: None,
            information: SdpInformation::default(),
            shown: Arc::new(Mutex::new(None)),
        }
    }

    /// Tells if the transmitter is on and sends silence, because its source gives no audio.
    ///
    /// Why: the status of GET /api/aes67, /api/batch and /api/discovery shows it beside "running" (Ward-Beck-Audio-Tap#123).
    pub(crate) fn is_idle(&self) -> bool {
        self.running.load(Ordering::Acquire) && self.idle.load(Ordering::Relaxed)
    }

    /// Tells if the transmitter is on and its packets do not leave: a loop, no GStreamer pipeline or a send error.
    ///
    /// Why: the status must not say that a transmitter sends while nothing reaches the wire (Ward-Beck-Audio-Tap#123).
    pub(crate) fn is_blocked(&self) -> bool {
        self.running.load(Ordering::Acquire) && self.blocked.load(Ordering::Relaxed)
    }

    /// Gives a copy for the SDP and the signal path. Why: they are made after the lock of the table (`Describer`).
    pub(crate) fn describer(&self) -> Describer {
        Describer {
            specification: self.specification.clone(),
            name: self.name.clone(),
            version: self.version,
            quality_number: self.quality.load(Ordering::Relaxed),
            group: self.group,
            shown: self.shown.clone(),
        }
    }

    /// Gives the id of the transmitter. Why: the API (Application Programming Interface), SAP (Session Announcement Protocol) and the logs.
    pub(crate) fn id(&self) -> &str {
        &self.specification.id
    }

    /// Gives the SDP now, with the information of the current quality. It asks the plugins on the signal path, so it
    /// is for a start, a stop and a rename of this one transmitter; a reader of many takes a `Describer`.
    pub(crate) fn sdp(&self) -> String {
        let specification = &self.specification;
        self.sdp_with(&sdp_information(specification, Quality::from_number(self.quality.load(Ordering::Relaxed))))
    }

    /// Gives the SDP with the information `information`. Why: a withdrawal must give the SDP that was announced.
    pub(crate) fn sdp_with(&self, information: &SdpInformation) -> String {
        session_description(&self.specification, &self.name, self.version, self.group, information)
    }

    /// Gives the status of the transmitter without its SDP and path, and the copy to make those two from when `fields`
    /// asks for one of them. `finished_status` makes the answer from the two, after the lock of the table.
    ///
    /// Why: GET /api/aes67. The SDP and the path are 70 % of the answer and cost the most to make, so they are made
    /// only when they are asked for (XTM#42), and never under the lock of the table.
    pub(crate) fn status_parts(&self, fields: Option<&[String]>) -> (Value, Option<Describer>) {
        (self.json_core(), (wants(fields, "sdp") || wants(fields, "path")).then(|| self.describer()))
    }

    /// Gives every key of the status but the SDP and the path. Why: `finished_status` adds those two only when asked.
    fn json_core(&self) -> Value {
        let on = self.running.load(Ordering::Acquire);
        let specification = &self.specification;
        let native = specification.index % TWIN_OFFSET;
        json!({
            "flow_id": specification.id,
            "label": specification.label,
            "loop_out": specification.source == Source::LoopOut,
            "bit_spitter_set": native >= SPITTER_INDEX && specification.group.is_none(),
            "batch": specification.group.is_some(),
            "by_id": specification.index + 1,
            "engine": specification.engine.name(),
            "profile": "aes67",
            // The native transmitter that this twin copies (twins only).
            "mirror_of": (specification.engine == Engine::Gst).then(|| specification.id.trim_end_matches(TWIN_SUFFIX).to_string()),
            "source_flow": specification.flow,
            "channel_first": specification.channel_first,
            "quality": Quality::from_number(self.quality.load(Ordering::Relaxed)).name(),
            "impairments": self.impairments.json(),
            "name": self.name,
            "version": self.version,
            "running": on,
            // On, and sending silence: the source gives no audio.
            "idle": self.is_idle(),
            // On, but the packets do not leave ("error" says why).
            "blocked": self.is_blocked(),
            "multicast_ip": self.group.to_string(),
            "port": port(),
            "ttl": ttl(),
            "source_ip": host_ip_version_4().to_string(),
            "payload_type": PAYLOAD_TYPE,
            "encoding": "L24",
            "sample_rate": specification.sample_rate,
            "channels": specification.channels,
            "ptime_ms": ptime_text(specification.frames, specification.sample_rate).parse::<f64>().unwrap_or(1.0),
            "frames_per_packet": specification.frames,
            "ssrc": fnv(&specification.id),
            "packets": self.packets.load(Ordering::Relaxed),
            "underruns": self.underruns.load(Ordering::Relaxed),
            "trims": self.trims.load(Ordering::Relaxed),
            "rate_ppm": ((f64::from_bits(self.rate.load(Ordering::Relaxed)) - 1.0) * 1e6).round() as i64,
            "started_at": self.started_at,
            "error": self.error.lock().unwrap().clone(),
        })
    }
}

/// Tells if a reader that asks for `fields` wants `key` (no list: every key; flow_id is always in the answer).
fn wants(fields: Option<&[String]>, key: &str) -> bool {
    fields.is_none_or(|wanted_fields| key == "flow_id" || wanted_fields.iter().any(|field| field == key))
}

/// Gives the status of one transmitter as JSON (JavaScript Object Notation) from the two parts of `status_parts`:
/// all its keys, or only `fields`. Call it with no lock of the table held: it asks the plugins on the signal path.
pub(crate) fn finished_status(mut status: Value, describer: Option<Describer>, fields: Option<&[String]>) -> Value {
    if let Some(describer) = describer {
        let (sdp_text, path_text) = describer.described();
        status["sdp"] = json!(sdp_text);
        // The signal path, source to wire (wbs_plugin::path), the steps joined by " → ".
        status["path"] = json!(path_text);
    }
    if fields.is_some() {
        if let Some(object) = status.as_object_mut() {
            object.retain(|key, _| wants(fields, key));
        }
    }
    status
}

/// The table of the transmitters and the thread of the SAP announcer. Why: one mutex holds all transmitters.
pub(crate) struct State {
    pub(crate) transmitters: Vec<Transmitter>,
    pub(crate) sap_thread: Option<JoinHandle<()>>,
}

/// Gives each fixed transmitter: the natives in group order, their ipMXL-67-30-gst twins, the RX-8 fold-downs and
/// the batch.
///
/// Why: `state` makes the table from it at the first use.
pub(crate) fn specifications() -> Vec<Specification> {
    let mxl = services::mxl();
    let make_specification = |index: usize, id: &str, flow: &str, label: String, channel_first: usize, channels: usize, sample_rate: u32, frames: usize, source: Source| Specification {
        index,
        id: id.to_string(),
        flow: flow.to_string(),
        label,
        channel_first,
        channels,
        sample_rate,
        frames,
        source,
        engine: Engine::Native,
        group: None,
    };
    let mut specifications_list: Vec<Specification> = ENGINE_FLOWS
        .iter()
        .enumerate()
        .filter_map(|(flow_index, id)| mxl.flow_information(id).map(|flow_information| (flow_index, flow_information)))
        .map(|(flow_index, flow_information)| make_specification(flow_index, &flow_information.flow_id, &flow_information.flow_id, short_label(&flow_information.label), 0, flow_information.channel_count, flow_information.sample_rate, PTIME_FRAMES, Source::Engine))
        .collect();
    // The loop outputs are always there (by-id 5 / 6). They send when their receiver has audio.
    for (offset, (id, label)) in LOOP_OUTPUTS.iter().enumerate() {
        specifications_list.push(make_specification(ENGINE_FLOWS.len() + offset, id, id, label.to_string(), 0, 6, 48000, PTIME_FRAMES, Source::LoopOut));
    }
    // The Bit Spitter's own set is always in the list (the engine makes the flows when it starts).
    for (offset, (channel_count, id)) in SPITTER_FLOWS.iter().enumerate() {
        specifications_list.push(make_specification(SPITTER_INDEX + offset, id, id, format!("Bit Spitter {channel_count} ch"), 0, *channel_count, 48000, PTIME_FRAMES, Source::Engine));
    }
    for (offset, extra) in SPITTER_EXTRA.iter().enumerate() {
        specifications_list.push(make_specification(EXTRA_INDEX + offset, extra.id, extra.flow, extra.label.to_string(), extra.channel_first, extra.channels, extra.rate, extra.frames, Source::Engine));
    }
    let twins: Vec<Specification> = specifications_list.iter().map(Specification::twin).collect();
    specifications_list.extend(twins);
    // The stereo fold-downs of the RX-8: L / R of the AMS-81 of each receiver (no twins).
    for receiver_index in 0..RECEIVER_FOLD_OUTPUTS {
        let id = receiver_fold_flow(receiver_index);
        specifications_list.push(make_specification(receiver_fold_index(receiver_index), &id, &id, format!("RX {} fold-down", receiver_index + 1), 0, 2, 48000, PTIME_FRAMES, Source::LoopOut));
    }
    // The batch: its own groups and no twins.
    let host = host_ip_version_4();
    for (offset, batch_flow) in BATCH.iter().enumerate() {
        let id = batch_flow.flow_id();
        specifications_list.push(Specification { group: Some(batch_flow.group(host)), ..make_specification(BATCH_INDEX + offset, &id, &id, batch_flow.name.to_string(), 0, batch_flow.channels, batch_flow.rate, batch_flow.frames, Source::Engine) });
    }
    specifications_list
}

/// Gives the table of the transmitters. Makes it at the first call. Why: each part of the crate shares one table.
pub(crate) fn state() -> &'static Mutex<State> {
    static TABLE: OnceLock<Mutex<State>> = OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(State { transmitters: specifications().into_iter().map(Transmitter::new).collect(), sap_thread: None }))
}

/// Gives the short label of a flow: "Ward-Beck Master Bus (Float32 Stereo)" -> "Master Bus".
/// Why: the default name of an engine transmitter.
pub(crate) fn short_label(label: &str) -> String {
    let label = label.strip_prefix("Ward-Beck ").unwrap_or(label);
    label.split(" (").next().unwrap_or(label).trim().to_string()
}

/// Makes a transmitter for each on-demand flow that has none. Updates the channels and the rate of one that does
/// not send (a rack module took a wider source).
///
/// Why: the on-demand flows come and go while the Tap runs. GET and POST /api/aes67 call this first.
pub(crate) fn adopt(state_table: &mut State) {
    let mxl = services::mxl();
    for id in mxl.flow_ids().into_iter().filter(|id| on_demand(id)) {
        let Some(flow_information) = mxl.flow_information(&id) else { continue };
        let frames = frames_for(flow_information.channel_count, flow_information.sample_rate);
        if let Some(transmitter) = state_table.transmitters.iter_mut().find(|transmitter| transmitter.specification.id == id) {
            if !transmitter.running.load(Ordering::Acquire) && (transmitter.specification.channels != flow_information.channel_count || transmitter.specification.sample_rate != flow_information.sample_rate) {
                (transmitter.specification.channels, transmitter.specification.sample_rate, transmitter.specification.frames) = (flow_information.channel_count, flow_information.sample_rate, frames);
                transmitter.specification.label = on_demand_label(&flow_information.label);
            }
            continue;
        }
        let taken: Vec<usize> = state_table.transmitters.iter().map(|transmitter| transmitter.specification.index).collect();
        // The group that a flow had while it was on stays its own (remembered.rs).
        let (kept, kept_for_others) = crate::remembered::kept_indexes(&id);
        let index = match (ltc_slot(&id), router_slot(&id)) {
            (Some(slot), _) if slot < LTC_COUNT => LTC_INDEX + slot,
            (_, Some(slot)) if slot < ROUTER_COUNT => ROUTER_INDEX + slot,
            _ => match kept.into_iter().chain(on_demand_indexes(&id).filter(|index| !kept_for_others.contains(index))).find(|index| !taken.contains(index)) {
                Some(index) => index,
                None => continue,
            },
        };
        state_table.transmitters.push(Transmitter::new(Specification {
            index,
            id: id.clone(),
            flow: id.clone(),
            label: on_demand_label(&flow_information.label),
            channel_first: 0,
            channels: flow_information.channel_count,
            sample_rate: flow_information.sample_rate,
            frames,
            source: Source::Engine,
            engine: Engine::Native,
            group: None,
        }));
    }
}

/// Gives the label of an on-demand flow: "Ward-Beck Master Bus (Float32 5.1).Compressed" ->
/// "Master Bus 5.1.Compressed". It keeps the words of the format, not its brackets.
///
/// Why: the default name of an on-demand transmitter.
pub fn on_demand_label(label: &str) -> String {
    let label = label.strip_prefix("Ward-Beck ").unwrap_or(label).replace("Float32 ", "");
    label.replace(" (", " ").replace(')', "").trim().to_string()
}
