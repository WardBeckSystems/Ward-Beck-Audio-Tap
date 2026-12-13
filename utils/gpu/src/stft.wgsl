// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
// STFT magnitude: one workgroup per frame (channel, frame), 1024 points, radix 2 in workgroup memory, 513 bins out.
// Why: the analyzers and spectral noise reduction transform every frame of every channel; the frames are independent.
struct Dims { len: u32, frames: u32, hop: u32, pad: u32 }
@group(0) @binding(0) var<uniform> d: Dims;
@group(0) @binding(1) var<storage, read> x: array<f32>;
@group(0) @binding(2) var<storage, read> win: array<f32>;
@group(0) @binding(3) var<storage, read_write> mag: array<f32>;

const N: u32 = 1024u;
const BINS: u32 = 513u;
const PI: f32 = 3.14159265358979;
var<workgroup> re: array<f32, 1024>;
var<workgroup> im: array<f32, 1024>;

@compute @workgroup_size(256)
fn main(@builtin(workgroup_id) wid: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let job = wid.x + wid.y * 32768u;
    let ch = job / d.frames;
    let f = job % d.frames;
    let base = ch * d.len + f * d.hop;
    for (var r = 0u; r < 4u; r++) {
        let i = li + r * 256u;
        let j = reverseBits(i) >> 22u;
        re[j] = x[base + i] * win[i];
        im[j] = 0.0;
    }
    workgroupBarrier();
    for (var s = 0u; s < 10u; s++) {
        let half = 1u << s;
        for (var r = 0u; r < 2u; r++) {
            let b = li + r * 256u;
            let k = b % half;
            let a = (b / half) * 2u * half + k;
            let c = a + half;
            let ang = -PI * f32(k) / f32(half);
            let w = vec2<f32>(cos(ang), sin(ang));
            let tr = w.x * re[c] - w.y * im[c];
            let ti = w.x * im[c] + w.y * re[c];
            re[c] = re[a] - tr;
            im[c] = im[a] - ti;
            re[a] = re[a] + tr;
            im[a] = im[a] + ti;
        }
        workgroupBarrier();
    }
    for (var r = 0u; r < 3u; r++) {
        let k = li + r * 256u;
        if (k < BINS) {
            mag[job * BINS + k] = sqrt(re[k] * re[k] + im[k] * im[k]);
        }
    }
}
