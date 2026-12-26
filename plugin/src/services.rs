// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The services that the applications offer each other.
//!
//! Why: an application must not depend on another application (DOCUMENTATION.md section 4). Thus each application
//! provides its service one time at start-up (`provide_*`). Each other application gets it through the getter
//! (`mxl()`, `aoip()`, ...). Each method has an inert default. A caller also gets the default when the application
//! is not in the build: nothing to show, nothing done, no panic.
//!
//! Why a separate file: the service traits are one job. The applications and the host use them.

use serde_json::{Map, Value};
use std::sync::OnceLock;
use wbs_common::PcmChunk;

/// Makes the slot of one service: its static, its inert default, its getter and its `provide_*`.
/// Why: each service has the same four parts.
macro_rules! slot {
    ($Trait:ident, $get:ident, $provide:ident, $SLOT:ident, $Absent:ident) => {
        static $SLOT: OnceLock<Box<dyn $Trait>> = OnceLock::new();
        struct $Absent;
        impl $Trait for $Absent {}
        /// Gives the provider of this service (an inert default when none is plugged in).
        pub fn $get() -> &'static dyn $Trait {
            $SLOT.get().map(|provider| provider.as_ref()).unwrap_or(&$Absent)
        }
        /// Offers this service (one time, at start-up). A second call does nothing.
        pub fn $provide(service: Box<dyn $Trait>) {
            if $SLOT.set(service).is_ok() {
                PROVIDED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(stringify!($get));
            }
        }
    };
}

/// The names of the services that a provider of this process offers ("mxl", "aes67" …), in the order of the offers.
/// Why: in a Tap of one process per rack, the host tells the other racks which rack provides each service
/// (docs/PROCESSES.md), and puts a stand-in in the slots that no plugin of its own rack fills.
static PROVIDED: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());

/// Gives the names of the services offered in this process (`provided` = the getter names: "mxl", "patchbay" …).
/// Why: see PROVIDED.
pub fn provided() -> Vec<&'static str> {
    PROVIDED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
}

/// The description of one channel of a flow, for its SDP (Session Description Protocol) (a=label, a=track-name, a=i, a=synth-info).
/// Why: the AES67 transmitters describe each channel of a generator flow.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChannelDescription {
    /// Console label ("AES 1/2 A", "Lead")
    pub label: String,
    /// DAW (Digital Audio Workstation) slug, no spaces ("AES12_A_SWEEP")
    pub track: String,
    /// One sentence for a person ("Sweep 20 Hz-20 kHz at -20 dBFS")
    pub information: String,
    /// The parameters of the generator as "Key=Value; Key=Value" (like a=mic-info)
    pub params: String,
}

/// The description of the content of a flow, from the application that makes it.
/// Why: the SDP of a transmitter tells the source, the fault and each channel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlowDescription {
    /// The source in a few words ("M452S Bit Spitter 8 ch", "M452M Bit Spitter Arpeggio, 120 BPM")
    pub source: String,
    /// The line fault that is on ("Clean", "Jitter on AES 3/4"). Empty when there is none.
    pub fault: String,
    pub channels: Vec<ChannelDescription>,
}

/// One MXL (Media eXchange Layer) flow, as other applications see it. Why: the readers size their buffers from it.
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

