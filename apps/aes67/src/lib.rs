// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! AES67 transmitters: one per engine MXL flow, the router's MXL67-1 … 4 (Repeater,
//! POD-33 1 kHz, POD-33 400 / 100 Hz, Bit Spitter), the Bit Spitter's own set (its 1, 2,
//! 4, 8 and 16-channel flows, groups .11 … .15), and the loop outs MXL67-5 / 6 that
//! re-send the network / MoIP receivers' AMS-81 stereo fold-downs (read through the
//! receivers service), and the receivers' stereo fold-downs .23 … .30 (rx1 … rx8) and .45 … .52 (rx9 … rx16), L / R. A loop out whose receiver is taking one of this TAP's own groups
//! stays silent ("loop: receiving its own stream"). Each reads its flow's ring behind the write head and sends
//! RTP L24 / 48 kHz / 1 ms packets to its own multicast group, announced by SAP/SDP
//! (RFC 2974 / RFC 4566) the way AES67, RAVENNA and Dante (AES67 mode) expect.
//!
//!   group     239.69.<host octet 4>.<flow index + 1>  (override base: WBS_AES67_NET=239.69.10)
//!   port      5004 (WBS_AES67_PORT), TTL 16 (WBS_AES67_TTL)
//!   format    L24 big-endian, PT 96, ptime 1 ms (48 frames), channels = flow channels
//!   clock     RTP timestamp starts on the TAI media clock (mediaclk:direct=0, ts-refclk
//!             traceable); the send rate then follows the flow's writer (rate servo)
//!   SAP       239.255.255.255:9875 every 30 s while running, deletion on stop
//!   Bonjour   RAVENNA style: _rtsp._tcp.local. with subtype _ravenna_session, one record
//!             per running transmitter, pointing at a small RTSP responder (OPTIONS and
//!             DESCRIBE of rtsp://host:port/by-name/<name> or /by-id/<1-6>) on TCP
//!             WBS_AES67_RTSP_PORT (9010). No port, no Bonjour: SAP carries on alone.
//!   name      each transmitter has a name (default: the flow's short label), the SDP's s=.
//!             Renaming bumps the SDP version (o=), withdraws the old SAP announcement,
//!             announces the new one at once and re-registers the Bonjour record.
//!
//!   quality   every transmitter sends GOOD (as is), BAD or UGLY (lost, late, re-ordered
//!             and doubled packets; UGLY adds loss bursts, wrong timestamps and damaged
//!             payloads), counted in its status ("impairments"). Set by POST
//!             {"flow_id", "quality": "good" | "bad" | "ugly"}.
//!
//!   wide      the Bit Spitter's 16 channels also go out as 125 µs packets (ST 2110-30
//!             level C, .16) and as two 8-channel halves at 1 ms (.17 ch 1-8, .18 ch 9-16):
//!             a 16-channel 1 ms packet (2,316 bytes) is IP-fragmented, which Dante drops.
//!   rates     the Bit Spitter's odd rates: 8 ch at 44.1 kHz (.19), 4 ch at 88.2 kHz (.20)
//!             and 4 ch at 96 kHz (.21); 48 or 96 frames a packet (ptime 1.088 / 1 ms).
//!   arpeggio  the Bit Spitter's 8-channel song (mxl arpeggio, /api/arpeggio) on .22.
//!   batch     the Bit Spitter batch (wbs_plugin::batch, /api/batch): 14 odd flows spread
//!             over the multicast blocks (239.255 / .254 / .253 local, 239.192 / .193 / .195
//!             org, 239.1 / 239.100, 232 SSM, 233.252 and 224.3 ad hoc, 234 unicast-prefix,
//!             228 / 230 reserved), 1 … 16 ch, 44.1 … 96 kHz, 125 µs … 4 ms; by-id 31 … 44.
//!             Their groups are their own (not 239.69) and they have no gst twins.
//!   mirrors   every native transmitter but the batch has an ipMXL-67-30-gst twin (apps/ipmxl): the same flow
//!             sent by GStreamer on group .index+101 (.101 … .122), flow id + ".gst", named
//!             "<label> (gst)", announced on SAP and RAVENNA the same way. Without
//!             GStreamer a twin reports why and the native one carries on.
//!
//! Transmitters are off until asked for (POST /api/aes67, or WBS_AES67=all at start).
//! WBS_DRY_RUN=1 builds packets but never opens a socket (unless WBS_AES67_TTL=0: host-only),
//! and runs no mDNS and no RTSP either, host-only included (Bonjour would reach the LAN).
//! WBS_AES67_SAP=0 sends no SAP (a host-only test Tap beside a live one stays out of its discovery).

// Plugged into the host: routes, services and start-up (plugin.rs).
pub mod plugin;
pub use plugin::plug;

use wbs_common::current_tai_ns;
use wbs_plugin::{path, services};
use serde_json::{json, Value};
use mdns_sd::{ServiceDaemon, ServiceInfo};
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const PAYLOAD_TYPE: u8 = 96;
pub const PTIME_FRAMES: usize = 48; // 1 ms at 48 kHz
const SAP_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 255);
const SAP_PORT: u16 = 9875;
const SAP_INTERVAL: Duration = Duration::from_secs(30);
/// Frames kept queued before the first packet: absorbs the bursty delivery of the
/// ring writers (parec on the sound card clock, generator threads in 256-frame quanta).
const PREROLL_FRAMES: usize = 1920; // 40 ms
/// Queue above this is trimmed back to the pre-roll (the source clock ran fast).
const MAX_QUEUE_FRAMES: usize = 9600; // 200 ms
/// The engine flows that transmit, in the router's order (MXL67-1 … 4 = groups .1 … .4).
/// Other flows (the 8-channel Bit Spitter, the multichannel test flows) do not.
pub const ENGINE_FLOWS: [&str; 4] =
    ["wbs-flow-master-stereo", "wbs-flow-ref-tone", "wbs-flow-ref-tone-low", "wbs-flow-bit-spitter"];
/// The Bit Spitter's own transmitters: its 1, 2, 4, 8 and 16-channel flows (mxl spitters),
/// groups .11 … .15 (by-id 11 … 15).
pub const SPITTER_FLOWS: [(usize, &str); 5] = [
    (1, "wbs-flow-bit-spitter-1"),
    (2, "wbs-flow-bit-spitter-2"),
    (4, "wbs-flow-bit-spitter-4"),
    (8, "wbs-flow-bit-spitter-8"),
    (16, "wbs-flow-bit-spitter-16"),
];
/// Group index of the first Bit Spitter transmitter (.11).
pub const SPITTER_INDEX: usize = 10;
/// The loop outs, MXL67-5 / 6 (groups .5 / .6): the receivers' AMS-81 outputs, 48 kHz 5.1.
pub const LOOP_OUTS: [(&str, &str); 2] = [("wbs-network-ams81", "Network loop out"), ("wbs-moip-ams81", "MoIP loop out")];
/// The RX-8's stereo transmitters (user, 2026-12-06: "when a receiver has a fold down I would like a stereo tx created
/// of its mix"; 2026-12-08: "16... so 8 and 8"): receiver rx1 … rx16's AMS-81 fold-down, L / R only, rx1 … rx8 on
/// groups .23 … .30, rx9 … rx16 on .45 … .52 (the first free eight after the batch's by-ids 31 … 44), no gst twins.
/// They exist always and send once switched on (POST /api/aes67 {flow_id: "wbs-rxN-ams81", enabled}).
pub const RX8_INDEX: usize = 22;
pub const RX8_INDEX_2: usize = 44;
pub const RX8_OUTS: usize = 16;
/// The group index of receiver line `n`'s fold-down (0-15).
pub fn rx8_index(n: usize) -> usize {
    if n < 8 { RX8_INDEX + n } else { RX8_INDEX_2 + n - 8 }
}
pub fn rx8_fold(n: usize) -> String {
    format!("wbs-rx{}-ams81", n + 1)
}
/// The Bit Spitter's wide and odd-rate transmitters, groups .16 … .21 (by-id 16 … 21).
pub struct Extra {
    pub id: &'static str,
    pub flow: &'static str,
    /// First channel of the flow sent (0-based) and how many.
    pub ch_first: usize,
    pub channels: usize,
    pub rate: u32,
    /// Frames per packet.
    pub frames: usize,
    pub label: &'static str,
}
pub const SPITTER_EXTRA: [Extra; 7] = [
    Extra { id: "wbs-flow-bit-spitter-16@125us", flow: "wbs-flow-bit-spitter-16", ch_first: 0, channels: 16, rate: 48000, frames: 6, label: "Bit Spitter 16 ch 125 µs" },
    Extra { id: "wbs-flow-bit-spitter-16:1-8", flow: "wbs-flow-bit-spitter-16", ch_first: 0, channels: 8, rate: 48000, frames: 48, label: "Bit Spitter 16 ch 1-8" },
    Extra { id: "wbs-flow-bit-spitter-16:9-16", flow: "wbs-flow-bit-spitter-16", ch_first: 8, channels: 8, rate: 48000, frames: 48, label: "Bit Spitter 16 ch 9-16" },
    Extra { id: "wbs-flow-bit-spitter-8-44k1", flow: "wbs-flow-bit-spitter-8-44k1", ch_first: 0, channels: 8, rate: 44100, frames: 48, label: "Bit Spitter 8 ch 44.1 kHz" },
    Extra { id: "wbs-flow-bit-spitter-4-88k2", flow: "wbs-flow-bit-spitter-4-88k2", ch_first: 0, channels: 4, rate: 88200, frames: 96, label: "Bit Spitter 4 ch 88.2 kHz" },
    Extra { id: "wbs-flow-bit-spitter-4-96k", flow: "wbs-flow-bit-spitter-4-96k", ch_first: 0, channels: 4, rate: 96000, frames: 96, label: "Bit Spitter 4 ch 96 kHz" },
    Extra { id: "wbs-flow-bit-spitter-arp", flow: "wbs-flow-bit-spitter-arp", ch_first: 0, channels: 8, rate: 48000, frames: 48, label: "Bit Spitter Arpeggio 8 ch" },
];
/// Group index of the first wide / odd-rate transmitter (.16).
pub const EXTRA_INDEX: usize = SPITTER_INDEX + SPITTER_FLOWS.len();
/// Group index (by-id - 1) of the first batch transmitter (by-id 31).
pub const BATCH_INDEX: usize = 30;
pub use wbs_plugin::batch::FLOWS as BATCH;
/// Transmitters made on demand (user, 2026-12-03: "a bunch more transmitters … the filters and the compressors"):
/// The 8-channel test flows (wbs-flow-8ch-*), every rack module's output (wbs-rack-*), every POD16's (wbs-pod-*), the
/// PRE-MIXERS' and FADERS' buses (wbs-premix-*, wbs-faders-*), groups .61 … .100. A flow keeps its group (a
/// hash of its id, the next free one on a clash); no gst twins.
pub const DYN_INDEX: usize = 60;
pub const DYN_MAX: usize = 40;
/// The LTC generators' mono transmitters (LTC.WBSps.ca/rust: 7 rates × UTC / COMPUTER / OFFSET, then TC100 TAI), groups .161 … .182, each its
/// own fixed group (by-id 161 …).
pub const LTC_INDEX: usize = 160;
pub const LTC_MAX: usize = 22;
/// The router's twelve outputs (apps/router, wbs-router-out-1 … -12), groups .191 … .202, each its own fixed group.
pub const ROUTER_INDEX: usize = 190;
pub const ROUTER_MAX: usize = 12;
/// "wbs-router-out-3" → 2
pub fn router_slot(flow_id: &str) -> Option<usize> {
    flow_id.strip_prefix("wbs-router-out-")?.parse::<usize>().ok()?.checked_sub(1)
}
/// "wbs-ltc-29df-utc" → its place in the LTC block (rate by rate, UTC / COMPUTER / OFFSET).
pub fn ltc_slot(flow_id: &str) -> Option<usize> {
    const RATES: [&str; 7] = ["24", "25", "29df", "30", "59df", "60", "100"];
    const REFS: [&str; 3] = ["utc", "computer", "offset"];
    if flow_id == "wbs-ltc-100-tai" {
        return Some(RATES.len() * REFS.len()); // TC100 TAI, after the 21 (.182)
    }
    let rest = flow_id.strip_prefix("wbs-ltc-")?;
    let (rate, rf) = rest.split_once('-')?;
    Some(RATES.iter().position(|r| *r == rate)? * REFS.len() + REFS.iter().position(|x| *x == rf)?)
}
/// Does this flow get a transmitter on demand? (The PRE-MIXERS' six buses and the FADERS' three too, 2026-12-06; the
/// CARTS rack's eight PL400s, wbs-carts-pl400-*; the ARENA's, STADIUM's and STUDIO's mixes, wbs-<place>-mix.)
pub fn on_demand(flow_id: &str) -> bool {
    ["wbs-rack-", "wbs-pod-", "wbs-flow-8ch-", "wbs-ltc-", "wbs-premix-", "wbs-faders-", "wbs-carts-", "wbs-arena-", "wbs-stadium-", "wbs-studio-", "wbs-gathering-", "wbs-audience-", "wbs-router-"].iter().any(|p| flow_id.starts_with(p))
}
/// AES67 packet time for `channels`: 1 ms up to 8, else 125 µs (64 ch × 6 frames × 3 bytes fits a packet).
pub fn frames_for(channels: usize, rate: u32) -> usize {
    let ms1 = rate as usize / 1000;
    if channels <= 8 { ms1 } else { (ms1 / 8).max(1) }
}
/// A twin's group index is its native's + 100 (.101 …); its flow id ends in ".gst".
pub const GST_OFFSET: usize = 100;
pub const GST_SUFFIX: &str = ".gst";
const LOOP_ERROR: &str = "loop: receiving its own stream";

