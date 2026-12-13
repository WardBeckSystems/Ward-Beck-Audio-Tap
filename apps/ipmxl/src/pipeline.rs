// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The gst-launch-1.0 arguments of the pipelines, the packet time, and the multicast interface.
//!
//! Why a separate file: the pipeline text is one job, which the unit tests check without GStreamer. lib.rs
//! re-exports all items. Users: lib.rs (`tx`, `rx`).

use std::net::Ipv4Addr;
use std::time::Duration;
use wbs_plugin::services::{GstRxParams, GstTxParams};

/// Gives the packet time in ns, rounded up.
///
/// Why: rtpL24pay counts floor(ptime × rate) frames. Thus 48 frames at 44.1 kHz (1.088435… ms) need the next whole
/// ns, so that the packet has all 48 frames.
pub fn ptime_ns(frames: usize, rate: u32) -> u64 {
    (frames as u64 * 1_000_000_000).div_ceil(rate.max(1) as u64)
}

/// Gives the name of the interface that holds `host`. Linux only; on other systems the default multicast route is
/// used (None). The loopback address gives "lo" (Linux) or "lo0".
///
/// Why: the multicast-iface property needs an interface name, not an address.
pub fn iface_of(host: Ipv4Addr) -> Option<String> {
    if host.is_loopback() {
        return Some(if cfg!(target_os = "linux") { "lo".into() } else { "lo0".into() });
    }
    if !cfg!(target_os = "linux") {
        return None;
    }
    let out = wbs_common::run_cmd(&["ip", "-o", "-4", "addr", "show"], Duration::from_secs(3))?;
    iface_in(&out, host)
}

/// Finds the interface of `host` in the output of `ip -o -4 addr show` ("2: eth0    inet 10.0.0.5/24 brd … ").
/// Why: `iface_of` uses it, and the unit test checks it without a network.
pub fn iface_in(ip_o: &str, host: Ipv4Addr) -> Option<String> {
    let want = host.to_string();
    ip_o.lines().find_map(|l| {
        let w: Vec<&str> = l.split_whitespace().collect();
        let i = w.iter().position(|x| *x == "inet")?;
        if w.get(i + 1)?.split('/').next()? != want {
            return None;
        }
        Some(w.get(1)?.trim_end_matches(':').to_string())
    })
}

/// Gives the gst-launch-1.0 arguments of a transmitter: raw S24BE to rtpL24pay (GOOD), or RFC 4571 RTP to
/// rtpstreamdepay (`rtp_stream`, BAD / UGLY), then udpsink.
///
/// Why: `tx` starts the pipeline with these arguments.
pub fn tx_args(p: &GstTxParams, iface: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = vec!["-q".into(), "fdsrc".into(), "fd=0".into()];
    if p.rtp_stream {
        a.push("!".into());
        a.push(format!(
            "application/x-rtp-stream,media=audio,clock-rate={},encoding-name=L24,channels={},payload={}",
            p.sample_rate, p.channels, p.payload_type
        ));
        a.extend(["!".into(), "rtpstreamdepay".into()]);
    } else {
        let ns = ptime_ns(p.frames, p.sample_rate);
        a.push(format!("blocksize={}", p.frames * p.channels * 3));
        a.extend(
            [
                "!",
                "rawaudioparse",
                "use-sink-caps=false",
                "format=pcm",
                "pcm-format=s24be",
            ]
            .map(String::from),
        );
        a.push(format!("sample-rate={}", p.sample_rate));
        a.push(format!("num-channels={}", p.channels));
        a.extend(["!".into(), "rtpL24pay".into()]);
        a.push(format!("pt={}", p.payload_type));
        a.push(format!("min-ptime={ns}"));
        a.push(format!("max-ptime={ns}"));
        a.push("mtu=9000".into());
        a.push(format!("ssrc={}", p.ssrc));
        a.push(format!("seqnum-offset={}", p.seq));
        a.push(format!("timestamp-offset={}", p.timestamp));
        a.push("perfect-rtptime=true".into());
    }
    a.extend(["!".into(), "udpsink".into()]);
    a.push(format!("host={}", p.group));
    a.push(format!("port={}", p.port));
    a.push(format!("ttl-mc={}", p.ttl));
    a.push("auto-multicast=true".into());
    a.push("loop=true".into());
    a.push("qos-dscp=46".into());
    if let Some(i) = iface {
        a.push(format!("multicast-iface={i}"));
    }
    a.extend(["sync=false".into(), "async=false".into()]);
    a
}

