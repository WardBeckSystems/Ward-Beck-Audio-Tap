// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sum of the router: one block of the inputs routed to an output, added at unity gain.
//!
//! Why a separate file: the sum is pure signal processing, without the rings, the clock or the thread. The worker
//! (worker.rs) calls `mix_block` for each output, and the golden test (tests/golden.rs) calls it on test signals.

/// Adds one block of each input into an output `width` channels wide and `n` samples long.
///
/// - `inputs[k][c]`: channel `c` of input `k` (planar).
/// - An input narrower than the output goes on its first channels. Channels past `width` are dropped.
/// - A short channel adds only the samples it has.
///
/// Why: an output of the router is the sum of its routed inputs at unity gain (lib.rs). One function makes the sum,
/// so the worker and the test sound the same.
pub fn mix_block(inputs: &[Vec<Vec<f32>>], width: usize, n: usize) -> Vec<Vec<f64>> {
    let mut buf = Vec::new();
    mix_into(inputs, width, n, &mut buf);
    buf
}

/// Adds like `mix_block`, into `buf` (kept from pass to pass): `width` channels of `n` zeros, then each input.
/// It does not allocate once `buf` has the capacity.
///
/// Why: the worker sums every destination every 1 ms; a new buffer each time is allocator jitter on the audio
/// thread (docs/ELASTIC-DSP.md R4, Tap #17).
pub fn mix_into(inputs: &[Vec<Vec<f32>>], width: usize, n: usize, buf: &mut Vec<Vec<f64>>) {
    buf.resize_with(width, Vec::new);
    for d in buf.iter_mut() {
        d.clear();
        d.resize(n, 0.0);
    }
    for input in inputs {
        for (d, s) in buf.iter_mut().zip(input) {
            for (o, v) in d.iter_mut().zip(s) {
                *o += f64::from(*v);
            }
        }
    }
}
