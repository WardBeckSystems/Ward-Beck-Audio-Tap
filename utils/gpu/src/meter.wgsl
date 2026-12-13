// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
// Meter: one invocation per channel. The two K-weighting biquads (transposed direct form II) run along the block;
// out[2c] = sum of the squares, out[2c + 1] = the sample peak. The filter state stays on the GPU between blocks.
// Why: hundreds of MXL flows each need a loudness and a peak meter; the channels are independent.
struct Dims { c: u32, t: u32, pad0: u32, pad1: u32 }
@group(0) @binding(0) var<uniform> d: Dims;
@group(0) @binding(1) var<storage, read> k: array<f32, 10>;
@group(0) @binding(2) var<storage, read> x: array<f32>;
@group(0) @binding(3) var<storage, read_write> z: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> out: array<f32>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let ch = gid.x;
    if (ch >= d.c) { return; }
    var s = z[ch];
    var acc = 0.0;
    var peak = 0.0;
    let base = ch * d.t;
    for (var i = 0u; i < d.t; i++) {
        let v = x[base + i];
        peak = max(peak, abs(v));
        let y = k[0] * v + s.x;
        s.x = k[1] * v - k[3] * y + s.y;
        s.y = k[2] * v - k[4] * y;
        let h = k[5] * y + s.z;
        s.z = k[6] * y - k[8] * h + s.w;
        s.w = k[7] * y - k[9] * h;
        acc += h * h;
    }
    z[ch] = s;
    out[2u * ch] = acc;
    out[2u * ch + 1u] = peak;
}
