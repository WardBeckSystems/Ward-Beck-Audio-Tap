// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
// Mix matrix: y[o, s] = sum over i of g[o, i] * x[i, s]. A 16 x 16 tiled matrix product.
// Why: each output of a router, intercom or DA is a weighted sum of the inputs; on the GPU that is one matrix product.
struct Dims { n: u32, m: u32, t: u32, pad: u32 }
@group(0) @binding(0) var<uniform> d: Dims;
@group(0) @binding(1) var<storage, read> g: array<f32>;
@group(0) @binding(2) var<storage, read> x: array<f32>;
@group(0) @binding(3) var<storage, read_write> y: array<f32>;

const TS: u32 = 16u;
var<workgroup> ga: array<array<f32, 16>, 16>;
var<workgroup> xb: array<array<f32, 16>, 16>;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(local_invocation_id) lid: vec3<u32>) {
    let s = gid.x;
    let o = gid.y;
    var acc = 0.0;
    let tiles = (d.n + TS - 1u) / TS;
    for (var k = 0u; k < tiles; k++) {
        let gi = k * TS + lid.x;
        var a = 0.0;
        if (o < d.m && gi < d.n) { a = g[o * d.n + gi]; }
        ga[lid.y][lid.x] = a;
        let xi = k * TS + lid.y;
        var b = 0.0;
        if (xi < d.n && s < d.t) { b = x[xi * d.t + s]; }
        xb[lid.y][lid.x] = b;
        workgroupBarrier();
        for (var j = 0u; j < TS; j++) {
            acc += ga[lid.y][j] * xb[j][lid.x];
        }
        workgroupBarrier();
    }
    if (o < d.m && s < d.t) {
        y[o * d.t + s] = acc;
    }
}
