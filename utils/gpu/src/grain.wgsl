// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
// Grain meter: meter.wgsl with a slot of `slot` samples for each channel and its own length `lens[ch]` (0 … slot).
// One invocation per channel: the two K-weighting biquads run over the new samples of that channel only;
// out[2c] = the sum of the squares, out[2c + 1] = the sample peak. The filter state stays on the GPU between grains.
// Why: the flows of a grain bring different counts of new samples (each writer has its own quantum and phase); each
// sample must go through the filter exactly once (the spectrolith worker, apps/spectrolith).
struct Dims { c: u32, slot: u32, pad0: u32, pad1: u32 }
@group(0) @binding(0) var<uniform> d: Dims;
@group(0) @binding(1) var<storage, read> k: array<f32, 10>;
@group(0) @binding(2) var<storage, read> x: array<f32>;
@group(0) @binding(3) var<storage, read> lens: array<u32>;
@group(0) @binding(4) var<storage, read_write> z: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> out: array<f32>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let ch = gid.x;
    if (ch >= d.c) { return; }
    var s = z[ch];
    var acc = 0.0;
    var peak = 0.0;
    let base = ch * d.slot;
    let n = min(lens[ch], d.slot);
    for (var i = 0u; i < n; i++) {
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
