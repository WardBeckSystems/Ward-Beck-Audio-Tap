// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The running output: two console flows in an MXL (Media eXchange Layer) test folder, POSTed out as a programme
//! over unicast and multicast on the loopback, received by FFmpeg (a receiver of a different maker) and by our own
//! receiver with FEC (Forward Error Correction) and dropped datagrams. An outside video encoder is FFmpeg too.
//!
//! Needs FFmpeg and multicast on the loopback: `cargo test -p wbs-transport-stream-sender --test output -- --ignored`.

use std::net::UdpSocket;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use wbs_transport_stream::{Demultiplexer, Receiver};
use wbs_transport_stream_sender::{post, status, worker};

/// A flow of a tone that is written on the media clock until `stop`.
fn tone(folder: &std::path::Path, identifier: &str, hertz: f64, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    let flow = Arc::new(wbs_mxl::MxlFlow::new(&folder.to_string_lossy(), wbs_mxl::ENGINE_DOMAIN_ID, identifier, identifier, 48_000, 2, 48_000, 256, "generator"));
    flow.set_clock_locked(false);
    flow.birth();
    wbs_mxl::register_flow(flow.clone());
    std::thread::spawn(move || {
        let mut position = wbs_mxl::media_now(48_000);
        while !stop.load(Ordering::Relaxed) {
            let now = wbs_mxl::media_now(48_000);
            let samples: Vec<f64> = (position..now).map(|number| 0.25 * (std::f64::consts::TAU * hertz * (number % 48_000) as f64 / 48_000.0).sin()).collect();
            wbs_mxl::write_planar_at(&flow, position, &[samples.clone(), samples]);
            position = now;
            std::thread::sleep(Duration::from_millis(5));
        }
    })
}

/// The strongest frequency of mono 16-bit samples, by the zero crossings.
fn frequency(samples: &[u8]) -> f64 {
    let values: Vec<i16> = samples.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect();
    let crossings = values.windows(2).filter(|pair| pair[0] < 0 && pair[1] >= 0).count();
    crossings as f64 * 48_000.0 / values.len() as f64
}

