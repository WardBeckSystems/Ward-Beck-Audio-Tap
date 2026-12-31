// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The gst-launch-1.0 arguments of the pipelines, the packet time, and the multicast interface.
//!
//! Why a separate file: the pipeline text is one job, which the unit tests check without GStreamer. lib.rs
//! re-exports all items. Users: lib.rs (`transmit`, `receive`).

use std::net::Ipv4Addr;
use std::time::Duration;
use wbs_plugin::services::{GstreamerReceiveParameters, GstreamerTransmitParameters};

/// Gives the packet time in nanoseconds, rounded up.
///
/// Why: rtpL24pay counts floor(ptime × rate) frames. Thus 48 frames at 44.1 kilohertz (1.088435… milliseconds) need the next whole
/// nanosecond, so that the packet has all 48 frames.
pub fn packet_time_nanoseconds(frames: usize, rate: u32) -> u64 {
    (frames as u64 * 1_000_000_000).div_ceil(rate.max(1) as u64)
}

/// Gives the name of the interface that holds `host`. Linux only; on other systems the default multicast route is
/// used (None). The loopback address gives "lo" (Linux) or "lo0".
///
/// Why: the multicast-iface property (the GStreamer name) needs an interface name, not an address.
pub fn interface_of_host(host: Ipv4Addr) -> Option<String> {
    if host.is_loopback() {
        return Some(if cfg!(target_os = "linux") { "lo".into() } else { "lo0".into() });
    }
    if !cfg!(target_os = "linux") {
        return None;
    }
    let address_listing = wbs_common::run_command(&["ip", "-o", "-4", "addr", "show"], Duration::from_secs(3))?;
    interface_in_address_listing(&address_listing, host)
}

/// Finds the interface of `host` in the output of `ip -o -4 addr show` ("2: eth0    inet 10.0.0.5/24 brd … ").
/// Why: `interface_of_host` uses it, and the unit test checks it without a network.
pub fn interface_in_address_listing(address_listing: &str, host: Ipv4Addr) -> Option<String> {
    let want = host.to_string();
    address_listing.lines().find_map(|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let inet_position = words.iter().position(|word| *word == "inet")?;
        if words.get(inet_position + 1)?.split('/').next()? != want {
            return None;
        }
        Some(words.get(1)?.trim_end_matches(':').to_string())
    })
}

/// Gives the gst-launch-1.0 arguments of a transmitter: raw S24BE to rtpL24pay (GOOD), or RFC (Request for Comments) 4571 RTP (Real-time Transport Protocol) to
/// rtpstreamdepay (`rtp_stream`, BAD / UGLY), then udpsink.
///
/// Why: `transmit` starts the pipeline with these arguments.
pub fn transmit_arguments(parameters: &GstreamerTransmitParameters, interface: Option<&str>) -> Vec<String> {
    let mut arguments: Vec<String> = vec!["-q".into(), "fdsrc".into(), "fd=0".into()];
    if parameters.rtp_stream {
        arguments.push("!".into());
        arguments.push(format!(
            "application/x-rtp-stream,media=audio,clock-rate={},encoding-name=L24,channels={},payload={}",
            parameters.sample_rate, parameters.channels, parameters.payload_type
        ));
        arguments.extend(["!".into(), "rtpstreamdepay".into()]);
    } else {
        let packet_nanoseconds = packet_time_nanoseconds(parameters.frames, parameters.sample_rate);
        arguments.push(format!("blocksize={}", parameters.frames * parameters.channels * 3));
        arguments.extend(
            [
                "!",
                "rawaudioparse",
                "use-sink-caps=false",
                "format=pcm",
                "pcm-format=s24be",
            ]
            .map(String::from),
        );
        arguments.push(format!("sample-rate={}", parameters.sample_rate));
        arguments.push(format!("num-channels={}", parameters.channels));
        arguments.extend(["!".into(), "rtpL24pay".into()]);
        arguments.push(format!("pt={}", parameters.payload_type));
        arguments.push(format!("min-ptime={packet_nanoseconds}"));
        arguments.push(format!("max-ptime={packet_nanoseconds}"));
        arguments.push("mtu=9000".into());
        arguments.push(format!("ssrc={}", parameters.ssrc));
        arguments.push(format!("seqnum-offset={}", parameters.sequence));
        arguments.push(format!("timestamp-offset={}", parameters.timestamp));
        arguments.push("perfect-rtptime=true".into());
    }
    arguments.extend(["!".into(), "udpsink".into()]);
    arguments.push(format!("host={}", parameters.group));
    arguments.push(format!("port={}", parameters.port));
    arguments.push(format!("ttl-mc={}", parameters.ttl));
    arguments.push("auto-multicast=true".into());
    arguments.push("loop=true".into());
    arguments.push("qos-dscp=46".into());
    if let Some(interface_name) = interface {
        arguments.push(format!("multicast-iface={interface_name}"));
    }
    arguments.extend(["sync=false".into(), "async=false".into()]);
    arguments
}