/// Who puts a transmitter's packets on the wire.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Engine {
    /// This process's own sockets.
    Native,
    /// The ipMXL-67-30-gst streamer (GStreamer, apps/ipmxl).
    Gst,
}

impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Engine::Native => "native",
            Engine::Gst => "gst",
        }
    }
}

/// The SDP's ptime (ms) for `frames` at `rate`: "1", "0.125", "1.08844".
pub fn ptime_text(frames: usize, rate: u32) -> String {
    let ms = frames as f64 * 1000.0 / rate.max(1) as f64;
    let t = format!("{ms:.5}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}
/// RAVENNA's Bonjour type: _rtsp._tcp with the _ravenna_session subtype.
const MDNS_TYPE: &str = "_ravenna_session._sub._rtsp._tcp.local.";
const NAME_MAX: usize = 64;

fn env_u(key: &str, default: u64) -> u64 {
    std::env::var(key).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

pub fn port() -> u16 {
    env_u("WBS_AES67_PORT", 5004) as u16
}

pub fn rtsp_port() -> u16 {
    env_u("WBS_AES67_RTSP_PORT", 9010) as u16
}

pub fn ttl() -> u32 {
    env_u("WBS_AES67_TTL", 16) as u32
}

/// No sockets under WBS_DRY_RUN=1, except with WBS_AES67_TTL=0: those packets never
/// leave the host (loopback only), so a dry-run test daemon can still be listened to.
fn dry_run() -> bool {
    wbs_common::dry_run() && ttl() != 0
}

/// No Bonjour and no RTSP: the install profile announces nothing (listen, local), or WBS_DRY_RUN=1 with any TTL (mDNS
/// packets leave the host whatever the media TTL).
fn no_bonjour() -> bool {
    !wbs_common::profile::announce()
}

/// SAP announcements on: WBS_AES67_SAP=0 is final (off); else the install profile's announce gate. (A dry run's
/// host-only transmitters, WBS_AES67_TTL=0, still announce on the host: their SAP never leaves it either.)
fn sap_on() -> bool {
    match std::env::var("WBS_AES67_SAP") {
        Ok(v) if v.trim() == "0" => false,
        _ => wbs_common::profile::gates().announce,
    }
}

pub use wbs_net::host_v4;

/// Multicast group of the flow at `index`: 239.69.<host octet 4>.<index + 1>.
pub fn group_for(index: usize) -> Ipv4Addr {
    let n = (index + 1).min(254) as u8;
    if let Ok(net) = std::env::var("WBS_AES67_NET") {
        let o: Vec<u8> = net.trim().split('.').filter_map(|x| x.parse().ok()).collect();
        if o.len() == 3 {
            return Ipv4Addr::new(o[0], o[1], o[2], n);
        }
    }
    let host = host_v4().octets();
    Ipv4Addr::new(239, 69, host[3], n)
}

/// Every native group index: .1 … .6, .11 … .21.
fn native_indexes() -> impl Iterator<Item = usize> + Clone {
    (0..ENGINE_FLOWS.len() + LOOP_OUTS.len()).chain(SPITTER_INDEX..EXTRA_INDEX + SPITTER_EXTRA.len())
}

/// Every group this TAP transmits on (.1 … .6, .11 … .21 and their twins .101 … .121,
/// then the batch's own), whether running or not.
pub fn groups() -> Vec<Ipv4Addr> {
    let host = host_v4();
    native_indexes()
        .chain(native_indexes().map(|i| i + GST_OFFSET))
        .map(group_for)
        .chain(BATCH.iter().map(|b| b.group(host)))
        .chain((0..RX8_OUTS).map(rx8_index).map(group_for))
        .chain((DYN_INDEX..DYN_INDEX + DYN_MAX).map(group_for))
        .chain((LTC_INDEX..LTC_INDEX + LTC_MAX).map(group_for))
        .chain((ROUTER_INDEX..ROUTER_INDEX + ROUTER_MAX).map(group_for))
        .collect()
}

/// How clean a transmitter's packets are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Quality {
    /// Every packet on time, as made.
    Good,
    /// A busy network: the odd packet lost, late, re-ordered or doubled.
    Bad,
    /// A broken one: loss bursts, late and re-ordered packets, doubles, wrong
    /// timestamps and damaged payloads.
    Ugly,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::Good, Quality::Bad, Quality::Ugly];

    pub fn name(self) -> &'static str {
        match self {
            Quality::Good => "good",
            Quality::Bad => "bad",
            Quality::Ugly => "ugly",
        }
    }

    pub fn parse(s: &str) -> Option<Quality> {
        Quality::ALL.into_iter().find(|q| q.name().eq_ignore_ascii_case(s.trim()))
    }

    fn from_u8(v: u8) -> Quality {
        Quality::ALL[(v as usize).min(2)]
    }

    /// Per-packet odds: (loss, burst start, late, re-order, double, bad timestamp, damaged).
    fn odds(self) -> [f64; 7] {
        match self {
            Quality::Good => [0.0; 7],
            Quality::Bad => [0.005, 0.0, 0.003, 0.002, 0.001, 0.0, 0.0],
            Quality::Ugly => [0.03, 0.003, 0.02, 0.02, 0.01, 0.005, 0.005],
        }
    }
}

/// What the impairments did, packet by packet.
#[derive(Default)]
pub struct ImpairStats {
    pub lost: AtomicU64,
    pub late: AtomicU64,
    pub reordered: AtomicU64,
    pub doubled: AtomicU64,
    pub bad_timestamp: AtomicU64,
    pub damaged: AtomicU64,
}

impl ImpairStats {
    fn json(&self) -> Value {
        let g = |a: &AtomicU64| a.load(Ordering::Relaxed);
        json!({
            "lost": g(&self.lost), "late": g(&self.late), "reordered": g(&self.reordered),
            "doubled": g(&self.doubled), "bad_timestamp": g(&self.bad_timestamp), "damaged": g(&self.damaged),
        })
    }

    fn reset(&self) {
        for a in [&self.lost, &self.late, &self.reordered, &self.doubled, &self.bad_timestamp, &self.damaged] {
            a.store(0, Ordering::Relaxed);
        }
    }
}

/// The network between a transmitter and its receivers: takes each packet as made and
/// gives back what goes on the wire this millisecond (none, it, it twice, or packets
/// held back earlier). Late packets are held 3-40 ms, past a receiver's link offset.
pub struct Impairment {
    /// Frames per packet (wrong timestamps are off by whole packets).
    frames: usize,
    seed: u64,
    n: u64,
    burst: u32,
    /// (send at packet n, packet)
    held: Vec<(u64, Vec<u8>)>,
}

impl Impairment {
    pub fn new(seed: u64) -> Self {
        Impairment { frames: PTIME_FRAMES, seed: seed | 1, n: 0, burst: 0, held: Vec::new() }
    }

    pub fn with_frames(mut self, frames: usize) -> Self {
        self.frames = frames.max(1);
        self
    }

    fn rnd(&mut self) -> f64 {
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.seed = x;
        (x >> 11) as f64 / (1u64 << 53) as f64
    }

    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + (self.rnd() * (hi - lo + 1) as f64) as u64 % (hi - lo + 1)
    }

    /// One packet in, what to send now out. `Good` passes it straight through (and lets
    /// anything still held go).
    pub fn step(&mut self, q: Quality, mut pkt: Vec<u8>, stats: &ImpairStats) -> Vec<Vec<u8>> {
        self.n += 1;
        let n = self.n;
        let mut out = Vec::new();
        // Held packets whose time has come go first (they are older).
        let mut k = 0;
        while k < self.held.len() {
            if self.held[k].0 <= n {
                out.push(self.held.remove(k).1);
            } else {
                k += 1;
            }
        }
        if q == Quality::Good {
            out.push(pkt);
            return out;
        }
        let [loss, burst, late, reorder, double, bad_ts, damaged] = q.odds();
        if self.burst > 0 {
            self.burst -= 1;
            stats.lost.fetch_add(1, Ordering::Relaxed);
            return out;
        }
        if self.rnd() < burst {
            self.burst = self.range(5, 50) as u32 - 1;
            stats.lost.fetch_add(1, Ordering::Relaxed);
            return out;
        }
        if self.rnd() < loss {
            stats.lost.fetch_add(1, Ordering::Relaxed);
            return out;
        }
        if pkt.len() >= 12 && self.rnd() < bad_ts {
            // The RTP timestamp 1-10 ms off, either way
            let ts = u32::from_be_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
            let off = (self.range(1, 10) * self.frames as u64) as u32;
            let ts = if self.rnd() < 0.5 { ts.wrapping_add(off) } else { ts.wrapping_sub(off) };
            pkt[4..8].copy_from_slice(&ts.to_be_bytes());
            stats.bad_timestamp.fetch_add(1, Ordering::Relaxed);
        }
        if pkt.len() > 12 && self.rnd() < damaged {
            // A run of payload bytes scrambled (full-scale clicks in the audio)
            let len = pkt.len() - 12;
            let start = 12 + self.range(0, len as u64 - 1) as usize;
            let run = self.range(3, 24).min((pkt.len() - start) as u64) as usize;
            for i in 0..run {
                pkt[start + i] = (self.rnd() * 256.0) as u8;
            }
            stats.damaged.fetch_add(1, Ordering::Relaxed);
        }
        if self.rnd() < late {
            let hold = if q == Quality::Ugly { self.range(5, 40) } else { self.range(3, 5) };
            self.held.push((n + hold, pkt));
            stats.late.fetch_add(1, Ordering::Relaxed);
            return out;
        }
        if self.rnd() < reorder {
            self.held.push((n + 1, pkt)); // goes out after the next one
            stats.reordered.fetch_add(1, Ordering::Relaxed);
            return out;
        }
        if self.rnd() < double {
            out.push(pkt.clone());
            stats.doubled.fetch_add(1, Ordering::Relaxed);
        }
        out.push(pkt);
        out
    }
}

/// A receiver taking `source` would feed one of our own groups back into a loop out.
pub fn is_loop(source: Option<&str>, ours: &[Ipv4Addr]) -> bool {
    source.and_then(|s| s.trim().parse::<Ipv4Addr>().ok()).is_some_and(|g| ours.contains(&g))
}

/// Where a transmitter's audio comes from.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Source {
    /// An MXL engine ring (services::mxl).
    Engine,
    /// A receiver's fold-down ring (services::receivers).
    LoopOut,
}