/// The MXL / EBU (European Broadcasting Union) DMF (Dynamic Media Facility) engine (apps/mxl): the shared-memory data plane.
/// Why: all applications read and write audio through MXL flows.
pub trait Mxl: Send + Sync {
    /// Starts the engine with `source`.
    fn start(&self, _source: &str) {}
    /// Stops the engine.
    fn stop(&self) {}
    /// Sets the source of the master flow.
    fn set_source(&self, _source: &str) {}
    /// Starts the generator `name`.
    fn start_generator(&self, _name: &str) {}
    /// Sets reference tone `_number` (0 … 3, the reference keys of the POD-33) on with its setting (the /api/test_tone body), or off
    /// (None). Each reference tone has its own flow.
    fn set_reference_tone(&self, _number: usize, _setting: Option<Value>) {}
    /// Stops all generators. Gives the names of the stopped generators.
    fn stop_generators(&self) -> Vec<String> {
        Vec::new()
    }
    /// Gives the telemetry of the engine.
    fn telemetry(&self) -> Value {
        Value::Null
    }
    /// Gives the flows of each MXL domain.
    fn scan_all_domains(&self) -> Value {
        Value::Object(Map::new())
    }
    /// Gives the id of the MXL domain of the engine.
    fn domain_id(&self) -> String {
        String::new()
    }
    /// Gives the waveform of a flow that another writer owns.
    fn external_waveform(&self, _flow_id: &str) -> Value {
        Value::Null
    }
    /// Gives the ids of all flows.
    fn flow_ids(&self) -> Vec<String> {
        Vec::new()
    }
    /// Gives the description of a flow.
    fn flow_info(&self, _flow_id: &str) -> Option<FlowInfo> {
        None
    }
    /// Gives the write head of a flow, as a ring position.
    fn write_head(&self, _flow_id: &str) -> Option<usize> {
        None
    }
    /// Gives the absolute head index of the writer (frames written since its start), when the flow has one.
    /// A jump back, or a jump of more than the ring, is a restart of the writer.
    fn write_index(&self, _flow_id: &str) -> Option<u64> {
        None
    }
    /// Reads `count` frames from `start`, one vector for each channel.
    fn read_planar(&self, _flow_id: &str, _start: usize, _count: usize) -> Vec<Vec<f32>> {
        Vec::new()
    }
    /// Gives the audio of a flow after `since`, at most `_maximum_frames`.
    fn flow_pcm(&self, _flow_id: &str, _since: i64, _maximum_frames: usize) -> Option<PcmChunk> {
        None
    }
    /// Gives (write head, write sequence) of the master flow, for the meter stream.
    fn master_head(&self) -> (usize, u64) {
        (0, 0)
    }
    /// Gives the head as a ring position from the WBS (Ward-Beck Systems) reader, for any reader in play (the compare of the MXL reader).
    fn wbs_write_head(&self, _flow_id: &str) -> Option<usize> {
        None
    }
    /// Reads with the WBS reader, for any reader in play.
    fn wbs_read_planar(&self, _flow_id: &str, _start: usize, _count: usize) -> Vec<Vec<f32>> {
        Vec::new()
    }
    /// Sets the synthesizers of the Bit Spitter batch (crate::batch::FLOWS) on or off.
    fn set_batch(&self, _on: bool) {}
    /// Tells if the synthesizers of the batch play.
    fn batch_active(&self) -> bool {
        false
    }
    /// Switches on the generator behind a flow, if there is one (a Bit Spitter synthesizer).
    /// Why: a transmitter that comes on must send audio, not silence.
    fn wake_generator(&self, _flow_id: &str) {}
    /// Gives the description of a generator flow, channel by channel (None: not a generator flow).
    fn describe(&self, _flow_id: &str) -> Option<FlowDescription> {
        None
    }
}
slot!(Mxl, mxl, provide_mxl, MXL, NoMxl);

/// The MXL reader and writer (apps/mxl-sdk): the official MXL SDK (Software Development Kit) (submodule MXL-SDK, github.com/dmf-mxl/mxl) with
/// no change, beside the WBS reader and writer (apps/mxl).
///
/// Why: this service has the switch for the reader in play. The WBS engine asks `reader_in_play()`. When the answer
/// is true, the engine gives each flow that it does not write itself to this reader.
pub trait MxlSdk: Send + Sync {
    /// Tells if the MXL reader is in play (else the WBS reader).
    fn reader_in_play(&self) -> bool {
        false
    }
    /// Gives the description of a flow from the MXL reader.
    fn flow_info(&self, _flow_id: &str) -> Option<FlowInfo> {
        None
    }
    /// Gives the write head of a flow from the MXL reader.
    fn write_head(&self, _flow_id: &str) -> Option<usize> {
        None
    }
    /// Gives the absolute head index of a flow from the MXL reader.
    fn write_index(&self, _flow_id: &str) -> Option<u64> {
        None
    }
    /// Reads `count` frames from `start` with the MXL reader.
    fn read_planar(&self, _flow_id: &str, _start: usize, _count: usize) -> Vec<Vec<f32>> {
        Vec::new()
    }
    /// Tells if libmxl is loaded, so that the data flows below work. Why: the M5040T shows MXL off without it.
    fn sdk_loaded(&self) -> bool {
        false
    }
    /// Writes one grain of an ANC (Ancillary data) data flow (urn:x-nmos:format:data, video/smpte291): the RFC 8331 payload from its
    /// Length field on, as the SDK stores it. The flow (a fixed id made from `key`, labelled `label`) is made at the
    /// first write. Gives the flow id. Why: the M5040T chat room writes each talker's lines as an MXL flow
    /// (ANC.WBSps.ca#1), and the ANC crate must not depend on apps/mxl-sdk.
    fn data_write(&self, _key: &str, _label: &str, _grain: &[u8]) -> Result<String, String> {
        Err("no MXL SDK in this Tap".into())
    }
    /// Gives the ANC data flows (video/smpte291) on this machine: [{id, label, domain}].
    /// Why: a chat seat can listen to an MXL data flow.
    fn data_flows(&self) -> Vec<Value> {
        Vec::new()
    }
    /// Reads the grains of a data flow after index `after`, up to its head. `after` = 0 starts at the head (no old
    /// grains). Gives the last index read and the grains (each from the Length field on).
    /// Why: a chat seat reads its talker's MXL flow with it.
    fn data_read(&self, _flow_id: &str, _after: u64) -> Result<(u64, Vec<Vec<u8>>), String> {
        Err("no MXL SDK in this Tap".into())
    }
}
slot!(MxlSdk, mxl_sdk, provide_mxl_sdk, MXL_SDK, NoMxlSdk);