/// Gives the gst-launch-1.0 arguments of a receiver: udpsrc, jitter buffer, L16 or L24 depay, F32LE to stdout.
///
/// Why: `receive` starts the pipeline with these arguments.
pub fn receive_arguments(parameters: &GstreamerReceiveParameters, interface: Option<&str>) -> Vec<String> {
    let encoding = if parameters.encoding.eq_ignore_ascii_case("L16") { "L16" } else { "L24" };
    let mut arguments: Vec<String> = vec!["-q".into(), "udpsrc".into()];
    arguments.push(format!("address={}", parameters.group));
    arguments.push(format!("port={}", parameters.port));
    arguments.push("auto-multicast=true".into());
    arguments.push("buffer-size=1048576".into());
    if let Some(interface_name) = interface {
        arguments.push(format!("multicast-iface={interface_name}"));
    }
    let payload_suffix = parameters.payload_type.map(|payload_type| format!(",payload={payload_type}")).unwrap_or_default();
    arguments.push(format!("caps=application/x-rtp,media=audio,clock-rate={},encoding-name={encoding},channels={}{payload_suffix}", parameters.sample_rate, parameters.channels));
    arguments.extend(["!".into(), "rtpjitterbuffer".into()]);
    arguments.push(format!("latency={}", parameters.latency_milliseconds.max(1)));
    arguments.extend(["!".into(), format!("rtp{encoding}depay"), "!".into(), "audioconvert".into(), "!".into()]);
    arguments.push(format!("audio/x-raw,format=F32LE,layout=interleaved,rate={},channels={}", parameters.sample_rate, parameters.channels));
    arguments.extend(["!", "fdsink", "fd=1", "sync=false"].map(String::from));
    arguments
}
#[cfg(test)]
mod tests {
    use super::*;

    /// Gives transmitter parameters for the tests. Why: two tests use the same values.
    fn transmitter_parameters(rtp_stream: bool) -> GstreamerTransmitParameters {
        GstreamerTransmitParameters {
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
            sequence: 9,
            timestamp: 11,
            rtp_stream,
        }
    }

    #[test]
    fn ptime_rounds_up() {
        assert_eq!(packet_time_nanoseconds(48, 48000), 1_000_000);
        assert_eq!(packet_time_nanoseconds(6, 48000), 125_000);
        assert_eq!(packet_time_nanoseconds(48, 44100), 1_088_436);
        assert_eq!(packet_time_nanoseconds(96, 88200), 1_088_436);
        assert_eq!(packet_time_nanoseconds(96, 96000), 1_000_000);
    }

    #[test]
    fn transmit_pipelines() {
        let arguments = transmit_arguments(&transmitter_parameters(false), Some("eth0")).join(" ");
        assert!(arguments.starts_with("-q fdsrc fd=0 blocksize=1152 ! rawaudioparse"), "{arguments}");
        for expected in ["pcm-format=s24be", "sample-rate=44100", "num-channels=8", "rtpL24pay pt=96", "min-ptime=1088436",
            "ssrc=7", "seqnum-offset=9", "timestamp-offset=11", "udpsink host=239.69.1.101 port=5004 ttl-mc=16",
            "qos-dscp=46", "multicast-iface=eth0", "sync=false"] {
            assert!(arguments.contains(expected), "{expected} in {arguments}");
        }
        let stream_arguments = transmit_arguments(&transmitter_parameters(true), None).join(" ");
        assert!(stream_arguments.contains("application/x-rtp-stream,media=audio,clock-rate=44100,encoding-name=L24,channels=8,payload=96 ! rtpstreamdepay ! udpsink"), "{stream_arguments}");
        assert!(!stream_arguments.contains("multicast-iface") && !stream_arguments.contains("rtpL24pay"));
    }

    #[test]
    fn receive_pipeline() {
        let parameters = GstreamerReceiveParameters {
            label: "r".into(),
            group: Ipv4Addr::new(239, 1, 2, 3),
            port: 5004,
            sample_rate: 48000,
            channels: 2,
            encoding: "l16".into(),
            payload_type: Some(97),
            latency_milliseconds: 5,
        };
        let arguments = receive_arguments(&parameters, None).join(" ");
        assert!(arguments.contains("encoding-name=L16,channels=2,payload=97 ! rtpjitterbuffer latency=5 ! rtpL16depay ! audioconvert"), "{arguments}");
        assert!(arguments.ends_with("format=F32LE,layout=interleaved,rate=48000,channels=2 ! fdsink fd=1 sync=false"), "{arguments}");
    }

    #[test]
    fn interface_lookup() {
        let address_listing = "1: lo    inet 127.0.0.1/8 scope host lo\n2: enp3s0    inet 10.0.0.5/24 brd 10.0.0.255 scope global enp3s0\n";
        assert_eq!(interface_in_address_listing(address_listing, Ipv4Addr::new(10, 0, 0, 5)).as_deref(), Some("enp3s0"));
        assert_eq!(interface_in_address_listing(address_listing, Ipv4Addr::new(10, 0, 0, 6)), None);
    }
}
