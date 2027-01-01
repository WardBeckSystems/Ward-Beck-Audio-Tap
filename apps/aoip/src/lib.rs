// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The AoIP listener: SAP (Session Announcement Protocol) / SDP (Session Description Protocol), PTP (v1 / v2) and SIP multicast listeners, and PTP (Precision Time Protocol) over MQTT (Message Queuing Telemetry Transport). This crate is the
//! port of aoip_listener.py.
//!
//! Why: the XTM (Ward-Beck XTM console) must show which AES67 / RAVENNA (RAVENNA audio-over-IP technology) / Dante streams, PTP clocks and SIP devices are on the network.
//! The receivers find a stream by its SAP announcement, and each AES67 transmitter names the PTP leader in its SDP.
//!
//! CONTRACT: keep the pub signatures of this file. The parsers can be pub for the tests.
//!
//! The listener joins the real multicast groups of the Audio-over-IP networks and decodes what it receives:
//! - SAP / SDP (RFC 2974 / RFC 4566): 239.255.255.255:9875, 224.2.127.254:9875 (AES67, RAVENNA, Dante in AES67
//!   mode).
//! - PTP: 224.0.1.129 UDP (User Datagram Protocol) 319 (event) and 320 (general).
//!   - PTPv2 / IEEE 1588-2008 (AES67, RAVENNA, Dante AES67 mode).
//!   - PTPv1 / IEEE 1588-2002 (Dante native clocking).
//! - SIP: 224.0.1.75:5060 (sip.mcast.net).
//!
//! The listener makes no data. When a socket cannot bind or join, the listener gives listening=false, the error
//! text and an empty list.
//!
//! PTP comes from the built-in APK (APK.audio (the two-rack APK.audio layout and site)) PTP sniffer (crate apkaudio-ptp, submodule PTP/). It listens only: PTPv1 and
//! PTPv2 on UDP 319/320, and gPTP on raw Ethernet. It needs cap_net_bind_service and cap_net_raw on this binary.
//! Without them, the snapshot has a `fix` prompt. AOIP_PTP_MODE=mqtt reads the topic of the apk-ptp container.
//! AOIP_PTP_MODE=sockets uses the old built-in 319/320 listener.
//!
//! Environment:
//! - AOIP_IFACE: an optional IPv4 address of the interface to join on. The default joins on each interface and
//!   shows 0.0.0.0.
//! - AOIP_PTP_MODE: "apk" (default, the built-in sniffer), "mqtt" or "sockets".
//! - MQTT_HOST / MQTT_PORT: the broker of the passive PTP source (127.0.0.1:1883).
//! - AOIP_PTP_TOPIC: the topic to read (APK.audio/System/Gui/Discovered/ptp).
//!
//! This file holds the constants, the configuration, the start of the listeners, the PTP leader and the snapshot.
//! Other files:
//! - registry.rs: what the listeners heard (`Registry`) and its snapshot.
//! - listen.rs: the multicast sockets and the receive threads (SAP, SIP, PTP sockets mode).
//! - sap.rs: the SAP and SDP parsers.
//! - inflate: the zlib decoder of compressed SAP payloads (now utils/sdp, shared with Discovery).
//! - ptp.rs: the PTPv1 / PTPv2 wire parsers.
//! - ptp_rows.rs: the discovery rows of a PTP source to the clocks contract.
//! - ptp_apk.rs: the built-in APK PTP sniffer.
//! - ptp_mqtt.rs: the passive PTP source over MQTT.
//! - sip.rs: the SIP parser.
//! - plugin.rs: the plugin that connects the crate to the Tap host.

/// The zlib decoder, shared with Discovery (utils/sdp).
pub(crate) use wbs_sdp::inflate;
mod listen;
pub mod plugin;
mod ptp;
mod flow_clock;
mod node_clock;
mod ptp_announced;
mod ptp_apk;
mod ptp_capture;
mod ptp_mqtt;
mod ptp_rows;
mod registry;
mod sap;
mod sip;
pub use plugin::plug;
pub use ptp::parse_ptp;
pub use node_clock::{report as clock_report, status as clock_status, LOCK_LIMIT_NANOSECONDS};
pub use ptp_apk::{apk_fix, apk_rows, ptp_events, ptp_offset};
pub use ptp_rows::parse_ptp_discovery;
pub use registry::Registry;
pub use sap::{parse_sap, parse_sdp};
pub use sip::parse_sip;

use listen::{run_listener, Kind};
use ptp_apk::run_ptp_apk;
use ptp_mqtt::run_ptp_mqtt;
use registry::registry;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use wbs_common::now_seconds;

/// The SAP multicast groups and port. Why: AES67, RAVENNA and Dante (AES67 mode) announce their streams here.
pub const SAP_GROUPS: [(&str, u16); 2] = [("239.255.255.255", 9875), ("224.2.127.254", 9875)];
/// The PTP multicast group. Why: the sockets mode joins it.
pub const PTP_GROUP: &str = "224.0.1.129";
/// The PTP ports: 319 (event) and 320 (general). Why: the sockets mode binds both.
pub const PTP_PORTS: [u16; 2] = [319, 320];
/// The SIP multicast group and port (sip.mcast.net). Why: SIP devices announce themselves here.
pub const SIP_GROUP: (&str, u16) = ("224.0.1.75", 5060);

/// The age in seconds after which a SAP session leaves the list. Why: a sender that stops does not always send a
/// deletion.
pub const SAP_EXPIRY_SECONDS: f64 = 300.0;
/// The age in seconds after which a PTP clock leaves the list (sockets mode). Why: a clock that stops sends nothing.
pub const PTP_EXPIRY_SECONDS: f64 = 30.0;
/// The maximum number of SIP entries. Why: the oldest entries go, so that the list does not grow without limit.
pub const SIP_MAXIMUM_ENTRIES: usize = 50;

/// The maximum number of SAP sessions, and of those from one sender. Why: any host on the network can announce
/// sessions, and one host must not fill the list.
pub const SAP_MAXIMUM_SESSIONS: usize = 1024;
pub const SAP_MAXIMUM_SESSIONS_PER_SOURCE: usize = 512;
/// The maximum number of PTP clocks (each PTP source). Why: any host on the network can send PTP with new identities.
pub const PTP_MAXIMUM_CLOCKS: usize = 512;
/// The SAP packets that one sender can send at one time, and then each second. Why: a sender of 512 sessions every 30
/// seconds needs about 17 packets each second.
pub const SAP_SOURCE_BURST: u32 = 512;
pub const SAP_SOURCE_PER_SECOND: u32 = 64;
/// The PTP messages that one sender can send at one time, and then each second. Why: a leader that answers hundreds of
/// followers sends some thousands each second.
pub const PTP_SOURCE_BURST: u32 = 8000;
pub const PTP_SOURCE_PER_SECOND: u32 = 4000;

/// A function that gives the IPs of the Dante devices. Why: the NMOS (Networked Media Open Specifications) service knows them; this crate does not.
type Provider = Box<dyn Fn() -> Vec<String> + Send + Sync>;

