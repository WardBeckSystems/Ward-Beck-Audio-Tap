// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The K-weighting that this crate uses (wbs-fault-detectors) is that of the M437 module, sample for sample.
//!
//! Why by the source file: the crate of the M437 brings speech recognition with it, which a file measurement does not
//! need. When one of the two copies changes alone, this test fails.
#![allow(dead_code)] // only a part of the module's files is used

#[path = "../../../modules/SUB MODULE - Loudness.WBSps.ca/rust/src/gate.rs"]
mod gate;
#[path = "../../../modules/SUB MODULE - Loudness.WBSps.ca/rust/src/kweight.rs"]
mod kweight;

mod common;

#[test]
fn both_copies_give_the_same_samples() {
    for rate in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
        let [mut shelf, mut high_pass] = kweight::weighting_filters(rate);
        let mut weighting = wbs_fault_detectors::loudness::Weighting::new(rate);
        for sample in common::noise(20_000, 5) {
            assert_eq!(high_pass.step(shelf.step(sample)), weighting.step(sample), "{rate}");
        }
    }
    assert_eq!(gate::lkfs(0.1), wbs_fault_detectors::loudness::loudness_of(0.1));
}
