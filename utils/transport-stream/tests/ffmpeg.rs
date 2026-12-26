// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The demultiplexer against FFmpeg: FFmpeg makes a stream with two programmes and five audio codings, and each
//! stream that comes out must be, byte for byte, what FFmpeg itself takes out.
//!
//! It needs the `ffmpeg` program, so it runs only when asked: `cargo test -p wbs-transport-stream -- --ignored`.

use std::process::Command;

use wbs_transport_stream::{AudioCoding, Demultiplexer};

fn ffmpeg(arguments: &[&str]) -> Vec<u8> {
    let output = Command::new("ffmpeg").args(["-hide_banner", "-loglevel", "error", "-y"]).args(arguments).output().expect("ffmpeg runs");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    output.stdout
}

#[test]
#[ignore = "needs ffmpeg"]
fn agrees_with_ffmpeg_on_two_programmes_of_audio() {
    let path = std::env::temp_dir().join(format!("wbs-transport-stream-{}.ts", std::process::id()));
    let file = path.to_str().expect("a readable path");
    let codings = [
        (AudioCoding::Mpeg, "mp2", "eng"),
        (AudioCoding::AacAdts, "aac", "fra"),
        (AudioCoding::Ac3, "ac3", "spa"),
        (AudioCoding::EnhancedAc3, "eac3", "deu"),
        (AudioCoding::Pcm302m, "s302m", "ita"),
    ];
    let mut arguments: Vec<String> = Vec::new();
    for number in 0..codings.len() {
        let frequency = 300 * (number + 1);
        arguments.extend(["-f", "lavfi", "-i"].map(String::from));
        arguments.push(format!("sine=frequency={frequency}:sample_rate=48000:duration=2"));
    }
    for number in 0..codings.len() {
        arguments.extend(["-map".into(), format!("{number}:a")]);
    }
    for (number, (_, coder, language)) in codings.iter().enumerate() {
        arguments.extend([format!("-c:a:{number}"), coder.to_string(), format!("-ac:a:{number}"), "2".into()]);
        arguments.extend([format!("-metadata:s:a:{number}"), format!("language={language}")]);
    }
    arguments.extend(["-strict", "-2", "-program", "program_num=1:st=0:st=1", "-program", "program_num=2:st=2:st=3:st=4", "-f", "mpegts"].map(String::from));
    arguments.push(file.into());
    ffmpeg(&arguments.iter().map(String::as_str).collect::<Vec<_>>());

    let mut demultiplexer = Demultiplexer::new();
    let bytes = std::fs::read(&path).expect("the stream");
    let mut units: Vec<_> = bytes.chunks(7 * 188).flat_map(|datagram| demultiplexer.push(datagram)).collect();
    units.extend(demultiplexer.finish());

    let programs = demultiplexer.programs();
    assert_eq!(programs.iter().map(|program| program.streams.len()).collect::<Vec<_>>(), vec![2, 3]);
    let streams: Vec<_> = programs.iter().flat_map(|program| &program.streams).collect();
    for (number, (stream, (coding, _, language))) in streams.iter().zip(codings).enumerate() {
        assert_eq!(stream.audio, Some(coding));
        assert_eq!(stream.language.as_deref(), Some(language));
        let own: Vec<_> = units.iter().filter(|unit| unit.packet_identifier == stream.packet_identifier).collect();
        let data: Vec<u8> = own.iter().flat_map(|unit| unit.data.iter().copied()).collect();
        let expected = ffmpeg(&["-i", file, "-map", &format!("0:a:{number}"), "-c", "copy", "-f", "data", "-"]);
        assert!(!data.is_empty());
        assert!(data == expected, "stream {number}: {} bytes, FFmpeg gives {}", data.len(), expected.len());
        let times: Vec<u64> = own.iter().filter_map(|unit| unit.presentation_timestamp).collect();
        assert_eq!(times.len(), own.len());
        assert!(times.windows(2).all(|pair| pair[0] < pair[1]));
    }
    let counters = demultiplexer.counters();
    assert_eq!((counters.continuity_errors, counters.checksum_errors, counters.damaged_units, counters.synchronisation_losses), (0, 0, 0, 0));
    std::fs::remove_file(path).ok();
}
