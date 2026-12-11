// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the applications offer each other. Each application provides its service once at
//! start-up (`provide_*`); every other application reaches it through the getter (`mxl()`,
//! `aoip()`, ...). Every method has an inert default, which is also what a caller gets when
//! the application is not in the build: nothing to show, nothing done, no panic.

use serde_json::{Map, Value};
use std::sync::OnceLock;
use wbs_common::PcmChunk;

macro_rules! slot {
    ($Trait:ident, $get:ident, $provide:ident, $SLOT:ident, $Absent:ident) => {
        static $SLOT: OnceLock<Box<dyn $Trait>> = OnceLock::new();
        struct $Absent;
        impl $Trait for $Absent {}
        /// The provider of this service (an inert default when none is plugged in).
        pub fn $get() -> &'static dyn $Trait {
            $SLOT.get().map(|b| b.as_ref()).unwrap_or(&$Absent)
        }
        /// Offer this service (once, at start-up).
        pub fn $provide(s: Box<dyn $Trait>) {
            let _ = $SLOT.set(s);
        }
    };
}

/// One channel of a flow, described for its SDP (a=label, a=track-name, a=i, a=synth-info).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChannelDesc {
    /// Console label ("AES 1/2 A", "Lead")
    pub label: String,
    /// DAW slug, no spaces ("AES12_A_SWEEP")
    pub track: String,
    /// One human sentence ("Sweep 20 Hz-20 kHz at -20 dBFS")
    pub info: String,
    /// The generator's parameters as "Key=Value; Key=Value" (like a=mic-info)
    pub params: String,
}

/// What a flow carries, described by the application that makes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlowDesc {
    /// The source in a few words ("ABS-1 Bit Spitter 8 ch", "ABS-1 Arpeggio 120 BPM")
    pub source: String,
    /// The line fault in force ("Clean", "Jitter on AES 3/4"); empty when it has none
    pub fault: String,
    pub channels: Vec<ChannelDesc>,
}

/// One MXL flow, as other applications see it.
#[derive(Clone, Debug, Default)]
pub struct FlowInfo {
    pub flow_id: String,
    pub label: String,
    pub domain_id: String,
    pub channel_count: usize,
    pub sample_rate: u32,
    pub quantum: usize,
    pub buffer_length: usize,
}

/// MXL / EBU DMF engine (apps/mxl): the shared-memory data plane.
pub trait Mxl: Send + Sync {
    fn start(&self, _source: &str) {}
    fn stop(&self) {}
    fn set_source(&self, _source: &str) {}
    fn start_generator(&self, _name: &str) {}
    /// The POD-33's REF n (0 … 3) on with its setting (the /api/test_tone body), or off (None): its own flow.
    fn set_ref_tone(&self, _n: usize, _spec: Option<Value>) {}
    fn stop_generators(&self) -> Vec<String> {
        Vec::new()
    }
    fn telemetry(&self) -> Value {
        Value::Null
    }
    fn scan_all_domains(&self) -> Value {
        Value::Object(Map::new())
    }
    fn domain_id(&self) -> String {
        String::new()
    }
    fn external_waveform(&self, _flow_id: &str) -> Value {
        Value::Null
    }
    fn flow_ids(&self) -> Vec<String> {
        Vec::new()
    }
    fn flow_info(&self, _flow_id: &str) -> Option<FlowInfo> {
        None
    }
    fn write_head(&self, _flow_id: &str) -> Option<usize> {
        None
    }
    /// The writer's absolute head index (frames written since it started), when the flow
    /// carries one: a jump backwards or by more than the ring is a writer restart.
    fn write_index(&self, _flow_id: &str) -> Option<u64> {
        None
    }
    fn read_planar(&self, _flow_id: &str, _start: usize, _count: usize) -> Vec<Vec<f32>> {
        Vec::new()
    }
    fn flow_pcm(&self, _flow_id: &str, _since: i64, _max_frames: usize) -> Option<PcmChunk> {
        None
    }
    /// (write head, write sequence) of the master flow, for the meter stream.
    fn master_head(&self) -> (usize, u64) {
        (0, 0)
    }
    /// The WBS reader itself, whichever reader is in play (the MXL reader's compare): the head as a ring position.
    fn wbs_write_head(&self, _flow_id: &str) -> Option<usize> {
        None
    }
    /// The WBS reader itself, whichever reader is in play.
    fn wbs_read_planar(&self, _flow_id: &str, _start: usize, _count: usize) -> Vec<Vec<f32>> {
        Vec::new()
    }
    /// The Bit Spitter batch's synths (crate::batch::FLOWS) on / off.
    fn set_batch(&self, _on: bool) {}
    /// Are the batch's synths playing?
    fn batch_active(&self) -> bool {
        false
    }
    /// Switch on the generator behind a flow, if one is (a Bit Spitter synth), so a transmitter switched on
    /// sends audio and not nothing.
    fn wake_generator(&self, _flow_id: &str) {}
    /// What a generator flow carries, channel by channel (None: not a generator flow).
    fn describe(&self, _flow_id: &str) -> Option<FlowDesc> {
        None
    }
}
slot!(Mxl, mxl, provide_mxl, MXL, NoMxl);