/// Gives the gst-launch-1.0 arguments of a receiver: udpsrc, jitter buffer, L16 or L24 depay, F32LE to stdout.
///
/// Why: `rx` starts the pipeline with these arguments.
pub fn rx_args(p: &GstRxParams, iface: Option<&str>) -> Vec<String> {
    let enc = if p.encoding.eq_ignore_ascii_case("L16") { "L16" } else { "L24" };
    let mut a: Vec<String> = vec!["-q".into(), "udpsrc".into()];
    a.push(format!("address={}", p.group));
    a.push(format!("port={}", p.port));
    a.push("auto-multicast=true".into());
    a.push("buffer-size=1048576".into());
    if let Some(i) = iface {
        a.push(format!("multicast-iface={i}"));
    }
    let pt = p.payload_type.map(|t| format!(",payload={t}")).unwrap_or_default();
    a.push(format!("caps=application/x-rtp,media=audio,clock-rate={},encoding-name={enc},channels={}{pt}", p.sample_rate, p.channels));
    a.extend(["!".into(), "rtpjitterbuffer".into()]);
    a.push(format!("latency={}", p.latency_ms.max(1)));
    a.extend(["!".into(), format!("rtp{enc}depay"), "!".into(), "audioconvert".into(), "!".into()]);
    a.push(format!("audio/x-raw,format=F32LE,layout=interleaved,rate={},channels={}", p.sample_rate, p.channels));
    a.extend(["!", "fdsink", "fd=1", "sync=false"].map(String::from));
    a
}
#[cfg(test)]
mod tests {
    use super::*;

    /// Gives transmitter parameters for the tests. Why: two tests use the same values.
    fn txp(rtp_stream: bool) -> GstTxParams {
        GstTxParams {
            label: "t".into(),
            group: Ipv4Addr::new(239, 69, 1, 101),
            port: 5004,
            ttl: 16,
            host: Ipv4Addr::new(10, 0, 0, 5),
            sample_rate: 44100,
            channels: 8,
            frames: 48,
            payload_type: 96,
            ssrc: 7,
            seq: 9,
            timestamp: 11,
            rtp_stream,
        }
    }

    #[test]
    fn ptime_rounds_up() {
        assert_eq!(ptime_ns(48, 48000), 1_000_000);
        assert_eq!(ptime_ns(6, 48000), 125_000);
        assert_eq!(ptime_ns(48, 44100), 1_088_436);
        assert_eq!(ptime_ns(96, 88200), 1_088_436);
        assert_eq!(ptime_ns(96, 96000), 1_000_000);
    }

    #[test]
    fn tx_pipelines() {
        let a = tx_args(&txp(false), Some("eth0")).join(" ");
        assert!(a.starts_with("-q fdsrc fd=0 blocksize=1152 ! rawaudioparse"), "{a}");
        for w in ["pcm-format=s24be", "sample-rate=44100", "num-channels=8", "rtpL24pay pt=96", "min-ptime=1088436",
            "ssrc=7", "seqnum-offset=9", "timestamp-offset=11", "udpsink host=239.69.1.101 port=5004 ttl-mc=16",
            "qos-dscp=46", "multicast-iface=eth0", "sync=false"] {
            assert!(a.contains(w), "{w} in {a}");
        }
        let s = tx_args(&txp(true), None).join(" ");
        assert!(s.contains("application/x-rtp-stream,media=audio,clock-rate=44100,encoding-name=L24,channels=8,payload=96 ! rtpstreamdepay ! udpsink"), "{s}");
        assert!(!s.contains("multicast-iface") && !s.contains("rtpL24pay"));
    }

    #[test]
    fn rx_pipeline() {
        let p = GstRxParams {
            label: "r".into(),
            group: Ipv4Addr::new(239, 1, 2, 3),
            port: 5004,
            sample_rate: 48000,
            channels: 2,
            encoding: "l16".into(),
            payload_type: Some(97),
            latency_ms: 5,
        };
        let a = rx_args(&p, None).join(" ");
        assert!(a.contains("encoding-name=L16,channels=2,payload=97 ! rtpjitterbuffer latency=5 ! rtpL16depay ! audioconvert"), "{a}");
        assert!(a.ends_with("format=F32LE,layout=interleaved,rate=48000,channels=2 ! fdsink fd=1 sync=false"), "{a}");
    }

    #[test]
    fn iface_lookup() {
        let o = "1: lo    inet 127.0.0.1/8 scope host lo\n2: enp3s0    inet 10.0.0.5/24 brd 10.0.0.255 scope global enp3s0\n";
        assert_eq!(iface_in(o, Ipv4Addr::new(10, 0, 0, 5)).as_deref(), Some("enp3s0"));
        assert_eq!(iface_in(o, Ipv4Addr::new(10, 0, 0, 6)), None);
    }
}
