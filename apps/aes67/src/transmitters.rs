// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The table of the transmitters: what each one sends (`Spec`), its live state (`Tx`), the table (`State`) and the
//! transmitters of the on-demand flows.
//!
//! Why a separate file: the table is one job: it holds the transmitters that control.rs, sap.rs, information.rs and
//! ravenna.rs read and change.

use crate::information::sdp_info;
use crate::quality::{ImpairmentCounts, Quality};
use crate::sdp::{refclk, sdp, SdpInformation};
use crate::{fnv, frames_for, group_for, host_v4, ltc_slot, on_demand, port, ptime_text, router_slot, receiver_fold_flow, receiver_fold_index};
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
    /// An MXL engine ring (services::mxl).
    Engine,
    /// A receiver's fold-down ring (services::receivers).
    LoopOut,
}

/// What a transmitter sends. It is fixed when the transmitter is made.
///
/// Why: the sender thread takes a copy, so that it needs no lock on the table.
#[derive(Clone, Debug)]
pub(crate) struct Spec {
    /// The group index: group .index+1, RTSP by-id index+1.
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

impl Spec {
    /// Gives the ipMXL-67-30-gst twin of a native transmitter. Why: `specs` adds a twin for each native one.
    fn twin(&self) -> Spec {
        Spec {
            index: self.index + TWIN_OFFSET,
            id: format!("{}{TWIN_SUFFIX}", self.id),
            label: format!("{} (gst)", self.label),
            engine: Engine::Gst,
            ..self.clone()
        }
    }
}

/// One transmitter: its spec, name, version, group, quality, counters, thread and the SDP last shown.
///
/// Why: the table holds one for each transmitter. The sender thread shares the counters through `Arc`s.
pub(crate) struct Tx {
    pub(crate) spec: Spec,
    /// The s= of the SDP (and the Bonjour instance name). It is the label until a rename.
    pub(crate) name: String,
    /// The o= version of the SDP. It increases at each rename.
    pub(crate) version: u32,
    /// The Bonjour full name while the record is registered.
    pub(crate) mdns: Option<String>,
    pub(crate) group: Ipv4Addr,
    /// The quality as a u8 (the Quality::ALL index). The sender reads it for each packet.
    pub(crate) quality: Arc<AtomicU8>,
    pub(crate) impair: Arc<ImpairmentCounts>,
    pub(crate) running: Arc<AtomicBool>,
    pub(crate) packets: Arc<AtomicU64>,
    pub(crate) underruns: Arc<AtomicU64>,
    pub(crate) trims: Arc<AtomicU64>,
    pub(crate) rate: Arc<AtomicU64>,
    pub(crate) started_at: Option<f64>,
    pub(crate) error: Arc<Mutex<Option<String>>>,
    pub(crate) thread: Option<JoinHandle<()>>,
    /// The SDP info last announced. A change announces again with a new version.
    pub(crate) info: SdpInformation,
    /// The SDP and the signal path as GET /api/aes67 shows them, kept for two seconds (`described`).
    pub(crate) shown: Mutex<Option<Shown>>,
}

/// The SDP and the signal path text of a transmitter, made at `at` for this name, version and quality.
///
/// Why: to make them, the Tap goes through each hop back to the sources (4 … 40 ms for each transmitter). A hundred
/// transmitters for each poller, under the one state lock, made each other caller wait for seconds (XTM #4, the
/// Windows smoke run).
pub(crate) struct Shown {
    at: Instant,
    key: (String, u32, u8),
    sdp: String,
    path: String,
}

/// The time that the shown SDP and path of a transmitter are kept. Why: see `Shown`.
const SHOWN_FOR: Duration = Duration::from_secs(2);

impl Tx {
    /// Makes a stopped transmitter of `spec`, named by its label. Why: `state` and `adopt`.
    pub(crate) fn new(spec: Spec) -> Tx {
        Tx {
            name: spec.label.clone(),
            group: spec.group.unwrap_or_else(|| group_for(spec.index)),
            spec,
            version: 0,
            mdns: None,
            quality: Arc::new(AtomicU8::new(0)),
            impair: Arc::new(ImpairmentCounts::default()),
            running: Arc::new(AtomicBool::new(false)),
            packets: Arc::new(AtomicU64::new(0)),
            underruns: Arc::new(AtomicU64::new(0)),
            trims: Arc::new(AtomicU64::new(0)),
            rate: Arc::new(AtomicU64::new(1.0f64.to_bits())),
            started_at: None,
            error: Arc::new(Mutex::new(None)),
            thread: None,
            info: SdpInformation::default(),
            shown: Mutex::new(None),
        }
    }

