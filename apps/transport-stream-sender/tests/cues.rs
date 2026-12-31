// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Splice cues of SCTE (Society of Cable Telecommunications Engineers) 35 through the running output, on the loopback.
//! FFmpeg makes the picture of an outside encoder, whose clock passes its 33-bit wrap on the way; this test puts cues in
//! it. The output passes them with the picture, and a request inserts one more. The running input receives the stream that
//! was sent, and must list and log the same cues. ffprobe (a reader of a different maker)
//! must find the cue stream in what was sent.
//!
//! Needs FFmpeg: `cargo test -p wbs-transport-stream-sender --test cues -- --ignored`. With `WBS_KEEP_CAPTURE=<folder>` the
//! streams stay there, for a second reader of cues.

use std::net::UdpSocket;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::json;
use wbs_scte35::{checksum, BreakDuration, Direction, SpliceCommand, SpliceDescriptor, SpliceInformationSection, SpliceInsert, SpliceInsertDetails, SplicePoint, CUE_IDENTIFIER, TIME_MASK};
use wbs_transport_stream::{signed_ticks, AccessUnit, Cue, Demultiplexer, Monitor};
use wbs_transport_stream_sender::{insert_cue, post, status, worker};

const PACKET_SIZE: usize = 188;
const CUES: u16 = 0x1f0;
const INPUT: &str = "127.0.0.1:41530";
const OUTPUT: &str = "127.0.0.1:41540";
const OWN_RECEIVER: &str = "127.0.0.1:41550";

/// A stream of H.264 and sound at a constant rate, whose clock starts about 5 seconds before its wrap.
fn encoder_stream(folder: &Path) -> Vec<u8> {
    let file = folder.join("picture.ts");
    let made = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25:duration=14", "-f", "lavfi", "-i", "sine=duration=14"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "25", "-bf", "2", "-b:v", "800k", "-c:a", "mp2"])
        .args(["-output_ts_offset", "95438", "-muxrate", "3000000", "-f", "mpegts"])
        .arg(&file)
        .status()
        .expect("FFmpeg");
    assert!(made.success());
    std::fs::read(file).unwrap()
}

fn packet_identifier(packet: &[u8]) -> u16 {
    u16::from_be_bytes([packet[1] & 0x1f, packet[2]])
}

/// The clock reference of a packet, 90 kilohertz ticks.
fn clock(packet: &[u8]) -> Option<u64> {
    let present = packet[3] & 0x20 != 0 && packet[4] >= 7 && packet[5] & 0x10 != 0;
    present.then(|| u64::from(u32::from_be_bytes([packet[6], packet[7], packet[8], packet[9]])) << 1 | u64::from(packet[10] >> 7))
}

/// Puts the bytes after a pointer field of 0 in packets, with stuffing.
fn packets(packet_identifier: u16, section: &[u8], counter: &mut u8) -> Vec<Vec<u8>> {
    let payload = [&[0], section].concat();
    let [high, low] = packet_identifier.to_be_bytes();
    let part = |(number, part): (usize, &[u8])| {
        let mut packet = vec![0x47, high | if number == 0 { 0x40 } else { 0 }, low, 0x10 | *counter];
        packet.extend(part);
        packet.resize(PACKET_SIZE, 0xff);
        *counter = (*counter + 1) & 0x0f;
        packet
    };
    payload.chunks(PACKET_SIZE - 4).enumerate().map(part).collect()
}

/// The programme table of FFmpeg's stream, with the cue stream and its registration.
fn map_with_cues(stream: &[u8]) -> (u16, Vec<u8>) {
    let mut demultiplexer = Demultiplexer::new();
    demultiplexer.push(stream);
    let program = demultiplexer.programs().remove(0);
    let bytes = |packet_identifier: u16| (0xe000 | packet_identifier).to_be_bytes();
    let mut body = bytes(program.clock_packet_identifier.unwrap()).to_vec();
    body.extend([0xf0, 6, 5, 4, b'C', b'U', b'E', b'I']);
    for (stream_type, identifier) in program.streams.iter().map(|stream| (stream.stream_type, stream.packet_identifier)).chain([(0x86, CUES)]) {
        body.push(stream_type);
        body.extend(bytes(identifier));
        body.extend([0xf0, 0]);
    }
    let [high, low] = program.number.to_be_bytes();
    let mut section = vec![2, 0xb0, (9 + body.len()) as u8, high, low, 0xc3, 0, 0]; // version 1
    section.extend(body);
    section.extend(checksum(&section).to_be_bytes());
    (program.map_packet_identifier, section)
}