/// The configuration from the environment, read one time (as the module globals of the Python port).
///
/// Why: the PTP source and the MQTT broker do not change while the Tap runs.
struct Configuration {
    ptp_mode: String,
    mqtt_host: String,
    mqtt_port: u16,
    ptp_topic: String,
}

/// Gives the configuration. Reads the environment at the first call. Why: each PTP source and the snapshot read it.
pub(crate) fn configuration() -> &'static Configuration {
    static CONFIGURATION: OnceLock<Configuration> = OnceLock::new();
    CONFIGURATION.get_or_init(|| Configuration {
        ptp_mode: std::env::var("AOIP_PTP_MODE").unwrap_or_else(|_| "apk".into()).trim().to_lowercase(),
        mqtt_host: std::env::var("MQTT_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
        mqtt_port: std::env::var("MQTT_PORT").ok().and_then(|value| value.trim().parse::<i64>().ok()).map(|value| value as u16).unwrap_or(1883),
        ptp_topic: std::env::var("AOIP_PTP_TOPIC").unwrap_or_else(|_| "APK.audio/System/Gui/Discovered/ptp".into()),
    })
}

/// Gives true when AOIP_PTP_MODE=sockets. Why: `start` then opens the PTP sockets, and the registry snapshots them.
pub(crate) fn sockets_mode() -> bool {
    configuration().ptp_mode == "sockets"
}

/// Gives true when the built-in APK sniffer is the PTP source (the default).
///
/// Why: `start` starts the sniffer, and the snapshot shows its fix prompt and events.
pub(crate) fn apk_mode() -> bool {
    !matches!(configuration().ptp_mode.as_str(), "sockets" | "mqtt")
}

/// Gives AOIP_IFACE, or "0.0.0.0" (join on each interface). Why: the sockets and the snapshot use it.
pub(crate) fn interface_address() -> String {
    let value = std::env::var("AOIP_IFACE").unwrap_or_default();
    let value = value.trim();
    if value.is_empty() { "0.0.0.0".into() } else { value.to_string() }
}

/// Writes bytes as "00-1D-C1-…" (uppercase hexadecimal, joined by "-"). Why: the PTP clock identities have this form.
pub(crate) fn format_identifier(raw: &[u8]) -> String {
    raw.iter().map(|byte| format!("{:02X}", byte)).collect::<Vec<_>>().join("-")
}

/// Reads a big-endian u16 at byte `i`. Why: the SAP and PTP headers are big-endian.
pub(crate) fn big_endian_unsigned_16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([bytes[offset], bytes[offset + 1]])
}

/// Reads an ASCII (American Standard Code for Information Interchange) string up to the first NUL. Why: PTPv1 has fixed-size string fields.
pub(crate) fn null_terminated_text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&byte| byte == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// Gives the Dante IP (Internet Protocol) provider, or None. Why: the plugin sets it at the start, and `dante_addresses` calls it.
fn provider() -> &'static Mutex<Option<Arc<Provider>>> {
    static PROVIDER: OnceLock<Mutex<Option<Arc<Provider>>>> = OnceLock::new();
    PROVIDER.get_or_init(|| Mutex::new(None))
}

/// Sets the function that gives the IPs of the Dante devices.
///
/// Why: the snapshot marks a PTPv2 clock from a Dante device as "dante (aes67 mode)".
pub fn set_dante_ip_provider(provider_function: Box<dyn Fn() -> Vec<String> + Send + Sync>) {
    *provider().lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::new(provider_function));
}

/// Removes the Dante IP provider (Python: set_dante_ip_provider(None)). Why: the tests.
pub fn clear_dante_ip_provider() {
    *provider().lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

/// Gives the IPs of the Dante devices. A panic in the provider gives an empty set.
///
/// Why: a fault in the NMOS service must not stop the snapshot.
fn dante_addresses() -> HashSet<String> {
    let provider = provider().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
    match provider {
        None => HashSet::new(),
        Some(provider_function) => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| provider_function()))
            .map(|addresses| addresses.into_iter().filter(|address| !address.is_empty()).collect())
            .unwrap_or_default(),
    }
}

/// Starts the SAP and SIP listeners and the PTP source. A second call does nothing.
///
/// Why: the plugin start and each user of the aoip service call this. The PTP source is the APK sniffer, the MQTT
/// topic or the PTP sockets, from AOIP_PTP_MODE.
pub fn start(stop: Arc<AtomicBool>) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    // Local flows drift too, so this runs in each profile and with each PTP source (flow_clock.rs).
    let follow_stop = stop.clone();
    let _ = std::thread::Builder::new().name("aoip-flow-clock".into()).spawn(move || flow_clock::follow(&follow_stop));
    if !wbs_common::profile::receive() {
        // Local only (Tap #9): no SAP/SIP/PTP sockets and no PTP sniffer. The snapshot says "local_only" so the
        // Timing tab shows why it is empty (and asks for no setcap). A switch back to a listening profile needs a restart.
        wbs_log::information("aoip", "local only: not listening on the network (no SAP, SIP or PTP)");
        return;
    }
    let mut listeners: Vec<(&str, Vec<&'static str>, u16, Kind)> = vec![
        ("aoip-sap", SAP_GROUPS.iter().map(|(group, _)| *group).collect(), 9875, Kind::Sap),
        ("aoip-sip", vec![SIP_GROUP.0], SIP_GROUP.1, Kind::Sip),
    ];
    if sockets_mode() {
        listeners.push(("aoip-ptp-319", vec![PTP_GROUP], 319, Kind::Ptp(319)));
        listeners.push(("aoip-ptp-320", vec![PTP_GROUP], 320, Kind::Ptp(320)));
    }
    for (name, groups, port, kind) in listeners {
        let stop = stop.clone();
        let _ = std::thread::Builder::new().name(name.into()).spawn(move || run_listener(groups, port, kind, stop));
    }
    if apk_mode() {
        let _ = std::thread::Builder::new().name("aoip-ptp-apk".into()).spawn(move || run_ptp_apk(stop));
    } else if !sockets_mode() {
        let stop = stop.clone();
        let _ = std::thread::Builder::new().name("aoip-ptp-mqtt".into()).spawn(move || run_ptp_mqtt(stop));
    }
}

/// Gives the PTP leader (identity, domain) that an AES67 sender names in its SDP.
///
/// Why: a receiver must lock to the same clock as the sender. The leader is a PTPv2 grandmaster (not gPTP, not
/// Dante PTPv1). The function prefers the NIC (Network Interface Card) that the streams leave from, then AES67 / RAVENNA networks, then the
/// best priority1, then the lowest domain.
pub fn pick_ptp_leader(grandmasters: &Value, transmit_interface: Option<&str>) -> Option<(String, i64)> {
    let mut version_2: Vec<&Value> = grandmasters
        .as_array()?
        .iter()
        .filter(|grandmaster| grandmaster["version"].as_i64() == Some(2) && grandmaster["domain"].is_i64() && grandmaster["network"] != "avb (gPTP)")
        .filter(|grandmaster| grandmaster["identity"].as_str().is_some_and(|identity| !identity.is_empty()))
        .collect();
    version_2.sort_by_key(|grandmaster| {
        (
            transmit_interface.is_some() && grandmaster["interface"].as_str() != transmit_interface,
            !grandmaster["network"].as_str().unwrap_or("").contains("aes67"),
            grandmaster["priority1"].as_i64().unwrap_or(255),
            grandmaster["domain"].as_i64().unwrap_or(0),
        )
    });
    version_2.first().map(|grandmaster| (grandmaster["identity"].as_str().unwrap_or("").to_string(), grandmaster["domain"].as_i64().unwrap_or(0)))
}