/// The MXL reader and writer (apps/mxl-sdk): the official MXL SDK (submodule MXL-SDK, github.com/dmf-mxl/mxl) as it
/// is, beside the WBS reader and writer (apps/mxl). Which reader is in play is its switch: the WBS engine asks
/// `reader_in_play()` and hands a flow it does not write itself to this reader when it answers true.
pub trait MxlSdk: Send + Sync {
    /// Is the MXL reader in play (else the WBS reader)?
    fn reader_in_play(&self) -> bool {
        false
    }
    fn flow_info(&self, _flow_id: &str) -> Option<FlowInfo> {
        None
    }
    fn write_head(&self, _flow_id: &str) -> Option<usize> {
        None
    }
    fn write_index(&self, _flow_id: &str) -> Option<u64> {
        None
    }
    fn read_planar(&self, _flow_id: &str, _start: usize, _count: usize) -> Vec<Vec<f32>> {
        Vec::new()
    }
}
slot!(MxlSdk, mxl_sdk, provide_mxl_sdk, MXL_SDK, NoMxlSdk);

/// Patchbay (apps/patchbay): the TAP buses, routes, sources and their meters.
pub trait Patchbay: Send + Sync {
    fn refresh_sources(&self) {}
    fn apply_routes(&self) {}
    fn available_sources(&self) -> Vec<Value> {
        Vec::new()
    }
    fn is_virtual_sink(&self, _name: &str) -> bool {
        false
    }
    fn physical_sink(&self) -> String {
        String::new()
    }
    fn selected_source(&self) -> String {
        String::new()
    }
    fn set_selected_source(&self, _name: &str) {}
    fn source_meters(&self) -> Value {
        Value::Object(Map::new())
    }
    fn meter_levels(&self) -> Value {
        Value::Object(Map::new())
    }
    /// Tear everything down (shutdown).
    fn abandon_ship(&self) {}
    /// A page is still there (keeps the idle watchdog quiet).
    fn client_checkin(&self) {}
}
slot!(Patchbay, patchbay, provide_patchbay, PATCHBAY, NoPatchbay);

/// AoIP listener (apps/aoip): SAP / SDP, SIP, the PTP sniffer.
pub trait Aoip: Send + Sync {
    fn snapshot(&self) -> Value {
        Value::Object(Map::new())
    }
    /// Make sure the listeners run (a receiver needs SAP).
    fn ensure_started(&self) {}
    /// The PTP leader (grandmaster identity, domain), if one is heard.
    fn ptp_leader(&self) -> Option<(String, i64)> {
        None
    }
    /// Optional features it was built with ({"vendors": true} = PTP clock vendor names).
    fn features(&self) -> Value {
        Value::Object(Map::new())
    }
    /// An SDP's fields (session_name, multicast_ip, port, encoding, sample_rate, channels, ptime ...).
    fn parse_sdp(&self, _text: &str) -> Value {
        Value::Null
    }
}
slot!(Aoip, aoip, provide_aoip, AOIP, NoAoip);

/// Receivers (apps/receivers): the test point and the network / MoIP receivers.
pub trait Receivers: Send + Sync {
    fn stop_point(&self) -> bool {
        false
    }
    fn stop_receivers(&self) -> bool {
        false
    }
    /// The test point's ring, then the network / MoIP receivers' rings (as MXL ring reports).
    fn rings(&self, _bins: usize) -> (Option<Value>, Vec<Value>) {
        (None, Vec::new())
    }
    fn test_point_status(&self) -> Value {
        Value::Null
    }
    fn receivers_status(&self) -> Value {
        Value::Null
    }
    /// Audio of a receiver's flow: None when `flow_id` is not a receiver's.
    fn pcm(&self, _flow_id: &str, _since: i64, _max_frames: usize) -> Option<Option<PcmChunk>> {
        None
    }
    /// The multicast group the receiver of `flow_id` (its own or its AMS-81 fold-down flow)
    /// is receiving right now, if any.
    fn source_group(&self, _flow_id: &str) -> Option<String> {
        None
    }
}
slot!(Receivers, receivers, provide_receivers, RECEIVERS, NoReceivers);

