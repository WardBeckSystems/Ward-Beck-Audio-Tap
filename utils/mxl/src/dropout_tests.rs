// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Tests of the audio path with no allocation and of the dropout counts in the header (Tap #17, docs/ELASTIC-DSP.md
//! steps 1 and 2).
//!
//! Why a separate file: the tests of flow.rs and helpers.rs for one change, apart from the files that other work
//! changes at the same time.

use super::*;

/// Gives a new empty shm base for one test. Why: the tests must not touch /dev/shm/mxl of the live Tap.
fn base(name: &str) -> String {
    let d = std::env::temp_dir().join(format!("wbs-mxl-drop-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    d.to_string_lossy().into_owned()
}

/// py_round with no String gives the same bits as the old format! + parse, on many values and places.
#[test]
fn py_round_without_a_string_is_the_same_number() {
    let old = |x: f64, n: usize| -> f64 { format!("{:.*}", n, x).parse().unwrap_or(x) };
    let mut x = 0.123456789f64;
    for i in 0..20000 {
        x = (x * 1103515245.0 + 12345.0) % 2.0 - 1.0;
        let v = x * 10f64.powi((i % 12) - 4);
        for n in [0, 2, 3, 4, 5] {
            assert_eq!(py_round(v, n).to_bits(), old(v, n).to_bits(), "py_round({v}, {n})");
        }
    }
    for v in [0.125, -0.00001, 2.6453333, 1e300, -1e308, f64::MAX, f64::MIN_POSITIVE, 0.0, -0.0] {
        assert_eq!(py_round(v, 5).to_bits(), old(v, 5).to_bits(), "py_round({v}, 5)");
    }
    assert!(py_round(f64::NAN, 2).is_nan());
}

/// A write and a read into kept buffers give the samples back, across the ring end.
#[test]
fn read_into_keeps_its_buffers_and_wraps() {
    let b = base("into");
    let f = MxlFlow::new(&b, "dom", "wbs-flow-into", "INTO", 48000, 2, 480, 256, "generator");
    f.set_clock_locked(false);
    f.birth();
    write_planar_at(&f, 470, &[(0..20).map(|i| i as f64 / 32.0).collect(), vec![-0.5; 20]]);
    let mut out: Vec<Vec<f32>> = Vec::new();
    f.read_planar_into(470, 20, &mut out);
    assert_eq!(out.len(), 2);
    assert_eq!(out[0], (0..20).map(|i| i as f32 / 32.0).collect::<Vec<_>>());
    assert!(out[1].iter().all(|&v| v == -0.5));
    let p = out[0].as_ptr();
    f.read_planar_into(0, 10, &mut out);
    assert_eq!(out[0].as_ptr(), p, "the same buffer, no new allocation");
    assert_eq!(out[0][..], (10..20).map(|i| i as f32 / 32.0).collect::<Vec<_>>()[..]);
    let _ = fs::remove_dir_all(&b);
}

/// A clock-locked writer that slips past CLOCK_SLIP_MAX_S counts one underrun (behind) in the shared header; the
/// first write and an in-time write count nothing; `count_underrun` adds one more.
#[test]
fn a_slip_counts_in_the_header() {
    let b = base("slip");
    let f = MxlFlow::new(&b, "dom", "wbs-flow-slip", "SLIP", 48000, 1, 48000, 256, "generator");
    f.set_clock_locked(true);
    f.birth();
    write_planar(&f, &[vec![0.0; 48]]);
    assert_eq!(f.header().underrun_count + f.header().overrun_count, 0, "the first write starts on the clock");
    // Set the head 0.2 s behind the clock: the next write is late, a gap.
    let now = clock_position(current_tai_ns(), 48000, 48000);
    f.write_head.store((now + 48000 - 9600) % 48000, Ordering::Release);
    write_planar(&f, &[vec![0.0; 48]]);
    assert_eq!(f.header().underrun_count, 1);
    assert_eq!(f.header().overrun_count, 0);
    write_planar(&f, &[vec![0.0; 48]]);
    assert_eq!(f.header().underrun_count, 1, "in time: no count");
    f.count_underrun();
    assert_eq!(f.header().underrun_count, 2);
    assert_eq!(f.read_header()["underrun_count"], 2);
    let _ = fs::remove_dir_all(&b);
}