    /// Gives the SDP and the signal path text (source to wire). It makes them at most each two seconds for the same
    /// name, version and quality.
    ///
    /// Why: GET /api/aes67 shows them for each transmitter (see `Shown`).
    pub(crate) fn described(&self) -> (String, String) {
        let q = self.quality.load(Ordering::Relaxed);
        let key = (self.name.clone(), self.version, q);
        let mut g = self.shown.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(sh) = g.as_ref().filter(|sh| sh.key == key && sh.at.elapsed() < SHOWN_FOR) {
            return (sh.sdp.clone(), sh.path.clone());
        }
        let s = &self.spec;
        let good = sdp_info(s, Quality::Good);
        let now = Quality::from_number(q);
        let sdp = if now == Quality::Good { self.sdp_with(&good) } else { self.sdp_with(&sdp_info(s, now)) };
        let mut p = good.path;
        p.push(format!("Sent as AES67 to {}:{}", self.group, port()));
        let path = p.iter().map(|x| path::text_of(x)).collect::<Vec<_>>().join(" → ");
        *g = Some(Shown { at: Instant::now(), key, sdp: sdp.clone(), path: path.clone() });
        (sdp, path)
    }

    /// Gives the id of the transmitter. Why: the API, SAP and the logs.
    pub(crate) fn id(&self) -> &str {
        &self.spec.id
    }

    /// Gives the SDP now, with the info of the current quality. Why: SAP and RTSP.
    pub(crate) fn sdp(&self) -> String {
        let s = &self.spec;
        self.sdp_with(&sdp_info(s, Quality::from_number(self.quality.load(Ordering::Relaxed))))
    }

    /// Gives the SDP with the info `info`. Why: a withdrawal must give the SDP that was announced.
    pub(crate) fn sdp_with(&self, info: &SdpInformation) -> String {
        let s = &self.spec;
        sdp(&s.id, &s.flow, s.engine, &self.name, self.version, self.group, s.channels, s.sample_rate, s.frames, &refclk(services::aoip().ptp_leader()), info)
    }

    /// Gives the status of the transmitter as JSON: all its keys, or only `fields` (flow_id is always in it).
    ///
    /// Why: GET /api/aes67. The SDP and the path are 70 % of the answer and cost the most to make, so they are made
    /// only when they are asked for (XTM#42).
    pub(crate) fn json(&self, fields: Option<&[String]>) -> Value {
        let want = |k: &str| fields.is_none_or(|f| k == "flow_id" || f.iter().any(|x| x == k));
        let mut v = self.json_core();
        if want("sdp") || want("path") {
            let (sdp_text, path_text) = self.described();
            v["sdp"] = json!(sdp_text);
            // The signal path, source to wire (wbs_plugin::path), the steps joined by " → ".
            v["path"] = json!(path_text);
        }
        if fields.is_some() {
            if let Some(o) = v.as_object_mut() {
                o.retain(|k, _| want(k));
            }
        }
        v
    }