/// Module inserts (apps/inserts): Ward-Beck module plugins (M466 …) in a receiver's path.
pub trait Inserts: Send + Sync {
    /// Whether `slot` (network, moip) has an insert switched in: if not, the receiver skips the copy.
    fn active(&self, _slot: &str) -> bool {
        false
    }
    /// Run `slot`'s inserts over one packet of planar audio at `sample_rate`, in place.
    fn process(&self, _slot: &str, _sample_rate: u32, _planar: &mut [Vec<f32>]) {}
}
slot!(Inserts, inserts, provide_inserts, INSERTS, NoInserts);

/// AES67 transmitters (apps/aes67).
pub trait Aes67: Send + Sync {
    fn status(&self) -> Value {
        Value::Object(Map::new())
    }
    fn stop_all(&self) -> Vec<String> {
        Vec::new()
    }
    /// This TAP's transmitter groups ("239.69.x.n"). Takes no lock: safe from anywhere.
    fn groups(&self) -> Vec<String> {
        Vec::new()
    }
    /// POST /api/aes67's body ({"flow_id", "enabled"} …): another app switching its flow's transmitter.
    fn control(&self, _body: &Map<String, Value>) -> Result<Value, String> {
        Err("no AES67 transmitters in this TAP".into())
    }
    /// The song the browser plays (MPRIS "Artist - Title", "" when none): the transmitters' SDP i=, the ANC metadata.
    fn song(&self) -> String {
        String::new()
    }
}
slot!(Aes67, aes67, provide_aes67, AES67, NoAes67);

/// Hardware outputs (apps/hardware): TAP outputs and hardware inputs to sound card outputs.
pub trait Hardware: Send + Sync {
    fn set(&self, _source: &str, _sink: &str, _on: bool) -> Result<Value, String> {
        Err("no hardware outputs in this build".into())
    }
    /// Is anything linked from `source` to a sound card?
    fn has_link_from(&self, _source: &str) -> bool {
        false
    }
    /// Every module-loopback in `pactl list short modules` output: (module id, source, sink, made by the grid).
    fn loopbacks(&self, _mods: &str) -> Vec<(String, String, String, bool)> {
        Vec::new()
    }
}
slot!(Hardware, hardware, provide_hardware, HARDWARE, NoHardware);

/// Headphones on Cue/HP and every hardware output's M475A monitor (Monitor.WBSps.ca rust/headphones).
pub trait Headphones: Send + Sync {
    /// Does an output's M475A listen to `bus` (it carries what a HW OUT link from it would)?
    fn feeds_from(&self, _bus: &str) -> bool {
        false
    }
}
slot!(Headphones, headphones, provide_headphones, HEADPHONES, NoHeadphones);

/// NMOS / AoIP device discovery (apps/nmos).
pub trait Nmos: Send + Sync {
    fn nodes(&self) -> Vec<Value> {
        Vec::new()
    }
    fn aoip_or_inspect(&self) -> Value {
        Value::Object(Map::new())
    }
    fn dante_ips(&self) -> Vec<String> {
        Vec::new()
    }
}
slot!(Nmos, nmos, provide_nmos, NMOS, NoNmos);

/// Pipeline inspector (apps/pipeline).
pub trait Pipeline: Send + Sync {
    fn inspect_full(&self) -> Value {
        Value::Null
    }
    fn inspect_aoip(&self, _use_cache: bool) -> Value {
        Value::Object(Map::new())
    }
}
slot!(Pipeline, pipeline, provide_pipeline, PIPELINE, NoPipeline);

/// CBC / Radio-Canada MXL test set (apps/cbc).
pub trait Cbc: Send + Sync {
    fn state(&self) -> Value {
        Value::Object(Map::new())
    }
    fn poll_generator(&self) {}
    fn post_raw(&self, _url: &str, _body: &[u8], _timeout: f64) -> Result<Vec<u8>, String> {
        Err("no CBC test set in this build".into())
    }
    fn get(&self, _url: &str, _headers: &[(&str, &str)], _timeout: f64) -> Result<Vec<u8>, String> {
        Err("no CBC test set in this build".into())
    }
}
slot!(Cbc, cbc, provide_cbc, CBC, NoCbc);

/// NTP (apps/ntp).
pub trait Ntp: Send + Sync {
    fn status(&self) -> Value {
        Value::Object(Map::new())
    }
}
slot!(Ntp, ntp, provide_ntp, NTP, NoNtp);

