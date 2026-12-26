// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
// STFT (Short-Time Fourier Transform) magnitude: one workgroup per frame (channel, frame), 1024 points, radix 2 in workgroup memory, 513 bins out.
// Why: the analyzers and spectral noise reduction transform every frame of every channel; the frames are independent.
struct Dimensions { channel_length: u32, frames: u32, hop: u32, padding: u32 }
@group(0) @binding(0) var<uniform> dimensions: Dimensions;
@group(0) @binding(1) var<storage, read> samples: array<f32>;
@group(0) @binding(2) var<storage, read> window: array<f32>;
@group(0) @binding(3) var<storage, read_write> magnitudes: array<f32>;

const POINTS: u32 = 1024u;
const BINS: u32 = 513u;
const PI: f32 = 3.14159265358979;
var<workgroup> real: array<f32, 1024>;
var<workgroup> imaginary: array<f32, 1024>;

@compute @workgroup_size(256)
fn main(@builtin(workgroup_id) workgroup_identifier: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let job = workgroup_identifier.x + workgroup_identifier.y * 32768u;
    let channel = job / dimensions.frames;
    let frame = job % dimensions.frames;
    let first_sample = channel * dimensions.channel_length + frame * dimensions.hop;
    for (var quarter = 0u; quarter < 4u; quarter++) {
        let point = lane + quarter * 256u;
        let reversed = reverseBits(point) >> 22u;
        real[reversed] = samples[first_sample + point] * window[point];
        imaginary[reversed] = 0.0;
    }
    workgroupBarrier();
    for (var stage = 0u; stage < 10u; stage++) {
        let half_span = 1u << stage;
        for (var quarter = 0u; quarter < 2u; quarter++) {
            let butterfly = lane + quarter * 256u;
            let offset = butterfly % half_span;
            let upper = (butterfly / half_span) * 2u * half_span + offset;
            let lower = upper + half_span;
            let angle = -PI * f32(offset) / f32(half_span);
            let twiddle = vec2<f32>(cos(angle), sin(angle));
            let turned_real = twiddle.x * real[lower] - twiddle.y * imaginary[lower];
            let turned_imaginary = twiddle.x * imaginary[lower] + twiddle.y * real[lower];
            real[lower] = real[upper] - turned_real;
            imaginary[lower] = imaginary[upper] - turned_imaginary;
            real[upper] = real[upper] + turned_real;
            imaginary[upper] = imaginary[upper] + turned_imaginary;
        }
        workgroupBarrier();
    }
    for (var quarter = 0u; quarter < 3u; quarter++) {
        let offset = lane + quarter * 256u;
        if (offset < BINS) {
            magnitudes[job * BINS + offset] = sqrt(real[offset] * real[offset] + imaginary[offset] * imaginary[offset]);
        }
    }
}
