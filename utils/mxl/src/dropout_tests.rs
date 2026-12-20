// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Tests of the audio path with no allocation and of the dropout counts in the header (Tap #17, docs/ELASTIC-DSP.md
//! steps 1 and 2).
//!
//! Why a separate file: the tests of flow.rs and helpers.rs for one change, apart from the files that other work
//! changes at the same time.

use super::*;

/// Gives a new empty shared memory base for one test. Why: the tests must not touch /dev/shm/mxl of the live Tap.
fn base(name: &str) -> String {
    let folder = std::env::temp_dir().join(format!("wbs-mxl-drop-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    folder.to_string_lossy().into_owned()
}

/// python_round with no String gives the same bits as the old format! + parse, on many values and places.
#[test]
fn python_round_without_a_string_is_the_same_number() {
    let old = |value: f64, digits: usize| -> f64 { format!("{:.*}", digits, value).parse().unwrap_or(value) };
    let mut value = 0.123456789f64;
    for step in 0..20000 {
        value = (value * 1103515245.0 + 12345.0) % 2.0 - 1.0;
        let sample = value * 10f64.powi((step % 12) - 4);
        for digits in [0, 2, 3, 4, 5] {
            assert_eq!(python_round(sample, digits).to_bits(), old(sample, digits).to_bits(), "python_round({sample}, {digits})");
        }
    }
    for sample in [0.125, -0.00001, 2.6453333, 1e300, -1e308, f64::MAX, f64::MIN_POSITIVE, 0.0, -0.0] {
        assert_eq!(python_round(sample, 5).to_bits(), old(sample, 5).to_bits(), "python_round({sample}, 5)");
    }
    assert!(python_round(f64::NAN, 2).is_nan());
}

/// A write and a read into kept buffers give the samples back, across the ring end.
#[test]
fn read_into_keeps_its_buffers_and_wraps() {
    let base = base("into");
    let flow = MxlFlow::new(&base, "dom", "wbs-flow-into", "INTO", 48000, 2, 480, 256, "generator");
    flow.set_clock_locked(false);
    flow.birth();
    write_planar_at(&flow, 470, &[(0..20).map(|index| index as f64 / 32.0).collect(), vec![-0.5; 20]]);
    let mut out: Vec<Vec<f32>> = Vec::new();
    flow.read_planar_into(470, 20, &mut out);
    assert_eq!(out.len(), 2);
    assert_eq!(out[0], (0..20).map(|index| index as f32 / 32.0).collect::<Vec<_>>());
    assert!(out[1].iter().all(|&sample| sample == -0.5));
    let pointer = out[0].as_ptr();
    flow.read_planar_into(0, 10, &mut out);
    assert_eq!(out[0].as_ptr(), pointer, "the same buffer, no new allocation");
    assert_eq!(out[0][..], (10..20).map(|index| index as f32 / 32.0).collect::<Vec<_>>()[..]);
    let _ = fs::remove_dir_all(&base);
}

/// A clock-locked writer that slips past CLOCK_SLIP_MAXIMUM_SECONDS counts one underrun (behind) in the shared header; the
/// first write and an in-time write count nothing; `count_underrun` adds one more.
#[test]
fn a_slip_counts_in_the_header() {
    let base = base("slip");
    let flow = MxlFlow::new(&base, "dom", "wbs-flow-slip", "SLIP", 48000, 1, 48000, 256, "generator");
    flow.set_clock_locked(true);
    flow.birth();
    write_planar(&flow, &[vec![0.0; 48]]);
    assert_eq!(flow.header().underrun_count + flow.header().overrun_count, 0, "the first write starts on the clock");
    // Set the head 0.2 s behind the clock: the next write is late, a gap.
    let now = clock_position(current_tai_ns(), 48000, 48000);
    flow.write_head.store((now + 48000 - 9600) % 48000, Ordering::Release);
    write_planar(&flow, &[vec![0.0; 48]]);
    assert_eq!(flow.header().underrun_count, 1);
    assert_eq!(flow.header().overrun_count, 0);
    write_planar(&flow, &[vec![0.0; 48]]);
    assert_eq!(flow.header().underrun_count, 1, "in time: no count");
    flow.count_underrun();
    assert_eq!(flow.header().underrun_count, 2);
    assert_eq!(flow.read_header()["underrun_count"], 2);
    let _ = fs::remove_dir_all(&base);
}

/// Writers that make one flow's files at the same time, each with another size, never fault: each makes its new
/// ring.data under its own name before the rename.
///
/// Why: with one shared `ring.data.new`, a writer's open truncated another writer's new file after its set_len; that
/// one renamed it into place, mapped it and faulted on its first write (SIGBUS, Ward-Beck-Audio-Tap#66: two tests of
/// one test process wrote one receiver flow). A fault ends the whole test process, so the old code fails here at once.
#[test]
fn writers_that_make_one_flow_at_once_never_fault() {
    let base = base("makers");
    // Four writers of one flow, each with its own channel count, so that each make finds the other's size and makes
    // the ring again. All are made before any starts (a new flow clears the folder of an earlier run).
    let flows: Vec<_> = (1..=4usize).map(|channels| (channels, MxlFlow::new(&base, "dom", "wbs-flow-made-at-once", "SAME", 48000, channels, 2400, 256, "generator"))).collect();
    let go = std::sync::Arc::new(std::sync::Barrier::new(flows.len()));
    let all: Vec<_> = flows
        .into_iter()
        .map(|(channels, flow)| {
            let go = go.clone();
            std::thread::spawn(move || {
                go.wait();
                for _ in 0..300 {
                    let maps = flow.initialise_files().expect("the files");
                    // SAFETY: the writer's own map of channel count × 2400 Float32 (initialise_files maps that size).
                    unsafe { std::ptr::write_bytes(maps.data_writer, 0x3f, channels * 2400 * 4) };
                }
            })
        })
        .collect();
    for handle in all {
        handle.join().unwrap();
    }
    let left: Vec<_> = fs::read_dir(Path::new(&base).join("dom").join("wbs-flow-made-at-once")).unwrap().flatten().map(|entry| entry.file_name()).collect();
    assert!(left.iter().all(|name| !name.to_string_lossy().starts_with("ring.data.new")), "no new file left: {left:?}");
    let _ = fs::remove_dir_all(&base);
}
