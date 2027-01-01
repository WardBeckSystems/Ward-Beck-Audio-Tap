// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The AES67 transmitters of the Tap. Each transmitter reads one MXL (Media eXchange Layer) flow (or one receiver fold-down) and sends it as
//! an AES67 stream.
//!
//! Why: AES67, RAVENNA (RAVENNA audio-over-IP technology) and Dante (AES67 mode) devices on the network must receive the
//! Tap's audio. The XTM (Ward-Beck XTM console) switches each transmitter on POST /api/aes67.
//!
//! The transmitters:
//! - One for each engine MXL flow: the router's X67-1 … 4 (Repeater, POD-33 1 kilohertz, POD-33 400 / 100 hertz, Bit
//!   Spitter).
//! - The Bit Spitter's own set: its 1, 2, 4, 8 and 16-channel flows, groups .11 … .15.
//! - The loop outputs X67-5 / 6. They send again the AMS-81 stereo fold-downs of the network and MoIP receivers (read
//!   through the receivers service).
//! - The stereo fold-downs (L / R) of the receivers: .23 … .30 (rx1 … rx8) and .45 … .52 (rx9 … rx16).
//!
//! A loop out whose receiver takes one of this Tap's own groups stays silent ("loop: receiving its own stream").
//! Each transmitter reads its flow's ring behind the write head. It sends RTP (Real-time Transport Protocol) L24 / 48 kilohertz /
//! 1 millisecond packets to its own multicast group. SAP/SDP (RFC 2974 / RFC 4566) announce it, as AES67, RAVENNA and Dante (AES67 mode) expect.
//!
//! | Item | Value |
//! |---|---|
//! | group | 239.69.<host octet 4>.<flow index + 1>. WBS_AES67_NET=239.69.10 changes the base. The third block of on-demand transmitters (by-id 301 … 554, used when .61 … .100 and .203 … .250 are full) is in 239.70.<host octet 4>.1 … .254: the second octet of the base plus one. |
//! | port | 5004 (WBS_AES67_PORT). TTL (Time To Live) 16 (WBS_AES67_TTL). |
//! | format | L24 big-endian, payload type 96, ptime 1 millisecond (48 frames). The channels are the flow's channels. |
//! | clock | The RTP timestamp starts on the TAI (International Atomic Time) media clock (mediaclk:direct=0, ts-refclk traceable). Then the send rate follows the writer of the flow (rate servo). |
//! | SAP (Session Announcement Protocol) | 239.255.255.255:9875 each 30 seconds while the transmitter runs. A deletion at the stop. |
//! | Bonjour | RAVENNA style: _rtsp._tcp.local. with the subtype _ravenna_session. One record for each running transmitter. It points to a small RTSP (Real Time Streaming Protocol) responder (OPTIONS and DESCRIBE of rtsp://host:port/by-name/<name> or /by-id/<1-6>) on TCP (Transmission Control Protocol) WBS_AES67_RTSP_PORT (9010). Without a port there is no Bonjour, and SAP continues alone. |
//! | name | Each transmitter has a name (default: the flow's short label), the s= of the SDP (Session Description Protocol). A rename increases the SDP version (o=), withdraws the old SAP announcement, announces the new one at once and registers the Bonjour record again. |
//! | quality | Each transmitter sends GOOD (as is), BAD or UGLY (lost, late, re-ordered and doubled packets; UGLY adds loss bursts, wrong timestamps and damaged payloads). Its status counts them ("impairments"). Set it with POST {"flow_id", "quality": "good" \| "bad" \| "ugly"}. |
//! | wide | The Bit Spitter's 16 channels also go out as 125 µs packets (ST 2110-30 level C, .16) and as two 8-channel halves at 1 millisecond (.17 channels 1-8, .18 channels 9-16). A 16-channel 1 millisecond packet (2,316 bytes) is IP-fragmented, and Dante drops it. |
//! | rates | The Bit Spitter's odd rates: 8 channels at 44.1 kilohertz (.19), 4 channels at 88.2 kilohertz (.20) and 4 channels at 96 kilohertz (.21). 48 or 96 frames a packet (ptime 1.088 / 1 millisecond). |
//! | arpeggio | The Bit Spitter's 8-channel song (mxl arpeggio, /api/arpeggio) on .22. |
//! | batch | The Bit Spitter batch (wbs_plugin::batch, /api/batch): 14 odd flows over the multicast blocks (239.255 / .254 / .253 local, 239.192 / .193 / .195 org, 239.1 / 239.100, 232 SSM (Source-Specific Multicast), 233.252 and 224.3 ad hoc, 234 unicast-prefix, 228 / 230 reserved). 1 … 16 channels, 44.1 … 96 kilohertz, 125 µs … 4 milliseconds; by-id 31 … 44. Their groups are their own (not 239.69), and they have no GStreamer twins. |
//! | mirrors | Each native transmitter (not the batch) has an ipMXL-67-30-gst twin (apps/ipmxl): GStreamer sends the same flow on group .index+101 (.101 … .122). Its flow id ends in ".gst", its name is "<label> (gst)", and SAP and RAVENNA announce it in the same way. Without GStreamer, a twin tells why, and the native transmitter continues. |
//!
//! The transmitters are off until a request starts them (POST /api/aes67, or WBS_AES67=all at the start). What a
//! request started is on again after a restart, where the install profile and TEST MODE allow (remembered.rs).
//! WBS_DRY_RUN=1 makes the packets but opens no socket (except with WBS_AES67_TTL=0: host only). It also runs no
//! mDNS and no RTSP, host only too (Bonjour goes to the LAN (Local Area Network)). WBS_AES67_SAP=0 sends no SAP (a host-only test Tap
//! beside a live Tap stays out of its discovery).
//!
//! This file holds the constants, the group plan, the environment and the start. Other files:
//! - transmitters.rs: the table of the transmitters (`Spec`, `Tx`, `State`) and the adoption of on-demand flows.
//! - control.rs: the API (Application Programming Interface): status, devices, start / stop / rename, the batch, the profile changes.
//! - sender.rs: the sender thread of one transmitter (queue, pacing, frame slip, native socket or GStreamer).
//! - quality.rs: the GOOD / BAD / UGLY network impairments.
//! - sdp.rs: the SDP text of a transmitter.
//! - information.rs: the signal information in the SDP (source, song, line fault, path) and its watcher.
//! - wire.rs: the SAP and RTP packets and the multicast socket.
//! - sap.rs: the SAP announcer.
//! - ravenna.rs: Bonjour (RAVENNA) and the RTSP responder.
//! - remembered.rs: what was on, kept beside tap.json, and its restore.
//! - plugin.rs: the plugin that connects the crate to the Tap host.

mod control;
mod information;
pub mod plugin;
mod quality;
mod ravenna;
mod remembered;
mod sap;
mod sdp;
mod sender;
mod transmitters;
mod wire;
pub use control::{
    any_running, batch_control, batch_status, batch_would_start, control, control_pick, devices, holds_awake, profile_changed,
    refuse_start, status, status_pick, stop_all, would_start, Pick,
};
pub use information::{current_song, flow_path};
pub use plugin::plug;
pub use quality::{ImpairmentCounts, Impairment, Quality};
pub use ravenna::{parse_rtsp_request, rtsp_reply, rtsp_response, rtsp_target, RtspRequest, RtspTarget};
pub use sdp::{channel_lines, path_lines, reference_clock, SdpInformation, SessionDescription};
pub use sender::pick_frames;
pub use transmitters::on_demand_label;
pub use wire::{linear_24_payload, rtp_packet, sap_packet};

use control::start_transmitter;
use std::net::Ipv4Addr;
use std::time::Duration;
use transmitters::state;