/// The patchbay (apps/patchbay): the TAP buses, routes, sources and their meters.
/// Why: the host stops it, and the meter stream and other apps read its sources and levels.
pub trait Patchbay: Send + Sync {
    /// Reads the sources again.
    fn refresh_sources(&self) {}
    /// Applies the routes again.
    fn apply_routes(&self) {}
    /// Gives the sources that a route can take.
    fn available_sources(&self) -> Vec<Value> {
        Vec::new()
    }
    /// Tells if `name` is a virtual sink.
    fn is_virtual_sink(&self, _name: &str) -> bool {
        false
    }
    /// Gives the name of the physical output sink.
    fn physical_sink(&self) -> String {
        String::new()
    }
    /// Gives the selected source.
    fn selected_source(&self) -> String {
        String::new()
    }
    /// Sets the selected source.
    fn set_selected_source(&self, _name: &str) {}
    /// Gives the levels of each source.
    fn source_meters(&self) -> Value {
        Value::Object(Map::new())
    }
    /// Gives the levels of the meter tap.
    fn meter_levels(&self) -> Value {
        Value::Object(Map::new())
    }
    /// Removes all WBS sinks and routes (shutdown).
    fn abandon_ship(&self) {}
    /// Tells the patchbay that a page is still open (the idle watchdog then does not act).
    fn client_checkin(&self) {}
}
slot!(Patchbay, patchbay, provide_patchbay, PATCHBAY, NoPatchbay);

/// The AoIP listener (apps/aoip): SAP (Session Announcement Protocol) / SDP, SIP, the PTP (Precision Time Protocol)
/// sniffer.
/// Why: receivers, discovery and the diagnostics need the streams and the clock on the network.
pub trait Aoip: Send + Sync {
    /// Gives the state of the listeners: streams, SIP, PTP.
    fn snapshot(&self) -> Value {
        Value::Object(Map::new())
    }
    /// Starts the listeners if they do not run (a receiver needs SAP).
    fn ensure_started(&self) {}
    /// Gives the PTP leader (grandmaster identity, domain), if the listener hears one.
    /// The clock status of this node: {state: not_used | locked | unlocked | lost, locked, grandmaster, domain,
    /// offset_nanoseconds, message, changed}. Null when the listener is not in the build.
    fn clock_status(&self) -> Value {
        Value::Null
    }
    fn ptp_leader(&self) -> Option<(String, i64)> {
        None
    }
    /// Gives the optional features of the build ({"vendors": true} = PTP clock vendor names).
    fn features(&self) -> Value {
        Value::Object(Map::new())
    }
    /// Gives the fields of an SDP (session_name, multicast_ip, port, encoding, sample_rate, channels, ptime ...).
    fn parse_sdp(&self, _text: &str) -> Value {
        Value::Null
    }
}
slot!(Aoip, aoip, provide_aoip, AOIP, NoAoip);

