// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sum of the router: one block of the inputs routed to an output, added at unity gain.
//!
//! Why a separate file: the sum is pure signal processing, without the rings, the clock or the thread. The worker
//! (worker.rs) calls `mix_block` for each output, and the golden test (tests/golden.rs) calls it on test signals.

/// Adds one block of each input into an output `width` channels wide and `frame_count` samples long.
///
/// - `inputs[k][c]`: channel `c` of input `k` (planar).
/// - An input narrower than the output goes on its first channels. Channels past `width` are dropped.
/// - A short channel adds only the samples it has.
///
/// Why: an output of the router is the sum of its routed inputs at unity gain (lib.rs). One function makes the sum,
/// so the worker and the test sound the same.
pub fn mix_block(inputs: &[Vec<Vec<f32>>], width: usize, frame_count: usize) -> Vec<Vec<f64>> {
    let mut mixed = Vec::new();
    mix_into(inputs, width, frame_count, &mut mixed);
    mixed
}

/// Adds like `mix_block`, into `mixed` (kept from pass to pass): `width` channels of `frame_count` zeros, then each input.
/// It does not allocate once `mixed` has the capacity.
///
/// Why: the worker sums every destination every 1 millisecond; a new buffer each time is allocator jitter on the audio
/// thread (docs/ELASTIC-DSP.md R4, Tap #17).
pub fn mix_into(inputs: &[Vec<Vec<f32>>], width: usize, frame_count: usize, mixed: &mut Vec<Vec<f64>>) {
    mixed.resize_with(width, Vec::new);
    for channel in mixed.iter_mut() {
        channel.clear();
        channel.resize(frame_count, 0.0);
    }
    for input in inputs {
        for (channel, source) in mixed.iter_mut().zip(input) {
            for (sum, sample) in channel.iter_mut().zip(source) {
                *sum += f64::from(*sample);
            }
        }
    }
}