/// Puts each cue in place of null packets, when the clock is `seconds` after its start.
fn with_cues(stream: &[u8], cues: &[(f64, Vec<u8>)]) -> Vec<u8> {
    let (map_packet_identifier, map) = map_with_cues(stream);
    let (mut start, mut now, mut counter, mut next, mut waiting) = (None, 0, 0, 0, Vec::new());
    let mut changed = Vec::with_capacity(stream.len());
    for packet in stream.chunks_exact(PACKET_SIZE) {
        if let Some(clock) = clock(packet) {
            now = signed_ticks(*start.get_or_insert(clock), clock);
        }
        if waiting.is_empty() && next < cues.len() && now as f64 >= cues[next].0 * 90_000.0 {
            waiting = packets(CUES, &cues[next].1, &mut counter);
            next += 1;
        }
        match packet_identifier(packet) {
            identifier if identifier == map_packet_identifier => changed.extend(packets(identifier, &map, &mut (packet[3] & 0x0f)).concat()),
            0x1fff if !waiting.is_empty() => changed.extend(waiting.remove(0)),
            _ => changed.extend(packet),
        }
    }
    assert!(next == cues.len() && waiting.is_empty(), "every cue found room");
    changed
}

/// The pictures and the cues of a stream, with the counts of its errors.
fn read(stream: &[u8]) -> (Vec<AccessUnit>, Vec<Cue>) {
    let (mut demultiplexer, mut monitor) = (Demultiplexer::new(), Monitor::default());
    demultiplexer.collect_video();
    demultiplexer.collect_cues();
    demultiplexer.choose(Some(Default::default()));
    let (mut units, mut cues) = (Vec::new(), Vec::new());
    for piece in stream.chunks(7 * PACKET_SIZE) {
        units.extend(demultiplexer.push(piece));
        cues.extend(demultiplexer.take_cues());
        monitor.observe(piece, &demultiplexer.programs(), 0.0);
    }
    let counters = demultiplexer.counters();
    assert_eq!((counters.continuity_errors, counters.checksum_errors, counters.damaged_cues, counters.synchronisation_losses), (0, 0, 0, 0));
    (units, cues)
}

/// Sends the stream of the encoder in the time of its own clock.
fn play(stream: Vec<u8>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let begin = Instant::now();
        let mut start = None;
        for datagram in stream.chunks(7 * PACKET_SIZE) {
            if let Some(clock) = datagram.chunks_exact(PACKET_SIZE).find_map(clock) {
                let due = Duration::from_secs_f64(signed_ticks(*start.get_or_insert(clock), clock) as f64 / 90_000.0);
                std::thread::sleep(due.saturating_sub(begin.elapsed()));
            }
            socket.send_to(datagram, INPUT).unwrap();
        }
    })
}

fn section(command: SpliceCommand, descriptors: Vec<SpliceDescriptor>, time_adjustment: u64) -> Vec<u8> {
    let mut section = SpliceInformationSection::new(command, descriptors);
    section.time_adjustment = time_adjustment;
    section.encode().unwrap()
}