/// The receivers (apps/receivers): the test point and the network / MoIP receivers.
/// Why: the MXL rings report, the PCM (Pulse-Code Modulation) API (Application Programming Interface) and the transmitters read the receivers.
pub trait Receivers: Send + Sync {
    /// Stops the test point. Gives true when it ran.
    fn stop_point(&self) -> bool {
        false
    }
    /// Stops the receivers. Gives true when one ran.
    fn stop_receivers(&self) -> bool {
        false
    }
    /// Gives the ring of the test point, then the rings of the network / MoIP receivers (as MXL ring reports).
    fn rings(&self, _bins: usize) -> (Option<Value>, Vec<Value>) {
        (None, Vec::new())
    }
    /// Gives the state of the test point.
    fn test_point_status(&self) -> Value {
        Value::Null
    }
    /// Gives the state of the receivers.
    fn receivers_status(&self) -> Value {
        Value::Null
    }
    /// Gives audio of the flow of a receiver. None when `flow_id` is not the flow of a receiver.
    fn pcm(&self, _flow_id: &str, _since: i64, _maximum_frames: usize) -> Option<Option<PcmChunk>> {
        None
    }
    /// Gives the multicast group that the receiver of `flow_id` (its own flow or its AMS-81 fold-down flow) receives
    /// now, if any.
    fn source_group(&self, _flow_id: &str) -> Option<String> {
        None
    }
    /// Connects the receiver `slot` (rx1 …) to the stream `reference` (an SDP, or "group:port"), or stops it (None).
    ///
    /// Why: an NMOS (Networked Media Open Specifications) controller connects a receiver through the IS-05 node (apps/discovery, Tap #12), as
    /// POST /api/receiver does.
    fn connect(&self, _slot: &str, _reference: Option<&str>, _label: &str) -> Result<(), String> {
        Err("no receivers in this build".into())
    }
}
slot!(Receivers, receivers, provide_receivers, RECEIVERS, NoReceivers);

/// The module inserts (apps/inserts): Ward-Beck module plugins (M466 …) in the path of a receiver.
/// Why: the receivers run the inserts without a dependency on the module crates.
pub trait Inserts: Send + Sync {
    /// Tells if `slot` (network, moip) has an insert switched in. If not, the receiver does not make the copy.
    fn active(&self, _slot: &str) -> bool {
        false
    }
    /// Runs the inserts of `slot` over one packet of planar audio at `sample_rate`, in place.
    fn process(&self, _slot: &str, _sample_rate: u32, _planar: &mut [Vec<f32>]) {}
}
slot!(Inserts, inserts, provide_inserts, INSERTS, NoInserts);

/// The AES67 transmitters (apps/aes67). Why: other apps switch their transmitters and read their groups.
pub trait Aes67: Send + Sync {
    /// Gives the state of the transmitters.
    fn status(&self) -> Value {
        Value::Object(Map::new())
    }
    /// Stops all transmitters. Gives their ids.
    fn stop_all(&self) -> Vec<String> {
        Vec::new()
    }
    /// Gives the transmitter groups of this TAP ("239.69.x.n"). It takes no lock, so any thread can call it.
    fn groups(&self) -> Vec<String> {
        Vec::new()
    }
    /// Applies a body of POST /api/aes67 ({"flow_id", "enabled"} …): another app switches the transmitter of its flow.
    fn control(&self, _body: &Map<String, Value>) -> Result<Value, String> {
        Err("no AES67 transmitters in this TAP".into())
    }
    /// Gives the song that the browser plays (MPRIS (Media Player Remote Interfacing Specification) "Artist - Title", "" when none): the SDP i= of the transmitters,
    /// the ANC metadata.
    fn song(&self) -> String {
        String::new()
    }
}
slot!(Aes67, aes67, provide_aes67, AES67, NoAes67);

/// The hardware outputs (apps/hardware): TAP outputs and hardware inputs to sound card outputs.
/// Why: the patchbay and the headphones must know the links to the sound cards.
pub trait Hardware: Send + Sync {
    /// Links (`on`) or unlinks `source` to the sound card output `sink`.
    fn set(&self, _source: &str, _sink: &str, _on: bool) -> Result<Value, String> {
        Err("no hardware outputs in this build".into())
    }
    /// Tells if a link goes from `source` to a sound card.
    fn has_link_from(&self, _source: &str) -> bool {
        false
    }
    /// Gives each loopback module in the output of `pactl list short modules`: (module id, source, sink, made by the grid).
    /// (A query: the links themselves are registered by the implementation, apps/hardware, with `path::link`.)
    fn loopbacks(&self, _mods: &str) -> Vec<(String, String, String, bool)> {
        Vec::new()
    }
}
slot!(Hardware, hardware, provide_hardware, HARDWARE, NoHardware);