/// 32-bit FNV-1a of the flow id (stable SSRC, SAP message id hash and SDP session id).
fn fnv(s: &str) -> u32 {
    s.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

/// SAP message id hash: the flow's hash with the version folded in, so a renamed
/// transmitter is a new announcement (odd multiplier: every version differs mod 2^16).
fn msg_hash(flow_id: &str, version: u32) -> u16 {
    ((fnv(flow_id) ^ version.wrapping_mul(0x9e37_79b1)) & 0xffff) as u16
}

/// A transmitter name as asked for: trimmed, no control characters, at most 64
/// characters. None (empty) means back to the default.
pub fn sanitize_name(raw: &str) -> Option<String> {
    let clean: String = raw.chars().filter(|c| !c.is_control()).collect();
    let name: String = clean.trim().chars().take(NAME_MAX).collect();
    let name = name.trim_end().to_string();
    (!name.is_empty()).then_some(name)
}

/// SDP (RFC 4566 + AES67 / RFC 7273 clock attributes) for one transmitter.
pub use wbs_net::refclk;

/// `tx_id` makes the session id; `flow` is the MXL flow named in i=.
#[allow(clippy::too_many_arguments)]
pub fn sdp(
    tx_id: &str,
    flow: &str,
    engine: Engine,
    name: &str,
    version: u32,
    group: Ipv4Addr,
    channels: usize,
    sample_rate: u32,
    frames: usize,
    refclk: &str,
    info: &SdpInfo,
) -> String {
    let host = host_v4();
    let sess = fnv(tx_id);
    let (port, ttl) = (port(), ttl());
    let ptime = ptime_text(frames, sample_rate);
    let by = match engine {
        Engine::Native => "AES67",
        Engine::Gst => "ipMXL-67-30-gst",
    };
    format!(
        "v=0\r\n\
         o=- {sess} {version} IN IP4 {host}\r\n\
         s={name}\r\n\
         i={session_i}\r\n\
         c=IN IP4 {group}/{ttl}\r\n\
         t=0 0\r\n\
         a=recvonly\r\n\
         {path}m=audio {port} RTP/AVP {PAYLOAD_TYPE}\r\n\
         i={media_i}\r\n\
         a=rtpmap:{PAYLOAD_TYPE} L24/{sample_rate}/{channels}\r\n\
         a=ptime:{ptime}\r\n\
         a=maxptime:{ptime}\r\n\
         a=source-filter: incl IN IP4 {group} {host}\r\n\
         a=ts-refclk:{refclk}\r\n\
         a=mediaclk:direct=0\r\n{chans}",
        session_i = info_line(if info.session.is_empty() { format!("Ward-Beck {by}") } else { info.session.clone() }),
        media_i = info_line(format!("{}MXL flow {flow} → Ward-Beck {by}", if info.routed_from.is_empty() { String::new() } else { format!("Routed from {} → ", info.routed_from) })),
        chans = info.channels,
        path = path_lines(&info.path, &format!("Sent as AES67 L24/{sample_rate}/{channels} ({by}), {ptime} ms packets, to {group}:{port} TTL {ttl}, as \"{name}\""), &format!("http://{host}:{}", wbs_common::port())),
    )
}

/// The signal path in the SDP (wbs_plugin::path): one `a=x-wbs-path:` line, the steps joined by " → ", then each
/// step on its own `a=x-wbs-step:<n>` line, a process's control under it as `a=x-wbs-control:<n> <url>` (the Tap's
/// API at `base`, http://<host>:<port>, that sets the process: a GET with its settings in the query). Session level,
/// before m=. Empty when nothing is known of the path.
pub fn path_lines(path: &[String], last: &str, base: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let steps: Vec<String> = path.iter().map(|p| path::sdp_text(p, 400)).chain(std::iter::once(path::sdp_text(last, 400))).collect();
    let mut out = format!("a=x-wbs-path:{}\r\n", path::sdp_text(&steps.join(" → "), 2000));
    for (k, st) in steps.iter().enumerate() {
        out.push_str(&format!("a=x-wbs-step:{} {st}\r\n", k + 1));
        if let Some(c) = path.get(k).and_then(|p| path::control_of(p)) {
            let c: String = c.chars().filter(|ch| !ch.is_control() && !ch.is_whitespace()).take(1000).collect();
            out.push_str(&format!("a=x-wbs-control:{} {base}{c}\r\n", k + 1));
        }
    }
    out
}

/// The path of the flow a transmitter sends, source first (wbs_plugin::path); a flow no application describes falls
/// back on what XTM says routes into it and the flow's own description.
pub fn flow_path(flow: &str) -> Vec<String> {
    path::chain_with(flow, &hop_of)
}

/// A flow's hop: the application's that makes it, with the Web Router's crosspoints onto it (POST routed_from) after.
fn hop_of(flow: &str) -> Option<path::Hop> {
    let from = routed().lock().unwrap().get(flow).cloned().unwrap_or_default();
    let mut h = path::hop(flow);
    if h.is_none() && from.is_empty() {
        let d = services::mxl().describe(flow).filter(|d| !d.source.is_empty())?;
        return Some(path::Hop::new().step(format!("Generated: {}", d.source)));
    }
    if !from.is_empty() {
        let mut r = h.take().unwrap_or_default();
        let x = ROUTER_OUTS.iter().position(|f| *f == flow).map(|k| format!(" MXL67-{}", k + 1)).unwrap_or_default();
        let step = format!("Web Router{x}: crosspoints from {}, summed", from.join(" + "));
        // the master: the router sums into the sound card the edge bridge then captures
        if flow == ENGINE_FLOWS[0] { r.steps.insert(0, step) } else { r.steps.push(step) }
        h = Some(r);
    }
    h
}

/// The router's outputs MXL67-1 … 6, in order.
const ROUTER_OUTS: [&str; 6] = [ENGINE_FLOWS[0], ENGINE_FLOWS[1], ENGINE_FLOWS[2], ENGINE_FLOWS[3], LOOP_OUTS[0].0, LOOP_OUTS[1].0];

/// What a transmitter's SDP says about its signal (i= lines and the per-channel block).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SdpInfo {
    /// Session i=: "Source: … · Playing: … · Line fault: …"
    pub session: String,
    /// What feeds the MXL flow ("Browser Tab, POD-33 REF 1"); empty: not known
    pub routed_from: String,
    /// a=Channel / a=label / a=track-name / a=i / a=synth-info lines, CRLF-ended
    pub channels: String,
    /// The signal path, source first (flow_path): a=x-wbs-path / a=x-wbs-step
    pub path: Vec<String>,
}

/// One SDP text field: no line breaks, at most 240 characters.
fn info_line(t: String) -> String {
    let t: String = t.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    t.trim().chars().take(240).collect()
}

/// The per-channel block for channels `first .. first+n` of a described flow, numbered from 01.
pub fn channel_lines(chans: &[services::ChannelDesc], first: usize, n: usize) -> String {
    let mut out = String::new();
    for (k, c) in chans.iter().skip(first).take(n).enumerate() {
        out.push_str(&format!(
            "a=Channel:{:02}\r\na=label:{}\r\na=track-name:{}\r\na=i:{}\r\n{}",
            k + 1,
            info_line(c.label.clone()),
            info_line(c.track.replace(' ', "_")),
            info_line(c.info.clone()),
            if c.params.is_empty() { String::new() } else { format!("a=synth-info:{}\r\n", info_line(c.params.clone())) }
        ));
    }
    out
}

/// SAP carries one datagram: past this the per-channel block stays on RTSP / the API only.
const SAP_SDP_MAX: usize = 1200;

/// The SDP SAP announces: the whole one, or without its channel block when that is too big.
fn sap_sdp(sdp: &str) -> std::borrow::Cow<'_, str> {
    if sdp.len() <= SAP_SDP_MAX {
        return sdp.into();
    }
    let s = sdp.find("a=Channel:").map(|i| &sdp[..i]).unwrap_or(sdp);
    if s.len() <= SAP_SDP_MAX {
        return s.into();
    }
    // still too big: the path's step lines go too (a=x-wbs-path keeps the whole path on one line)
    s.split_inclusive("\r\n").filter(|l| !l.starts_with("a=x-wbs-step:")).collect::<String>().into()
}

/// What XTM says feeds each MXL flow (POST /api/aes67 {"routed_from": {flow: [inputs]}}).
fn routed() -> &'static Mutex<std::collections::HashMap<String, Vec<String>>> {
    static R: OnceLock<Mutex<std::collections::HashMap<String, Vec<String>>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// The song the browser plays (MPRIS: "Artist - Title"), refreshed by the info watcher.
fn song() -> &'static Mutex<String> {
    static S: OnceLock<Mutex<String>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// The song now for anyone asking (services::aes67().song()): the watcher's, asked again when over 3 s old.
pub fn current_song() -> String {
    static AT: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let stale = AT.lock().unwrap().is_none_or(|t| t.elapsed() >= Duration::from_secs(3));
    if stale {
        *AT.lock().unwrap() = Some(std::time::Instant::now());
        let now = now_playing();
        *song().lock().unwrap() = now;
    }
    song().lock().unwrap().clone()
}

/// The SDP info for a transmitter of `flow` (channels first..first+n), its network quality `q`.
fn sdp_info(spec: &Spec, q: Quality) -> SdpInfo {
    let desc = services::mxl().describe(&spec.flow);
    let from = routed().lock().unwrap().get(&spec.flow).cloned().unwrap_or_default();
    let mut parts = vec![format!("Source: {}", desc.as_ref().map(|d| d.source.clone()).filter(|s| !s.is_empty()).or_else(|| rx8_source(&spec.flow)).unwrap_or_else(|| spec.label.clone()))];
    if from.iter().any(|f| f.to_ascii_lowercase().contains("browser") || f.to_ascii_lowercase().contains("tab")) {
        let sng = song().lock().unwrap().clone();
        if !sng.is_empty() {
            parts.push(format!("Playing: {sng}"));
        }
    }
    if let Some(f) = desc.as_ref().map(|d| d.fault.clone()).filter(|f| !f.is_empty()) {
        parts.push(format!("Line fault: {f}"));
    }
    if q != Quality::Good {
        parts.push(format!("Network: {}", q.name()));
    }
    SdpInfo {
        session: parts.join(" · "),
        routed_from: from.join(", "),
        channels: desc.map(|d| channel_lines(&d.channels, spec.ch_first, spec.channels)).unwrap_or_default(),
        path: {
            let mut p = flow_path(&spec.flow);
            if spec.ch_first > 0 || services::mxl().flow_info(&spec.flow).is_some_and(|f| f.channel_count > spec.channels) {
                p.push(format!("Channels {} - {} of it", spec.ch_first + 1, spec.ch_first + spec.channels));
            }
            p
        },
    }
}

/// An RX-8 transmitter's source (sdp-signal-info): "the AMS-81 fold-down of RX 3: <what it receives>".
fn rx8_source(flow: &str) -> Option<String> {
    let n = (0..RX8_OUTS).find(|&n| rx8_fold(n) == flow)?;
    let st = services::receivers().receivers_status();
    let point = &st[format!("rx{}", n + 1)]["point"];
    let what = point["label"].as_str().filter(|l| !l.is_empty()).or_else(|| point["ref"].as_str()).unwrap_or("nothing received");
    Some(format!("the AMS-81 fold-down of RX {}: {what}", n + 1))
}

/// The playing song from the session bus (MPRIS), the browser first: "Artist - Title".
fn now_playing() -> String {
    let t = Duration::from_secs(2);
    let Some(names) = wbs_common::run_cmd(&["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus", "--object-path", "/org/freedesktop/DBus", "--method", "org.freedesktop.DBus.ListNames"], t) else {
        return String::new();
    };
    let mut players: Vec<String> = names.split(['\'', ',']).map(str::trim).filter(|n| n.starts_with("org.mpris.MediaPlayer2.")).map(String::from).collect();
    players.sort_by_key(|n| !(n.contains("chrom") || n.contains("firefox") || n.contains("brave")));
    for p in players {
        let Some(out) = wbs_common::run_cmd(&["gdbus", "call", "--session", "--dest", &p, "--object-path", "/org/mpris/MediaPlayer2", "--method", "org.freedesktop.DBus.Properties.GetAll", "org.mpris.MediaPlayer2.Player"], t) else { continue };
        if !out.contains("'PlaybackStatus': <'Playing'>") {
            continue;
        }
        if let Some(s) = parse_mpris(&out) {
            return s;
        }
    }
    String::new()
}

/// "Artist - Title" out of a gdbus GetAll dump.
fn parse_mpris(out: &str) -> Option<String> {
    let grab = |key: &str| -> Option<String> {
        let i = out.find(key)? + key.len();
        let rest = &out[i..];
        let q = rest.find('\'')? + 1;
        let end = rest[q..].find('\'')?;
        Some(rest[q..q + end].to_string()).filter(|s| !s.is_empty())
    };
    let title = grab("'xesam:title': <")?;
    Some(match grab("'xesam:artist': <[") {
        Some(a) => format!("{a} - {title}"),
        None => title,
    })
}

/// SAP packet (RFC 2974): v1, IPv4 origin, no auth, application/sdp payload.
pub fn sap_packet(flow_id: &str, version: u32, sdp: &str, delete: bool) -> Vec<u8> {
    let mut p = Vec::with_capacity(24 + sdp.len());
    p.push(if delete { 0x24 } else { 0x20 }); // V=1, A=0, R=0, T=delete, E=0, C=0
    p.push(0); // auth length
    p.extend_from_slice(&msg_hash(flow_id, version).to_be_bytes());
    p.extend_from_slice(&host_v4().octets());
    p.extend_from_slice(b"application/sdp\0");
    p.extend_from_slice(sdp.as_bytes());
    p
}

/// Interleaved big-endian 24-bit samples (the RTP payload, and the GStreamer feed).
pub fn l24(frames: &[Vec<f32>]) -> Vec<u8> {
    let nch = frames.first().map(|f| f.len()).unwrap_or(0);
    let mut p = Vec::with_capacity(frames.len() * nch * 3);
    for fr in frames {
        for &s in fr {
            let v = (s.clamp(-1.0, 1.0) as f64 * 8_388_607.0).round() as i32;
            p.extend_from_slice(&v.to_be_bytes()[1..4]);
        }
    }
    p
}

