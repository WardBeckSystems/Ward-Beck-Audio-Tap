// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The multiplexer and the sender against FFmpeg as a receiver from a different maker: FFmpeg takes the stream from
//! the network (unicast and multicast, on the loopback interface only) and decodes every audio stream of it.
//!
//! The names used here: UDP (User Datagram Protocol), RTP (Real-time Transport Protocol), SDP (Session Description
//! Protocol), AAC (Advanced Audio Coding), AC-3 (Audio Codec 3), and 302M, the uncompressed PCM (Pulse Code
//! Modulation) audio.
//!
//! It needs the `ffmpeg` program, so it runs only when asked: `cargo test -p wbs-transport-stream -- --ignored`.

use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use wbs_transport_stream::{AudioCoding, Demultiplexer, Destination, Multiplexer, ProgramSetup, Sender, Setup, StreamSetup, UncompressedAudio};

const SECONDS: u64 = 7;
const RATE: u64 = 4_000_000;
/// Sample frames in one unit of the uncompressed audio.
const FRAMES: usize = 960;

fn ffmpeg(arguments: &[&str]) -> Vec<u8> {
    let output = Command::new("ffmpeg").args(["-hide_banner", "-loglevel", "error", "-y"]).args(arguments).output().expect("ffmpeg runs");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    output.stdout
}