/// The headphones on Cue/HP and the M475A monitor of each hardware output (Monitor.WBSps.ca rust/headphones).
/// Why: the hardware grid must know what a monitor already listens to.
pub trait Headphones: Send + Sync {
    /// Tells if the M475A of an output listens to `bus` (it carries the same audio as a hardware output link from `bus`).
    fn feeds_from(&self, _bus: &str) -> bool {
        false
    }
}
slot!(Headphones, headphones, provide_headphones, HEADPHONES, NoHeadphones);

/// The NMOS / AoIP device discovery (apps/nmos). Why: the pipeline inspector and the diagnostics list the devices.
pub trait Nmos: Send + Sync {
    /// Gives the NMOS nodes found.
    fn nodes(&self) -> Vec<Value> {
        Vec::new()
    }
    /// Gives the AoIP devices, or the result of an inspection.
    fn aoip_or_inspect(&self) -> Value {
        Value::Object(Map::new())
    }
    /// Gives the addresses of the Dante devices found.
    fn dante_addresses(&self) -> Vec<String> {
        Vec::new()
    }
}
slot!(Nmos, nmos, provide_nmos, NMOS, NoNmos);

/// The pipeline inspector (apps/pipeline). Why: the diagnostics and the NMOS app read its report.
pub trait Pipeline: Send + Sync {
    /// Gives the full pipeline report.
    fn inspect_full(&self) -> Value {
        Value::Null
    }
    /// Gives the AoIP part of the report (from the cache if `use_cache`).
    fn inspect_aoip(&self, _use_cache: bool) -> Value {
        Value::Object(Map::new())
    }
}
slot!(Pipeline, pipeline, provide_pipeline, PIPELINE, NoPipeline);

/// The CBC (Canadian Broadcasting Corporation) / Radio-Canada MXL test set (apps/cbc). Why: other apps reach the test set
/// through its HTTP (HyperText Transfer Protocol) client.
pub trait Cbc: Send + Sync {
    /// Gives the state of the test set.
    fn state(&self) -> Value {
        Value::Object(Map::new())
    }
    /// Reads the state of the generator of the test set.
    fn poll_generator(&self) {}
    /// POSTs `body` to `url` and gives the answer.
    fn post_raw(&self, _url: &str, _body: &[u8], _timeout: f64) -> Result<Vec<u8>, String> {
        Err("no CBC test set in this build".into())
    }
    /// GETs `url` with `headers` and gives the answer.
    fn get(&self, _url: &str, _headers: &[(&str, &str)], _timeout: f64) -> Result<Vec<u8>, String> {
        Err("no CBC test set in this build".into())
    }
}
slot!(Cbc, cbc, provide_cbc, CBC, NoCbc);

/// The NTP (Network Time Protocol) client (apps/ntp). Why: the diagnostics show the clock state.
pub trait Ntp: Send + Sync {
    /// Gives the state of the NTP client.
    fn status(&self) -> Value {
        Value::Object(Map::new())
    }
}
slot!(Ntp, ntp, provide_ntp, NTP, NoNtp);

/// One GStreamer pipeline (apps/ipmxl, the ipMXL-67-30-gst streamer): a `gst-launch-1.0` child. A transmitter
/// writes to its `stdin`. A receiver reads its `stdout`. The drop ends the child.
///
/// Why: the transmitters and receivers use GStreamer without a dependency on apps/ipmxl.
pub struct GstreamerPipe {
    pub process_id: u32,
    pub stdin: Option<Box<dyn std::io::Write + Send>>,
    pub stdout: Option<Box<dyn std::io::Read + Send>>,
    /// The last line that GStreamer wrote on stderr ("" while it writes nothing).
    pub stderr_tail: std::sync::Arc<std::sync::Mutex<String>>,
    /// Ends the child at the drop.
    pub guard: Box<dyn Send>,
}