/// One GStreamer pipeline (apps/ipmxl, the ipMXL-67-30-gst streamer): a `gst-launch-1.0`
/// child, fed through `stdin` (a transmitter) or read through `stdout` (a receiver).
/// Dropping it ends the child.
pub struct GstPipe {
    pub pid: u32,
    pub stdin: Option<Box<dyn std::io::Write + Send>>,
    pub stdout: Option<Box<dyn std::io::Read + Send>>,
    /// The last line GStreamer wrote on stderr ("" while it is quiet).
    pub stderr_tail: std::sync::Arc<std::sync::Mutex<String>>,
    /// Ends the child when dropped.
    pub guard: Box<dyn Send>,
}

/// What an ipMXL-67-30-gst transmitter sends.
#[derive(Clone, Debug)]
pub struct GstTxParams {
    pub label: String,
    pub group: std::net::Ipv4Addr,
    pub port: u16,
    pub ttl: u32,
    /// Leave by the interface holding this address (multicast).
    pub host: std::net::Ipv4Addr,
    pub sample_rate: u32,
    pub channels: usize,
    /// Frames per packet (48 = 1 ms at 48 kHz, 6 = 125 µs).
    pub frames: usize,
    pub payload_type: u8,
    pub ssrc: u32,
    /// First sequence number and RTP timestamp (the Tap keeps counting them).
    pub seq: u16,
    pub timestamp: u32,
    /// false: stdin takes L24 (S24BE interleaved, `frames` per write) and GStreamer
    /// packs the RTP; true: stdin takes finished RTP packets, RFC 4571 framed (2-byte
    /// length), and GStreamer only sends them (BAD / UGLY impairments).
    pub rtp_stream: bool,
}

/// What an ipMXL-67-30-gst receiver takes.
#[derive(Clone, Debug)]
pub struct GstRxParams {
    pub label: String,
    pub group: std::net::Ipv4Addr,
    pub port: u16,
    pub sample_rate: u32,
    pub channels: usize,
    /// "L24" or "L16".
    pub encoding: String,
    /// None: any (the SDP parser does not keep it).
    pub payload_type: Option<u8>,
    /// Jitter buffer (ms).
    pub latency_ms: u32,
}

/// The ipMXL-67-30-gst streamer (apps/ipmxl): GStreamer transmit and receive pipelines.
/// GStreamer is optional: without it every call says why and the native engines carry on.
pub trait Ipmxl: Send + Sync {
    fn status(&self) -> Value {
        Value::Object(Map::new())
    }
    /// Is GStreamer here with every element the streamer needs?
    fn available(&self) -> bool {
        false
    }
    fn tx(&self, _p: &GstTxParams) -> Result<GstPipe, String> {
        Err("ipMXL-67-30-gst is not in this build".into())
    }
    /// stdout gives F32LE interleaved frames.
    fn rx(&self, _p: &GstRxParams) -> Result<GstPipe, String> {
        Err("ipMXL-67-30-gst is not in this build".into())
    }
}
slot!(Ipmxl, ipmxl, provide_ipmxl, IPMXL, NoIpmxl);

/// Discovery (apps/discovery): the flow discovery engine and its wrapped pseudo devices.
pub trait Discovery: Send + Sync {
    fn status(&self) -> Value {
        Value::Object(Map::new())
    }
    /// Withdraw every wrapped announcement (SAP deletion, Bonjour goodbye).
    fn stop_all(&self) -> Vec<String> {
        Vec::new()
    }
    /// The streams heard on the network with an SDP, by name: `[{key, name, protocol, sdp}]` (what a DA can take).
    fn sources(&self) -> Vec<Value> {
        Vec::new()
    }
    /// Announce exactly these wrapped streams for `owner` (DISTRIBUTION: "dist"), withdrawing its others:
    /// `[{id, name, from, src, sdp, sap, ravenna, nmos}]`, `sdp` already named `name` (a name taken is made unique).
    fn put_owned(&self, _owner: &str, _outs: Vec<Value>) {}
    /// How `owner`'s wrapped streams stand: `{id: {name, on_sap, on_ravenna, on_nmos, double, error, sdp}}`.
    fn owned(&self, _owner: &str) -> Value {
        Value::Object(Map::new())
    }
}
slot!(Discovery, discovery, provide_discovery, DISCOVERY, NoDiscovery);

/// Router (apps/router): its destinations and what is routed to each.
pub trait Router: Send + Sync {
    /// GET /api/router: `{outputs: [{out, flow, label, kind, n, inputs: [flow], channels, …}]}` (Null: no router).
    fn status(&self) -> Value {
        Value::Null
    }
}
slot!(Router, router, provide_router, ROUTER, NoRouter);