/// RTP packet: 12-byte header + interleaved big-endian 24-bit samples.
pub fn rtp_packet(seq: u16, ts: u32, ssrc: u32, frames: &[Vec<f32>]) -> Vec<u8> {
    let nch = frames.first().map(|f| f.len()).unwrap_or(0);
    let mut p = Vec::with_capacity(12 + frames.len() * nch * 3);
    p.push(0x80); // V=2
    p.push(PAYLOAD_TYPE);
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(&ts.to_be_bytes());
    p.extend_from_slice(&ssrc.to_be_bytes());
    p.extend_from_slice(&l24(frames));
    p
}

fn multicast_socket() -> std::io::Result<Socket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_multicast_ttl_v4(ttl())?;
    s.set_multicast_loop_v4(true)?; // our own SAP listener and local receivers hear it
    let host = host_v4();
    if !host.is_loopback() {
        let _ = s.set_multicast_if_v4(&host);
    }
    // DSCP EF (46) for media, as AES67 recommends
    let _ = s.set_tos(46 << 2);
    Ok(s)
}

/// What a transmitter sends, fixed when it is made.
#[derive(Clone, Debug)]
struct Spec {
    /// Group index: group .index+1, RTSP by-id index+1.
    index: usize,
    /// Unique per transmitter (the key in POST /api/aes67): the flow id for the
    /// originals, "<flow>@125us" / "<flow>:1-8" for the wide ones, + ".gst" for twins.
    id: String,
    /// The MXL flow (or receiver fold-down) read.
    flow: String,
    label: String,
    ch_first: usize,
    channels: usize,
    sample_rate: u32,
    /// Frames per packet.
    frames: usize,
    source: Source,
    engine: Engine,
    /// A group of its own (the batch); None: group_for(index).
    group: Option<Ipv4Addr>,
}

impl Spec {
    /// The ipMXL-67-30-gst twin of a native transmitter.
    fn twin(&self) -> Spec {
        Spec {
            index: self.index + GST_OFFSET,
            id: format!("{}{GST_SUFFIX}", self.id),
            label: format!("{} (gst)", self.label),
            engine: Engine::Gst,
            ..self.clone()
        }
    }
}

struct Tx {
    spec: Spec,
    /// The SDP's s= (and the Bonjour instance name); label until renamed.
    name: String,
    /// SDP o= version: bumps on every rename.
    version: u32,
    /// Bonjour full name while registered.
    mdns: Option<String>,
    group: Ipv4Addr,
    /// Quality as a u8 (Quality::ALL index), read by the sender every packet.
    quality: Arc<AtomicU8>,
    impair: Arc<ImpairStats>,
    running: Arc<AtomicBool>,
    packets: Arc<AtomicU64>,
    underruns: Arc<AtomicU64>,
    trims: Arc<AtomicU64>,
    rate: Arc<AtomicU64>,
    started_at: Option<f64>,
    error: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
    /// The SDP info last announced (a change re-announces with a new version).
    info: SdpInfo,
    /// The SDP and signal path as GET /api/aes67 shows them, for two seconds (`described`).
    shown: Mutex<Option<Shown>>,
}

/// A transmitter's SDP and signal path text, made at `at` for this name, version and quality. Making them walks
/// every hop back to the sources (4 … 40 ms a transmitter); a hundred transmitters asked for by every poller
/// under the one state lock kept every other caller waiting seconds (XTM #4, the Windows smoke run).
struct Shown {
    at: Instant,
    key: (String, u32, u8),
    sdp: String,
    path: String,
}

/// How long a transmitter's shown SDP and path are kept.
const SHOWN_FOR: Duration = Duration::from_secs(2);

impl Tx {
    fn new(spec: Spec) -> Tx {
        Tx {
            name: spec.label.clone(),
            group: spec.group.unwrap_or_else(|| group_for(spec.index)),
            spec,
            version: 0,
            mdns: None,
            quality: Arc::new(AtomicU8::new(0)),
            impair: Arc::new(ImpairStats::default()),
            running: Arc::new(AtomicBool::new(false)),
            packets: Arc::new(AtomicU64::new(0)),
            underruns: Arc::new(AtomicU64::new(0)),
            trims: Arc::new(AtomicU64::new(0)),
            rate: Arc::new(AtomicU64::new(1.0f64.to_bits())),
            started_at: None,
            error: Arc::new(Mutex::new(None)),
            thread: None,
            info: SdpInfo::default(),
            shown: Mutex::new(None),
        }
    }

    /// The SDP and the signal path text (source to wire), made at most every two seconds for the same name, version
    /// and quality.
    fn described(&self) -> (String, String) {
        let q = self.quality.load(Ordering::Relaxed);
        let key = (self.name.clone(), self.version, q);
        let mut g = self.shown.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(sh) = g.as_ref().filter(|sh| sh.key == key && sh.at.elapsed() < SHOWN_FOR) {
            return (sh.sdp.clone(), sh.path.clone());
        }
        let s = &self.spec;
        let good = sdp_info(s, Quality::Good);
        let now = Quality::from_u8(q);
        let sdp = if now == Quality::Good { self.sdp_with(&good) } else { self.sdp_with(&sdp_info(s, now)) };
        let mut p = good.path;
        p.push(format!("Sent as AES67 to {}:{}", self.group, port()));
        let path = p.iter().map(|x| path::text_of(x)).collect::<Vec<_>>().join(" → ");
        *g = Some(Shown { at: Instant::now(), key, sdp: sdp.clone(), path: path.clone() });
        (sdp, path)
    }

    fn id(&self) -> &str {
        &self.spec.id
    }

    fn sdp(&self) -> String {
        let s = &self.spec;
        self.sdp_with(&sdp_info(s, Quality::from_u8(self.quality.load(Ordering::Relaxed))))
    }

    fn sdp_with(&self, info: &SdpInfo) -> String {
        let s = &self.spec;
        sdp(&s.id, &s.flow, s.engine, &self.name, self.version, self.group, s.channels, s.sample_rate, s.frames, &refclk(services::aoip().ptp_leader()), info)
    }

    fn json(&self) -> Value {
        let on = self.running.load(Ordering::Acquire);
        let s = &self.spec;
        let native = s.index % GST_OFFSET;
        let (sdp_text, path_text) = self.described();
        json!({
            "flow_id": s.id,
            "label": s.label,
            "loop_out": s.source == Source::LoopOut,
            "bit_spitter_set": native >= SPITTER_INDEX && s.group.is_none(),
            "batch": s.group.is_some(),
            "by_id": s.index + 1,
            "engine": s.engine.name(),
            "profile": "aes67",
            // The native transmitter this one mirrors (twins only).
            "mirror_of": (s.engine == Engine::Gst).then(|| s.id.trim_end_matches(GST_SUFFIX).to_string()),
            "source_flow": s.flow,
            "channel_first": s.ch_first,
            "quality": Quality::from_u8(self.quality.load(Ordering::Relaxed)).name(),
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
            "sdp": sdp_text,
            // the signal path, source to wire (wbs_plugin::path), the steps joined by " → "
            "path": path_text,
        })
    }
}

struct State {
    txs: Vec<Tx>,
    sap_thread: Option<JoinHandle<()>>,
}

/// Every transmitter: the natives in group order, then their ipMXL-67-30-gst twins.
fn specs() -> Vec<Spec> {
    let mxl = services::mxl();
    let spec = |index: usize, id: &str, flow: &str, label: String, ch_first: usize, channels: usize, sample_rate: u32, frames: usize, source: Source| Spec {
        index,
        id: id.to_string(),
        flow: flow.to_string(),
        label,
        ch_first,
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
    // The loop outs always exist (by-id 5 / 6); they send once their receiver has audio.
    for (k, (id, label)) in LOOP_OUTS.iter().enumerate() {
        v.push(spec(ENGINE_FLOWS.len() + k, id, id, label.to_string(), 0, 6, 48000, PTIME_FRAMES, Source::LoopOut));
    }
    // The Bit Spitter's own set: always listed (the flows are made when the engine starts).
    for (k, (n, id)) in SPITTER_FLOWS.iter().enumerate() {
        v.push(spec(SPITTER_INDEX + k, id, id, format!("Bit Spitter {n} ch"), 0, *n, 48000, PTIME_FRAMES, Source::Engine));
    }
    for (k, e) in SPITTER_EXTRA.iter().enumerate() {
        v.push(spec(EXTRA_INDEX + k, e.id, e.flow, e.label.to_string(), e.ch_first, e.channels, e.rate, e.frames, Source::Engine));
    }
    let twins: Vec<Spec> = v.iter().map(Spec::twin).collect();
    v.extend(twins);
    // The RX-8's stereo fold-downs: L / R of each receiver's AMS-81 (no twins)
    for n in 0..RX8_OUTS {
        let id = rx8_fold(n);
        v.push(spec(rx8_index(n), &id, &id, format!("RX {} fold-down", n + 1), 0, 2, 48000, PTIME_FRAMES, Source::LoopOut));
    }
    // The batch: its own groups, no twins.
    let host = host_v4();
    for (k, b) in BATCH.iter().enumerate() {
        let id = b.flow_id();
        v.push(Spec { group: Some(b.group(host)), ..spec(BATCH_INDEX + k, &id, &id, b.name.to_string(), 0, b.channels, b.rate, b.frames, Source::Engine) });
    }
    v
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State { txs: specs().into_iter().map(Tx::new).collect(), sap_thread: None }))
}

/// Every transmitter as a device of the plugin (GET /api/plugins): the MXL flow it sends, its group:port and SAP
/// name. Reads the state under its lock as it is (no adopting of new flows, no SDP made, no I/O).
pub fn devices() -> Vec<wbs_plugin::Device> {
    let st = state().lock().unwrap_or_else(|e| e.into_inner());
    let port = port();
    st.txs
        .iter()
        .map(|t| {
            let s = &t.spec;
            let on = t.running.load(Ordering::Acquire);
            wbs_plugin::Device {
                id: s.id.clone(),
                label: s.label.clone(),
                kind: "transmitter".into(),
                on,
                writes: Vec::new(),
                reads: vec![s.flow.clone()],
                endpoints: vec![format!("/api/aes67#{}", s.id)],
                extra: json!({
                    "group": t.group.to_string(), "port": port, "group_port": format!("{}:{port}", t.group),
                    "sap": t.name, "enabled": on, "engine": s.engine.name(), "by_id": s.index + 1,
                    "channels": s.channels, "channel_first": s.ch_first, "sample_rate": s.sample_rate,
                    "error": t.error.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                }),
            }
        })
        .collect()
}

/// "Ward-Beck Master Bus (Float32 Stereo)" -> "Master Bus".
fn short_label(l: &str) -> String {
    let l = l.strip_prefix("Ward-Beck ").unwrap_or(l);
    l.split(" (").next().unwrap_or(l).trim().to_string()
}

/// Make a transmitter for every on-demand flow that has none yet; refresh the channels / rate of one that is not
/// sending (a rack module took a wider source).
fn adopt(st: &mut State) {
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
        let h = fnv(&id) as usize % DYN_MAX;
        let index = match (ltc_slot(&id), router_slot(&id)) {
            (Some(k), _) if k < LTC_MAX => LTC_INDEX + k,
            (_, Some(k)) if k < ROUTER_MAX => ROUTER_INDEX + k,
            _ => match (0..DYN_MAX).map(|k| DYN_INDEX + (h + k) % DYN_MAX).find(|i| !taken.contains(i)) {
                Some(i) => i,
                None => continue,
            },
        };
        st.txs.push(Tx::new(Spec {
            index,
            id: id.clone(),
            flow: id.clone(),
            label: dyn_label(&f.label),
            ch_first: 0,
            channels: f.channel_count,
            sample_rate: f.sample_rate,
            frames,
            source: Source::Engine,
            engine: Engine::Native,
            group: None,
        }));
    }
}

/// "Ward-Beck Master Bus (Float32 5.1).Compressed" -> "Master Bus 5.1.Compressed": the format's words kept, its
/// brackets not.
pub fn dyn_label(l: &str) -> String {
    let l = l.strip_prefix("Ward-Beck ").unwrap_or(l).replace("Float32 ", "");
    l.replace(" (", " ").replace(')', "").trim().to_string()
}

/// GET /api/aes67
pub fn status() -> Value {
    let leader = services::aoip().ptp_leader();
    let mut st = state().lock().unwrap();
    adopt(&mut st);
    json!({
        // The PTP leader the SDPs name (ts-refclk), or null: no PTP heard.
        "ptp_leader": leader.map(|(gm, domain)| json!({"identity": gm.to_uppercase().replace(':', "-"), "domain": domain})),
        "sap_group": format!("{SAP_GROUP}:{SAP_PORT}"),
        "dry_run": dry_run(),
        // the install profile: why no transmitter may start now (the XTM keys show the yellow dot alarm), or null
        "refused": wbs_common::profile::refuse_transmit(),
        // announcing allowed now (SAP, Bonjour, RTSP): the install profile, WBS_DRY_RUN, WBS_AES67_SAP
        "announce": sap_on() && !no_bonjour(),
        "sap": sap_on(),
        // The RTSP responder Bonjour points at, or null: not started yet, dry run or no port.
        "rtsp_port": RTSP.get().copied().flatten(),
        // The ipMXL-67-30-gst streamer: is GStreamer here (the twins need it)?
        "ipmxl": services::ipmxl().status(),
        "transmitters": st.txs.iter().map(|t| t.json()).collect::<Vec<_>>(),
    })
}