#[test]
#[ignore = "needs FFmpeg"]
fn cues_of_the_encoder_and_our_own_go_out_with_the_picture() {
    let folder = std::env::temp_dir().join(format!("wbs-transport-stream-cues-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::env::set_var("WBS_LOG_FILE", folder.join("tap.log"));
    std::env::set_var("WBS_SHM_BASE", &folder);
    wbs_common::profile::set_unsaved(wbs_common::profile::Profile::Full);

    // the cues of the encoder name pictures of its stream: one after the wrap, warned of before it
    let picture = encoder_stream(&folder);
    let mut own_times: Vec<u64> = read(&picture).0.iter().filter_map(|unit| unit.presentation_timestamp).collect();
    let first = own_times[0];
    own_times.sort_by_key(|time| signed_ticks(first, *time));
    let (leave, back) = (own_times[225], own_times[300]);
    assert!(own_times[0] > TIME_MASK / 2 && leave < TIME_MASK / 2, "the clock wraps on the way");
    let details = SpliceInsertDetails {
        direction: Direction::Out,
        event_identifier_compliance_flag: true,
        point: SplicePoint::Program { presentation_time: Some(leave) },
        break_duration: Some(BreakDuration { auto_return: true, duration: 3 * 90_000 }),
        unique_program_identifier: 1,
        available_number: 0,
        availables_expected: 0,
    };
    let long = (0..3).map(|_| SpliceDescriptor::Other { tag: 0x80, identifier: CUE_IDENTIFIER + 1, bytes: vec![0x31; 200] }).collect();
    let cues = [
        (3.0, section(SpliceCommand::SpliceInsert(SpliceInsert { event_identifier: 41, details: Some(details) }), Vec::new(), 0)),
        // over several packets, and adjusted by a machine before the encoder
        (6.0, section(SpliceCommand::TimeSignal { presentation_time: Some(back.wrapping_sub(12_345) & TIME_MASK) }, long, 12_345)),
        (7.0, section(SpliceCommand::SpliceNull, Vec::new(), 0)),
    ];
    let encoder = with_cues(&picture, &cues);
    let (own_pictures, own_cues) = read(&encoder);
    assert_eq!(own_cues.len(), 3);

    let receiver = UdpSocket::bind(OUTPUT).unwrap();
    receiver.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    worker::start();
    wbs_transport_stream_receiver::worker::start();
    wbs_transport_stream_receiver::post(&json!({"address": OWN_RECEIVER, "real_time_protocol": false, "buffer_milliseconds": 100, "enabled": true})).unwrap();
    let request = json!({"command": "splice_insert", "event_identifier": 99, "direction": "out", "in_milliseconds": 5000, "break_milliseconds": 30000});
    assert!(insert_cue(&request).is_err(), "nothing is turned on");
    // no such flow: the sound is silence. The delay is longer than the 0.7 seconds that FFmpeg sends a picture ahead, so the
    // cues can keep their full warning time.
    post(&json!({"address": OUTPUT, "real_time_protocol": false, "video_input": INPUT, "insert_cues": true, "delay_milliseconds": 1000, "streams": [{"flow": "none", "coding": "302m"}], "enabled": true})).unwrap();
    let (begin, mut sent, mut datagram, mut playing, mut inserted) = (Instant::now(), Vec::new(), vec![0; 65536], None, None);
    while begin.elapsed() < Duration::from_secs(16) {
        if let Ok(length) = receiver.recv(&mut datagram) {
            sent.extend_from_slice(&datagram[..length]);
            receiver.send_to(&datagram[..length], OWN_RECEIVER).unwrap();
        }
        if playing.is_none() && begin.elapsed() > Duration::from_secs(1) {
            playing = Some(play(encoder.clone()));
        }
        if inserted.is_none() && begin.elapsed() > Duration::from_secs(9) {
            inserted = Some(insert_cue(&request).unwrap());
        }
    }
    let (reply, received) = (status(), wbs_transport_stream_receiver::status());
    wbs_transport_stream_receiver::post(&json!({"enabled": false})).unwrap();
    post(&json!({"enabled": false})).unwrap();
    playing.unwrap().join().unwrap();
    std::fs::write(folder.join("encoder.ts"), &encoder).unwrap();
    std::fs::write(folder.join("sent.ts"), &sent).unwrap();
    println!("{}", reply["cues"]);

    assert_eq!((reply["cues"]["passed"].as_u64(), reply["cues"]["inserted"].as_u64(), reply["cues"]["dropped"].as_u64()), (Some(3), Some(1), Some(0)), "{reply}");
    assert_eq!((reply["counters"]["late_units"].as_u64(), reply["counters"]["dropped_units"].as_u64()), (Some(0), Some(0)), "{reply}");
    let (pictures, sent_cues) = read(&sent);
    assert_eq!(sent_cues.len(), 4);
    let splice_time = |cue: &Cue| cue.contents.as_ref().unwrap().splice_time();
    for (cue, own) in sent_cues.iter().zip(&own_cues).take(2) {
        // the same coded picture, before and after the output
        let own_picture = own_pictures.iter().find(|unit| unit.presentation_timestamp == splice_time(own)).expect("the cue names a picture");
        let picture = pictures.iter().find(|unit| unit.data == own_picture.data).expect("the picture went out");
        assert_eq!(splice_time(cue), picture.presentation_timestamp);
        let (warning, own_warning) = (cue.ticks_to_splice().unwrap(), own.ticks_to_splice().unwrap());
        assert!((warning - own_warning).abs() < 9000, "the warning time is kept: {warning} {own_warning}");
    }
    let own = &sent_cues[3];
    assert_eq!(splice_time(own), inserted.unwrap()["splice_time"].as_u64());
    assert!((own.ticks_to_splice().unwrap() - 6 * 90_000).abs() < 9000, "five seconds, and the delay of one second");
    let log = std::fs::read_to_string(folder.join("tap.log")).unwrap();
    assert!(log.contains("splice cue passed") && log.contains("[OUT 41 3S]") && log.contains("splice cue inserted") && log.contains("[OUT 99 30S]"), "{log}");

    let summaries = |reply: &serde_json::Value| reply["cues"]["recent"].as_array().unwrap().iter().map(|cue| (cue["summary"].clone(), cue["splice_time"].clone())).collect::<Vec<_>>();
    assert_eq!(summaries(&received), summaries(&reply), "the input lists what the output sent");
    assert_eq!((received["cues"]["heartbeats"].as_u64(), received["cues"]["damaged"].as_u64(), received["counters"]["continuity_errors"].as_u64(), received["counters"]["packet_identifier_errors"].as_u64()), (Some(1), Some(0), Some(0), Some(0)), "{received}");
    assert_eq!(log.matches("splice cue received").count(), 3);

    // the reader of a different maker
    let probe = Command::new("ffprobe").args(["-v", "error", "-count_packets", "-show_entries", "stream=id,codec_name,nb_read_packets", "-of", "csv=p=0"]).arg(folder.join("sent.ts")).output().unwrap();
    let found = String::from_utf8_lossy(&probe.stdout).into_owned();
    println!("{found}{}", String::from_utf8_lossy(&probe.stderr));
    assert!(found.lines().any(|line| line.starts_with("scte_35,0x300,4")), "{found}");
    if let Ok(keep) = std::env::var("WBS_KEEP_CAPTURE") {
        for name in ["encoder.ts", "sent.ts", "tap.log"] {
            std::fs::copy(folder.join(name), Path::new(&keep).join(name)).unwrap();
        }
    }
    let _ = std::fs::remove_dir_all(&folder);
}