    /// Gives every key of the status but the SDP and the path. Why: `json` adds those two only when asked.
    fn json_core(&self) -> Value {
        let on = self.running.load(Ordering::Acquire);
        let s = &self.spec;
        let native = s.index % TWIN_OFFSET;
        json!({
            "flow_id": s.id,
            "label": s.label,
            "loop_out": s.source == Source::LoopOut,
            "bit_spitter_set": native >= SPITTER_INDEX && s.group.is_none(),
            "batch": s.group.is_some(),
            "by_id": s.index + 1,
            "engine": s.engine.name(),
            "profile": "aes67",
            // The native transmitter that this twin copies (twins only).
            "mirror_of": (s.engine == Engine::Gst).then(|| s.id.trim_end_matches(TWIN_SUFFIX).to_string()),
            "source_flow": s.flow,
            "channel_first": s.channel_first,
            "quality": Quality::from_number(self.quality.load(Ordering::Relaxed)).name(),
            "impairments": self.impair.json(),
            "name": self.name,
            "version": self.version,
            "running": on,
            "multicast_ip": self.group.to_string(),
            "port": port(),
            "ttl": ttl(),
            "source_ip": host_v4().to_string(),
            "payload_type": PAYLOAD_TYPE,
            "encoding": "L24",
            "sample_rate": s.sample_rate,
            "channels": s.channels,
            "ptime_ms": ptime_text(s.frames, s.sample_rate).parse::<f64>().unwrap_or(1.0),
            "frames_per_packet": s.frames,
            "ssrc": fnv(&s.id),
            "packets": self.packets.load(Ordering::Relaxed),
            "underruns": self.underruns.load(Ordering::Relaxed),
            "trims": self.trims.load(Ordering::Relaxed),
            "rate_ppm": ((f64::from_bits(self.rate.load(Ordering::Relaxed)) - 1.0) * 1e6).round() as i64,
            "started_at": self.started_at,
            "error": self.error.lock().unwrap().clone(),
        })
    }
}

/// The table of the transmitters and the thread of the SAP announcer. Why: one mutex holds all transmitters.
pub(crate) struct State {
    pub(crate) txs: Vec<Tx>,
    pub(crate) sap_thread: Option<JoinHandle<()>>,
}

/// Gives each fixed transmitter: the natives in group order, their ipMXL-67-30-gst twins, the RX-8 fold-downs and
/// the batch.
///
/// Why: `state` makes the table from it at the first use.
pub(crate) fn specs() -> Vec<Spec> {
    let mxl = services::mxl();
    let spec = |index: usize, id: &str, flow: &str, label: String, channel_first: usize, channels: usize, sample_rate: u32, frames: usize, source: Source| Spec {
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
    let mut v: Vec<Spec> = ENGINE_FLOWS
        .iter()
        .enumerate()
        .filter_map(|(i, id)| mxl.flow_info(id).map(|f| (i, f)))
        .map(|(i, f)| spec(i, &f.flow_id, &f.flow_id, short_label(&f.label), 0, f.channel_count, f.sample_rate, PTIME_FRAMES, Source::Engine))
        .collect();
    // The loop outs are always there (by-id 5 / 6). They send when their receiver has audio.
    for (k, (id, label)) in LOOP_OUTPUTS.iter().enumerate() {
        v.push(spec(ENGINE_FLOWS.len() + k, id, id, label.to_string(), 0, 6, 48000, PTIME_FRAMES, Source::LoopOut));
    }
    // The Bit Spitter's own set is always in the list (the engine makes the flows when it starts).
    for (k, (n, id)) in SPITTER_FLOWS.iter().enumerate() {
        v.push(spec(SPITTER_INDEX + k, id, id, format!("Bit Spitter {n} ch"), 0, *n, 48000, PTIME_FRAMES, Source::Engine));
    }
    for (k, e) in SPITTER_EXTRA.iter().enumerate() {
        v.push(spec(EXTRA_INDEX + k, e.id, e.flow, e.label.to_string(), e.channel_first, e.channels, e.rate, e.frames, Source::Engine));
    }
    let twins: Vec<Spec> = v.iter().map(Spec::twin).collect();
    v.extend(twins);
    // The stereo fold-downs of the RX-8: L / R of the AMS-81 of each receiver (no twins).
    for n in 0..RECEIVER_FOLD_OUTPUTS {
        let id = receiver_fold_flow(n);
        v.push(spec(receiver_fold_index(n), &id, &id, format!("RX {} fold-down", n + 1), 0, 2, 48000, PTIME_FRAMES, Source::LoopOut));
    }
    // The batch: its own groups and no twins.
    let host = host_v4();
    for (k, b) in BATCH.iter().enumerate() {
        let id = b.flow_id();
        v.push(Spec { group: Some(b.group(host)), ..spec(BATCH_INDEX + k, &id, &id, b.name.to_string(), 0, b.channels, b.rate, b.frames, Source::Engine) });
    }
    v
}

/// Gives the table of the transmitters. Makes it at the first call. Why: each part of the crate shares one table.
pub(crate) fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State { txs: specs().into_iter().map(Tx::new).collect(), sap_thread: None }))
}

/// Gives the short label of a flow: "Ward-Beck Master Bus (Float32 Stereo)" -> "Master Bus".
/// Why: the default name of an engine transmitter.
pub(crate) fn short_label(l: &str) -> String {
    let l = l.strip_prefix("Ward-Beck ").unwrap_or(l);
    l.split(" (").next().unwrap_or(l).trim().to_string()
}

/// Makes a transmitter for each on-demand flow that has none. Updates the channels and the rate of one that does
/// not send (a rack module took a wider source).
///
/// Why: the on-demand flows come and go while the Tap runs. GET and POST /api/aes67 call this first.
pub(crate) fn adopt(st: &mut State) {
    let mxl = services::mxl();
    for id in mxl.flow_ids().into_iter().filter(|id| on_demand(id)) {
        let Some(f) = mxl.flow_info(&id) else { continue };
        let frames = frames_for(f.channel_count, f.sample_rate);
        if let Some(t) = st.txs.iter_mut().find(|t| t.spec.id == id) {
            if !t.running.load(Ordering::Acquire) && (t.spec.channels != f.channel_count || t.spec.sample_rate != f.sample_rate) {
                (t.spec.channels, t.spec.sample_rate, t.spec.frames) = (f.channel_count, f.sample_rate, frames);
                t.spec.label = dyn_label(&f.label);
            }
            continue;
        }
        let taken: Vec<usize> = st.txs.iter().map(|t| t.spec.index).collect();
        let index = match (ltc_slot(&id), router_slot(&id)) {
            (Some(k), _) if k < LTC_COUNT => LTC_INDEX + k,
            (_, Some(k)) if k < ROUTER_COUNT => ROUTER_INDEX + k,
            _ => match on_demand_indexes(&id).find(|i| !taken.contains(i)) {
                Some(i) => i,
                None => continue,
            },
        };
        st.txs.push(Tx::new(Spec {
            index,
            id: id.clone(),
            flow: id.clone(),
            label: dyn_label(&f.label),
            channel_first: 0,
            channels: f.channel_count,
            sample_rate: f.sample_rate,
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
pub fn dyn_label(l: &str) -> String {
    let l = l.strip_prefix("Ward-Beck ").unwrap_or(l).replace("Float32 ", "");
    l.replace(" (", " ").replace(')', "").trim().to_string()
}
