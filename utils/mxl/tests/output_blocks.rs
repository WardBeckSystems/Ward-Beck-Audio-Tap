// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The recorded output blocks of `MxlFlow` (Ward-Beck-Audio-Tap#106): a fixed run of writes through every writer
//! gives the same ring bytes, header bytes and views as the code before the flow was split into parts.
//!
//! Why: other processes map these files. A change of the flow's structure must not change one byte of them. The
//! digests below were recorded with the code before the split.

use serde_json::Value;
use wbs_mxl::{clock_position, current_tai_ns, write_planar, write_planar_at, MxlFlow};

const RATE: u32 = 48_000;
const LENGTH: usize = 4800;

/// Gives the FNV (Fowler-Noll-Vo) 1a digest of `bytes`, 64 bits.
fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| (hash ^ byte as u64).wrapping_mul(0x100_0000_01b3))
}

/// Gives a born flow in a new empty folder, and that folder.
fn flow(name: &str, channel_count: usize) -> (std::path::PathBuf, MxlFlow) {
    flow_of_length(name, channel_count, LENGTH)
}

/// Gives a born flow like `flow`, with a ring of `buffer_length` frames.
fn flow_of_length(name: &str, channel_count: usize, buffer_length: usize) -> (std::path::PathBuf, MxlFlow) {
    let base = std::env::temp_dir().join(format!("wbs-mxl-blocks-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let flow = MxlFlow::new(&base.to_string_lossy(), "dom", "wbs-flow-blocks", "BLOCKS", RATE, channel_count, buffer_length, 256, "generator");
    flow.set_clock_locked(false);
    flow.birth();
    (base, flow)
}

/// Gives one block of `frame_count` samples for each of `channel_count` channels, the same on each run.
fn block(seed: usize, channel_count: usize, frame_count: usize) -> Vec<Vec<f64>> {
    (0..channel_count)
        .map(|channel| (0..frame_count).map(|frame| (((seed + channel * 977 + frame * 31) % 2003) as f64 - 1001.0) / 1009.0).collect())
        .collect()
}

/// Takes the time fields out of a view. Why: they differ on each run.
fn without_time(mut view: Value) -> String {
    for key in ["tai_timestamp_ns", "ntp_sec", "second_of_10"] {
        if let Some(object) = view.as_object_mut() {
            object.remove(key);
        }
    }
    view.to_string()
}

/// Gives the digests of all that a reader sees of the flow: ring.data, ring.header (without its time), and the views.
fn record(flow: &MxlFlow) -> Vec<u64> {
    flow.meter_read(LENGTH);
    let data = std::fs::read(std::path::Path::new(flow.flow_dir()).join("ring.data")).unwrap();
    let mut header = std::fs::read(std::path::Path::new(flow.flow_dir()).join("ring.header")).unwrap();
    header[24..32].fill(0);
    let planar: Vec<u8> = flow.read_planar(LENGTH - 100, 300).iter().flatten().flat_map(|sample| sample.to_le_bytes()).collect();
    let mut views = vec![digest(&data), digest(&header), digest(&planar), digest(without_time(flow.get_waveform_bins()).as_bytes()), digest(without_time(flow.ring_snapshot(90)).as_bytes())];
    if flow.channel_count >= 2 {
        views.push(digest(without_time(flow.get_samples(LENGTH as i64 - 7, 64)).as_bytes()));
    }
    views
}

/// Runs every writer on a flow of `channel_count` channels and gives the record after each step.
fn run(name: &str, channel_count: usize) -> Vec<Vec<u64>> {
    let (base, flow) = flow(name, channel_count);
    let mut records = Vec::new();
    let stereo = block(1, 2, 1000);
    flow.write_frames(&stereo[0], &stereo[1]);
    records.push(record(&flow));
    // Across the ring end.
    let stereo = block(2, 2, 4100);
    flow.write_frames(&stereo[0], &stereo[1]);
    records.push(record(&flow));
    write_planar(&flow, &block(3, channel_count, 4750));
    records.push(record(&flow));
    flow.write_planar(&block(4, channel_count, 333));
    records.push(record(&flow));
    write_planar_at(&flow, 9 * LENGTH as u64 + 4700, &block(5, channel_count, 256));
    records.push(record(&flow));
    flow.clear();
    records.push(record(&flow));
    let _ = std::fs::remove_dir_all(&base);
    records
}

#[test]
fn a_mono_flow_gives_the_recorded_blocks() {
    assert_eq!(run("mono", 1), MONO, "{:#x?}", run("mono", 1));
}

#[test]
fn a_stereo_flow_gives_the_recorded_blocks() {
    assert_eq!(run("stereo", 2), STEREO, "{:#x?}", run("stereo", 2));
}

#[test]
fn an_eight_channel_flow_gives_the_recorded_blocks() {
    assert_eq!(run("eight", 8), EIGHT, "{:#x?}", run("eight", 8));
}

/// The clock and the dropout counters: `write_frames` and the function `write_planar` count a slip from the clock,
/// the method `write_planar` moves to the clock and counts nothing, as before the split.
#[test]
fn slips_from_the_clock_count_as_recorded() {
    // One second of ring: a slip of a quarter second is then far over the limit, and under the one second of a stop.
    const RING: usize = 48_000;
    let (base, flow) = flow_of_length("clock", 2, RING);
    flow.set_clock_locked(true);
    let samples = block(6, 2, 480);
    let counts = || (flow.header().overrun_count, flow.header().underrun_count);
    let put_head = |offset: i64| {
        let now = clock_position(current_tai_ns(), RATE, RING) as i64;
        flow.write_head.store((now - 480 + offset).rem_euclid(RING as i64) as usize, std::sync::atomic::Ordering::Release);
    };
    flow.write_frames(&samples[0], &samples[1]);
    assert_eq!(counts(), (0, 0), "the first write is no dropout");
    put_head(-12_000);
    write_planar(&flow, &samples);
    assert_eq!(counts(), (0, 1), "behind the clock is an underrun");
    put_head(12_000);
    flow.write_frames(&samples[0], &samples[1]);
    assert_eq!(counts(), (1, 1), "ahead of the clock is an overrun");
    put_head(-12_000);
    flow.write_planar(&samples);
    assert_eq!(counts(), (1, 1), "the method write_planar counts nothing");
    flow.count_underrun();
    assert_eq!(counts(), (1, 2));
    let _ = std::fs::remove_dir_all(&base);
}

const MONO: [[u64; 5]; 6] = [
    [0x3d6aee35d11ae0b1, 0x61c88fa1d476332e, 0xe62e36dfcb4f4d54, 0x361c695c98497d5b, 0xb6293fc1c7bdcc3c],
    [0xb225a8c951097cf0, 0xcd8ff267e41960b8, 0xfc7e4d245352d230, 0x827463b55268c126, 0x907eed2b9d02b5a9],
    [0x986c082f0607d7de, 0xdbfb3cf61469b389, 0x3383b541630f40bc, 0xc134d212db20b6ed, 0x9e2f027aed112a65],
    [0x7f7be7ba7b688484, 0x0ab4e84a6b781e76, 0x3383b541630f40bc, 0xa39fb84662340a9a, 0x839c112ee8a32097],
    [0x276706a402d4c8f1, 0xb18859b9ac1675df, 0xcd018181d139888d, 0x551ea88993ba5328, 0x9b0a1110dda4a492],
    [0x044bbed217e07f25, 0xb18859b9ac1675df, 0x74b4429a2fdd70e5, 0x79ade623c33108f8, 0xf8ea1ba81f95d230],
];
const STEREO: [[u64; 6]; 6] = [
    [0x08f8af5e751adfd7, 0xa972b05901366e51, 0x10ef91ac7add5c80, 0x842787154c9cb7a0, 0xf133bf4143153bd2, 0x45437219f4bbe45d],
    [0x5758ee2d22e45e9a, 0x3b0e3c4502cb9777, 0x49c41a5faab3adde, 0xf8712e96efdb3a99, 0x06d973d476bf8993, 0x9bfcc4a24f181dbf],
    [0xf071a6fd092968e4, 0xab7d5b430cf1b9c6, 0xa46ddff353850b08, 0xd7aacfbc7f96f8be, 0x007690bf5a3458c4, 0x67a7a329fbd36cde],
    [0x63047b33236cbe33, 0x9970f9d00bd3bfb9, 0xa46ddff353850b08, 0x7623948d3c556856, 0xabe6ecf5eee04b22, 0x93d0ec02529294f4],
    [0x2d847d552037d197, 0xa5d69022cbaa9bc0, 0xdc6d8f3a74fa6798, 0x8923820d67645f18, 0x7c583b28e7873782, 0xff6dbd364684d175],
    [0x0a6fb8af536edb25, 0xa5d69022cbaa9bc0, 0x89290f58593c8ea5, 0xd77c5d5d7de719a7, 0xee4932e75b721670, 0x1cd603ae2afeb4cd],
];
const EIGHT: [[u64; 6]; 6] = [
    [0xbf3ac2b2a76897d7, 0x8d1cae4cef81c29b, 0x42ae826e36239c80, 0x0afafff3abe94ea6, 0xd640338293d1a8d3, 0x21ee2f875a4a41f7],
    [0xb6f71600f9c32e9a, 0x7eaf20d40877007d, 0xdf2953074cbf3cde, 0x1730e3a88c53896b, 0x3923900077748f0f, 0x6a7138e93aa6f595],
    [0x89d5fc89fc2566cf, 0x2adc0e89f00c13c4, 0xd224f4836777982a, 0x66f6bec5382dade0, 0x9f4e974dd1e8467c, 0x8788a17614625eec],
    [0xef422878c5c9466c, 0x25ea6376b7d531f3, 0xd224f4836777982a, 0xfb61ad82d24ace30, 0x3f6804170482e6ca, 0x6f6394ac1c9e145a],
    [0xb06b458f9bc17c1c, 0x9d607a12b65327d2, 0x5ad87a3c23fd0006, 0x4814835d81481ba2, 0x54e7db40250ab821, 0x376c71d25490a16b],
    [0x1100fdb97cd50325, 0x9d607a12b65327d2, 0x1679c52cd5075125, 0x6743332afa71b519, 0xfe834f5c1b35640e, 0x2666acaa09fbc913],
];