/// A transmitter on holds the Tap awake (wbs_common::demand), so what it sends keeps flowing with no page open; the
/// house timecode's (wbs-ltc-*) excepted, its rings are always written. Never waits: None while the lock is busy.
pub fn holds_awake() -> Option<bool> {
    let st = state().try_lock().ok()?;
    Some(st.txs.iter().any(|t| t.running.load(Ordering::Acquire) && !t.spec.flow.starts_with("wbs-ltc")))
}

pub fn any_running() -> bool {
    state().lock().unwrap().txs.iter().any(|t| t.running.load(Ordering::Acquire))
}

/// Where a transmitter's packets go: a socket of its own, or an ipMXL-67-30-gst pipeline.
enum Wire {
    Native(Option<Socket>),
    Gst(GstWire),
}

/// The GStreamer leg: restarted when the quality mode changes (GOOD: GStreamer packs the
/// RTP; BAD / UGLY: the Tap packs and impairs, GStreamer sends), when the stamps are
/// re-anchored, and after a failure (5 s later, so a missing GStreamer is not hammered).
struct GstWire {
    pipe: Option<services::GstPipe>,
    stream: bool,
    retry_at: Instant,
}

/// Interleaved frames of `channels` taken from planar f32 LE (`nch` channels × `n`
/// frames) starting at channel `first`; channels the chunk lacks are silent.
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

struct Counters {
    running: Arc<AtomicBool>,
    packets: Arc<AtomicU64>,
    underruns: Arc<AtomicU64>,
    trims: Arc<AtomicU64>,
    rate: Arc<AtomicU64>,
    error: Arc<Mutex<Option<String>>>,
    quality: Arc<AtomicU8>,
    impair: Arc<ImpairStats>,
}

fn set_error(error: &Mutex<Option<String>>, msg: Option<String>) {
    *error.lock().unwrap() = msg;
}

/// The sender: paces one packet per packet time (1 ms, 125 µs, 1.088 ms …) from a queue
/// fed by the ring.
fn sender(spec: Spec, group: Ipv4Addr, c: Counters) {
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
    // A loop out starts unanchored (-1): its receiver may not be running yet.
    let mut cursor: i64 = match source {
        Source::Engine => fetch(-1, 256).map(|c| c.cursor).unwrap_or(0),
        Source::LoopOut => fetch(-1, 256).map(|c| c.cursor).unwrap_or(-1),
    };
    let ours = groups();
    let mut looped = false;
    let mut loop_check = Instant::now();
    // Queue limits in time, so every rate behaves alike: 40 ms pre-roll, 200 ms ceiling,
    // ±10 ms before a frame slips.
    let preroll = (sample_rate as usize * PREROLL_FRAMES / 48000).max(frames_pp * 2);
    let max_queue = sample_rate as usize * MAX_QUEUE_FRAMES / 48000;
    let band = sample_rate as f64 / 100.0;
    let nch = spec.channels.max(1);
    let mut queue: VecDeque<Vec<f32>> = VecDeque::with_capacity(max_queue * 2);
    let mut seq: u16 = (ssrc & 0xffff) as u16;
    // AES67 media clock: RTP timestamp = TAI x sample rate (mediaclk:direct=0), and the
    // packet rate is exactly that clock. A receiver plays each packet at its timestamp +
    // its link offset (Dante: 1-10 ms), so a stamp that lags the wire is dropped as late.
    // The ring's writer runs on its own clock (parec follows the sound card, 1-2 % off),
    // so the queue absorbs the difference by slipping single frames, never by moving the
    // packet rate or the timestamps.
    let media_now = || ((current_tai_ns() as u128 * sample_rate as u128 / 1_000_000_000) & 0xffff_ffff) as u32;
    let mut ts: u32 = 0;
    let mut primed = false;
    let target = preroll as f64;
    let mut fill = target;
    // Packet k leaves at t0 + k × frames / rate (exact, whatever the packet time).
    let mut t0 = Instant::now();
    let mut k: u64 = 0;
    let due = |t0: Instant, k: u64| t0 + Duration::from_nanos((k as u128 * frames_pp as u128 * 1_000_000_000 / sample_rate as u128) as u64);

    while running.load(Ordering::Acquire) && !wbs_common::is_shutting_down() {
        // Loop outs: never send while the receiver takes one of our own groups.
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
        // Drain whatever the ring has written since the last pass (planar f32 LE).
        let got = fetch(cursor, 4800);
        if got.is_none() && source == Source::LoopOut {
            cursor = -1; // receiver stopped: re-anchor on its next ring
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
                queue.extend(pick_frames(&chunk.payload, chunk.channels.max(1), n, spec.ch_first, nch));
            }
        }
        if queue.len() > max_queue {
            let drop = queue.len() - preroll;
            queue.drain(..drop);
            trims.fetch_add(1, Ordering::Relaxed);
        }
        if !primed {
            if queue.len() < preroll {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            primed = true;
            t0 = Instant::now();
            k = 0;
            ts = media_now(); // stamped at the first send, after the pre-roll
        }

        // Send every packet that is due (catches up after a late wake-up).
        let now = Instant::now();
        while due(t0, k) <= now {
            // Frame slip: writer fast -> skip one frame, writer slow -> repeat one.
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
            let q = Quality::from_u8(quality.load(Ordering::Relaxed));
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
                        g.pipe = None; // GOOD <-> BAD / UGLY: the other pipeline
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
                            bytes = l24(&frames);
                        }
                        // A loop out that would loop still feeds silence-free nothing: skip the write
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
            // Reported as rate_ppm: how far the writer's clock is from the media clock
            let factor = (1.0 + 0.5 * (fill - target) / target).clamp(0.9, 1.1);
            rate.store(factor.to_bits(), Ordering::Relaxed);
            k += 1;
            // Keep the stamps on TAI: re-anchor if the system clock was stepped or slewed
            // more than 10 ms away from the monotonic pacing clock.
            let drift = media_now().wrapping_sub(ts) as i32;
            if drift.unsigned_abs() as f64 > band {
                ts = media_now();
                if let Wire::Gst(g) = &mut wire {
                    // GStreamer counts its own stamps from the offset it started with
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

/// Set while the goodbyes go out (the profile turned announcing off): the SAP deletions pass the gate once.
static GOODBYE: AtomicBool = AtomicBool::new(false);

fn send_sap(flow_id: &str, version: u32, sdp: &str, delete: bool) {
    let goodbye = delete && GOODBYE.load(Ordering::SeqCst);
    if dry_run() || !(sap_on() || goodbye) {
        return;
    }
    if let Ok(s) = multicast_socket() {
        let dest = SockAddr::from(SocketAddrV4::new(SAP_GROUP, SAP_PORT));
        let _ = s.send_to(&sap_packet(flow_id, version, &sap_sdp(sdp), delete), &dest);
    }
}

/// Every 3 s: the browser's song, then each running transmitter's SDP info; one that changed
/// (routing, song, generator settings, line fault) withdraws its announcement and announces
/// the new SDP under a new version, like a rename.
fn ensure_info_watch() {
    static W: OnceLock<()> = OnceLock::new();
    W.get_or_init(|| {
        std::thread::Builder::new()
            .name("aes67-info".into())
            .spawn(|| loop {
                std::thread::sleep(Duration::from_secs(3));
                if wbs_common::is_shutting_down() {
                    return;
                }
                let any = state().lock().unwrap().txs.iter().any(|t| t.running.load(Ordering::Acquire));
                if !any {
                    continue;
                }
                let now = now_playing();
                *song().lock().unwrap() = now;
                let mut st = state().lock().unwrap();
                for t in st.txs.iter_mut().filter(|t| t.running.load(Ordering::Acquire)) {
                    let info = sdp_info(&t.spec, Quality::from_u8(t.quality.load(Ordering::Relaxed)));
                    if info == t.info {
                        continue;
                    }
                    send_sap(t.id(), t.version, &t.sdp_with(&t.info), true);
                    t.info = info;
                    t.version = t.version.wrapping_add(1);
                    send_sap(t.id(), t.version, &t.sdp(), false);
                    println!("[AES67] TX {} SDP info: {}", t.id(), t.info.session);
                }
            })
            .ok();
    });
}

/// One announcer for all running transmitters (RFC 2974 interval, simplified to 30 s).
fn ensure_sap_thread(st: &mut State) {
    if st.sap_thread.as_ref().map(|h| !h.is_finished()).unwrap_or(false) {
        return;
    }
    st.sap_thread = Some(std::thread::spawn(|| loop {
        let live: Vec<(String, u32, String)> = {
            let st = state().lock().unwrap();
            st.txs
                .iter()
                .filter(|t| t.running.load(Ordering::Acquire))
                .map(|t| (t.id().to_string(), t.version, t.sdp()))
                .collect()
        };
        if live.is_empty() || wbs_common::is_shutting_down() {
            return;
        }
        for (id, v, sdp) in &live {
            send_sap(id, *v, sdp, false);
        }
        let until = Instant::now() + SAP_INTERVAL;
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(250));
            if wbs_common::is_shutting_down() || !any_running() {
                return;
            }
        }
    }));
}

fn start_tx(st: &mut State, i: usize) {
    let t = &mut st.txs[i];
    if t.running.load(Ordering::Acquire) {
        return;
    }
    // the install profile's backstop: restores, autostart (WBS_AES67=all) and every other path end here
    if let Some(why) = wbs_common::profile::refuse_transmit() {
        *t.error.lock().unwrap() = Some(format!("refused by {why}"));
        return;
    }
    if let Some(h) = t.thread.take() {
        let _ = h.join();
    }
    *t.error.lock().unwrap() = None;
    t.packets.store(0, Ordering::Relaxed);
    t.underruns.store(0, Ordering::Relaxed);
    t.trims.store(0, Ordering::Relaxed);
    t.rate.store(1.0f64.to_bits(), Ordering::Relaxed);
    t.impair.reset();
    t.running.store(true, Ordering::Release);
    t.started_at = Some(wbs_common::now_f64());
    t.info = sdp_info(&t.spec, Quality::from_u8(t.quality.load(Ordering::Relaxed)));
    ensure_info_watch();
    let c = Counters {
        running: t.running.clone(),
        packets: t.packets.clone(),
        underruns: t.underruns.clone(),
        trims: t.trims.clone(),
        rate: t.rate.clone(),
        error: t.error.clone(),
        quality: t.quality.clone(),
        impair: t.impair.clone(),
    };
    let (spec, g) = (t.spec.clone(), t.group);
    t.thread = Some(std::thread::spawn(move || sender(spec, g, c)));
    let s = &t.spec;
    println!(
        "[AES67] TX {} -> {}:{} (L24/{}/{} {} ms, {})",
        s.id, t.group, port(), s.sample_rate, s.channels, ptime_text(s.frames, s.sample_rate), s.engine.name()
    );
    bonjour_register(t);
    // Announce now: the announcer's next round may be up to 30 s away (it is
    // already running for the other transmitters).
    let already = st.sap_thread.as_ref().is_some_and(|h| !h.is_finished());
    if already {
        let t = &st.txs[i];
        send_sap(t.id(), t.version, &t.sdp(), false);
    }
    ensure_sap_thread(st);
}

fn stop_tx(st: &mut State, i: usize) -> bool {
    let t = &mut st.txs[i];
    let was = t.running.swap(false, Ordering::AcqRel);
    if let Some(h) = t.thread.take() {
        let _ = h.join();
    }
    t.started_at = None;
    bonjour_unregister(t);
    if was {
        send_sap(t.id(), t.version, &t.sdp(), true);
        println!("[AES67] TX {} stopped", t.id());
    }
    was
}

/// Renames transmitter `i` (None: back to the default). A real change bumps the version;
/// a running transmitter withdraws its old SAP announcement, announces the new one now
/// and re-registers on Bonjour.
fn rename_tx(st: &mut State, i: usize, name: Option<String>) {
    let t = &mut st.txs[i];
    let name = name.unwrap_or_else(|| t.spec.label.clone());
    if name == t.name {
        return;
    }
    let on = t.running.load(Ordering::Acquire);
    if on {
        send_sap(t.id(), t.version, &t.sdp(), true);
        bonjour_unregister(t);
    }
    println!("[AES67] TX {} renamed {:?} -> {:?}", t.id(), t.name, name);
    t.name = name;
    t.version = t.version.wrapping_add(1);
    if on {
        send_sap(t.id(), t.version, &t.sdp(), false);
        bonjour_register(t);
    }
}

/// On / off a POST asks for: "enabled" if given, nothing for a rename alone (the console
/// renames on every routing change), else a toggle (a body with just flow_id).
fn wanted_on(enabled: Option<bool>, has_name: bool, running: bool) -> Option<bool> {
    match enabled {
        Some(b) => Some(b),
        None if has_name => None,
        None => Some(!running),
    }
}

/// Would this POST /api/aes67 body start a transmitter? (`all: true`, or a flow switched or toggled on.) Stops,
/// renames, quality and routed_from alone do not.
pub fn would_start(body: &serde_json::Map<String, Value>) -> bool {
    if let Some(all) = body.get("all").and_then(Value::as_bool) {
        return all;
    }
    let Some(id) = body.get("flow_id").and_then(Value::as_str) else { return false };
    let running = state().lock().unwrap().txs.iter().find(|t| t.id() == id).is_some_and(|t| t.running.load(Ordering::Acquire));
    let has_name = body.contains_key("name") || body.get("quality").is_some_and(|q| !q.is_null());
    wanted_on(body.get("enabled").and_then(Value::as_bool), has_name, running) == Some(true)
}

/// Would this POST /api/batch body switch the batch on?
pub fn batch_would_start(body: &serde_json::Map<String, Value>) -> bool {
    match body.get("active") {
        Some(Value::Bool(b)) => *b,
        None | Some(Value::Null) => body.get("quality").is_none_or(Value::is_null) && !services::mxl().batch_active(),
        Some(_) => false,
    }
}

/// POST /api/aes67  {"flow_id": "...", "enabled": true|false, "name": "...", "quality": "good|bad|ugly"}
/// or {"all": true|false}. With none of "enabled", "name" or "quality" the named transmitter toggles;
/// an empty (or null) name goes back to the default.
pub fn control(body: &serde_json::Map<String, Value>) -> Result<Value, String> {
    if let Some(m) = body.get("routed_from") {
        let m = m.as_object().ok_or("routed_from: {flow: [inputs]}")?;
        let mut r = routed().lock().unwrap();
        for (flow, v) in m {
            let list: Vec<String> = v
                .as_array()
                .ok_or("routed_from: each flow takes a list of inputs")?
                .iter()
                .filter_map(|x| x.as_str())
                .map(|x| info_line(x.to_string()).chars().take(64).collect())
                .filter(|x: &String| !x.is_empty())
                .take(16)
                .collect();
            r.insert(flow.clone(), list);
        }
        if !body.contains_key("flow_id") && !body.contains_key("all") {
            drop(r);
            return Ok(status());
        }
    }
    {
        let mut st = state().lock().unwrap();
        if let Some(all) = body.get("all").and_then(|v| v.as_bool()) {
            for i in 0..st.txs.len() {
                if all && st.txs[i].spec.group.is_some() {
                    continue; // the batch is switched on by /api/batch only (off: with the rest)
                }
                if all {
                    start_tx(&mut st, i);
                } else {
                    stop_tx(&mut st, i);
                }
            }
        } else {
            let id = body.get("flow_id").and_then(|v| v.as_str()).ok_or("flow_id or all required")?;
            if on_demand(id) {
                adopt(&mut st);
            }
            let i = st.txs.iter().position(|t| t.id() == id).ok_or_else(|| format!("unknown flow {id}"))?;
            let name = match body.get("name") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(Value::String(s)) => Some(sanitize_name(s)),
                Some(_) => return Err("name must be a string".into()),
            };
            let quality = match body.get("quality") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(Quality::parse(s).ok_or_else(|| format!("quality: {s} is not good | bad | ugly"))?),
                Some(_) => return Err("quality must be good | bad | ugly".into()),
            };
            let on = wanted_on(
                body.get("enabled").and_then(|v| v.as_bool()),
                name.is_some() || quality.is_some(),
                st.txs[i].running.load(Ordering::Acquire),
            );
            if let Some(q) = quality {
                let idx = Quality::ALL.iter().position(|x| *x == q).unwrap() as u8;
                if st.txs[i].quality.swap(idx, Ordering::AcqRel) != idx {
                    println!("[AES67] TX {} quality {}", st.txs[i].id(), q.name());
                }
            }
            if let Some(n) = name {
                rename_tx(&mut st, i, n);
            }
            match on {
                Some(true) => {
                    services::mxl().wake_generator(&st.txs[i].spec.flow.clone());
                    start_tx(&mut st, i)
                }
                Some(false) => {
                    stop_tx(&mut st, i);
                }
                None => {}
            }
        }
    }
    Ok(status())
}