fn folder(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("wbs-transport-stream-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&path).expect("a folder");
    path
}

/// Coded units of MPEG (Moving Picture Experts Group) audio, AAC and AC-3: FFmpeg codes a tone for each, and the
/// demultiplexer takes the units out, with their times from the first one.
fn coded_units(folder: &Path) -> Vec<Vec<(u64, Vec<u8>)>> {
    ["mp2", "aac", "ac3"]
        .iter()
        .enumerate()
        .map(|(number, coder)| {
            let file = folder.join(format!("{coder}.ts"));
            let source = format!("sine=frequency={}:sample_rate=48000:duration={SECONDS}", 400 * (number + 1));
            ffmpeg(&["-f", "lavfi", "-i", &source, "-ac", "2", "-c:a", coder, "-f", "mpegts", file.to_str().expect("a path")]);
            let mut demultiplexer = Demultiplexer::new();
            let mut units = demultiplexer.push(&std::fs::read(&file).expect("the stream"));
            units.extend(demultiplexer.finish());
            let first = units[0].presentation_timestamp.expect("a time");
            units.into_iter().map(|unit| (unit.presentation_timestamp.expect("a time") - first, unit.data)).collect()
        })
        .collect()
}

fn setup() -> Setup {
    let codings = [AudioCoding::Mpeg, AudioCoding::AacAdts, AudioCoding::Ac3, AudioCoding::Pcm302m];
    let streams = codings
        .into_iter()
        .zip(["eng", "fra", "spa", "deu"])
        .enumerate()
        .map(|(number, (coding, language))| StreamSetup { packet_identifier: 0x101 + number as u16, coding, language: Some(language.into()) })
        .collect();
    Setup {
        transport_stream_identifier: 1,
        bits_per_second: RATE,
        programs: vec![ProgramSetup { number: 1, map_packet_identifier: 0x1000, clock_packet_identifier: 0x100, streams }],
    }
}

/// A free UDP port. Even, because RTP takes the next one for its reports.
fn free_port() -> u16 {
    loop {
        let port = UdpSocket::bind("127.0.0.1:0").expect("a socket").local_addr().expect("an address").port();
        if port.is_multiple_of(2) {
            return port;
        }
    }
}

/// Sends `SECONDS` of the four streams while FFmpeg receives from `input`, and checks what FFmpeg got.
fn play(name: &str, destination: Destination, input: impl Fn(&Path) -> Vec<String>) {
    let folder = folder(name);
    let coded = coded_units(&folder);
    let samples: Vec<f32> =
        (0..48_000 * SECONDS as usize * 2).map(|number| ((number / 2) as f32 * 0.05).sin() * if number % 2 == 0 { 0.5 } else { 0.25 }).collect();

    let outputs: Vec<PathBuf> = (0..4).map(|number| folder.join(format!("out{number}.pcm"))).collect();
    let mut arguments: Vec<String> = ["-hide_banner", "-loglevel", "error", "-y"].map(String::from).to_vec();
    // Read little before the decoding starts: FFmpeg would read 5 megabytes, more than the stream that is sent.
    arguments.extend(["-analyzeduration", "1000000", "-probesize", "1000000"].map(String::from));
    arguments.extend(input(&folder));
    for (number, output) in outputs.iter().enumerate() {
        arguments.extend(["-map".into(), format!("0:a:{number}"), "-t".into(), "2".into(), "-f".into(), "s24le".into()]);
        arguments.push(output.to_str().expect("a path").into());
    }
    let mut receiver = Command::new("ffmpeg").args(&arguments).stderr(Stdio::piped()).spawn().expect("ffmpeg runs");
    std::thread::sleep(Duration::from_millis(500)); // it opens its socket

    let mut multiplexer = Multiplexer::new(&setup()).expect("a good setup");
    let mut sender = Sender::new(destination).expect("a sender");
    let mut packer = UncompressedAudio::new(2).expect("2 channels");
    let delay = 9000; // 100 milliseconds
    let mut next = [0; 3];
    let mut frame = 0;
    while multiplexer.clock() < SECONDS * 90_000 {
        let ahead = multiplexer.clock() + 4500;
        for (stream, units) in coded.iter().enumerate() {
            while let Some((time, data)) = units.get(next[stream]).filter(|unit| unit.0 <= ahead) {
                multiplexer.push(0x101 + stream as u16, delay + time, data).expect("room");
                next[stream] += 1;
            }
        }
        while frame * 90_000 / 48_000 <= ahead as usize && (frame + FRAMES) * 2 <= samples.len() {
            let unit = packer.pack(&samples[frame * 2..(frame + FRAMES) * 2]).expect("whole frames");
            multiplexer.push(0x104, delay + (frame * 90_000 / 48_000) as u64, &unit).expect("room");
            frame += FRAMES;
        }
        sender.send(&mut multiplexer).expect("sent");
        if receiver.try_wait().expect("a status").is_some() {
            break; // it has its two seconds
        }
    }
    assert_eq!((multiplexer.counters().late_units, multiplexer.counters().dropped_units), (0, 0));
    for _ in 0..50 {
        if receiver.try_wait().expect("a status").is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = receiver.kill(); // only when it got too little
    let result = receiver.wait_with_output().expect("ffmpeg ends");
    let messages = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "FFmpeg got too little: {messages}");

    for (number, output) in outputs.iter().enumerate() {
        let audio = std::fs::read(output).expect("decoded audio");
        // Two seconds of two channels of 3 bytes, all but the first and last frame.
        assert!(audio.len() > 48_000 * 6 * 19 / 10, "stream {number}: only {} bytes; {messages}", audio.len());
        assert!(audio.iter().filter(|byte| **byte != 0).count() > audio.len() / 2, "stream {number} is silent");
        if number == 3 {
            // The uncompressed audio comes out as it went in, from wherever the receiver joined.
            let sent: Vec<u8> = samples.iter().flat_map(|sample| ((sample * 8_388_608.0).round() as i32).to_le_bytes().into_iter().take(3)).collect();
            assert!(sent.windows(6000).step_by(6).any(|part| part == &audio[..6000]), "302M audio differs from what was sent");
        }
    }
    std::fs::remove_dir_all(folder).ok();
}

#[test]
#[ignore = "needs ffmpeg"]
fn ffmpeg_plays_every_stream_from_unicast() {
    let port = free_port();
    let destination =
        Destination { address: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port), real_time_protocol: false, time_to_live: 1, interface: None };
    play("unicast", destination, |_| vec!["-i".into(), format!("udp://127.0.0.1:{port}?timeout=5000000")]);
}

#[test]
#[ignore = "needs ffmpeg"]
fn ffmpeg_plays_every_stream_from_multicast_by_its_session_description() {
    let port = free_port();
    let destination = Destination {
        address: SocketAddrV4::new(Ipv4Addr::new(239, 255, 42, 75), port),
        real_time_protocol: true,
        time_to_live: 1,
        interface: Some(Ipv4Addr::LOCALHOST),
    };
    let description = destination.session_description("Ward-Beck test").expect("an SDP for RTP");
    play("multicast", destination, |folder| {
        let file = folder.join("stream.sdp");
        std::fs::write(&file, &description).expect("written");
        let options = ["-protocol_whitelist", "file,udp,rtp", "-localaddr", "127.0.0.1", "-i"].map(String::from);
        options.into_iter().chain([file.to_str().expect("a path").into()]).collect()
    });
}