/// The RTP payload type of each transmitter. Why: the SDP and the RTP header must give the same dynamic type.
pub const PAYLOAD_TYPE: u8 = 96;
/// The frames in one packet at 48 kilohertz (1 millisecond). Why: the AES67 default packet time.
pub const PTIME_FRAMES: usize = 48;
/// The SAP multicast group. Why: AES67, RAVENNA and Dante listen for SAP here.
const SAP_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 255);
/// The SAP port. Why: RFC 2974.
const SAP_PORT: u16 = 9875;
/// The interval between two SAP announcements. Why: RFC 2974 gives an interval; this crate uses 30 seconds.
const SAP_INTERVAL: Duration = Duration::from_secs(30);
/// The frames in the queue before the first packet (40 milliseconds at 48 kilohertz).
///
/// Why: the ring writers give their audio in bursts (parec on the sound card clock, the generator threads in
/// 256-frame quanta). The pre-roll absorbs the bursts.
const PREROLL_FRAMES: usize = 1920;
/// The maximum queue (200 milliseconds at 48 kilohertz). A longer queue goes back to the pre-roll.
///
/// Why: when the source clock is fast, the queue must not grow without limit.
const MAXIMUM_QUEUE_FRAMES: usize = 9600;
/// The engine flows that transmit, in the order of the router (X67-1 … 4 = groups .1 … .4).
///
/// Why: these are the router's outputs. Other flows (the 8-channel Bit Spitter, the multichannel test flows) do
/// not transmit.
pub const ENGINE_FLOWS: [&str; 4] =
    ["wbs-flow-master-stereo", "wbs-flow-ref-tone", "wbs-flow-ref-tone-low", "wbs-flow-bit-spitter"];
/// The Bit Spitter's own transmitters: its 1, 2, 4, 8 and 16-channel flows (mxl spitters), groups .11 … .15
/// (by-id 11 … 15).
///
/// Why: the user tests receivers with streams of each width.
pub const SPITTER_FLOWS: [(usize, &str); 5] = [
    (1, "wbs-flow-bit-spitter-1"),
    (2, "wbs-flow-bit-spitter-2"),
    (4, "wbs-flow-bit-spitter-4"),
    (8, "wbs-flow-bit-spitter-8"),
    (16, "wbs-flow-bit-spitter-16"),
];
/// The group index of the first Bit Spitter transmitter (.11). Why: the group plan.
pub const SPITTER_INDEX: usize = 10;
/// The loop outputs, X67-5 / 6 (groups .5 / .6): the AMS-81 outputs of the network and MoIP receivers, 48 kilohertz 5.1.
///
/// Why: the network can receive again what the receivers fold down.
pub const LOOP_OUTPUTS: [(&str, &str); 2] = [("wbs-network-ams81", "Network loop out"), ("wbs-moip-ams81", "MoIP loop out")];
/// The group index of the first stereo transmitter of the RX-8 receivers (rx1, .23).
///
/// Why: the user asked for them (user, 2026-12-06: "when a receiver has a fold down I would like a stereo transmitter created
/// of its mix"; 2026-12-08: "16... so 8 and 8"). Each sends the AMS-81 fold-down of receiver rx1 … rx16, L / R only.
/// rx1 … rx8 are on groups .23 … .30, rx9 … rx16 on .45 … .52 (the first free eight after the batch's by-ids
/// 31 … 44). They have no GStreamer twins. They are always in the table, and send when switched on
/// (POST /api/aes67 {flow_id: "wbs-rxN-ams81", enabled}).
pub const RECEIVER_FOLD_INDEX: usize = 22;
/// The group index of the transmitter of rx9 (.45). Why: the second rack of receivers.
pub const RECEIVER_FOLD_INDEX_2: usize = 44;
/// The number of RX-8 stereo transmitters. Why: one for each receiver line.
pub const RECEIVER_FOLD_OUTPUTS: usize = 16;
/// Gives the group index of the fold-down of receiver line `line` (0-15). Why: the two blocks are not contiguous.
pub fn receiver_fold_index(line: usize) -> usize {
    if line < 8 { RECEIVER_FOLD_INDEX + line } else { RECEIVER_FOLD_INDEX_2 + line - 8 }
}
/// Gives the flow id of the fold-down of receiver line `line` (0-15): "wbs-rx<line+1>-ams81". Why: the table and the information.
pub fn receiver_fold_flow(line: usize) -> String {
    format!("wbs-rx{}-ams81", line + 1)
}
/// One wide or odd-rate transmitter of the Bit Spitter (groups .16 … .22, by-id 16 … 22).
///
/// Why: a receiver must be tested with 125 µs packets, split channels and odd rates.
pub struct Extra {
    pub id: &'static str,
    pub flow: &'static str,
    /// The first channel of the flow that the transmitter sends (0-based). `channels` gives how many.
    pub channel_first: usize,
    pub channels: usize,
    pub rate: u32,
    /// The frames in each packet.
    pub frames: usize,
    pub label: &'static str,
}
/// The wide and odd-rate transmitters of the Bit Spitter. Why: see `Extra`.
pub const SPITTER_EXTRA: [Extra; 7] = [
    Extra { id: "wbs-flow-bit-spitter-16@125us", flow: "wbs-flow-bit-spitter-16", channel_first: 0, channels: 16, rate: 48000, frames: 6, label: "Bit Spitter 16 ch 125 µs" },
    Extra { id: "wbs-flow-bit-spitter-16:1-8", flow: "wbs-flow-bit-spitter-16", channel_first: 0, channels: 8, rate: 48000, frames: 48, label: "Bit Spitter 16 ch 1-8" },
    Extra { id: "wbs-flow-bit-spitter-16:9-16", flow: "wbs-flow-bit-spitter-16", channel_first: 8, channels: 8, rate: 48000, frames: 48, label: "Bit Spitter 16 ch 9-16" },
    Extra { id: "wbs-flow-bit-spitter-8-44k1", flow: "wbs-flow-bit-spitter-8-44k1", channel_first: 0, channels: 8, rate: 44100, frames: 48, label: "Bit Spitter 8 ch 44.1 kHz" },
    Extra { id: "wbs-flow-bit-spitter-4-88k2", flow: "wbs-flow-bit-spitter-4-88k2", channel_first: 0, channels: 4, rate: 88200, frames: 96, label: "Bit Spitter 4 ch 88.2 kHz" },
    Extra { id: "wbs-flow-bit-spitter-4-96k", flow: "wbs-flow-bit-spitter-4-96k", channel_first: 0, channels: 4, rate: 96000, frames: 96, label: "Bit Spitter 4 ch 96 kHz" },
    Extra { id: "wbs-flow-bit-spitter-arp", flow: "wbs-flow-bit-spitter-arp", channel_first: 0, channels: 8, rate: 48000, frames: 48, label: "Bit Spitter Arpeggio 8 ch" },
];
/// The group index of the first wide or odd-rate transmitter (.16). Why: the group plan.
pub const EXTRA_INDEX: usize = SPITTER_INDEX + SPITTER_FLOWS.len();
/// The group index (by-id - 1) of the first batch transmitter (by-id 31). Why: the RTSP by-id of the batch.
pub const BATCH_INDEX: usize = 30;
pub use wbs_plugin::batch::FLOWS as BATCH;
/// The group index of the first transmitter made on demand (.61).
///
/// Why: the user asked for more transmitters (user, 2026-12-03: "a bunch more transmitters … the filters and the
/// compressors"): the 8-channel test flows (wbs-flow-8ch-*, wbs-flow-shepard-*), the output of each rack module
/// (wbs-rack-*), of each
/// POD16 (wbs-pod-*), and the buses of the PRE-MIXERS and FADERS (wbs-premix-*, wbs-faders-*), groups .61 … .100.
/// A flow keeps its group (a hash of its id; the next free group on a clash). They have no GStreamer twins.
pub const ON_DEMAND_INDEX: usize = 60;
/// The number of groups for the transmitters made on demand. Why: the block .61 … .100.
pub const ON_DEMAND_GROUPS: usize = 40;
/// The group index of the second block of transmitters made on demand (.203).
///
/// Why: 40 were not enough (2026-12-16): with the places and the FADERS on, the first block was full, and each later
/// flow (the Shepard tones, the racks, the POD16s) had no transmitter. A flow takes the second block only when the
/// first is full.
pub const ON_DEMAND_INDEX_2: usize = 202;
/// The number of groups in the second block. Why: the block .203 … .250.
pub const ON_DEMAND_GROUPS_2: usize = 48;
/// The group index of the third block of transmitters made on demand (by-id 301 …).
///
/// Why: 88 were not enough (2026-12-31, XTM (Ward-Beck XTM console) issue 260): a Tap with every rack has more than
/// 88 on-demand flows, and each flow that came after the two blocks were full had no transmitter at all. Which flows
/// those were depended on the order in which the flows came, so a Tap split in processes and a Tap in one process
/// listed other transmitters, and every control protocol served another tree. The last octet has no place left
/// (.251 … .254), so the third block is a network of its own: the second octet one higher, the last octet 1 … 254
/// (`group_for`). A flow takes the third block only when the first two are full.
pub const ON_DEMAND_INDEX_3: usize = 300;
/// The number of groups in the third block. Why: the last octets 1 … 254 of its network.
pub const ON_DEMAND_GROUPS_3: usize = 254;
/// Gives the group indexes that a flow tries, in their order: the first block from the hash of its id, then the
/// second, then the third.
/// Why: a flow gets the same group at each start while no other flow has it.
pub(crate) fn on_demand_indexes(flow_id: &str) -> impl Iterator<Item = usize> {
    let hash = fnv(flow_id) as usize;
    (0..ON_DEMAND_GROUPS)
        .map(move |step| ON_DEMAND_INDEX + (hash % ON_DEMAND_GROUPS + step) % ON_DEMAND_GROUPS)
        .chain((0..ON_DEMAND_GROUPS_2).map(move |step| ON_DEMAND_INDEX_2 + (hash % ON_DEMAND_GROUPS_2 + step) % ON_DEMAND_GROUPS_2))
        .chain((0..ON_DEMAND_GROUPS_3).map(move |step| ON_DEMAND_INDEX_3 + (hash % ON_DEMAND_GROUPS_3 + step) % ON_DEMAND_GROUPS_3))
}
/// The group index of the first LTC (Linear Timecode) transmitter (.161).
///
/// Why: the LTC generators have mono transmitters (SUB MODULE - LTC.WBSps.ca/rust: 7 rates × UTC (Coordinated Universal Time) / COMPUTER / OFFSET, then
/// TC100 TAI), groups .161 … .182. Each has its own fixed group (by-id 161 …).
pub const LTC_INDEX: usize = 160;
/// The number of LTC transmitters. Why: the block .161 … .182.
pub const LTC_COUNT: usize = 22;
/// The group index of the first router output (.191).
///
/// Why: the twelve outputs of the router (apps/router, wbs-router-out-1 … -12) have the groups .191 … .202. Each has
/// its own fixed group.
pub const ROUTER_INDEX: usize = 190;
/// The number of router outputs. Why: the block .191 … .202.
pub const ROUTER_COUNT: usize = 12;
/// Gives the place of a router output in its block: "wbs-router-out-3" → 2. Why: `adopt` gives it a fixed group.
pub fn router_slot(flow_id: &str) -> Option<usize> {
    flow_id.strip_prefix("wbs-router-out-")?.parse::<usize>().ok()?.checked_sub(1)
}
/// Gives the place of an LTC flow in the LTC block: "wbs-ltc-29df-utc" → its place (rate by rate, UTC / COMPUTER /
/// OFFSET). Why: `adopt` gives each LTC flow a fixed group.
pub fn ltc_slot(flow_id: &str) -> Option<usize> {
    const RATES: [&str; 7] = ["24", "25", "29df", "30", "59df", "60", "100"];
    const REFERENCES: [&str; 3] = ["utc", "computer", "offset"];
    if flow_id == "wbs-ltc-100-tai" {
        return Some(RATES.len() * REFERENCES.len()); // TC100 TAI, after the 21 (.182).
    }
    let rest = flow_id.strip_prefix("wbs-ltc-")?;
    let (rate, reference) = rest.split_once('-')?;
    Some(RATES.iter().position(|candidate| *candidate == rate)? * REFERENCES.len() + REFERENCES.iter().position(|candidate| *candidate == reference)?)
}
/// Gives true when the flow gets a transmitter on demand.
///
/// Why: `adopt` makes the transmitters of these flows. They include the six buses of the PRE-MIXERS and the three of
/// the FADERS (2026-12-06), the four PL400s of the CARTS rack (wbs-carts-pl400-*), and the mixes of the ARENA,
/// STADIUM and STUDIO (wbs-<place>-mix). And the M419 Cinema Processor's 7.2.4 (wbs-cinema-out, 13 channels at 125 µs):
/// it goes around the receiver lines (XTM.WBSps.ca#148, 2026-12-14), so it leaves whole on its own transmitter.
/// And the sweep of ROOM RESPONSE (wbs-room-sweep, XTM.WBSps.ca#346): a loudspeaker on the network finds it by its SDP. Its
/// transmitter is off until the operator switches it on, as each of these.
pub fn on_demand(flow_id: &str) -> bool {
    ["wbs-cinema-", "wbs-rack-", "wbs-pod-", "wbs-flow-8ch-", "wbs-flow-shepard-", "wbs-ltc-", "wbs-premix-", "wbs-faders-", "wbs-carts-", "wbs-crowd-", "wbs-laff", "wbs-arena-", "wbs-stadium-", "wbs-studio-", "wbs-gathering-", "wbs-audience-", "wbs-router-", "wbs-room-sweep"].iter().any(|prefix| flow_id.starts_with(prefix))
}
/// Gives the frames in each packet for `channels`: 1 millisecond up to 8 channels, else 125 µs.
///
/// Why: the AES67 packet times. At 125 µs, 64 channels × 6 frames × 3 bytes fit in one packet.
pub fn frames_for(channels: usize, rate: u32) -> usize {
    let frames_per_millisecond = rate as usize / 1000;
    if channels <= 8 { frames_per_millisecond } else { (frames_per_millisecond / 8).max(1) }
}
/// The group index of a twin is the index of its native transmitter + 100 (.101 …). Why: the group plan.
pub const TWIN_OFFSET: usize = 100;
/// The end of the id of a twin. Why: the API and the SDP tell a twin from its native transmitter.
pub const TWIN_SUFFIX: &str = ".gst";
/// The error of a loop out that would send its own stream back. Why: the face shows why it is silent.
const LOOP_ERROR: &str = "loop: receiving its own stream";