/// GET /api/batch: the batch's synths (mxl) and its transmitters, in table order.
pub fn batch_status() -> Value {
    let st = state().lock().unwrap();
    let txs: Vec<&Tx> = st.txs.iter().filter(|t| t.spec.group.is_some()).collect();
    json!({
        "active": services::mxl().batch_active(),
        "running": txs.iter().any(|t| t.running.load(Ordering::Acquire)),
        "dry_run": dry_run(),
        "refused": wbs_common::profile::refuse_transmit(),
        "flows": txs.iter().map(|t| {
            let s = &t.spec;
            json!({
                "flow_id": s.id,
                "name": t.name,
                "multicast_ip": t.group.to_string(),
                "channels": s.channels,
                "sample_rate": s.sample_rate,
                "ptime_ms": ptime_text(s.frames, s.sample_rate).parse::<f64>().unwrap_or(1.0),
                "running": t.running.load(Ordering::Acquire),
                "packets": t.packets.load(Ordering::Relaxed),
                "quality": Quality::from_u8(t.quality.load(Ordering::Relaxed)).name(),
                "error": t.error.lock().unwrap().clone(),
            })
        }).collect::<Vec<_>>(),
    })
}

/// POST /api/batch  {"active": true|false, "quality": "good|bad|ugly"?}: every batch synth
/// and transmitter on (each announced on SAP at once) or off (SAP deletions); quality is
/// set on all of them. Without "active" it toggles (unless only quality is given).
pub fn batch_control(body: &serde_json::Map<String, Value>) -> Result<Value, String> {
    let quality = match body.get("quality") {
        None | Some(Value::Null) => None,
        Some(Value::String(q)) => Some(Quality::parse(q).ok_or_else(|| format!("quality: {q} is not good | bad | ugly"))?),
        Some(_) => return Err("quality must be good | bad | ugly".into()),
    };
    let on = match body.get("active") {
        None | Some(Value::Null) if quality.is_some() => None,
        None | Some(Value::Null) => Some(!services::mxl().batch_active()),
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err("active: true / false".into()),
    };
    // Synths first, so the transmitters' first packets have audio behind them.
    if on == Some(true) {
        services::mxl().set_batch(true);
    }
    {
        let mut st = state().lock().unwrap();
        for i in 0..st.txs.len() {
            if st.txs[i].spec.group.is_none() {
                continue;
            }
            if let Some(q) = quality {
                let idx = Quality::ALL.iter().position(|x| *x == q).unwrap() as u8;
                st.txs[i].quality.store(idx, Ordering::Release);
            }
            match on {
                Some(true) => start_tx(&mut st, i),
                Some(false) => {
                    stop_tx(&mut st, i);
                }
                None => {}
            }
        }
    }
    if on == Some(false) {
        services::mxl().set_batch(false);
    }
    Ok(batch_status())
}

/// The install profile changed live. Transmit off: every transmitter stops (SAP deletions as goodbyes when it was
/// announcing). Announce off with transmitters still allowed (an override): the running ones withdraw their SAP and
/// Bonjour records and stay on; announce on again: they announce again.
pub fn profile_changed(old: &wbs_common::profile::Gates, new: &wbs_common::profile::Gates) {
    let sap_final_off = std::env::var("WBS_AES67_SAP").map(|v| v.trim() == "0").unwrap_or(false);
    GOODBYE.store(old.announce && !sap_final_off, Ordering::SeqCst);
    if old.transmit && !new.transmit {
        let was = stop_all();
        wbs_log::info("AES67", &format!("transmit off by the profile: {} stopped", was.len()));
    } else if old.announce != new.announce {
        let mut st = state().lock().unwrap();
        for t in st.txs.iter_mut().filter(|t| t.running.load(Ordering::Acquire)) {
            if new.announce {
                send_sap(t.id(), t.version, &t.sdp(), false);
                bonjour_register(t);
            } else {
                send_sap(t.id(), t.version, &t.sdp(), true);
                bonjour_unregister(t);
            }
        }
    }
    GOODBYE.store(false, Ordering::SeqCst);
}

/// Stops every transmitter, sends SAP deletions and withdraws the Bonjour records.
/// Returns the labels that were live.
pub fn stop_all() -> Vec<String> {
    let mut st = state().lock().unwrap();
    let mut out = Vec::new();
    for i in 0..st.txs.len() {
        if stop_tx(&mut st, i) {
            out.push(format!("AES67 TX {}", st.txs[i].spec.label));
        }
    }
    out
}

// ---- Bonjour (RAVENNA) and the RTSP responder it points at ----

/// The mDNS responder, started with the first transmitter (None: dry run or no RTSP).
fn mdns() -> Option<&'static ServiceDaemon> {
    static D: OnceLock<Option<ServiceDaemon>> = OnceLock::new();
    // quiet (the profile): nothing made yet, so it can be once the profile allows it
    if no_bonjour() && D.get().is_none() {
        return None;
    }
    D.get_or_init(|| {
        rtsp_listening()?;
        match ServiceDaemon::new() {
            Ok(d) => Some(d),
            Err(e) => {
                wbs_log::warn("AES67", &format!("Bonjour off: mDNS responder: {e}"));
                None
            }
        }
    })
    .as_ref()
}

static RTSP: OnceLock<Option<u16>> = OnceLock::new();

/// The RTSP responder's port, binding it on first use (None: dry run or it can't bind).
fn rtsp_listening() -> Option<u16> {
    // quiet (the profile, a dry run): not bound, so it can be once the profile allows it
    if no_bonjour() && RTSP.get().is_none() {
        return None;
    }
    *RTSP.get_or_init(|| {
        let port = rtsp_port();
        match TcpListener::bind(("0.0.0.0", port)) {
            Ok(l) => {
                std::thread::spawn(move || {
                    for c in l.incoming().flatten() {
                        // quiet again (the profile changed live): the port stays bound, nobody is answered
                        if no_bonjour() {
                            continue;
                        }
                        std::thread::spawn(move || rtsp_conn(c));
                    }
                });
                println!("[AES67] RTSP on :{port} (Bonjour {MDNS_TYPE})");
                Some(port)
            }
            Err(e) => {
                wbs_log::warn("AES67", &format!("Bonjour off: RTSP :{port}: {e}"));
                None
            }
        }
    })
}

/// This machine's Bonjour host name: "<hostname>.local.".
fn mdns_host() -> String {
    let raw = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .or_else(|| {
            std::process::Command::new("hostname").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        })
        .unwrap_or_default();
    let h: String = raw
        .trim()
        .split('.')
        .next()
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let h = h.trim_matches('-');
    format!("{}.local.", if h.is_empty() { "ward-beck-tap" } else { h })
}

fn bonjour_register(t: &mut Tx) {
    let (Some(d), Some(port)) = (mdns(), rtsp_listening()) else { return };
    bonjour_unregister(t);
    let props = [("id", (t.spec.index + 1).to_string()), ("flow", t.spec.flow.clone()), ("engine", t.spec.engine.name().to_string())];
    match ServiceInfo::new(MDNS_TYPE, &t.name, &mdns_host(), host_v4().to_string(), port, &props[..]) {
        Ok(info) => {
            let full = info.get_fullname().to_string();
            match d.register(info) {
                Ok(()) => t.mdns = Some(full),
                Err(e) => wbs_log::warn("AES67", &format!("Bonjour {}: {e}", t.name)),
            }
        }
        Err(e) => wbs_log::warn("AES67", &format!("Bonjour {}: {e}", t.name)),
    }
}

fn bonjour_unregister(t: &mut Tx) {
    if let (Some(full), Some(d)) = (t.mdns.take(), mdns()) {
        // Wait briefly for the goodbye to go out (stop_all runs at shutdown).
        if let Ok(rx) = d.unregister(&full) {
            let _ = rx.recv_timeout(Duration::from_millis(500));
        }
    }
}

/// What an RTSP URL asks for.
#[derive(Debug, PartialEq)]
pub enum RtspTarget {
    ByName(String),
    /// 1-based: the router's MXL67-n (1 … 6), the Bit Spitter set 11 … 21, twins + 100.
    ById(usize),
}

#[derive(Debug, PartialEq)]
pub struct RtspRequest {
    pub method: String,
    pub url: String,
    pub cseq: Option<String>,
}

