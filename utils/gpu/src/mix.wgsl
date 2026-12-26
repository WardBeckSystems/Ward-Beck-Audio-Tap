// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
// Mix matrix: mixed[output, sample] = sum over each input of gains[output, input] * samples[input, sample]. A 16 x 16 tiled matrix product.
// Why: each output of a router, intercom or DA is a weighted sum of the inputs; on the GPU (Graphics Processing Unit) that is one matrix product.
struct Dimensions { inputs: u32, outputs: u32, block_length: u32, padding: u32 }
@group(0) @binding(0) var<uniform> dimensions: Dimensions;
@group(0) @binding(1) var<storage, read> gains: array<f32>;
@group(0) @binding(2) var<storage, read> samples: array<f32>;
@group(0) @binding(3) var<storage, read_write> mixed: array<f32>;

const TILE_SIZE: u32 = 16u;
var<workgroup> gain_tile: array<array<f32, 16>, 16>;
var<workgroup> sample_tile: array<array<f32, 16>, 16>;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) global_identifier: vec3<u32>, @builtin(local_invocation_id) local_identifier: vec3<u32>) {
    let sample = global_identifier.x;
    let output = global_identifier.y;
    var total = 0.0;
    let tile_count = (dimensions.inputs + TILE_SIZE - 1u) / TILE_SIZE;
    for (var tile = 0u; tile < tile_count; tile++) {
        let gain_input = tile * TILE_SIZE + local_identifier.x;
        var gain_value = 0.0;
        if (output < dimensions.outputs && gain_input < dimensions.inputs) { gain_value = gains[output * dimensions.inputs + gain_input]; }
        gain_tile[local_identifier.y][local_identifier.x] = gain_value;
        let sample_input = tile * TILE_SIZE + local_identifier.y;
        var sample_value = 0.0;
        if (sample_input < dimensions.inputs && sample < dimensions.block_length) { sample_value = samples[sample_input * dimensions.block_length + sample]; }
        sample_tile[local_identifier.y][local_identifier.x] = sample_value;
        workgroupBarrier();
        for (var column = 0u; column < TILE_SIZE; column++) {
            total += gain_tile[local_identifier.y][column] * sample_tile[column][local_identifier.x];
        }
        workgroupBarrier();
    }
    if (output < dimensions.outputs && sample < dimensions.block_length) {
        mixed[output * dimensions.block_length + sample] = total;
    }
}