/// The settings of an ipMXL-67-30-gst transmitter. Why: `Ipmxl::transmit` makes the pipeline from them.
#[derive(Clone, Debug)]
pub struct GstreamerTransmitParameters {
    pub label: String,
    pub group: std::net::Ipv4Addr,
    pub port: u16,
    pub ttl: u32,
    /// The interface with this address sends the packets (multicast).
    pub host: std::net::Ipv4Addr,
    pub sample_rate: u32,
    pub channels: usize,
    /// Frames per packet (48 = 1 millisecond at 48 kilohertz, 6 = 125 microseconds).
    pub frames: usize,
    pub payload_type: u8,
    pub ssrc: u32,
    /// The first sequence number and RTP (Real-time Transport Protocol) timestamp (the Tap continues to count them).
    pub sequence: u16,
    pub timestamp: u32,
    /// false: stdin takes L24 (S24BE interleaved, `frames` for each write), and GStreamer makes the RTP.
    /// true: stdin takes finished RTP packets, RFC 4571 framed (2-byte length), and GStreamer only sends them
    /// (BAD / UGLY impairments).
    pub rtp_stream: bool,
}

/// The settings of an ipMXL-67-30-gst receiver. Why: `Ipmxl::receive` makes the pipeline from them.
#[derive(Clone, Debug)]
pub struct GstreamerReceiveParameters {
    pub label: String,
    pub group: std::net::Ipv4Addr,
    pub port: u16,
    pub sample_rate: u32,
    pub channels: usize,
    /// "L24" or "L16".
    pub encoding: String,
    /// None: any (the SDP parser does not keep it).
    pub payload_type: Option<u8>,
    /// The jitter buffer, in milliseconds.
    pub latency_milliseconds: u32,
}

/// The ipMXL-67-30-gst streamer (apps/ipmxl): GStreamer transmit and receive pipelines.
/// Why: GStreamer is optional. Without it, each call gives the cause, and the native engines continue.
pub trait Ipmxl: Send + Sync {
    /// Gives the state of the streamer.
    fn status(&self) -> Value {
        Value::Object(Map::new())
    }
    /// Tells if GStreamer is installed with each element that the streamer needs.
    fn available(&self) -> bool {
        false
    }
    /// Starts a transmitter pipeline. Its stdin takes the audio.
    fn transmit(&self, _parameters: &GstreamerTransmitParameters) -> Result<GstreamerPipe, String> {
        Err("ipMXL-67-30-gst is not in this build".into())
    }
    /// Starts a receiver pipeline. Its stdout gives F32LE interleaved frames.
    fn receive(&self, _parameters: &GstreamerReceiveParameters) -> Result<GstreamerPipe, String> {
        Err("ipMXL-67-30-gst is not in this build".into())
    }
}
slot!(Ipmxl, ipmxl, provide_ipmxl, IPMXL, NoIpmxl);

/// Discovery (apps/discovery): the flow discovery engine and its wrapped pseudo devices.
/// Why: the DISTRIBUTION rack announces its outputs through it.
pub trait Discovery: Send + Sync {
    /// Gives the state of the discovery engine.
    fn status(&self) -> Value {
        Value::Object(Map::new())
    }
    /// Withdraws each wrapped announcement (SAP deletion, Bonjour goodbye).
    fn stop_all(&self) -> Vec<String> {
        Vec::new()
    }
    /// Gives the streams on the network that have an SDP, by name: `[{key, name, protocol, sdp}]` (the inputs of a DA).
    fn sources(&self) -> Vec<Value> {
        Vec::new()
    }
    /// Announces only these wrapped streams for `owner` (DISTRIBUTION: "dist"), and withdraws its other streams:
    /// `[{id, name, from, src, sdp, sap, ravenna, nmos}]`. The `sdp` already has the name `name` (a name that is in
    /// use becomes unique).
    fn put_owned(&self, _owner: &str, _outputs: Vec<Value>) {}
    /// Gives the state of the wrapped streams of `owner`: `{id: {name, on_sap, on_ravenna, on_nmos, double, error, sdp}}`.
    fn owned(&self, _owner: &str) -> Value {
        Value::Object(Map::new())
    }
}
slot!(Discovery, discovery, provide_discovery, DISCOVERY, NoDiscovery);

/// The router (apps/router): its destinations and the inputs of each. Why: other racks show the routing.
pub trait Router: Send + Sync {
    /// Gives GET /api/router: `{outputs: [{out, flow, label, kind, n, inputs: [flow], channels, …}]}` (Null: no router).
    fn status(&self) -> Value {
        Value::Null
    }
}
slot!(Router, router, provide_router, ROUTER, NoRouter);