/// The request line and CSeq of one RTSP request (headers up to the blank line).
pub fn parse_rtsp_request(text: &str) -> Option<RtspRequest> {
    let mut lines = text.lines();
    let mut first = lines.next()?.split_whitespace();
    let (method, url, ver) = (first.next()?, first.next()?, first.next()?);
    if !ver.starts_with("RTSP/") {
        return None;
    }
    let cseq = lines
        .take_while(|l| !l.trim().is_empty())
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("cseq"))
        .map(|(_, v)| v.trim().to_string());
    Some(RtspRequest { method: method.to_ascii_uppercase(), url: url.to_string(), cseq })
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// rtsp://host:port/by-name/<url-encoded name> or /by-id/<n> (a bare path works too).
pub fn rtsp_target(url: &str) -> Option<RtspTarget> {
    let path = match url.split_once("://") {
        Some((_, rest)) => rest.find('/').map(|p| &rest[p..]).unwrap_or("/"),
        None => url,
    };
    let path = path.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
    if let Some(n) = path.strip_prefix("/by-name/") {
        let n = pct_decode(n);
        return (!n.is_empty()).then_some(RtspTarget::ByName(n));
    }
    let id: usize = path.strip_prefix("/by-id/")?.parse().ok()?;
    (id >= 1).then_some(RtspTarget::ById(id))
}

/// An RTSP/1.0 response; `sdp` makes it an application/sdp body.
pub fn rtsp_response(code: u16, reason: &str, cseq: Option<&str>, extra: &str, sdp: Option<&str>) -> String {
    let mut r = format!("RTSP/1.0 {code} {reason}\r\n");
    if let Some(c) = cseq {
        r += &format!("CSeq: {c}\r\n");
    }
    r += extra;
    match sdp {
        Some(b) => r += &format!("Content-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{b}", b.len()),
        None => r += "Content-Length: 0\r\n\r\n",
    }
    r
}

/// Answers one request; `lookup` gives the SDP of a running transmitter.
pub fn rtsp_reply(text: &str, lookup: impl Fn(&RtspTarget) -> Option<String>) -> String {
    let Some(req) = parse_rtsp_request(text) else {
        return rtsp_response(400, "Bad Request", None, "", None);
    };
    let cseq = req.cseq.as_deref();
    match req.method.as_str() {
        "OPTIONS" => rtsp_response(200, "OK", cseq, "Public: OPTIONS, DESCRIBE\r\n", None),
        "DESCRIBE" => match rtsp_target(&req.url).and_then(|t| lookup(&t)) {
            Some(sdp) => rtsp_response(200, "OK", cseq, &format!("Content-Base: {}/\r\n", req.url.trim_end_matches('/')), Some(&sdp)),
            None => rtsp_response(404, "Not Found", cseq, "", None),
        },
        _ => rtsp_response(404, "Not Found", cseq, "", None),
    }
}

/// The SDP of the running transmitter an RTSP URL names.
fn rtsp_lookup(t: &RtspTarget) -> Option<String> {
    let st = state().lock().unwrap();
    let tx = match t {
        RtspTarget::ById(n) => st.txs.iter().find(|x| x.spec.index + 1 == *n),
        RtspTarget::ByName(name) => st.txs.iter().find(|x| &x.name == name),
    }?;
    tx.running.load(Ordering::Acquire).then(|| tx.sdp())
}