/// What puts the packets of a transmitter on the wire. Why: each native transmitter has a GStreamer twin.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Engine {
    /// The sockets of this process.
    Native,
    /// The ipMXL-67-30-gst streamer (GStreamer, apps/ipmxl).
    Gst,
}

impl Engine {
    /// Gives "native" or "gst". Why: the API, the devices and the Bonjour record show it.
    pub fn name(self) -> &'static str {
        match self {
            Engine::Native => "native",
            Engine::Gst => "gst",
        }
    }
}

/// Gives the ptime of the SDP (milliseconds) for `frames` at `rate`: "1", "0.125", "1.08844".
///
/// Why: the SDP and the API show the packet time without trailing zeros.
pub fn ptime_text(frames: usize, rate: u32) -> String {
    let milliseconds = frames as f64 * 1000.0 / rate.max(1) as f64;
    let text = format!("{milliseconds:.5}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}
/// The Bonjour type of RAVENNA: _rtsp._tcp with the _ravenna_session subtype. Why: RAVENNA devices browse it.
const MDNS_TYPE: &str = "_ravenna_session._sub._rtsp._tcp.local.";
/// The maximum length of a transmitter name, in characters. Why: the SDP s= and the Bonjour instance name.
const MAXIMUM_NAME_CHARACTERS: usize = 64;

/// Reads an unsigned number from the environment, or gives `default`. Why: the port, RTSP port and TTL settings.
fn environment_unsigned(key: &str, default: u64) -> u64 {
    std::env::var(key).ok().and_then(|value| value.trim().parse().ok()).unwrap_or(default)
}

/// Gives the RTP port (WBS_AES67_PORT, default 5004). Why: each transmitter sends to this port.
pub fn port() -> u16 {
    environment_unsigned("WBS_AES67_PORT", 5004) as u16
}

/// Gives the RTSP port (WBS_AES67_RTSP_PORT, default 9010). Why: the Bonjour records point to it.
pub fn rtsp_port() -> u16 {
    environment_unsigned("WBS_AES67_RTSP_PORT", 9010) as u16
}

/// Gives the multicast TTL (WBS_AES67_TTL, default 16). 0 keeps the packets on the host. Why: the socket and the SDP.
pub fn ttl() -> u32 {
    environment_unsigned("WBS_AES67_TTL", 16) as u32
}

/// Gives true when the transmitters open no socket: WBS_DRY_RUN=1, except with WBS_AES67_TTL=0.
///
/// Why: with TTL 0 the packets do not leave the host (loopback only). Thus a dry-run test daemon can still be heard.
fn dry_run() -> bool {
    wbs_common::dry_run() && ttl() != 0
}

/// Gives true when there is no Bonjour and no RTSP: the install profile announces nothing (listen, local), or
/// WBS_DRY_RUN=1 with any TTL.
///
/// Why: mDNS packets leave the host, whatever the media TTL.
fn no_bonjour() -> bool {
    !wbs_common::profile::announce()
}

/// Gives true when SAP announces. WBS_AES67_SAP=0 is final (off). Else the announce gate of the install profile
/// decides.
///
/// Why: a test Tap must stay out of the discovery of a live Tap. The host-only transmitters of a dry run
/// (WBS_AES67_TTL=0) still announce on the host, because their SAP does not leave the host either.
fn sap_on() -> bool {
    match std::env::var("WBS_AES67_SAP") {
        Ok(value) if value.trim() == "0" => false,
        _ => wbs_common::profile::gates().announce,
    }
}

pub use wbs_net::host_ip_version_4;

/// Gives the multicast group of the transmitter at `index`: 239.69.<host octet 4>.<index + 1>, or the base of
/// WBS_AES67_NET. An index of the third on-demand block has the network with the second octet one higher (239.70.…,
/// or one lower when the base has 255 there) and the last octet <index - 299>.
///
/// Why: two Taps on one network must not use the same groups. The last octet of the host address keeps them apart.
pub fn group_for(index: usize) -> Ipv4Addr {
    let third_block = index >= ON_DEMAND_INDEX_3;
    let last_octet = (if third_block { index - ON_DEMAND_INDEX_3 + 1 } else { index + 1 }).min(254) as u8;
    let network = |first: u8, second: u8, third: u8| {
        let second = if !third_block { second } else if second == u8::MAX { second - 1 } else { second + 1 };
        Ipv4Addr::new(first, second, third, last_octet)
    };
    if let Ok(net) = std::env::var("WBS_AES67_NET") {
        let octets: Vec<u8> = net.trim().split('.').filter_map(|part| part.parse().ok()).collect();
        if octets.len() == 3 {
            return network(octets[0], octets[1], octets[2]);
        }
    }
    let host = host_ip_version_4().octets();
    network(239, 69, host[3])
}

/// Gives each native group index: .1 … .6, .11 … .22. Why: `groups` adds their twins.
fn native_indexes() -> impl Iterator<Item = usize> + Clone {
    (0..ENGINE_FLOWS.len() + LOOP_OUTPUTS.len()).chain(SPITTER_INDEX..EXTRA_INDEX + SPITTER_EXTRA.len())
}

/// Gives each group that this Tap can transmit on, running or not: the natives and their twins, the batch, the
/// RX-8, the on-demand, LTC and router blocks.
///
/// Why: a loop out must not send a stream that its receiver takes from one of these groups. The receivers and the
/// AoIP snapshot mark the own sessions with it.
pub fn groups() -> Vec<Ipv4Addr> {
    let host = host_ip_version_4();
    native_indexes()
        .chain(native_indexes().map(|index| index + TWIN_OFFSET))
        .map(group_for)
        .chain(BATCH.iter().map(|batch_flow| batch_flow.group(host)))
        .chain((0..RECEIVER_FOLD_OUTPUTS).map(receiver_fold_index).map(group_for))
        .chain((ON_DEMAND_INDEX..ON_DEMAND_INDEX + ON_DEMAND_GROUPS).map(group_for))
        .chain((LTC_INDEX..LTC_INDEX + LTC_COUNT).map(group_for))
        .chain((ROUTER_INDEX..ROUTER_INDEX + ROUTER_COUNT).map(group_for))
        .chain((ON_DEMAND_INDEX_2..ON_DEMAND_INDEX_2 + ON_DEMAND_GROUPS_2).map(group_for))
        .chain((ON_DEMAND_INDEX_3..ON_DEMAND_INDEX_3 + ON_DEMAND_GROUPS_3).map(group_for))
        .collect()
}

/// Gives true when a receiver that takes `source` gives one of our own groups back into a loop out.
///
/// Why: a loop out of its own stream makes a feedback loop. The sender then stays silent.
pub fn is_loop(source: Option<&str>, ours: &[Ipv4Addr]) -> bool {
    source.and_then(|text| text.trim().parse::<Ipv4Addr>().ok()).is_some_and(|group| ours.contains(&group))
}

/// Gives the 32-bit FNV-1a of the flow id.
///
/// Why: the SSRC (Synchronisation Source identifier), the SAP message id hash and the SDP session id must stay the same across restarts.
fn fnv(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5u32, |hash, byte| (hash ^ byte as u32).wrapping_mul(0x0100_0193))
}

/// Cleans a transmitter name from a request: trimmed, no control characters, at most 64 characters. None (empty)
/// means the default name.
///
/// Why: the name goes into the SDP s= and the Bonjour record. A control character breaks the SDP.
pub fn sanitize_name(raw: &str) -> Option<String> {
    let clean: String = raw.chars().filter(|character| !character.is_control()).collect();
    let name: String = clean.trim().chars().take(MAXIMUM_NAME_CHARACTERS).collect();
    let name = name.trim_end().to_string();
    (!name.is_empty()).then_some(name)
}

/// The flows that transmit from the start when WBS_AES67 is not set: the meter output, the reference tone and the
/// clock (LTC, Linear Timecode).
///
/// Why: each machine on the network is always seen (user, 2026-12-23: "meters and tone always there").
pub const ALWAYS_ON: [&str; 3] = ["wbs-flow-master-stereo", "wbs-flow-ref-tone", "wbs-ltc-100-utc"];

/// The number of seconds that `autostart` waits for a flow that another plugin makes later.
const FLOW_WAIT_SECONDS: u64 = 60;

/// Starts the transmitters at the start: ALWAYS_ON, or what WBS_AES67 asks for: "all" (or "1"), a comma list of flow
/// ids, or "0" (none).
///
/// Why: the transmitters can run from the start, before any request. "all" does not start the batch:
/// /api/batch switches the batch on, with its synths.
pub fn autostart() {
    let wanted = std::env::var("WBS_AES67").unwrap_or_else(|_| ALWAYS_ON.join(","));
    let wanted = wanted.trim().to_string();
    if wanted.is_empty() || wanted == "0" {
        return;
    }
    let mut missing: Vec<String> = if wanted == "all" || wanted == "1" { Vec::new() } else { wanted.split(',').map(|item| item.trim().to_string()).collect() };
    start_listed(&wanted, &mut missing);
    if missing.is_empty() {
        return;
    }
    // the clock's flow is made by the LTC plugin, which can start after this one
    wbs_common::spawn_named("aes67-autostart", move || {
        for _ in 0..FLOW_WAIT_SECONDS {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let wanted = missing.join(",");
            start_listed(&wanted, &mut missing);
            if missing.is_empty() {
                return;
            }
        }
    });
}

/// Starts each transmitter that `wanted` names and takes it out of `missing`.
fn start_listed(wanted: &str, missing: &mut Vec<String>) {
    let mut table = state().lock().unwrap();
    crate::transmitters::adopt(&mut table);
    for index in 0..table.transmitters.len() {
        let id = table.transmitters[index].id().to_string();
        let batch = table.transmitters[index].specification.group.is_some();
        if (!batch && (wanted == "all" || wanted == "1")) || wanted.split(',').any(|item| item.trim() == id) {
            start_transmitter(&mut table, index);
            missing.retain(|item| *item != id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::wanted_on;
    use crate::transmitters::{short_label, specifications, Specification, Transmitter};
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn rtp_header_and_linear_24_bit_payload() {
        let packet = rtp_packet(0x1234, 0xdeadbeef, 0x01020304, &[1.0, -1.0, 0.0, 0.5]);
        assert_eq!(&packet[..12], &[0x80, 96, 0x12, 0x34, 0xde, 0xad, 0xbe, 0xef, 1, 2, 3, 4]);
        assert_eq!(&packet[12..18], &[0x7f, 0xff, 0xff, 0x80, 0x00, 0x01]);
        assert_eq!(&packet[18..21], &[0, 0, 0]);
        assert_eq!(&packet[21..24], &[0x40, 0x00, 0x00]);
        assert_eq!(packet.len(), 12 + 2 * 2 * 3);
    }

    #[test]
    fn sap_header() {
        let packet = sap_packet("f", 0, "v=0\r\n", false);
        assert_eq!(packet[0], 0x20);
        assert_eq!(packet[1], 0);
        assert!(packet.windows(16).any(|window| window == b"application/sdp\0"));
        assert_eq!(sap_packet("f", 0, "", true)[0], 0x24);
        // Read it back with the SAP / SDP reader of the shell library (wbs_sdp), never with another application.
        let (_, _, delete, text) = wbs_sdp::parse_sap(&sap_packet("f", 0, &SessionDescription::new("f", "f", Ipv4Addr::new(239, 69, 1, 1)).name("Master").text(), false)).unwrap();
        assert!(!delete);
        let facts = wbs_sdp::facts(&text);
        assert_eq!(facts.group.as_deref(), Some("239.69.1.1"));
        assert_eq!(facts.port, Some(5004));
    }

    #[test]
    fn labels() {
        assert_eq!(short_label("Ward-Beck Master Bus (Float32 Stereo)"), "Master Bus");
    }

    #[test]
    fn sdp_name_and_version() {
        let text = SessionDescription::new("wbs-flow-ref-tone", "wbs-flow-ref-tone", Ipv4Addr::new(239, 69, 1, 2)).name("Studio A Tone").version(3).text();
        let line = |prefix: &str| text.lines().find(|candidate| candidate.starts_with(prefix)).unwrap().to_string();
        assert_eq!(line("s="), "s=Studio A Tone");
        assert_eq!(line("i="), "i=Ward-Beck AES67");
        assert!(text.contains("m=audio 5004 RTP/AVP 96\r\ni=MXL flow wbs-flow-ref-tone → Ward-Beck AES67\r\n"), "{text}");
        let origin = line("o=");
        let origin: Vec<&str> = origin.split(' ').collect();
        assert_eq!(origin[1], fnv("wbs-flow-ref-tone").to_string());
        assert_eq!(origin[2], "3");
        assert!(text.contains("a=rtpmap:96 L24/48000/2\r\n"));
        assert!(text.contains("a=ptime:1\r\na=maxptime:1\r\n"));
    }

    #[test]
    fn wide_odd_rate_and_twin_sdps() {
        let text = SessionDescription::new("wbs-flow-bit-spitter-16@125us.gst", "wbs-flow-bit-spitter-16", Ipv4Addr::new(239, 69, 1, 116)).engine(Engine::Gst).name("BS").audio_format(16, 48000, 6).text();
        assert!(text.contains("i=Ward-Beck ipMXL-67-30-gst\r\n"), "{text}");
        assert!(text.contains("i=MXL flow wbs-flow-bit-spitter-16 → Ward-Beck ipMXL-67-30-gst\r\n"), "{text}");
        assert!(text.contains("a=rtpmap:96 L24/48000/16\r\na=ptime:0.125\r\na=maxptime:0.125\r\n"), "{text}");
        assert_eq!(ptime_text(48, 44100), "1.08844");
        assert_eq!(ptime_text(96, 88200), "1.08844");
        assert_eq!(ptime_text(96, 96000), "1");
    }

    #[test]
    fn every_packet_fits_the_maximum_transmission_unit() {
        // AES67 / ST 2110-30: no IP (Internet Protocol) fragments. 1500 - 20 IP - 8 UDP (User Datagram Protocol) = 1472 for RTP.
        for extra in SPITTER_EXTRA.iter() {
            assert!(12 + extra.frames * extra.channels * 3 <= 1472, "{}", extra.id);
        }
        for (channel_count, _) in SPITTER_FLOWS.iter().filter(|flow| flow.0 <= 8) {
            assert!(12 + PTIME_FRAMES * channel_count * 3 <= 1472);
        }
    }

    #[test]
    fn channels_picked_from_planar() {
        // 3 channels by 2 frames, planar: channel 0 = [1, 2], channel 1 = [3, 4], channel 2 = [5, 6].
        let planar: Vec<u8> = [1f32, 2., 3., 4., 5., 6.].iter().flat_map(|sample| sample.to_le_bytes()).collect();
        assert_eq!(pick_frames(&planar, 3, 2, 1, 2).collect::<Vec<_>>(), [3., 5., 4., 6.]);
        assert_eq!(pick_frames(&planar, 3, 2, 2, 2).collect::<Vec<_>>(), [5., 0., 6., 0.], "missing channels are silent");
    }

    #[test]
    fn twins_mirror_every_native() {
        let all_specifications = specifications();
        let natives: Vec<&Specification> = all_specifications.iter().filter(|specification| specification.engine == Engine::Native && specification.group.is_none() && !(0..RECEIVER_FOLD_OUTPUTS).map(receiver_fold_index).any(|index| index == specification.index)).collect(); // The RX-8 transmitters have no twins.
        let twins: Vec<&Specification> = all_specifications.iter().filter(|specification| specification.engine == Engine::Gst).collect();
        assert_eq!(natives.len(), twins.len());
        for (native, twin) in natives.iter().zip(&twins) {
            assert_eq!(twin.index, native.index + TWIN_OFFSET);
            assert_eq!(twin.id, format!("{}.gst", native.id));
            assert_eq!((twin.flow.as_str(), twin.channels, twin.sample_rate, twin.frames), (native.flow.as_str(), native.channels, native.sample_rate, native.frames));
            assert_eq!(twin.label, format!("{} (gst)", native.label));
        }
        let ids: std::collections::HashSet<&str> = all_specifications.iter().map(|specification| specification.id.as_str()).collect();
        assert_eq!(ids.len(), all_specifications.len(), "transmitter ids are unique");
        let indexes: std::collections::HashSet<usize> = all_specifications.iter().map(|specification| specification.index).collect();
        assert_eq!(indexes.len(), all_specifications.len(), "groups are unique");
    }

    #[test]
    fn sap_hash_follows_version() {
        let hash = |packet: Vec<u8>| u16::from_be_bytes([packet[2], packet[3]]);
        let version_zero = hash(sap_packet("f", 0, "", false));
        assert_eq!(version_zero, (fnv("f") & 0xffff) as u16); // Version 0: as before.
        let mut seen = std::collections::HashSet::new();
        for version in 0..1000 {
            assert!(seen.insert(hash(sap_packet("f", version, "", false))));
        }
        assert_eq!(hash(sap_packet("f", 7, "", true)), hash(sap_packet("f", 7, "x", false)));
    }

    #[test]
    fn names() {
        assert_eq!(sanitize_name("  Studio A  "), Some("Studio A".into()));
        assert_eq!(sanitize_name("Evil\r\ns=Other\r\n"), Some("Evils=Other".into()));
        assert_eq!(sanitize_name("Tab\there"), Some("Tabhere".into()));
        assert_eq!(sanitize_name("   "), None);
        assert_eq!(sanitize_name("\r\n"), None);
        assert_eq!(sanitize_name(&"é".repeat(100)).unwrap().chars().count(), 64);
        assert_eq!(sanitize_name(&format!("{} x", "a".repeat(63))), Some("a".repeat(63)));
    }

    #[test]
    fn rtsp_parse() {
        let request = parse_rtsp_request("DESCRIBE rtsp://10.0.0.5:9010/by-name/Studio%20A%20Tone RTSP/1.0\r\ncseq: 7\r\nAccept: application/sdp\r\n\r\n").unwrap();
        assert_eq!(request.method, "DESCRIBE");
        assert_eq!(request.cseq.as_deref(), Some("7"));
        assert_eq!(rtsp_target(&request.url), Some(RtspTarget::ByName("Studio A Tone".into())));
        assert_eq!(rtsp_target("rtsp://h:9010/by-id/3"), Some(RtspTarget::ById(3)));
        assert_eq!(rtsp_target("/by-id/2/"), Some(RtspTarget::ById(2)));
        assert_eq!(rtsp_target("rtsp://h/by-id/0"), None);
        assert_eq!(rtsp_target("rtsp://h/other"), None);
        assert_eq!(rtsp_target("rtsp://h/by-name/50%"), Some(RtspTarget::ByName("50%".into())));
        assert_eq!(parse_rtsp_request("GET / HTTP/1.1\r\n\r\n"), None);
    }

    #[test]
    fn rtsp_answers() {
        let sdp = "v=0\r\ns=Tone\r\n";
        let look = |target: &RtspTarget| (target == &RtspTarget::ById(2)).then(|| sdp.to_string());
        let ok = rtsp_reply("DESCRIBE rtsp://h:9010/by-id/2 RTSP/1.0\r\nCSeq: 3\r\n", look);
        assert!(ok.starts_with("RTSP/1.0 200 OK\r\nCSeq: 3\r\n"));
        assert!(ok.contains("Content-Type: application/sdp\r\n"));
        assert!(ok.contains(&format!("Content-Length: {}\r\n", sdp.len())));
        assert!(ok.ends_with(&format!("\r\n\r\n{sdp}")));
        let none = rtsp_reply("DESCRIBE rtsp://h:9010/by-id/4 RTSP/1.0\r\nCSeq: 4\r\n", look);
        assert!(none.starts_with("RTSP/1.0 404 Not Found\r\nCSeq: 4\r\n"));
        let options = rtsp_reply("OPTIONS * RTSP/1.0\r\nCSeq: 1\r\n", look);
        assert!(options.starts_with("RTSP/1.0 200 OK\r\nCSeq: 1\r\n") && options.contains("Public: OPTIONS, DESCRIBE"));
        assert!(rtsp_reply("SETUP rtsp://h/by-id/2 RTSP/1.0\r\nCSeq: 5\r\n", look).starts_with("RTSP/1.0 404"));
    }

    #[test]
    fn rename_never_toggles() {
        assert_eq!(wanted_on(None, true, true), None);
        assert_eq!(wanted_on(None, true, false), None);
        assert_eq!(wanted_on(None, false, true), Some(false)); // Only flow_id: a toggle.
        assert_eq!(wanted_on(None, false, false), Some(true));
        assert_eq!(wanted_on(Some(true), true, false), Some(true));
        assert_eq!(wanted_on(Some(false), false, true), Some(false));
    }

    #[test]
    fn engine_flows_only() {
        assert_eq!(ENGINE_FLOWS[2], "wbs-flow-ref-tone-low");
        assert_eq!(group_for(3).octets()[3], 4);
    }

    #[test]
    fn loop_outputs() {
        assert_eq!(LOOP_OUTPUTS.map(|loop_out| loop_out.0), ["wbs-network-ams81", "wbs-moip-ams81"]);
        let all_groups = super::groups();
        let native: Vec<u8> = [1, 2, 3, 4, 5, 6].into_iter().chain(11..=22).collect();
        let want: Vec<u8> = native.iter().copied().chain(native.iter().map(|octet| octet + 100)).collect();
        assert_eq!(all_groups.iter().take(want.len()).map(|group| group.octets()[3]).collect::<Vec<_>>(), want);
        assert_eq!(all_groups.len(), want.len() + BATCH.len() + RECEIVER_FOLD_OUTPUTS + ON_DEMAND_GROUPS + LTC_COUNT + ROUTER_COUNT + ON_DEMAND_GROUPS_2 + ON_DEMAND_GROUPS_3, "then the batch's own groups, the RX-8's, the on-demand ones, the LTC's, the router's, the second on-demand block");
        let third_block = &all_groups[all_groups.len() - ON_DEMAND_GROUPS_3..];
        assert_eq!((third_block[0].octets()[3], third_block[ON_DEMAND_GROUPS_3 - 1].octets()[3]), (1, 254), "the third on-demand block .1 … .254");
        assert!(third_block.iter().all(|group| group.octets()[1] != all_groups[0].octets()[1] && group.octets()[2] == all_groups[0].octets()[2]), "in a network of its own");
        assert_eq!(all_groups.iter().collect::<std::collections::HashSet<_>>().len(), all_groups.len(), "no group two times");
        let all_groups = &all_groups[..all_groups.len() - ON_DEMAND_GROUPS_3];
        assert_eq!(all_groups.last().unwrap().octets()[3], 250, "the second on-demand block .203 … .250");
        let first_groups = &all_groups[..all_groups.len() - ON_DEMAND_GROUPS_2];
        let receiver_folds = &first_groups[want.len() + BATCH.len()..want.len() + BATCH.len() + RECEIVER_FOLD_OUTPUTS];
        assert_eq!(receiver_folds.iter().map(|group| group.octets()[3]).collect::<Vec<_>>(), (23..=30).chain(45..=52).collect::<Vec<u8>>(), "the fold-downs .23 … .30, .45 … .52");
        assert_eq!((receiver_fold_flow(7), receiver_fold_flow(15)), ("wbs-rx8-ams81".to_string(), "wbs-rx16-ams81".to_string()));
        assert_eq!(first_groups[first_groups.len() - ROUTER_COUNT - LTC_COUNT - 1].octets()[3], 100);
        assert_eq!(first_groups[first_groups.len() - ROUTER_COUNT - 1].octets()[3], 182, "the LTC generators .161 … .182");
        assert_eq!(first_groups.last().unwrap().octets()[3], 202, "the router's outputs .191 … .202");
        assert_eq!((router_slot("wbs-router-out-1"), router_slot("wbs-router-out-10"), router_slot("wbs-router-x")), (Some(0), Some(9), None));
        let ours = [Ipv4Addr::new(239, 69, 7, 1), Ipv4Addr::new(239, 69, 7, 5)];
        assert!(is_loop(Some("239.69.7.5"), &ours));
        assert!(is_loop(Some(" 239.69.7.1"), &ours));
        assert!(!is_loop(Some("239.69.7.9"), &ours));
        assert!(!is_loop(Some("not an ip"), &ours));
        assert!(!is_loop(None, &ours));
    }

    #[test]
    fn groups() {
        assert_eq!(group_for(0).octets()[0..2], [239, 69]);
        // Each on-demand flow can try each group one time, its own place in the first block first.
        let tried: Vec<usize> = on_demand_indexes("wbs-flow-shepard-up").collect();
        assert_eq!(tried.iter().collect::<std::collections::HashSet<_>>().len(), ON_DEMAND_GROUPS + ON_DEMAND_GROUPS_2 + ON_DEMAND_GROUPS_3);
        assert!(tried[ON_DEMAND_GROUPS + ON_DEMAND_GROUPS_2..].iter().all(|index| (ON_DEMAND_INDEX_3..ON_DEMAND_INDEX_3 + ON_DEMAND_GROUPS_3).contains(index)), "the third block last");
        assert_eq!((group_for(ON_DEMAND_INDEX_3).octets()[3], group_for(ON_DEMAND_INDEX_3 + 253).octets()[3]), (1, 254));
        assert!(tried[..ON_DEMAND_GROUPS].iter().all(|index| (ON_DEMAND_INDEX..ON_DEMAND_INDEX + ON_DEMAND_GROUPS).contains(index)));
        assert_eq!(group_for(2).octets()[3], 3);
    }

    #[test]
    fn batch_has_its_own_groups() {
        let all_specifications = specifications();
        let batch: Vec<&Specification> = all_specifications.iter().filter(|specification| specification.group.is_some()).collect();
        assert_eq!(batch.len(), BATCH.len());
        assert!(batch.iter().all(|specification| specification.engine == Engine::Native && specification.index >= BATCH_INDEX && specification.index < TWIN_OFFSET));
        assert_eq!(batch[0].id, "wbs-flow-batch-239-255");
        assert_eq!(batch[0].index + 1, 31, "by-id 31");
        let ours = super::groups();
        for specification in &batch {
            let group = specification.group.unwrap();
            assert!(ours.contains(&group), "{group} in groups()");
            assert!(group.octets()[0] >= 224 && group.octets()[0] <= 239, "{group}");
            assert!(12 + specification.frames * specification.channels * 3 <= 1472, "{}", specification.id);
            let transmitter = Transmitter::new((*specification).clone());
            assert_eq!(transmitter.group, group);
            assert!(transmitter.sdp().contains(&format!("c=IN IP4 {group}/")), "SDP names its own group");
        }
        let all: std::collections::HashSet<Ipv4Addr> = ours.iter().copied().collect();
        assert_eq!(all.len(), ours.len(), "no batch group repeats one of ours");
        assert_eq!(ptime_text(6, 48000), "0.125");
        assert_eq!(ptime_text(16, 48000), "0.33333");
        assert_eq!(ptime_text(192, 48000), "4");
    }

    #[test]
    fn bit_spitter_set() {
        assert_eq!(SPITTER_FLOWS.map(|flow| flow.0), [1, 2, 4, 8, 16]);
        assert_eq!(group_for(SPITTER_INDEX).octets()[3], 11);
        assert_eq!(group_for(SPITTER_INDEX + 4).octets()[3], 15);
    }

    #[test]
    fn quality_names() {
        assert_eq!(Quality::parse(" UGLY"), Some(Quality::Ugly));
        assert_eq!(Quality::parse("bad"), Some(Quality::Bad));
        assert_eq!(Quality::parse("fine"), None);
        assert_eq!(Quality::ALL.map(|quality| quality.name()), ["good", "bad", "ugly"]);
    }

    /// Sends `packet_count` packets (sequence number in the header) through an impairment. Gives what came out, in
    /// order, and the counts. Why: the quality tests.
    fn wire(quality: Quality, packet_count: u16) -> (Vec<Vec<u8>>, ImpairmentCounts) {
        let stats = ImpairmentCounts::default();
        let mut net = Impairment::new(0x5eed);
        let mut out = Vec::new();
        for sequence in 0..packet_count {
            out.extend(net.step(quality, rtp_packet(sequence, sequence as u32 * 48, 1, &[0.25f32, -0.25].repeat(48)), &stats));
        }
        (out, stats)
    }

    #[test]
    fn good_is_untouched() {
        let (out, stats) = wire(Quality::Good, 5000);
        assert_eq!(out.len(), 5000);
        assert!(out.iter().enumerate().all(|(index, packet)| u16::from_be_bytes([packet[2], packet[3]]) == index as u16));
        assert_eq!(stats.json(), json!({"lost": 0, "late": 0, "reordered": 0, "doubled": 0, "bad_timestamp": 0, "damaged": 0}));
    }

    #[test]
    fn bad_and_ugly_break_the_flow() {
        let (bad, bad_stats) = wire(Quality::Bad, 20000);
        let (ugly, ugly_stats) = wire(Quality::Ugly, 20000);
        let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        for (name, stats) in [("bad", &bad_stats), ("ugly", &ugly_stats)] {
            assert!(load(&stats.lost) > 0 && load(&stats.late) > 0 && load(&stats.reordered) > 0 && load(&stats.doubled) > 0, "{name}: {}", stats.json());
        }
        assert_eq!((load(&bad_stats.bad_timestamp), load(&bad_stats.damaged)), (0, 0), "BAD keeps stamps and payloads");
        assert!(load(&ugly_stats.bad_timestamp) > 0 && load(&ugly_stats.damaged) > 0, "UGLY: {}", ugly_stats.json());
        assert!(load(&ugly_stats.lost) > 5 * load(&bad_stats.lost), "UGLY loses far more: {} versus {}", load(&ugly_stats.lost), load(&bad_stats.lost));
        // Out of order: a packet arrives after a later packet.
        let sequences = |packets: &[Vec<u8>]| packets.iter().map(|packet| u16::from_be_bytes([packet[2], packet[3]])).collect::<Vec<_>>();
        for (name, order) in [("bad", sequences(&bad)), ("ugly", sequences(&ugly))] {
            assert!(order.windows(2).any(|pair| pair[1] < pair[0]), "{name}: something out of order");
            assert!(order.windows(2).any(|pair| pair[1] == pair[0]), "{name}: something doubled");
        }
    }
}

#[cfg(test)]
mod lock_order_tests;

#[cfg(test)]
mod information_tests {
    use super::*;
    use crate::information::parse_mpris;
    use crate::sdp::{information_line, sap_sdp};
    use wbs_plugin::path;
    use wbs_plugin::services::ChannelDescription;

    #[test]
    fn control_url_under_its_step() {
        let equaliser = path::Hop::new().step("M462B.2 Parametric EQ IN: LF GAIN +3 dB").control("/api/racks/M462B.2?on=true&lf_gain_db=3");
        let steps = vec!["MXL flow a".to_string(), equaliser.steps[0].clone(), "MXL flow b".to_string()];
        let text = path_lines(&steps, "Sent", "http://10.0.0.5:8467");
        assert!(text.contains("a=x-wbs-step:2 M462B.2 Parametric EQ IN: LF GAIN +3 dB\r\na=x-wbs-control:2 http://10.0.0.5:8467/api/racks/M462B.2?on=true&lf_gain_db=3\r\na=x-wbs-step:3 MXL flow b"), "{text}");
        assert!(!text.contains('\u{1F}') && text.contains("a=x-wbs-path:MXL flow a → M462B.2 Parametric EQ IN: LF GAIN +3 dB → MXL flow b → Sent"), "{text}");
    }

    #[test]
    fn session_description_text_is_exact() {
        // Every optional line, in its order. The text on the wire must not change when the code that writes it changes.
        let information = SdpInformation {
            session: "Source: M452S".into(),
            routed_from: "Browser Tab".into(),
            channels: channel_lines(&[ChannelDescription { label: "AES 1/2 A".into(), track: "Left side".into(), information: "sweep".into(), params: "Pattern=sweep".into() }], 0, 1),
            path: vec!["Router input 1".into(), "Parametric EQ\u{1F}/api/racks/M462B.2?on=true".into()],
            tape: "#3a78d8 DAN".into(),
            app: Some(wbs_plugin::shape::AppTag { name: "FADERS".into(), model: "M470F".into(), domain: "CONSOLE".into(), svg: "<svg>\n</svg>".into() }),
        };
        let text = SessionDescription::new("f", "wbs-flow-x", Ipv4Addr::new(239, 69, 1, 1)).name("Studio A").version(7).information(&information).text();
        let (host, identifier, web_port, reference_clock) = (host_ip_version_4(), fnv("f"), wbs_common::port(), reference_clock(None));
        let expected = format!(
            "v=0\r\no=- {identifier} 7 IN IP4 {host}\r\ns=Studio A\r\ni=Source: M452S\r\nc=IN IP4 239.69.1.1/16\r\nt=0 0\r\na=recvonly\r\n\
             a=x-wbs-app:M470F FADERS\r\na=x-wbs-domain:CONSOLE\r\na=x-wbs-shape:<svg></svg>\r\na=x-wbs-tape:#3a78d8 DAN\r\n\
             a=x-wbs-path:Router input 1 → Parametric EQ → Sent as AES67 L24/48000/2 (AES67), 1 ms packets, to 239.69.1.1:5004 TTL 16, as \"Studio A\"\r\n\
             a=x-wbs-step:1 Router input 1\r\na=x-wbs-step:2 Parametric EQ\r\na=x-wbs-control:2 http://{host}:{web_port}/api/racks/M462B.2?on=true\r\n\
             a=x-wbs-step:3 Sent as AES67 L24/48000/2 (AES67), 1 ms packets, to 239.69.1.1:5004 TTL 16, as \"Studio A\"\r\n\
             m=audio 5004 RTP/AVP 96\r\ni=Routed from Browser Tab → MXL flow wbs-flow-x → Ward-Beck AES67\r\n\
             a=rtpmap:96 L24/48000/2\r\na=ptime:1\r\na=maxptime:1\r\na=source-filter: incl IN IP4 239.69.1.1 {host}\r\n\
             a=ts-refclk:{reference_clock}\r\na=mediaclk:direct=0\r\n\
             a=Channel:01\r\na=label:AES 1/2 A\r\na=track-name:Left_side\r\na=i:sweep\r\na=synth-info:Pattern=sweep\r\n"
        );
        assert_eq!(text, expected);
    }

    #[test]
    fn information_lines_and_channel_block() {
        let channel = |label: &str| ChannelDescription { label: label.into(), track: format!("{label} X"), information: format!("{label} sweep"), params: "Pattern=sweep".into() };
        let information = SdpInformation {
            session: "Source: M452S · Playing: Zara Larsson - Midnight Sun · Line fault: Clean".into(),
            routed_from: "Browser Tab".into(),
            channels: channel_lines(&[channel("AES 1/2 A"), channel("AES 1/2 B"), channel("AES 3/4 A")], 1, 2),
            path: vec!["Received: sound card hw:1 inputs 1-2".into(), "Router input 1".into(), "MXL flow wbs-flow-x".into()],
            tape: "#3a78d8 DAN".into(),
            app: Some(wbs_plugin::shape::AppTag { name: "FADERS".into(), model: "M470F".into(), domain: "CONSOLE".into(), svg: wbs_plugin::shape::Domain::Console.svg() }),
        };
        let text = SessionDescription::new("f", "wbs-flow-x", Ipv4Addr::new(239, 69, 1, 1)).name("N").information(&information).text();
        assert!(text.contains("\r\ni=Source: M452S · Playing: Zara Larsson - Midnight Sun · Line fault: Clean\r\nc="), "{text}");
        assert!(text.contains("m=audio 5004 RTP/AVP 96\r\ni=Routed from Browser Tab → MXL flow wbs-flow-x → Ward-Beck AES67\r\na=rtpmap"), "{text}");
        // Channels 2..3 of the flow, numbered again from 01.
        assert!(text.contains("a=Channel:01\r\na=label:AES 1/2 B\r\na=track-name:AES_1/2_B_X\r\na=i:AES 1/2 B sweep\r\na=synth-info:Pattern=sweep\r\na=Channel:02\r\na=label:AES 3/4 A"), "{text}");
        assert!(!text.contains("a=Channel:03"));
        assert!(text.ends_with("\r\n"));
        // The tape of the source, then the signal path at the session level (before m=).
        // the app and its domain's shape first, the top level (shape.rs)
        assert!(text.contains("a=recvonly\r\na=x-wbs-app:M470F FADERS\r\na=x-wbs-domain:CONSOLE\r\na=x-wbs-shape:<svg "), "{text}");
        assert!(text.contains("a=x-wbs-shape:<svg") && text.contains("</svg>\r\na=x-wbs-tape:#3a78d8 DAN\r\na=x-wbs-path:"), "{text}");
        assert!(text.contains("a=x-wbs-tape:#3a78d8 DAN\r\na=x-wbs-path:Received: sound card hw:1 inputs 1-2 → Router input 1 → MXL flow wbs-flow-x → Sent as AES67 L24/48000/2"), "{text}");
        assert!(text.contains("a=x-wbs-step:1 Received: sound card hw:1 inputs 1-2\r\na=x-wbs-step:2 Router input 1\r\na=x-wbs-step:3 MXL flow wbs-flow-x\r\na=x-wbs-step:4 Sent as AES67"), "{text}");
        assert!(text.find("a=x-wbs-step:4").unwrap() < text.find("m=audio").unwrap());
        // It still parses as an AES67 stream.
        assert_eq!(wbs_sdp::facts(&text).channels, Some(2), "{text}");
    }

    #[test]
    fn sap_drops_the_big_channel_block() {
        let small = "v=0\r\na=Channel:01\r\n";
        assert_eq!(sap_sdp(small), small);
        let big = format!("v=0\r\nm=audio\r\n{}", "a=Channel:01\r\na=i:xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\r\n".repeat(30));
        assert_eq!(sap_sdp(&big), "v=0\r\nm=audio\r\n");
        // Still too big without it: the step lines go, and the one-line path stays.
        let steps = format!("v=0\r\na=x-wbs-path:a → b\r\n{}m=audio\r\n", "a=x-wbs-step:1 xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\r\n".repeat(20));
        assert_eq!(sap_sdp(&steps), "v=0\r\na=x-wbs-path:a → b\r\nm=audio\r\n");
    }

    #[test]
    fn mpris_and_text() {
        let dump = "({'CanPlay': <true>, 'Metadata': <{'mpris:length': <int64 1>, 'xesam:album': <'Midnight Sun'>, 'xesam:artist': <['Zara Larsson']>, 'xesam:title': <'Midnight Sun'>}>, 'PlaybackStatus': <'Playing'>},)";
        assert_eq!(parse_mpris(dump).as_deref(), Some("Zara Larsson - Midnight Sun"));
        assert_eq!(parse_mpris("({'Metadata': <{'xesam:title': <'Only'>}>},)").as_deref(), Some("Only"));
        assert_eq!(information_line("a\r\nb".into()), "a  b");
    }

    #[test]
    fn on_demand_transmitters() {
        assert!(on_demand("wbs-rack-m466-2") && on_demand("wbs-pod-pod16-2") && on_demand("wbs-flow-8ch-id"));
        assert!(on_demand("wbs-premix-master-a") && on_demand("wbs-faders-sub"));
        assert!(on_demand("wbs-cinema-out"), "the M419's 7.2.4 has its own transmitter, around the RX lines");
        assert!(on_demand("wbs-room-sweep"), "the measurement sweep is described by its SDP (XTM.WBSps.ca#346)");
        assert_eq!(frames_for(13, 48000), 6, "13 channels at 125 µs");
        assert_eq!((ltc_slot("wbs-ltc-24-utc"), ltc_slot("wbs-ltc-29df-computer"), ltc_slot("wbs-ltc-100-offset")), (Some(0), Some(7), Some(20)));
        assert!(!on_demand("wbs-flow-master-stereo") && !on_demand("wbs-flow-bit-spitter-8"));
        assert_eq!(frames_for(2, 48000), 48);
        assert_eq!(on_demand_label("Ward-Beck Master Bus (Float32 Stereo).Compressed"), "Master Bus Stereo.Compressed");
        assert_eq!(on_demand_label("Ward-Beck Master Bus (Float32 5.1)"), "Master Bus 5.1");
        assert_eq!(on_demand_label("WBS-Signal-Tap.Filtered"), "WBS-Signal-Tap.Filtered");
        assert_eq!(frames_for(64, 48000), 6);
        assert!(64 * frames_for(64, 48000) * 3 + 12 < 1500);
    }
}
