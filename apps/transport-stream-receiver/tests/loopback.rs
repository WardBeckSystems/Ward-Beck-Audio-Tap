// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The whole receiver over loopback, with FFmpeg as the sender: a stream with MPEG audio, AAC
//! (Advanced Audio Coding), AC-3 (Audio Codec 3), E-AC-3 and ST 302, one tone each, and FFmpeg's own ST 2022-1 FEC
//! (Forward Error Correction) as the reference. Datagrams are dropped on the way. No flow of the computer is written:
//! the samples go to a list.
//!
//! Needs FFmpeg: `cargo test -p wbs-transport-stream-receiver --test loopback -- --include-ignored`.

use std::collections::BTreeMap;
use std::net::{SocketAddrV4, UdpSocket};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use wbs_transport_stream_receiver::engine::{Engine, Sink, RATE};
use wbs_transport_stream_receiver::settings::Settings;
use wbs_transport_stream_receiver::worker::listen;

#[derive(Default)]
struct Kept {
    /// packet identifier → (first position, next position, planar samples, jumps)
    streams: BTreeMap<u16, (u64, u64, Vec<Vec<f32>>, u64)>,
}

impl Sink for Kept {
    fn write(&mut self, packet_identifier: u16, _language: Option<&str>, position: u64, planar: &[Vec<f32>]) {
        let kept = self.streams.entry(packet_identifier).or_insert_with(|| (position, position, vec![Vec::new(); planar.len()], 0));
        if position != kept.1 {
            kept.3 += 1;
        }
        kept.1 = position + planar[0].len() as u64;
        for (all, piece) in kept.2.iter_mut().zip(planar) {
            all.extend_from_slice(piece);
        }
    }
    fn close(&mut self, _packet_identifier: u16) {}
}

/// The strongest frequency of the middle of a channel, by its zero crossings.
fn frequency(samples: &[f32]) -> f64 {
    let middle = &samples[samples.len() / 4..samples.len() * 3 / 4];
    let crossings = middle.windows(2).filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0).count();
    crossings as f64 * RATE as f64 / middle.len() as f64
}