/// One RTSP client: requests in turn until it hangs up (or goes quiet for 60 s).
fn rtsp_conn(c: TcpStream) {
    let _ = c.set_read_timeout(Some(Duration::from_secs(60)));
    let Ok(mut w) = c.try_clone() else { return };
    let mut r = BufReader::new(c);
    loop {
        let mut req = String::new();
        loop {
            let mut line = String::new();
            match r.read_line(&mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            if line.trim().is_empty() {
                if req.is_empty() {
                    continue; // stray blank line between requests
                }
                break;
            }
            req += &line;
            if req.len() > 8192 {
                return;
            }
        }
        // Requests we answer carry no body; skip one if a client sends it anyway.
        let body = req
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
            .and_then(|(_, v)| v.trim().parse::<usize>().ok())
            .unwrap_or(0);
        if body > 0 {
            let mut skip = vec![0u8; body.min(65536)];
            if std::io::Read::read_exact(&mut r, &mut skip).is_err() {
                return;
            }
        }
        if w.write_all(rtsp_reply(&req, rtsp_lookup).as_bytes()).is_err() {
            return;
        }
    }
}

/// WBS_AES67=all (or a comma list of flow ids) starts transmitters at launch ("all" leaves
/// the batch out: it is switched on by /api/batch, synths and all).
pub fn autostart() {
    let Ok(v) = std::env::var("WBS_AES67") else { return };
    let v = v.trim().to_string();
    if v.is_empty() || v == "0" {
        return;
    }
    let mut st = state().lock().unwrap();
    for i in 0..st.txs.len() {
        let id = st.txs[i].id().to_string();
        let batch = st.txs[i].spec.group.is_some();
        if (!batch && (v == "all" || v == "1")) || v.split(',').any(|x| x.trim() == id) {
            start_tx(&mut st, i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtp_header_and_l24() {
        let p = rtp_packet(0x1234, 0xdeadbeef, 0x01020304, &[vec![1.0, -1.0], vec![0.0, 0.5]]);
        assert_eq!(&p[..12], &[0x80, 96, 0x12, 0x34, 0xde, 0xad, 0xbe, 0xef, 1, 2, 3, 4]);
        assert_eq!(&p[12..18], &[0x7f, 0xff, 0xff, 0x80, 0x00, 0x01]);
        assert_eq!(&p[18..21], &[0, 0, 0]);
        assert_eq!(&p[21..24], &[0x40, 0x00, 0x00]);
        assert_eq!(p.len(), 12 + 2 * 2 * 3);
    }

    #[test]
    fn sap_header() {
        let p = sap_packet("f", 0, "v=0\r\n", false);
        assert_eq!(p[0], 0x20);
        assert_eq!(p[1], 0);
        assert!(p.windows(16).any(|w| w == b"application/sdp\0"));
        assert_eq!(sap_packet("f", 0, "", true)[0], 0x24);
        // read back with the shell library's SAP / SDP reader (wbs_sdp), never another application
        let (_, _, delete, text) = wbs_sdp::parse_sap(&sap_packet("f", 0, &sdp("f", "f", Engine::Native, "Master", 0, Ipv4Addr::new(239, 69, 1, 1), 2, 48000, 48, &refclk(None), &SdpInfo::default()), false)).unwrap();
        assert!(!delete);
        let f = wbs_sdp::facts(&text);
        assert_eq!(f.group.as_deref(), Some("239.69.1.1"));
        assert_eq!(f.port, Some(5004));
    }

    #[test]
    fn labels() {
        assert_eq!(short_label("Ward-Beck Master Bus (Float32 Stereo)"), "Master Bus");
    }

    #[test]
    fn sdp_name_and_version() {
        let s = sdp("wbs-flow-ref-tone", "wbs-flow-ref-tone", Engine::Native, "Studio A Tone", 3, Ipv4Addr::new(239, 69, 1, 2), 2, 48000, 48, &refclk(None), &SdpInfo::default());
        let line = |k: &str| s.lines().find(|l| l.starts_with(k)).unwrap().to_string();
        assert_eq!(line("s="), "s=Studio A Tone");
        assert_eq!(line("i="), "i=Ward-Beck AES67");
        assert!(s.contains("m=audio 5004 RTP/AVP 96\r\ni=MXL flow wbs-flow-ref-tone → Ward-Beck AES67\r\n"), "{s}");
        let o = line("o=");
        let o: Vec<&str> = o.split(' ').collect();
        assert_eq!(o[1], fnv("wbs-flow-ref-tone").to_string());
        assert_eq!(o[2], "3");
        assert!(s.contains("a=rtpmap:96 L24/48000/2\r\n"));
        assert!(s.contains("a=ptime:1\r\na=maxptime:1\r\n"));
    }

    #[test]
    fn wide_odd_rate_and_twin_sdps() {
        let s = sdp("wbs-flow-bit-spitter-16@125us.gst", "wbs-flow-bit-spitter-16", Engine::Gst, "BS", 0, Ipv4Addr::new(239, 69, 1, 116), 16, 48000, 6, &refclk(None), &SdpInfo::default());
        assert!(s.contains("i=Ward-Beck ipMXL-67-30-gst\r\n"), "{s}");
        assert!(s.contains("i=MXL flow wbs-flow-bit-spitter-16 → Ward-Beck ipMXL-67-30-gst\r\n"), "{s}");
        assert!(s.contains("a=rtpmap:96 L24/48000/16\r\na=ptime:0.125\r\na=maxptime:0.125\r\n"), "{s}");
        assert_eq!(ptime_text(48, 44100), "1.08844");
        assert_eq!(ptime_text(96, 88200), "1.08844");
        assert_eq!(ptime_text(96, 96000), "1");
    }

    #[test]
    fn every_packet_fits_the_mtu() {
        // AES67 / ST 2110-30: no IP fragments. 1500 - 20 IP - 8 UDP = 1472 for RTP.
        for e in SPITTER_EXTRA.iter() {
            assert!(12 + e.frames * e.channels * 3 <= 1472, "{}", e.id);
        }
        for (n, _) in SPITTER_FLOWS.iter().filter(|f| f.0 <= 8) {
            assert!(12 + PTIME_FRAMES * n * 3 <= 1472);
        }
    }

    #[test]
    fn channels_picked_from_planar() {
        // 3 channels x 2 frames, planar: c0 = [1, 2], c1 = [3, 4], c2 = [5, 6]
        let pl: Vec<u8> = [1f32, 2., 3., 4., 5., 6.].iter().flat_map(|v| v.to_le_bytes()).collect();
        assert_eq!(pick_frames(&pl, 3, 2, 1, 2), vec![vec![3., 5.], vec![4., 6.]]);
        assert_eq!(pick_frames(&pl, 3, 2, 2, 2), vec![vec![5., 0.], vec![6., 0.]], "missing channels are silent");
    }

    #[test]
    fn twins_mirror_every_native() {
        let v = specs();
        let natives: Vec<&Spec> = v.iter().filter(|s| s.engine == Engine::Native && s.group.is_none() && !(0..RX8_OUTS).map(rx8_index).any(|i| i == s.index)).collect(); // the RX-8's have no twins
        let twins: Vec<&Spec> = v.iter().filter(|s| s.engine == Engine::Gst).collect();
        assert_eq!(natives.len(), twins.len());
        for (n, t) in natives.iter().zip(&twins) {
            assert_eq!(t.index, n.index + GST_OFFSET);
            assert_eq!(t.id, format!("{}.gst", n.id));
            assert_eq!((t.flow.as_str(), t.channels, t.sample_rate, t.frames), (n.flow.as_str(), n.channels, n.sample_rate, n.frames));
            assert_eq!(t.label, format!("{} (gst)", n.label));
        }
        let ids: std::collections::HashSet<&str> = v.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids.len(), v.len(), "transmitter ids are unique");
        let idx: std::collections::HashSet<usize> = v.iter().map(|s| s.index).collect();
        assert_eq!(idx.len(), v.len(), "groups are unique");
    }

    #[test]
    fn sap_hash_follows_version() {
        let h = |p: Vec<u8>| u16::from_be_bytes([p[2], p[3]]);
        let v0 = h(sap_packet("f", 0, "", false));
        assert_eq!(v0, (fnv("f") & 0xffff) as u16); // version 0: as before
        let mut seen = std::collections::HashSet::new();
        for v in 0..1000 {
            assert!(seen.insert(h(sap_packet("f", v, "", false))));
        }
        assert_eq!(h(sap_packet("f", 7, "", true)), h(sap_packet("f", 7, "x", false)));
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
        let r = parse_rtsp_request("DESCRIBE rtsp://10.0.0.5:9010/by-name/Studio%20A%20Tone RTSP/1.0\r\ncseq: 7\r\nAccept: application/sdp\r\n\r\n").unwrap();
        assert_eq!(r.method, "DESCRIBE");
        assert_eq!(r.cseq.as_deref(), Some("7"));
        assert_eq!(rtsp_target(&r.url), Some(RtspTarget::ByName("Studio A Tone".into())));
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
        let look = |t: &RtspTarget| (t == &RtspTarget::ById(2)).then(|| sdp.to_string());
        let ok = rtsp_reply("DESCRIBE rtsp://h:9010/by-id/2 RTSP/1.0\r\nCSeq: 3\r\n", look);
        assert!(ok.starts_with("RTSP/1.0 200 OK\r\nCSeq: 3\r\n"));
        assert!(ok.contains("Content-Type: application/sdp\r\n"));
        assert!(ok.contains(&format!("Content-Length: {}\r\n", sdp.len())));
        assert!(ok.ends_with(&format!("\r\n\r\n{sdp}")));
        let none = rtsp_reply("DESCRIBE rtsp://h:9010/by-id/4 RTSP/1.0\r\nCSeq: 4\r\n", look);
        assert!(none.starts_with("RTSP/1.0 404 Not Found\r\nCSeq: 4\r\n"));
        let opt = rtsp_reply("OPTIONS * RTSP/1.0\r\nCSeq: 1\r\n", look);
        assert!(opt.starts_with("RTSP/1.0 200 OK\r\nCSeq: 1\r\n") && opt.contains("Public: OPTIONS, DESCRIBE"));
        assert!(rtsp_reply("SETUP rtsp://h/by-id/2 RTSP/1.0\r\nCSeq: 5\r\n", look).starts_with("RTSP/1.0 404"));
    }

    #[test]
    fn rename_never_toggles() {
        assert_eq!(wanted_on(None, true, true), None);
        assert_eq!(wanted_on(None, true, false), None);
        assert_eq!(wanted_on(None, false, true), Some(false)); // just flow_id: toggle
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
    fn loop_outs() {
        assert_eq!(LOOP_OUTS.map(|l| l.0), ["wbs-network-ams81", "wbs-moip-ams81"]);
        let g = super::groups();
        let native: Vec<u8> = [1, 2, 3, 4, 5, 6].into_iter().chain(11..=22).collect();
        let want: Vec<u8> = native.iter().copied().chain(native.iter().map(|n| n + 100)).collect();
        assert_eq!(g.iter().take(want.len()).map(|x| x.octets()[3]).collect::<Vec<_>>(), want);
        assert_eq!(g.len(), want.len() + BATCH.len() + RX8_OUTS + DYN_MAX + LTC_MAX + ROUTER_MAX, "then the batch's own groups, the RX-8's, the on-demand ones, the LTC's, the router's");
        let rx8 = &g[want.len() + BATCH.len()..want.len() + BATCH.len() + RX8_OUTS];
        assert_eq!(rx8.iter().map(|x| x.octets()[3]).collect::<Vec<_>>(), (23..=30).chain(45..=52).collect::<Vec<u8>>(), "the fold-downs .23 … .30, .45 … .52");
        assert_eq!((rx8_fold(7), rx8_fold(15)), ("wbs-rx8-ams81".to_string(), "wbs-rx16-ams81".to_string()));
        assert_eq!(g[g.len() - ROUTER_MAX - LTC_MAX - 1].octets()[3], 100);
        assert_eq!(g[g.len() - ROUTER_MAX - 1].octets()[3], 182, "the LTC generators .161 … .182");
        assert_eq!(g.last().unwrap().octets()[3], 202, "the router's outputs .191 … .202");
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
        assert_eq!(group_for(2).octets()[3], 3);
    }

    #[test]
    fn batch_has_its_own_groups() {
        let v = specs();
        let b: Vec<&Spec> = v.iter().filter(|s| s.group.is_some()).collect();
        assert_eq!(b.len(), BATCH.len());
        assert!(b.iter().all(|s| s.engine == Engine::Native && s.index >= BATCH_INDEX && s.index < GST_OFFSET));
        assert_eq!(b[0].id, "wbs-flow-batch-239-255");
        assert_eq!(b[0].index + 1, 31, "by-id 31");
        let ours = super::groups();
        for s in &b {
            let g = s.group.unwrap();
            assert!(ours.contains(&g), "{g} in groups()");
            assert!(g.octets()[0] >= 224 && g.octets()[0] <= 239, "{g}");
            assert!(12 + s.frames * s.channels * 3 <= 1472, "{}", s.id);
            let t = Tx::new((*s).clone());
            assert_eq!(t.group, g);
            assert!(t.sdp().contains(&format!("c=IN IP4 {g}/")), "SDP names its own group");
        }
        let all: std::collections::HashSet<Ipv4Addr> = ours.iter().copied().collect();
        assert_eq!(all.len(), ours.len(), "no batch group repeats one of ours");
        assert_eq!(ptime_text(6, 48000), "0.125");
        assert_eq!(ptime_text(16, 48000), "0.33333");
        assert_eq!(ptime_text(192, 48000), "4");
    }

    #[test]
    fn bit_spitter_set() {
        assert_eq!(SPITTER_FLOWS.map(|f| f.0), [1, 2, 4, 8, 16]);
        assert_eq!(group_for(SPITTER_INDEX).octets()[3], 11);
        assert_eq!(group_for(SPITTER_INDEX + 4).octets()[3], 15);
    }

    #[test]
    fn quality_names() {
        assert_eq!(Quality::parse(" UGLY"), Some(Quality::Ugly));
        assert_eq!(Quality::parse("bad"), Some(Quality::Bad));
        assert_eq!(Quality::parse("fine"), None);
        assert_eq!(Quality::ALL.map(|q| q.name()), ["good", "bad", "ugly"]);
    }

    /// Run `n` packets (seq in the header) through an impairment; what came out, in order.
    fn wire(q: Quality, n: u16) -> (Vec<Vec<u8>>, ImpairStats) {
        let stats = ImpairStats::default();
        let mut net = Impairment::new(0x5eed);
        let mut out = Vec::new();
        for s in 0..n {
            out.extend(net.step(q, rtp_packet(s, s as u32 * 48, 1, &vec![vec![0.25f32, -0.25]; 48]), &stats));
        }
        (out, stats)
    }

    #[test]
    fn good_is_untouched() {
        let (out, st) = wire(Quality::Good, 5000);
        assert_eq!(out.len(), 5000);
        assert!(out.iter().enumerate().all(|(i, p)| u16::from_be_bytes([p[2], p[3]]) == i as u16));
        assert_eq!(st.json(), json!({"lost": 0, "late": 0, "reordered": 0, "doubled": 0, "bad_timestamp": 0, "damaged": 0}));
    }

    #[test]
    fn bad_and_ugly_break_the_flow() {
        let (bad, b) = wire(Quality::Bad, 20000);
        let (ugly, u) = wire(Quality::Ugly, 20000);
        let g = |a: &AtomicU64| a.load(Ordering::Relaxed);
        for (name, st) in [("bad", &b), ("ugly", &u)] {
            assert!(g(&st.lost) > 0 && g(&st.late) > 0 && g(&st.reordered) > 0 && g(&st.doubled) > 0, "{name}: {}", st.json());
        }
        assert_eq!((g(&b.bad_timestamp), g(&b.damaged)), (0, 0), "BAD keeps stamps and payloads");
        assert!(g(&u.bad_timestamp) > 0 && g(&u.damaged) > 0, "UGLY: {}", u.json());
        assert!(g(&u.lost) > 5 * g(&b.lost), "UGLY loses far more: {} vs {}", g(&u.lost), g(&b.lost));
        // Out of order: some packet arrives after a later one
        let seqs = |v: &[Vec<u8>]| v.iter().map(|p| u16::from_be_bytes([p[2], p[3]])).collect::<Vec<_>>();
        for (name, v) in [("bad", seqs(&bad)), ("ugly", seqs(&ugly))] {
            assert!(v.windows(2).any(|w| w[1] < w[0]), "{name}: something out of order");
            assert!(v.windows(2).any(|w| w[1] == w[0]), "{name}: something doubled");
        }
    }
}

#[cfg(test)]
mod info_tests {
    use super::*;
    use wbs_plugin::services::ChannelDesc;

    #[test]
    fn control_url_under_its_step() {
        let eq = path::Hop::new().step("M462B.2 Parametric EQ IN: LF GAIN +3 dB").control("/api/racks/M462B.2?on=true&lf_gain_db=3");
        let p = vec!["MXL flow a".to_string(), eq.steps[0].clone(), "MXL flow b".to_string()];
        let s = path_lines(&p, "Sent", "http://10.0.0.5:8467");
        assert!(s.contains("a=x-wbs-step:2 M462B.2 Parametric EQ IN: LF GAIN +3 dB\r\na=x-wbs-control:2 http://10.0.0.5:8467/api/racks/M462B.2?on=true&lf_gain_db=3\r\na=x-wbs-step:3 MXL flow b"), "{s}");
        assert!(!s.contains('\u{1F}') && s.contains("a=x-wbs-path:MXL flow a → M462B.2 Parametric EQ IN: LF GAIN +3 dB → MXL flow b → Sent"), "{s}");
    }

    #[test]
    fn i_lines_and_channel_block() {
        let ch = |l: &str| ChannelDesc { label: l.into(), track: format!("{l} X"), info: format!("{l} sweep"), params: "Pattern=sweep".into() };
        let info = SdpInfo {
            session: "Source: ABS-1 · Playing: Zara Larsson - Midnight Sun · Line fault: Clean".into(),
            routed_from: "Browser Tab".into(),
            channels: channel_lines(&[ch("AES 1/2 A"), ch("AES 1/2 B"), ch("AES 3/4 A")], 1, 2),
            path: vec!["Received: sound card hw:1 inputs 1-2".into(), "Router input 1".into(), "MXL flow wbs-flow-x".into()],
        };
        let s = sdp("f", "wbs-flow-x", Engine::Native, "N", 0, Ipv4Addr::new(239, 69, 1, 1), 2, 48000, 48, &refclk(None), &info);
        assert!(s.contains("\r\ni=Source: ABS-1 · Playing: Zara Larsson - Midnight Sun · Line fault: Clean\r\nc="), "{s}");
        assert!(s.contains("m=audio 5004 RTP/AVP 96\r\ni=Routed from Browser Tab → MXL flow wbs-flow-x → Ward-Beck AES67\r\na=rtpmap"), "{s}");
        // channels 2..3 of the flow, renumbered from 01
        assert!(s.contains("a=Channel:01\r\na=label:AES 1/2 B\r\na=track-name:AES_1/2_B_X\r\na=i:AES 1/2 B sweep\r\na=synth-info:Pattern=sweep\r\na=Channel:02\r\na=label:AES 3/4 A"), "{s}");
        assert!(!s.contains("a=Channel:03"));
        assert!(s.ends_with("\r\n"));
        // the signal path, session level (before m=), one line then a line a step
        assert!(s.contains("a=recvonly\r\na=x-wbs-path:Received: sound card hw:1 inputs 1-2 → Router input 1 → MXL flow wbs-flow-x → Sent as AES67 L24/48000/2"), "{s}");
        assert!(s.contains("a=x-wbs-step:1 Received: sound card hw:1 inputs 1-2\r\na=x-wbs-step:2 Router input 1\r\na=x-wbs-step:3 MXL flow wbs-flow-x\r\na=x-wbs-step:4 Sent as AES67"), "{s}");
        assert!(s.find("a=x-wbs-step:4").unwrap() < s.find("m=audio").unwrap());
        // still parses as an AES67 stream
        assert_eq!(wbs_sdp::facts(&s).channels, Some(2), "{s}");
    }

    #[test]
    fn sap_drops_a_big_channel_block() {
        let small = "v=0\r\na=Channel:01\r\n";
        assert_eq!(sap_sdp(small), small);
        let big = format!("v=0\r\nm=audio\r\n{}", "a=Channel:01\r\na=i:xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\r\n".repeat(30));
        assert_eq!(sap_sdp(&big), "v=0\r\nm=audio\r\n");
        // still too big without it: the step lines go, the one-line path stays
        let steps = format!("v=0\r\na=x-wbs-path:a → b\r\n{}m=audio\r\n", "a=x-wbs-step:1 xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\r\n".repeat(20));
        assert_eq!(sap_sdp(&steps), "v=0\r\na=x-wbs-path:a → b\r\nm=audio\r\n");
    }

    #[test]
    fn mpris_and_text() {
        let dump = "({'CanPlay': <true>, 'Metadata': <{'mpris:length': <int64 1>, 'xesam:album': <'Midnight Sun'>, 'xesam:artist': <['Zara Larsson']>, 'xesam:title': <'Midnight Sun'>}>, 'PlaybackStatus': <'Playing'>},)";
        assert_eq!(parse_mpris(dump).as_deref(), Some("Zara Larsson - Midnight Sun"));
        assert_eq!(parse_mpris("({'Metadata': <{'xesam:title': <'Only'>}>},)").as_deref(), Some("Only"));
        assert_eq!(info_line("a\r\nb".into()), "a  b");
    }

    #[test]
    fn on_demand_transmitters() {
        assert!(on_demand("wbs-rack-m466-2") && on_demand("wbs-pod-pod16-2") && on_demand("wbs-flow-8ch-id"));
        assert!(on_demand("wbs-premix-master-a") && on_demand("wbs-faders-sub"));
        assert_eq!((ltc_slot("wbs-ltc-24-utc"), ltc_slot("wbs-ltc-29df-computer"), ltc_slot("wbs-ltc-100-offset")), (Some(0), Some(7), Some(20)));
        assert!(!on_demand("wbs-flow-master-stereo") && !on_demand("wbs-flow-bit-spitter-8"));
        assert_eq!(frames_for(2, 48000), 48);
        assert_eq!(dyn_label("Ward-Beck Master Bus (Float32 Stereo).Compressed"), "Master Bus Stereo.Compressed");
        assert_eq!(dyn_label("Ward-Beck Master Bus (Float32 5.1)"), "Master Bus 5.1");
        assert_eq!(dyn_label("WBS-Signal-Tap.Filtered"), "WBS-Signal-Tap.Filtered");
        assert_eq!(frames_for(64, 48000), 6);
        assert!(64 * frames_for(64, 48000) * 3 + 12 < 1500);
    }
}
