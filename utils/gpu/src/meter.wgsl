// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
// Meter: one invocation per channel. The two K-weighting biquads (transposed direct form II) run along the block;
// results[2 * channel] = sum of the squares, results[2 * channel + 1] = the sample peak. The filter state stays on the GPU (Graphics Processing Unit) between blocks.
// Why: hundreds of MXL (Media eXchange Layer) flows each need a loudness and a peak meter; the channels are independent.
struct Dimensions { channels: u32, block_length: u32, padding0: u32, padding1: u32 }
@group(0) @binding(0) var<uniform> dimensions: Dimensions;
@group(0) @binding(1) var<storage, read> coefficients: array<f32, 10>;
@group(0) @binding(2) var<storage, read> samples: array<f32>;
@group(0) @binding(3) var<storage, read_write> filter_states: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> results: array<f32>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) global_identifier: vec3<u32>) {
    let channel = global_identifier.x;
    if (channel >= dimensions.channels) { return; }
    var state = filter_states[channel];
    var sum_of_squares = 0.0;
    var peak = 0.0;
    let first_sample = channel * dimensions.block_length;
    for (var sample_number = 0u; sample_number < dimensions.block_length; sample_number++) {
        let input_sample = samples[first_sample + sample_number];
        peak = max(peak, abs(input_sample));
        let shelved = coefficients[0] * input_sample + state.x;
        state.x = coefficients[1] * input_sample - coefficients[3] * shelved + state.y;
        state.y = coefficients[2] * input_sample - coefficients[4] * shelved;
        let weighted = coefficients[5] * shelved + state.z;
        state.z = coefficients[6] * shelved - coefficients[8] * weighted + state.w;
        state.w = coefficients[7] * shelved - coefficients[9] * weighted;
        sum_of_squares += weighted * weighted;
    }
    filter_states[channel] = state;
    results[2u * channel] = sum_of_squares;
    results[2u * channel + 1u] = peak;
}
