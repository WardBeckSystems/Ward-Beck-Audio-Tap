// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
// Grain meter: meter.wgsl with a slot of `slot` samples for each channel and its own length `lengths[channel]` (0 … slot).
// One invocation per channel: the two K-weighting biquads run over the new samples of that channel only;
// results[3 * channel] = the sum of the squares, results[3 * channel + 1] = the sample peak, results[3 * channel + 2] = the true peak (ITU-R BS.1770-4
// Annex 2: 4x oversampled, the 48-tap interpolator, the largest absolute value of the four phases and of the sample; XTM (Ward-Beck XTM console) #116).
// The filter state and the interpolator's ring (true_peak_rings: 12 samples + its position, 16 floats a channel) stay on the GPU (Graphics Processing Unit)
// between grains. The same steps in the same order as lib.rs `true_peak_step` (the CPU (Central Processing Unit) path).
// Why: the flows of a grain bring different counts of new samples (each writer has its own quantum and phase); each
// sample must go through the filter exactly once (the spectrolith worker, apps/spectrolith).
struct Dimensions { channels: u32, slot: u32, padding0: u32, padding1: u32 }
@group(0) @binding(0) var<uniform> dimensions: Dimensions;
@group(0) @binding(1) var<storage, read> coefficients: array<f32, 10>;
@group(0) @binding(2) var<storage, read> samples: array<f32>;
@group(0) @binding(3) var<storage, read> lengths: array<u32>;
@group(0) @binding(4) var<storage, read_write> filter_states: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> results: array<f32>;
@group(0) @binding(6) var<storage, read_write> true_peak_rings: array<f32>;

var<private> TRUE_PEAK_COEFFICIENTS: array<f32, 48> = array<f32, 48>(
    0.0017089843750, 0.0109863281250, -0.0196533203125, 0.0332031250000, -0.0594482421875, 0.1373291015625, 0.9721679687500, -0.1022949218750, 0.0476074218750, -0.0266113281250, 0.0148925781250, -0.0083007812500,
    -0.0291748046875, 0.0292968750000, -0.0517578125000, 0.0891113281250, -0.1665039062500, 0.4650878906250, 0.7797851562500, -0.2003173828125, 0.1015625000000, -0.0582275390625, 0.0330810546875, -0.0189208984375,
    -0.0189208984375, 0.0330810546875, -0.0582275390625, 0.1015625000000, -0.2003173828125, 0.7797851562500, 0.4650878906250, -0.1665039062500, 0.0891113281250, -0.0517578125000, 0.0292968750000, -0.0291748046875,
    -0.0083007812500, 0.0148925781250, -0.0266113281250, 0.0476074218750, -0.1022949218750, 0.9721679687500, 0.1373291015625, -0.0594482421875, 0.0332031250000, -0.0196533203125, 0.0109863281250, 0.0017089843750
);

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) global_identifier: vec3<u32>) {
    let channel = global_identifier.x;
    if (channel >= dimensions.channels) { return; }
    var state = filter_states[channel];
    var sum_of_squares = 0.0;
    var peak = 0.0;
    var true_peak = 0.0;
    var history: array<f32, 12>;
    let ring_start = channel * 16u;
    for (var history_index = 0u; history_index < 12u; history_index++) { history[history_index] = true_peak_rings[ring_start + history_index]; }
    var ring_position = u32(true_peak_rings[ring_start + 12u]) % 12u;
    let first_sample = channel * dimensions.slot;
    let sample_count = min(lengths[channel], dimensions.slot);
    for (var sample_number = 0u; sample_number < sample_count; sample_number++) {
        let input_sample = samples[first_sample + sample_number];
        peak = max(peak, abs(input_sample));
        history[ring_position] = input_sample;
        var largest = abs(input_sample);
        for (var phase = 0u; phase < 4u; phase++) {
            var interpolated = 0.0;
            for (var tap = 0u; tap < 12u; tap++) {
                interpolated += TRUE_PEAK_COEFFICIENTS[phase * 12u + tap] * history[(ring_position + 12u - tap) % 12u];
            }
            largest = max(largest, abs(interpolated));
        }
        true_peak = max(true_peak, largest);
        ring_position = (ring_position + 1u) % 12u;
        let shelved = coefficients[0] * input_sample + state.x;
        state.x = coefficients[1] * input_sample - coefficients[3] * shelved + state.y;
        state.y = coefficients[2] * input_sample - coefficients[4] * shelved;
        let weighted = coefficients[5] * shelved + state.z;
        state.z = coefficients[6] * shelved - coefficients[8] * weighted + state.w;
        state.w = coefficients[7] * shelved - coefficients[9] * weighted;
        sum_of_squares += weighted * weighted;
    }
    filter_states[channel] = state;
    for (var history_index = 0u; history_index < 12u; history_index++) { true_peak_rings[ring_start + history_index] = history[history_index]; }
    true_peak_rings[ring_start + 12u] = f32(ring_position);
    results[3u * channel] = sum_of_squares;
    results[3u * channel + 1u] = peak;
    results[3u * channel + 2u] = true_peak;
}