#[test]
#[ignore = "needs FFmpeg"]
fn flows_and_an_outside_picture_go_out_and_are_decoded() {
    let folder = std::env::temp_dir().join(format!("wbs-transport-stream-output-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::env::set_var("WBS_LOG_FILE", folder.join("tap.log"));
    wbs_common::profile::set_unsaved(wbs_common::profile::Profile::Full);
    let stop = Arc::new(AtomicBool::new(false));
    let tones = [tone(&folder, "test-tone-one", 500.0, stop.clone()), tone(&folder, "test-tone-two", 3000.0, stop.clone())];
    worker::start();
    let streams = json!([
        {"flow": "test-tone-one", "coding": "mp2", "language": "eng"}, {"flow": "test-tone-two", "coding": "aac", "language": "fra"},
        {"flow": "test-tone-one", "coding": "ac3", "language": "spa"}, {"flow": "test-tone-two", "coding": "302m", "language": "deu"},
    ]);
    for (address, input) in [("127.0.0.1:41410", "udp://127.0.0.1:41410"), ("239.77.68.5:41420", "udp://239.77.68.5:41420?localaddr=127.0.0.1")] {
        let capture = folder.join("capture.ts");
        let mut receiver = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(format!("{input}{}fifo_size=200000&overrun_nonfatal=1", if input.contains('?') { "&" } else { "?" }))
            .args(["-t", "6", "-map", "0", "-c", "copy", "-f", "mpegts"])
            .arg(&capture)
            .stdout(Stdio::null())
            .spawn()
            .expect("FFmpeg");
        std::thread::sleep(Duration::from_millis(500));
        post(&json!({"address": address, "interface": "127.0.0.1", "real_time_protocol": false, "streams": streams, "video_input": "127.0.0.1:41430", "enabled": true})).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let mut picture = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25:duration=9"])
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-g", "25", "-b:v", "1M", "-f", "mpegts", "udp://127.0.0.1:41430?pkt_size=1316"])
            .spawn()
            .expect("FFmpeg");
        let started = Instant::now();
        while receiver.try_wait().unwrap().is_none() {
            assert!(started.elapsed() < Duration::from_secs(20), "FFmpeg did not get 6 seconds: {}", status());
            std::thread::sleep(Duration::from_millis(100));
        }
        let reply = status();
        assert_eq!(reply["counters"]["late_units"], 0, "{reply}");
        assert_eq!(reply["counters"]["dropped_units"], 0, "{reply}");
        assert!((reply["streams"][0]["true_peak_decibels"].as_f64().unwrap() + 12.0).abs() < 1.0, "{reply}");
        post(&json!({"enabled": false})).unwrap();
        let _ = picture.kill();
        let _ = picture.wait();
        for (number, hertz) in [500.0, 3000.0, 500.0, 3000.0].into_iter().enumerate() {
            let decoded = Command::new("ffmpeg")
                .args(["-hide_banner", "-loglevel", "error", "-i"])
                .arg(&capture)
                .args(["-map", &format!("0:a:{number}"), "-ss", "2", "-t", "2", "-ac", "1", "-ar", "48000", "-f", "s16le", "-"])
                .output()
                .unwrap();
            let found = frequency(&decoded.stdout);
            assert!(decoded.stdout.len() > 180_000 && (found - hertz).abs() < 5.0, "{address} audio {number}: {found} hertz, {} bytes", decoded.stdout.len());
        }
        let pictures = Command::new("ffmpeg").args(["-hide_banner", "-loglevel", "error", "-i"]).arg(&capture).args(["-map", "0:v:0", "-vf", "scale=16:9", "-pix_fmt", "gray", "-f", "rawvideo", "-"]).output().unwrap();
        assert!(pictures.stdout.len() > 16 * 9 * 60, "{address}: {} bytes of pictures, {}", pictures.stdout.len(), String::from_utf8_lossy(&pictures.stderr));
    }
    // RTP (Real-time Transport Protocol) with FEC to our own receiver: one media datagram in 40 is lost on the way and made again
    let media = UdpSocket::bind("127.0.0.1:41440").unwrap();
    let repairs = [UdpSocket::bind("127.0.0.1:41442").unwrap(), UdpSocket::bind("127.0.0.1:41444").unwrap()];
    for socket in repairs.iter().chain([&media]) {
        socket.set_nonblocking(true).unwrap();
    }
    post(&json!({"address": "127.0.0.1:41440", "real_time_protocol": true, "forward_error_correction": true, "streams": streams, "video_input": "", "enabled": true})).unwrap();
    assert!(status()["sdp"].as_str().unwrap().contains("MP2T/90000"));
    let (mut receiver, mut demultiplexer) = (Receiver::new(0.5), Demultiplexer::new());
    let (mut datagram, mut count, mut units) = ([0u8; 2048], 0u32, 0usize);
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(5) {
        let now = started.elapsed().as_secs_f64();
        while let Ok(length) = media.recv(&mut datagram) {
            count += 1;
            if count % 40 != 0 {
                receiver.media(0, &datagram[..length], now);
            }
        }
        for socket in &repairs {
            while let Ok(length) = socket.recv(&mut datagram) {
                receiver.repair_datagram(&datagram[..length], now);
            }
        }
        for payload in receiver.take(now) {
            units += demultiplexer.push(&payload).len();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let protection = receiver.counters();
    assert!(protection.recovered > 5 && protection.lost == 0, "{protection:?}");
    assert!(units > 300 && demultiplexer.counters().continuity_errors == 0, "{units} {:?}", demultiplexer.counters());
    post(&json!({"enabled": false})).unwrap();
    stop.store(true, Ordering::Relaxed);
    for tone in tones {
        tone.join().unwrap();
    }
    let _ = std::fs::remove_dir_all(&folder);
}
