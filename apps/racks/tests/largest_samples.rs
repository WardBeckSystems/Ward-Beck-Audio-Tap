// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Every effect of the racks goes on after the largest samples that a flow can bring.
//!
//! Why: a sample that becomes infinite inside an effect stays in its filters, and the rack is then silent until it starts
//! again. `wbs_rackio::LARGEST_SAMPLE` is set so that this does not happen; a new effect must keep it so.

use wbs_insert_dsp::{InsertSlot, MODULES};

const BLOCK: usize = 480;
const WIDTH: usize = 2;

/// Runs one block of `level` with changing sign, and gives whether all that comes out is finite.
fn is_finite_after(slot: &mut InsertSlot, sample_rate: u32, level: f32) -> bool {
    let block: Vec<f32> = (0..BLOCK).map(|frame| if frame % 7 < 3 { level } else { -level }).collect();
    let mut channels = vec![block.clone(); WIDTH];
    let mut slices: Vec<&mut [f32]> = channels.iter_mut().map(Vec::as_mut_slice).collect();
    slot.dsp.process_keyed(sample_rate, &mut slices, &[&block]);
    channels.iter().flatten().all(|sample| sample.is_finite())
}

#[test]
fn every_effect_goes_on_after_the_largest_samples() {
    let gains = serde_json::json!({"pre_gain_db": 40.0, "out_db": 20.0});
    for module in MODULES {
        for sample_rate in [8_000, 48_000] {
            let mut slot = InsertSlot::new(module.id).unwrap();
            slot.dsp.set(gains.as_object().unwrap()).unwrap();
            for _block in 0..10 {
                is_finite_after(&mut slot, sample_rate, wbs_rackio::LARGEST_SAMPLE);
            }
            // Longer than the delay of any effect at its first settings.
            let ends_finite = (0..100).map(|_block| is_finite_after(&mut slot, sample_rate, 0.1)).last();
            assert_eq!(ends_finite, Some(true), "{} at {sample_rate} hertz", module.id);
        }
    }
}