/// Sends the test stream with FFmpeg to `port` and gives it to the engine, dropping the media datagrams that `drop`
/// names on each path (two paths: the same datagrams are given to both).
fn run(port: u16, two_paths: bool, repair: bool, drop: impl Fn(usize, u64) -> bool) -> (Engine, Kept) {
    let address: SocketAddrV4 = format!("127.0.0.1:{port}").parse().unwrap();
    let mut settings = Settings { forward_error_correction: repair, buffer_milliseconds: 600, offset_milliseconds: 1500, ..Settings::default() };
    settings.paths[0] = Some(address);
    let mut sockets: Vec<(Option<usize>, UdpSocket)> = vec![(Some(0), listen(address, [0, 0, 0, 0].into()).unwrap())];
    for above in [2, 4] {
        sockets.push((None, listen(SocketAddrV4::new(*address.ip(), port + above), [0, 0, 0, 0].into()).unwrap()));
    }
    let mut command = Command::new("ffmpeg");
    command.args(["-hide_banner", "-loglevel", "error", "-re"]);
    let tones = [300, 500, 700, 900, 1100];
    for tone in tones {
        command.args(["-f", "lavfi", "-i", &format!("sine=frequency={tone}:sample_rate=48000:duration=5,aformat=channel_layouts=stereo")]);
    }
    for number in 0..tones.len() {
        command.args(["-map", &format!("{number}:a")]);
    }
    command.args(["-c:a:0", "mp2", "-c:a:1", "aac", "-c:a:2", "ac3", "-c:a:3", "eac3", "-c:a:4", "s302m", "-strict", "-2"]);
    // FFmpeg's RTP (Real-time Transport Protocol) muxer makes one programme; several are in the library's own tests
    if repair {
        command.args(["-fec", "prompeg=l=5:d=5"]);
    }
    command.args(["-muxrate", "4000000", "-f", "rtp_mpegts", &format!("rtp://{address}")]);
    let mut sender = command.stdout(Stdio::null()).spawn().expect("FFmpeg");
    let (mut engine, mut kept) = (Engine::new(settings), Kept::default());
    let start = Instant::now();
    let mut buffer = [0u8; 65536];
    let mut number = 0u64;
    let mut ended = None;
    while ended.is_none_or(|at: Instant| at.elapsed() < Duration::from_secs(3)) {
        let now = start.elapsed().as_secs_f64();
        for (path, socket) in &sockets {
            while let Ok(length) = socket.recv(&mut buffer) {
                match path {
                    Some(_) => {
                        number += 1;
                        for path in 0..if two_paths { 2 } else { 1 } {
                            if !drop(path, number) {
                                engine.media(path, &buffer[..length], now);
                            }
                        }
                    }
                    None => engine.receiver.repair_datagram(&buffer[..length], now),
                }
            }
        }
        engine.step(now, 1_000_000 + (now * RATE as f64) as u64, &mut kept);
        if ended.is_none() && sender.try_wait().unwrap().is_some() {
            ended = Some(Instant::now());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    sender.wait().unwrap();
    (engine, kept)
}

fn check_audio(engine: &Engine, kept: &Kept, what: &str) {
    assert_eq!(engine.demultiplexer.programs().len(), 1, "{what}");
    assert_eq!(kept.streams.len(), 5, "{what}: {:?}", engine.streams.values().map(|stream| &stream.error).collect::<Vec<_>>());
    for ((packet_identifier, (first, _, channels, jumps)), tone) in kept.streams.iter().zip([300.0, 500.0, 700.0, 900.0, 1100.0]) {
        let seconds = channels[0].len() as f64 / RATE as f64;
        assert_eq!(channels.len(), 2, "{what} {packet_identifier}");
        assert!(seconds > 4.5, "{what} {packet_identifier}: {seconds} s");
        assert!((frequency(&channels[0]) - tone).abs() < 3.0, "{what} {packet_identifier}: {} Hz", frequency(&channels[0]));
        assert_eq!(*jumps, 0, "{what} {packet_identifier}");
        // together in the stream, together on the clock (within the encoders' own delays)
        let apart = (*first as i64 - kept.streams.values().next().unwrap().0 as i64).abs();
        assert!(apart < RATE as i64 / 10, "{what} {packet_identifier}: {apart} samples");
    }
    assert_eq!(engine.demultiplexer.counters().continuity_errors, 0, "{what}");
}

#[test]
#[ignore = "needs FFmpeg"]
fn every_audio_stream_is_decoded() {
    let (engine, kept) = run(41200, false, false, |_, _| false);
    check_audio(&engine, &kept, "clean");
    assert_eq!(engine.receiver.counters().lost, 0);
    assert_eq!(engine.slips, 0);
}

#[test]
#[ignore = "needs FFmpeg"]
fn lost_datagrams_are_repaired_from_the_forward_error_correction_of_ffmpeg() {
    // one datagram in 23 is lost: the column or row of the 5 by 5 matrix gives it back. The last matrix of the
    // stream has no FEC, so the loss stops before the end.
    let (engine, kept) = run(41210, false, true, |_, number| number % 23 == 7 && number < 1500);
    check_audio(&engine, &kept, "repaired");
    let counters = engine.receiver.counters();
    assert!(counters.recovered > 20 && counters.lost == 0, "{counters:?}");
}

#[test]
#[ignore = "needs FFmpeg"]
fn a_lost_path_is_not_heard() {
    // path one stops for good a third of the way; path two loses a few datagrams before that
    let (engine, kept) = run(41220, true, false, |path, number| if path == 0 { number > 500 } else { number < 400 && number % 11 == 0 });
    check_audio(&engine, &kept, "one path");
    let counters = engine.receiver.counters();
    assert!(counters.lost == 0 && counters.path_missing[0] > 300 && counters.path_missing[1] > 0, "{counters:?}");
}