/// Gives the PTP leader that the Tap hears now, or None. The value is kept for 1 s.
///
/// Why: the SDP of each AES67 transmitter names it, and GET /api/aes67 makes about 150 of them. Each look lists the
/// interfaces (GetAdaptersAddresses on Windows: tens of milliseconds) and copies all that the Tap heard. Without the cache,
/// the request took more than 10 s on the Windows CI runner.
pub fn ptp_leader() -> Option<(String, i64)> {
    static LAST: Mutex<Option<(Instant, Option<(String, i64)>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((at, leader)) = last.as_ref() {
        if at.elapsed() < Duration::from_secs(1) {
            return leader.clone();
        }
    }
    let leader = ptp_leader_now();
    *last = Some((Instant::now(), leader.clone()));
    leader
}

/// Finds the PTP leader now, on the interface of this host's IPv4 address. Why: `ptp_leader` caches it.
fn ptp_leader_now() -> Option<(String, i64)> {
    pick_ptp_leader(&snapshot()["ptp"]["grandmasters"], host_interface().as_deref())
}

/// Gives the name of the network interface that has this host's IPv4 address. Why: the streams leave from it, so its
/// PTP grandmaster is the one of this node. Listing the interfaces is slow on Windows, so the name is kept for 10 s.
pub(crate) fn host_interface() -> Option<String> {
    static LAST: Mutex<Option<(Instant, Option<String>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((at, name)) = last.as_ref() {
        if at.elapsed() < Duration::from_secs(10) {
            return name.clone();
        }
    }
    let host = wbs_net::host_ip_version_4();
    let name = apkaudio_ptp::net::list_interfaces().unwrap_or_default().into_iter().find(|(_, _, _, ip)| *ip == host).map(|(name, ..)| name);
    *last = Some((Instant::now(), name.clone()));
    name
}

/// Gives all that the listeners heard on the multicast groups, as JSON (JavaScript Object Notation). It is thread-safe.
///
/// Why: GET /api/aoip, the receivers and the Discovery tab read it. The SAP sessions that this Tap announces have
/// "own": true, because a receiver of one of them makes a loop.
pub fn snapshot() -> Value {
    let now = now_seconds();
    let dante = dante_addresses();
    let mut snapshot = registry().snapshot_at(now, &dante);
    // Local only (Tap #9): nothing listens, so the Timing tab says why the lists are empty (no setcap prompt).
    if let Some(object) = snapshot.as_object_mut() {
        object.insert("local_only".into(), json!(!wbs_common::profile::receive()));
    }
    let groups = wbs_plugin::services::aes67().groups();
    if let Some(sessions) = snapshot["sap"]["sessions"].as_array_mut() {
        mark_own(sessions, &wbs_net::host_ip_version_4().to_string(), &groups);
    }
    snapshot
}

/// Sets "own": true on each session that `host` announces to one of `groups`, else "own": false.
///
/// Why: `snapshot` marks the sessions of this Tap's own transmitters.
fn mark_own(sessions: &mut [Value], host: &str, groups: &[String]) {
    for session in sessions.iter_mut() {
        let own = session["origin_ip"].as_str() == Some(host)
            && session["multicast_ip"].as_str().is_some_and(|group| groups.iter().any(|own_group| own_group == group));
        if let Some(object) = session.as_object_mut() {
            object.insert("own".into(), json!(own));
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::listen::*;
    use crate::ptp_mqtt::*;
    use std::io;

    #[test]
    fn sap_sessions_and_ptp_clocks_have_a_maximum() {
        let mut registry = registry_in_sockets_mode();
        // Many senders, so that only the maximum of the list holds them back.
        for number in 0..SAP_MAXIMUM_SESSIONS as u16 + 50 {
            registry.handle_sap(&sap_packet(SDP, false, number, [10, 0, 0, 1], true), &format!("10.1.0.{}", number % 8), 100.0);
        }
        assert_eq!(registry.sap_sessions.entry_count(), SAP_MAXIMUM_SESSIONS);
        for number in 0..PTP_MAXIMUM_CLOCKS as u16 + 50 {
            let mut clock = [0u8; 8];
            clock[6..].copy_from_slice(&number.to_be_bytes());
            registry.handle_ptp(&ptp2_announce(clock, GRANDMASTER_IDENTITY, 0), "10.2.0.1", 100.0);
        }
        assert_eq!(registry.ptp_clocks.entry_count(), PTP_MAXIMUM_CLOCKS);
        // Old entries give their places to new ones, with no snapshot in between.
        registry.handle_sap(&sap_packet(SDP, false, 60_000, [10, 0, 0, 1], true), "10.1.0.200", 101.0 + SAP_EXPIRY_SECONDS);
        assert_eq!(registry.sap_sessions.entry_count(), 1);
        registry.handle_ptp(&ptp2_announce(GRANDMASTER_IDENTITY, GRANDMASTER_IDENTITY, 0), "10.2.0.1", 101.0 + PTP_EXPIRY_SECONDS);
        assert_eq!(registry.ptp_clocks.entry_count(), 1);
    }

    #[test]
    fn one_sender_is_limited() {
        let mut registry = registry_in_sockets_mode();
        for number in 0..SAP_MAXIMUM_SESSIONS as u16 {
            // The time moves, so that the rate limit does not hold this sender back.
            registry.handle_sap(&sap_packet(SDP, false, number, [10, 0, 0, 1], true), "10.0.0.1", 100.0 + f64::from(number) / 32.0);
        }
        assert_eq!(registry.sap_sessions.entry_count(), SAP_MAXIMUM_SESSIONS_PER_SOURCE);
        // All at one time: only the burst gets in.
        for _ in 0..SAP_SOURCE_BURST + 100 {
            registry.handle_sap(&sap(SDP), "10.0.0.2", 500.0);
        }
        let entry = registry.snapshot_at(500.0, &HashSet::new());
        let heard = entry["sap"]["sessions"].as_array().unwrap().iter().find(|session| session["source_ip"] == "10.0.0.2").unwrap().clone();
        assert_eq!(heard["announce_count"], SAP_SOURCE_BURST);
    }

    #[test]
    fn own_sessions_marked() {
        let mut sessions = vec![
            json!({"origin_ip": "10.0.0.5", "multicast_ip": "239.69.5.5"}),
            json!({"origin_ip": "10.0.0.9", "multicast_ip": "239.69.5.5"}),
            json!({"origin_ip": "10.0.0.5", "multicast_ip": "239.1.1.1"}),
        ];
        mark_own(&mut sessions, "10.0.0.5", &["239.69.5.1".into(), "239.69.5.5".into()]);
        assert_eq!(sessions.iter().map(|session| session["own"].as_bool().unwrap()).collect::<Vec<_>>(), [true, false, false]);
    }

    /// A grandmaster identity, as bytes. Why: the PTP packets of the tests.
    const GRANDMASTER_IDENTITY: [u8; 8] = [0x00, 0x1D, 0xC1, 0xFF, 0xFE, 0x12, 0x34, 0x56];
    /// The same identity, as the parsers write it. Why: the asserts.
    const GRANDMASTER_TEXT: &str = "00-1D-C1-FF-FE-12-34-56";

    /// An AES67 SDP. Why: the SAP tests announce it.
    const SDP: &str = concat!(
        "v=0\r\n",
        "o=- 1311738121 1311738121 IN IP4 192.168.1.50\r\n",
        "s=Stage Box 1-2\r\n",
        "c=IN IP4 239.69.1.10/32\r\n",
        "t=0 0\r\n",
        "a=ts-refclk:ptp=IEEE1588-2008:00-1D-C1-FF-FE-12-34-56:0\r\n",
        "a=mediaclk:direct=0\r\n",
        "m=audio 5004 RTP/AVP 96\r\n",
        "a=rtpmap:96 L24/48000/2\r\n",
        "a=ptime:1\r\n",
    );

    /// Makes a SAP packet with `sdp`, the deletion bit, the hash, the origin and an optional payload type.
    /// Why: the SAP tests.
    fn sap_packet(sdp: &str, deletion: bool, message_identifier_hash: u16, origin: [u8; 4], with_payload_type: bool) -> Vec<u8> {
        let first_byte = (1u8 << 5) | if deletion { 0x04 } else { 0 };
        let mut packet = vec![first_byte, 0];
        packet.extend_from_slice(&message_identifier_hash.to_be_bytes());
        packet.extend_from_slice(&origin);
        if with_payload_type {
            packet.extend_from_slice(b"application/sdp\x00");
        }
        packet.extend_from_slice(sdp.as_bytes());
        packet
    }

    /// Makes a SAP announcement of `sdp`. Why: the SAP tests.
    fn sap(sdp: &str) -> Vec<u8> {
        sap_packet(sdp, false, 0xBEEF, [192, 168, 1, 50], true)
    }

    /// Makes a PTPv2 Announce of `clock` with the grandmaster `gm` on `domain`. Why: the PTP tests.
    fn ptp2_announce(clock: [u8; 8], grandmaster: [u8; 8], domain: u8) -> Vec<u8> {
        let mut header = vec![0u8; 34];
        header[0] = 0x0B;
        header[1] = 0x02;
        header[2..4].copy_from_slice(&64u16.to_be_bytes());
        header[4] = domain;
        header[20..28].copy_from_slice(&clock);
        header[28..30].copy_from_slice(&1u16.to_be_bytes());
        header[30..32].copy_from_slice(&42u16.to_be_bytes());
        header[32] = 5;
        header[33] = 1;
        let mut body = vec![0u8; 30];
        body[10..12].copy_from_slice(&37i16.to_be_bytes()); // currentUtcOffset (offset 44)
        body[13] = 128; // priority1 (47)
        body[14] = 248; // clockClass (48)
        body[15] = 0x20; // clockAccuracy (49)
        body[16..18].copy_from_slice(&0x4E5Du16.to_be_bytes()); // offsetScaledLogVariance (50)
        body[18] = 127; // priority2 (52)
        body[19..27].copy_from_slice(&grandmaster); // grandmasterIdentity (53)
        body[27..29].copy_from_slice(&0u16.to_be_bytes()); // stepsRemoved (61)
        body[29] = 0xA0; // timeSource (63)
        header.extend(body);
        header
    }

    /// Makes a PTPv1 Sync (124 bytes) of a Dante clock. Why: the PTP tests.
    fn ptp1_sync() -> Vec<u8> {
        let uuid = [0x00, 0x1D, 0xC1, 0x12, 0x34, 0x56];
        let mut packet = vec![0u8; 124];
        packet[0..2].copy_from_slice(&1u16.to_be_bytes());
        packet[2..4].copy_from_slice(&1u16.to_be_bytes());
        packet[4..9].copy_from_slice(b"_DFLT");
        packet[20] = 1; // Event message.
        packet[21] = 1; // Ethernet.
        packet[22..28].copy_from_slice(&uuid);
        packet[28..30].copy_from_slice(&1u16.to_be_bytes());
        packet[30..32].copy_from_slice(&7u16.to_be_bytes());
        packet[32] = 0; // Control = Sync.
        packet[53] = 1;
        packet[54..60].copy_from_slice(&uuid);
        packet[60..62].copy_from_slice(&1u16.to_be_bytes());
        packet[67] = 4; // Stratum.
        packet[68..72].copy_from_slice(b"DFLT");
        packet[77] = 1; // Preferred.
        packet
    }

    /// A SIP REGISTER. Why: the SIP tests.
    const SIP_REGISTER: &str = concat!(
        "REGISTER sip:sip.mcast.net SIP/2.0\r\n",
        "Via: SIP/2.0/UDP 192.168.1.60:5060\r\n",
        "From: <sip:intercom@192.168.1.60>;tag=1234\r\n",
        "To: <sip:intercom@192.168.1.60>\r\n",
        "Call-ID: abc123@192.168.1.60\r\n",
        "CSeq: 1 REGISTER\r\n",
        "Contact: <sip:intercom@192.168.1.60:5060>\r\n",
        "User-Agent: WBS-Intercom/1.0\r\n",
        "Content-Length: 0\r\n\r\n",
    );

    /// Makes an empty registry set to the sockets mode (Python setUp). Why: each test starts from it.
    fn registry_in_sockets_mode() -> Registry {
        let mut registry = Registry::new();
        registry.set_ptp_sockets_mode(true);
        registry
    }

    /// Gives the snapshot of `r` now, without Dante IPs. Why: the tests read the snapshot.
    fn snapshot_of(registry: &mut Registry) -> Value {
        registry.snapshot_at(now_seconds(), &HashSet::new())
    }

    #[test]
    fn test_sap_announcement() {
        let packet = parse_sap(&sap(SDP)).unwrap();
        assert_eq!(packet["version"], 1);
        assert_eq!(packet["deletion"], false);
        assert_eq!(packet["msg_id_hash"], 0xBEEF);
        assert_eq!(packet["origin_ip"], "192.168.1.50");
        assert_eq!(packet["payload_type"], "application/sdp");
        let sdp = &packet["sdp"];
        assert_eq!(sdp["session_name"], "Stage Box 1-2");
        assert_eq!(sdp["multicast_ip"], "239.69.1.10");
        assert_eq!(sdp["ttl"], 32);
        assert_eq!(sdp["port"], 5004);
        assert_eq!((&sdp["encoding"], &sdp["sample_rate"], &sdp["channels"]), (&json!("L24"), &json!(48000), &json!(2)));
        assert_eq!(sdp["ptime"], 1.0);
        assert!(sdp["ptime"].is_f64());
        assert_eq!(sdp["ptp_grandmaster"], GRANDMASTER_TEXT);
        assert_eq!(sdp["ptp_domain"], 0);
        assert_eq!(sdp["mediaclk"], "direct=0");
        // Without the optional payload-type string.
        let packet_without_type = parse_sap(&sap_packet(SDP, false, 0xBEEF, [192, 168, 1, 50], false)).unwrap();
        assert_eq!(packet_without_type["sdp"]["port"], 5004);
    }

    #[test]
    fn test_sap_key_order() {
        let packet = parse_sap(&sap(SDP)).unwrap();
        let keys: Vec<&String> = packet["sdp"].as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            vec![
                "session_name", "origin", "origin_address", "multicast_ip", "ttl", "port", "encoding",
                "sample_rate", "channels", "ptime", "ptp_version", "ptp_grandmaster", "ptp_domain", "mediaclk"
            ]
        );
    }

    #[test]
    fn test_sap_deletion_drops_session() {
        let mut registry = registry_in_sockets_mode();
        registry.handle_sap(&sap(SDP), "192.168.1.50", now_seconds());
        let snapshot = snapshot_of(&mut registry);
        let sessions = snapshot["sap"]["sessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 1);
        let session = sessions[0].as_object().unwrap();
        for key in [
            "id", "origin_ip", "session_name", "multicast_ip", "port", "encoding", "sample_rate", "channels",
            "ptime", "ptp_grandmaster", "ptp_domain", "last_seen", "age_s",
        ] {
            assert!(session.contains_key(key), "missing {key}");
        }
        assert_eq!(session["id"], "192.168.1.50#beef");
        assert_eq!(session["announce_count"], 1);
        let deletion_sdp = "v=0\r\no=- 1311738121 1311738121 IN IP4 192.168.1.50\r\n";
        let deletion = parse_sap(&sap_packet(deletion_sdp, true, 0xBEEF, [192, 168, 1, 50], true)).unwrap();
        assert_eq!(deletion["deletion"], true);
        registry.handle_sap(&sap_packet(deletion_sdp, true, 0xBEEF, [192, 168, 1, 50], true), "192.168.1.50", now_seconds());
        assert_eq!(snapshot_of(&mut registry)["sap"]["sessions"], json!([]));
    }

    #[test]
    fn test_sap_deletion_other_hash_matches_origin() {
        let mut registry = registry_in_sockets_mode();
        registry.handle_sap(&sap(SDP), "192.168.1.50", now_seconds());
        let deletion_sdp = "v=0\r\no=- 1311738121 1311738121 IN IP4 192.168.1.50\r\n";
        registry.handle_sap(&sap_packet(deletion_sdp, true, 0x1234, [192, 168, 1, 50], true), "192.168.1.50", now_seconds());
        assert_eq!(snapshot_of(&mut registry)["sap"]["sessions"], json!([]));
    }

    #[test]
    fn test_sap_reannounce_counts() {
        let mut registry = registry_in_sockets_mode();
        registry.handle_sap(&sap(SDP), "192.168.1.50", now_seconds());
        registry.handle_sap(&sap(SDP), "192.168.1.50", now_seconds());
        assert_eq!(snapshot_of(&mut registry)["sap"]["sessions"][0]["announce_count"], 2);
    }

    #[test]
    fn test_sap_expiry() {
        let mut registry = registry_in_sockets_mode();
        registry.handle_sap(&sap(SDP), "192.168.1.50", 1.0); // Very old.
        assert_eq!(snapshot_of(&mut registry)["sap"]["sessions"], json!([]));
    }

    #[test]
    fn test_sap_compressed() {
        // zlib.compress(SDP.encode()) with the compressed bit set.
        let compressed = inflate_test_vector();
        let mut packet = vec![(1u8 << 5) | 0x01, 0];
        packet.extend_from_slice(&0xBEEFu16.to_be_bytes());
        packet.extend_from_slice(&[192, 168, 1, 50]);
        packet.extend(compressed);
        let packet = parse_sap(&packet).unwrap();
        assert_eq!(packet["compressed"], true);
        assert_eq!(packet["sdp"]["session_name"], "Stage Box 1-2");
    }

    /// Gives the SDP compressed by Python zlib. Why: the compressed SAP test.
    fn inflate_test_vector() -> Vec<u8> {
        // Python: zlib.compress(SDP.encode(), 9).hex().
        let hexadecimal = "78da4d8ec14ac4301445f785fec3fb81d7be97a4310964e1ccb45010292aee431ba56869e864c4cfb71517ee2e9c73e07e792a8bd523b064be938605ff9ffd23f48302b6a2626d2aae9a5dbffae71cde239cd66f60146531fa3f4f485b69bb6b4cb5dc41f6047b107cbee216dfc6cf0f9772f27ddbb6dc188382c83822e40b9e19bb0ebb1659a054d868f71b2e719ac3d14df316c77cbc5d7cb84df30a0d9182a797a1be7f1dc0eac3de725a427256c38350b53244548b03a43c2fd17159fc0072ce3ad1";
        (0..hexadecimal.len()).step_by(2).map(|index| u8::from_str_radix(&hexadecimal[index..index + 2], 16).unwrap()).collect()
    }

    #[test]
    fn test_ptp2_announce() {
        let message = parse_ptp(&ptp2_announce(GRANDMASTER_IDENTITY, GRANDMASTER_IDENTITY, 3)).unwrap();
        assert_eq!(message["version"], 2);
        assert_eq!(message["message_name"], "Announce");
        assert_eq!(message["domain"], 3);
        assert_eq!(message["clock_identity"], GRANDMASTER_TEXT);
        assert_eq!(message["sequence_id"], 42);
        let announce = &message["announce"];
        assert_eq!(announce["grandmaster_identity"], GRANDMASTER_TEXT);
        assert_eq!((&announce["priority1"], &announce["priority2"]), (&json!(128), &json!(127)));
        assert_eq!(announce["clock_class"], 248);
        assert_eq!(announce["clock_accuracy"], "0x20");
        assert_eq!(announce["offset_scaled_log_variance"], "0x4E5D");
        assert_eq!(announce["steps_removed"], 0);
        assert_eq!(announce["time_source"], "INTERNAL_OSCILLATOR");
        assert_eq!(announce["current_utc_offset"], 37);

        let mut registry = registry_in_sockets_mode();
        registry.handle_ptp(&ptp2_announce(GRANDMASTER_IDENTITY, GRANDMASTER_IDENTITY, 0), "192.168.1.70", now_seconds());
        let snapshot = snapshot_of(&mut registry);
        let ptp = &snapshot["ptp"];
        let clock = &ptp["clocks"][0];
        assert_eq!(clock["network"], "ravenna/aes67");
        assert_eq!(clock["is_grandmaster"], true);
        assert_eq!(clock["announce_count"], 1);
        assert_eq!(ptp["grandmasters"][0]["identity"], GRANDMASTER_TEXT);
        assert_eq!(ptp["grandmasters"][0]["source_ip"], "192.168.1.70");
        assert_eq!(ptp["mode"], "sockets");
        let dante: HashSet<String> = ["192.168.1.70".to_string()].into_iter().collect();
        assert_eq!(registry.snapshot_at(now_seconds(), &dante)["ptp"]["clocks"][0]["network"], "dante (aes67 mode)");
    }

    #[test]
    fn test_dante_provider() {
        set_dante_ip_provider(Box::new(|| vec!["192.168.1.70".into(), String::new()]));
        let addresses = dante_addresses();
        clear_dante_ip_provider();
        assert_eq!(addresses.len(), 1);
        assert!(addresses.contains("192.168.1.70"));
        assert!(dante_addresses().is_empty());
    }

    #[test]
    fn test_ptp1_sync() {
        let message = parse_ptp(&ptp1_sync()).unwrap();
        assert_eq!(message["version"], 1);
        assert_eq!(message["subdomain"], "_DFLT");
        assert_eq!(message["message_name"], "Sync");
        assert_eq!(message["message_type"], 1);
        assert_eq!(message["clock_identity"], "00-1D-C1-12-34-56");
        assert_eq!(message["sequence_id"], 7);
        let sync = &message["sync"];
        assert_eq!(sync["grandmaster_identity"], "00-1D-C1-12-34-56");
        assert_eq!(sync["grandmaster_stratum"], 4);
        assert_eq!(sync["grandmaster_identifier"], "DFLT");
        assert_eq!(sync["grandmaster_preferred"], true);

        let mut registry = registry_in_sockets_mode();
        registry.handle_ptp(&ptp1_sync(), "192.168.1.80", now_seconds());
        let snapshot = snapshot_of(&mut registry);
        let ptp = &snapshot["ptp"];
        let clock = &ptp["clocks"][0];
        assert_eq!(clock["network"], "dante");
        assert_eq!(clock["domain"], "_DFLT");
        assert_eq!(clock["sync_count"], 1);
        assert_eq!(clock["is_grandmaster"], true);
        assert_eq!(clock["clock_identifier"], "DFLT");
        assert_eq!(ptp["grandmasters"][0]["network"], "dante");
    }

    #[test]
    fn test_ptp_clock_key_order() {
        let mut registry = registry_in_sockets_mode();
        registry.handle_ptp(&ptp1_sync(), "192.168.1.80", now_seconds());
        let snapshot = snapshot_of(&mut registry);
        let keys: Vec<&String> = snapshot["ptp"]["clocks"][0].as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            vec![
                "clock_identity", "version", "domain", "source_ip", "network", "grandmaster_identity",
                "is_grandmaster", "priority1", "priority2", "clock_class", "clock_accuracy",
                "offset_scaled_log_variance", "steps_removed", "time_source", "sync_count", "follow_up_count",
                "delay_req_count", "announce_count", "other_count", "last_message", "last_seen",
                "clock_identifier", "grandmaster_preferred", "age_s"
            ]
        );
        let ptp_keys: Vec<&String> = snapshot["ptp"].as_object().unwrap().keys().collect();
        assert_eq!(
            ptp_keys,
            vec!["listening", "error", "groups", "packets", "joined_interfaces", "join_errors", "bound_ports", "clocks", "grandmasters", "mode"]
        );
    }

    #[test]
    fn test_ptp_expiry() {
        let mut registry = registry_in_sockets_mode();
        registry.handle_ptp(&ptp1_sync(), "192.168.1.80", now_seconds() - 31.0);
        assert_eq!(snapshot_of(&mut registry)["ptp"]["clocks"], json!([]));
    }

    #[test]
    fn test_ptp_rejects_garbage() {
        assert!(parse_ptp(&[0u8; 10]).is_err());
    }

    #[test]
    fn test_sip_register() {
        let message = parse_sip(SIP_REGISTER.as_bytes()).unwrap();
        assert_eq!(message["method"], "REGISTER");
        assert_eq!(message["is_request"], true);
        assert_eq!(message["from"], "<sip:intercom@192.168.1.60>;tag=1234");
        assert_eq!(message["to"], "<sip:intercom@192.168.1.60>");
        assert_eq!(message["call_id"], "abc123@192.168.1.60");
        assert_eq!(message["contact"], "<sip:intercom@192.168.1.60:5060>");
        assert_eq!(message["user_agent"], "WBS-Intercom/1.0");
        assert_eq!(message["cseq"], "1 REGISTER");
        let mut registry = registry_in_sockets_mode();
        registry.handle_sip(SIP_REGISTER.as_bytes(), "192.168.1.60", now_seconds());
        registry.handle_sip(SIP_REGISTER.as_bytes(), "192.168.1.60", now_seconds());
        let snapshot = snapshot_of(&mut registry);
        let messages = snapshot["sip"]["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["count"], 2);
        assert_eq!(messages[0]["source_ip"], "192.168.1.60");
        let keys: Vec<&String> = messages[0].as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            vec!["method", "from", "count", "to", "call_id", "contact", "user_agent", "start_line", "source_ip", "last_seen", "age_s"]
        );
    }

    #[test]
    fn test_sip_response_and_cap() {
        let message = parse_sip(b"SIP/2.0 200 OK\r\nf: a\r\nServer: X\r\n\r\n").unwrap();
        assert_eq!(message["method"], "200 OK");
        assert_eq!(message["is_request"], false);
        assert_eq!(message["from"], "a");
        assert_eq!(message["user_agent"], "X");
        assert!(parse_sip(b"HELLO\r\n").is_err());
        let mut registry = registry_in_sockets_mode();
        for index in 0..60 {
            let message = format!("OPTIONS sip:x SIP/2.0\r\nFrom: u{index}\r\n\r\n");
            registry.handle_sip(message.as_bytes(), "10.0.0.1", 1000.0 + index as f64);
        }
        assert_eq!(registry.sip_messages.entry_count(), SIP_MAXIMUM_ENTRIES);
        assert_eq!(registry.sip_messages.items[0].1["from"], "u10");
    }

    #[test]
    fn test_snapshot_contract() {
        let mut registry = registry_in_sockets_mode();
        let snapshot = snapshot_of(&mut registry);
        let keys: Vec<&String> = snapshot.as_object().unwrap().keys().collect();
        assert_eq!(keys, vec!["iface", "sap", "ptp", "sip"]);
        for key in ["sap", "ptp", "sip"] {
            for field in ["listening", "error", "groups", "packets"] {
                assert!(snapshot[key].get(field).is_some(), "{key}.{field}");
            }
        }
        assert_eq!(snapshot["sap"]["groups"], json!(["239.255.255.255:9875", "224.2.127.254:9875"]));
        assert_eq!(snapshot["ptp"]["groups"], json!(["224.0.1.129:319", "224.0.1.129:320"]));
        assert_eq!(snapshot["sip"]["groups"], json!(["224.0.1.75:5060"]));
    }

    #[test]
    fn the_ptp_leader_is_an_aes67_version_2_grandmaster() {
        let grandmasters = json!([
            {"version": 1, "domain": "_DFLT", "network": "dante", "identity": "00-1d-c1-ff-fe-00-00-01", "priority1": 0},
            {"version": 2, "domain": 0, "network": "avb (gPTP)", "identity": "00-1d-c1-ff-fe-00-00-02", "priority1": 0},
            {"version": 2, "domain": 1, "network": "dante", "identity": "00-1d-c1-ff-fe-00-00-03", "priority1": 10},
            {"version": 2, "domain": 0, "network": "aes67", "identity": "00-0a-92-ff-fe-02-77-5b", "priority1": 128}
        ]);
        assert_eq!(pick_ptp_leader(&grandmasters, None), Some(("00-0a-92-ff-fe-02-77-5b".into(), 0)));
        assert_eq!(pick_ptp_leader(&json!([]), None), None);
        // Two segments on domain 44: the leader is the one on the NIC the streams leave from.
        let split = json!([
            {"version": 2, "domain": 44, "network": "ravenna/aes67", "identity": "00-07-f5-ff-fe-42-06-a2", "priority1": 20, "interface": "enp12s0"},
            {"version": 2, "domain": 44, "network": "ravenna/aes67", "identity": "00-07-f5-ff-fe-00-54-72", "priority1": 220, "interface": "enp5s0f0"}
        ]);
        assert_eq!(pick_ptp_leader(&split, Some("enp5s0f0")).unwrap().0, "00-07-f5-ff-fe-00-54-72");
        assert_eq!(pick_ptp_leader(&split, Some("enp12s0")).unwrap().0, "00-07-f5-ff-fe-42-06-a2");
        assert_eq!(
            wbs_net::reference_clock(pick_ptp_leader(&grandmasters, None)),
            "ptp=IEEE1588-2008:00-0A-92-FF-FE-02-77-5B:0"
        );
    }

    #[test]
    fn ptp_events_report_what_changed() {
        let grandmaster = |id: &str, lead: bool, health: &str, priority_1: i64| {
            json!({"clock_identity": id, "interface": "enp12s0", "version": 2, "domain": 44, "network": "aes67",
                   "is_grandmaster": lead, "sync_health": health, "priority1": priority_1, "clock_class": 6})
        };
        let first_rows = vec![grandmaster("A", true, "stable", 20)];
        let events = ptp_events(&[], &first_rows);
        assert_eq!(events.iter().map(|error| error["kind"].as_str().unwrap()).collect::<Vec<_>>(), ["heard", "leader"]);
        assert_eq!(events[1]["text"], "A leads PTPv2 domain 44 on enp12s0");
        let second_rows = vec![grandmaster("A", true, "contested", 10), grandmaster("B", true, "contested", 20)];
        let kinds: Vec<String> = ptp_events(&first_rows, &second_rows).iter().map(|error| error["kind"].as_str().unwrap().to_string()).collect();
        assert_eq!(kinds, ["contested", "changed", "heard", "leader"]);
        assert_eq!(ptp_events(&second_rows, &[])[0]["kind"], "gone");
        assert!(ptp_events(&first_rows, &first_rows).is_empty());
    }

    /// One clock that two network ports hear is one clock (Tap #60).
    #[test]
    fn a_clock_on_two_ports_is_one_clock() {
        let on = |port: &str, lead: bool| {
            json!({"clock_identity": "A", "interface": port, "version": 2, "variant": "gPTP", "domain": 0, "network": "avb (gPTP)",
                   "is_grandmaster": lead, "sync_health": "stable", "priority1": 20, "clock_class": 6})
        };
        let (first_port, second_port) = (vec![on("enp5s0f0", true)], vec![on("enp12s0", true)]);
        for _ in 0..3 {
            assert!(ptp_events(&first_port, &second_port).is_empty());
            assert!(ptp_events(&second_port, &first_port).is_empty());
        }
        // Two rows (two ports of the clock itself), one of them without an Announce: one clock, and one leader.
        let both = vec![on("enp5s0f0", true), on("enp12s0", false)];
        assert_eq!(ptp_events(&[], &both).iter().filter(|error| error["kind"] == "heard").count(), 1);
        assert!(ptp_events(&both, &both).is_empty() && ptp_events(&both, &second_port).is_empty());
        let gone = ptp_events(&both, &[]);
        assert_eq!(gone.iter().map(|error| error["kind"].as_str().unwrap()).collect::<Vec<_>>(), ["gone"]);
    }

    #[test]
    fn ptp_offset_is_ptp_minus_host() {
        // The sniffer crate's own `ptp_timescale` comes from the Sync and is not used: the Announce decides.
        let diagnostics = json!({"apparent_offset_ns": 1500, "offset_spread_ns": 20.0, "offset_samples": 9, "ptp_timescale": true});
        let offset = ptp_offset(&diagnostics, Some(true));
        assert_eq!((offset["ptp_minus_ntp_ns"].as_f64(), offset["ptp_timescale"].as_bool()), (Some(-1500.0), Some(true)));
        assert_eq!(ptp_offset(&diagnostics, Some(false))["ptp_timescale"], false);
        assert_eq!(ptp_offset(&diagnostics, None)["ptp_timescale"], false);
        assert_eq!(ptp_offset(&json!({"apparent_offset_ns": null}), Some(true)), Value::Null);
    }

    #[test]
    fn apk_rows_feed_the_discovery_parser() {
        let snapshot_of = json!({"clocks": [
            {"clock_id": "00:1d:c1:ff:fe:0e:10:64", "role": "grandmaster", "variant": "PTPv2", "domain": 0,
             "source": "44.44.44.12", "grandmaster": "00:1d:c1:ff:fe:0e:10:64", "gm_class": 6, "gm_accuracy": "within 100 ns",
             "time_source": "GPS", "steps_removed": 0, "priority1": 100, "priority2": 128, "subdomain": null,
             "messages": "Sync ×8, Announce ×2", "diagnostics": {"verdict": "stable"}},
            {"clock_id": "00:0a:92:ff:fe:01:56:a3", "role": "clock", "variant": "gPTP", "domain": 0,
             "source": "00:0A:92:01:56:A3", "grandmaster": null, "subdomain": null, "messages": "Pdelay_Req ×3",
             "diagnostics": {"verdict": "unknown"}}
        ]});
        let rows = parse_ptp_discovery(&apk_rows(&snapshot_of, &|_| Some("Audinate".into()), &|_| None)).unwrap();
        assert_eq!(rows[0]["clock_identity"], "00-1d-c1-ff-fe-0e-10-64");
        assert_eq!(rows[0]["is_grandmaster"], true);
        assert_eq!(rows[0]["source_ip"], "44.44.44.12");
        assert_eq!(rows[0]["sync_count"], 8);
        assert_eq!(rows[0]["online"], true);
        assert_eq!(rows[1]["source_ip"], Value::Null); // gPTP: a MAC, not an IP.
        assert_eq!(rows[1]["network"], "avb (gPTP)");
        assert_eq!(rows[1]["grandmaster_identity"], Value::Null);
    }

    #[test]
    fn apk_fix_asks_for_capabilities_then_the_firewall() {
        let denied = vec!["UDP port 319 unavailable (permission denied — PTP needs privileged ports)".to_string()];
        let field = apk_fix(&denied, false, "/x/tap").unwrap();
        assert!(field["options"][0]["command"].as_str().unwrap().contains("setcap cap_net_raw,cap_net_bind_service,cap_checkpoint_restore+ep /x/tap"));
        assert!(apk_fix(&[], true, "/x/tap").unwrap()["title"].as_str().unwrap().contains("firewall"));
        assert!(apk_fix(&[], false, "/x/tap").is_none());
    }

    #[test]
    fn test_mqtt_snapshot_contract() {
        let mut registry = Registry::new();
        registry.set_ptp_sockets_mode(false);
        registry.mqtt_rows = parse_ptp_discovery(&discovery_rows()).unwrap();
        registry.mqtt.updated = Some(100.0);
        registry.mqtt.connected = true;
        registry.mqtt.messages = 1;
        let ptp = registry.snapshot_at(102.5, &HashSet::new())["ptp"].clone();
        let keys: Vec<&String> = ptp.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            vec![
                "listening", "error", "mode", "source", "groups", "fix", "events", "packets", "joined_interfaces", "join_errors",
                "bound_ports", "updated_age_s", "clocks", "grandmasters"
            ]
        );
        assert_eq!(ptp["updated_age_s"], 2.5);
        assert_eq!(ptp["mode"], "passive");
        assert_eq!(ptp["clocks"][0]["age_s"], Value::Null);
        assert_eq!(ptp["clocks"][0]["last_seen"], 100.0);
        // A v1 (Dante) clock that sends Sync is in the list as a master, and is first.
        assert_eq!(ptp["grandmasters"][0]["version"], 1);
        assert_eq!(ptp["grandmasters"][1]["identity"], "00-07-F5-FF-FE-42-06-A2");
    }

    /// Gives two apk-ptp discovery rows: a PTPv2 grandmaster and a PTPv1 Dante clock. Why: the mapping tests.
    fn discovery_rows() -> Value {
        json!([
            {"clock_id": "00:07:F5:FF:FE:42:06:A2", "variant": "PTPv2/UDP", "vendor": "Bridgeco Co AG",
             "domain": "44", "subdomain": "-", "role": "grandmaster", "grandmaster": "00:07:F5:FF:FE:42:06:A2",
             "priority1": "200", "priority2": "200", "gm_class": "255", "gm_accuracy": "100ns",
             "steps_removed": "0", "sync_health": "contested", "_row_state": "online",
             "messages": "Sync \u{00d7}11829, Follow_Up \u{00d7}10062, Announce \u{00d7}4981"},
            {"clock_id": "00:0A:92:FF:FE:02:77:5B", "variant": "PTPv1", "vendor": "Presonus Corporation",
             "domain": "0", "subdomain": "_DFLT", "role": "clock", "grandmaster": "-", "priority1": "-",
             "_row_state": "online", "messages": "Sync \u{00d7}45950, Follow_Up \u{00d7}39562"}
        ])
    }

    #[test]
    fn test_ptp_discovery_mapping() {
        let out = parse_ptp_discovery(&discovery_rows()).unwrap();
        let (first_row, second_row) = (&out[0], &out[1]);
        assert_eq!(first_row["clock_identity"], "00-07-F5-FF-FE-42-06-A2");
        assert_eq!((&first_row["version"], &first_row["domain"], &first_row["network"]), (&json!(2), &json!(44), &json!("ravenna/aes67")));
        assert_eq!(first_row["is_grandmaster"], true);
        assert_eq!((&first_row["priority1"], &first_row["sync_count"], &first_row["announce_count"]), (&json!(200), &json!(11829), &json!(4981)));
        assert_eq!((&second_row["version"], &second_row["domain"], &second_row["network"]), (&json!(1), &json!("_DFLT"), &json!("dante")));
        assert_eq!(second_row["grandmaster_identity"], Value::Null);
        assert_eq!(second_row["sync_count"], 45950);
        assert_eq!(second_row["priority1"], Value::Null);
        let keys: Vec<&String> = first_row.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            vec![
                "clock_identity", "version", "variant", "domain", "source_ip", "network", "vendor",
                "grandmaster_identity", "is_grandmaster", "priority1", "priority2", "clock_class", "clock_accuracy",
                "steps_removed", "time_source", "sync_health", "online", "sync_count", "follow_up_count",
                "delay_req_count", "announce_count", "last_seen_text", "ptp_offset", "interface"
            ]
        );
    }

    #[test]
    fn test_ptp_discovery_garbage() {
        assert_eq!(parse_ptp_discovery(&json!({"not": "a list"})).unwrap(), Vec::<Value>::new());
        assert!(parse_ptp_discovery(&json!([1])).is_err());
    }

    #[test]
    fn test_mqtt_packet_framing() {
        assert_eq!(mqtt_packet(0xC0, b""), vec![0xC0, 0x00]);
        let big = vec![0u8; 321];
        let packet = mqtt_packet(0x30, &big);
        assert_eq!(&packet[..3], &[0x30, 0xC1, 0x02]);
        assert_eq!(mqtt_string("MQTT"), b"\x00\x04MQTT".to_vec());
    }

    #[test]
    #[cfg(target_os = "linux")] // It compares Linux errno numbers (macOS EADDRINUSE is 48).
    fn test_describe_error() {
        let error = OpenError::from(io::Error::from_raw_os_error(libc::EACCES));
        assert!(describe_error(&error, 319).starts_with("bind UDP 319: Permission denied (os error 13); needs CAP_NET_BIND_SERVICE"));
        let error = OpenError::from(io::Error::from_raw_os_error(libc::EADDRINUSE));
        assert_eq!(describe_error(&error, 9875), "UDP 9875: Address already in use (os error 98)");
    }

    /// Local only (Tap #9): a socket joins no group, and the snapshot says why the lists are empty.
    #[test]
    fn local_only_joins_nothing() {
        use wbs_common::profile::{self, Profile};
        profile::set_unsaved(Profile::Local);
        let error = open_socket(&["239.255.255.255"], 0).expect_err("local refuses the join");
        let text = describe_error(&error, 9875);
        assert!(text.contains("profile local: no multicast") && !text.contains("setcap"), "{text}");
        assert_eq!(snapshot()["local_only"], true);
        profile::set_unsaved(Profile::Full);
        assert_eq!(snapshot()["local_only"], false);
    }

    /// Binds the real SAP / SIP ports and joins the groups. It needs the network. Run it with --ignored.
    #[test]
    #[ignore]
    fn live_open_socket_joins() {
        let (_socket, joined, _errors) = open_socket(&["239.255.255.255", "224.2.127.254"], 9875).ok().expect("bind 9875");
        assert!(!joined.is_empty());
    }

    /// Listens for SAP for 3 s and prints the snapshot. It needs the network. Run it with --ignored --nocapture.
    #[test]
    #[ignore]
    fn live_sap_listen() {
        let stop = Arc::new(AtomicBool::new(false));
        start(stop.clone());
        std::thread::sleep(Duration::from_secs(3));
        let snapshot = snapshot();
        println!("{}", serde_json::to_string_pretty(&snapshot).unwrap());
        stop.store(true, Ordering::Relaxed);
        assert_eq!(snapshot["sap"]["listening"], true);
    }
}
