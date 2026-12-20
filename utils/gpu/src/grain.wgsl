// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
// Grain meter: meter.wgsl with a slot of `slot` samples for each channel and its own length `lens[ch]` (0 … slot).
// One invocation per channel: the two K-weighting biquads run over the new samples of that channel only;
// out[3c] = the sum of the squares, out[3c + 1] = the sample peak, out[3c + 2] = the true peak (ITU-R BS.1770-4
// Annex 2: 4x oversampled, the 48-tap interpolator, the largest |y| of the four phases and |x|; XTM#116).
// The filter state and the interpolator's ring (tp: 12 samples + its position, 16 floats a channel) stay on the GPU
// between grains. The same steps in the same order as lib.rs `true_peak_step` (the CPU path).
// Why: the flows of a grain bring different counts of new samples (each writer has its own quantum and phase); each
// sample must go through the filter exactly once (the spectrolith worker, apps/spectrolith).
struct Dims { c: u32, slot: u32, pad0: u32, pad1: u32 }
@group(0) @binding(0) var<uniform> d: Dims;
@group(0) @binding(1) var<storage, read> k: array<f32, 10>;
@group(0) @binding(2) var<storage, read> x: array<f32>;
@group(0) @binding(3) var<storage, read> lens: array<u32>;
@group(0) @binding(4) var<storage, read_write> z: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> out: array<f32>;
@group(0) @binding(6) var<storage, read_write> tp: array<f32>;

var<private> TPC: array<f32, 48> = array<f32, 48>(
    0.0017089843750, 0.0109863281250, -0.0196533203125, 0.0332031250000, -0.0594482421875, 0.1373291015625, 0.9721679687500, -0.1022949218750, 0.0476074218750, -0.0266113281250, 0.0148925781250, -0.0083007812500,
    -0.0291748046875, 0.0292968750000, -0.0517578125000, 0.0891113281250, -0.1665039062500, 0.4650878906250, 0.7797851562500, -0.2003173828125, 0.1015625000000, -0.0582275390625, 0.0330810546875, -0.0189208984375,
    -0.0189208984375, 0.0330810546875, -0.0582275390625, 0.1015625000000, -0.2003173828125, 0.7797851562500, 0.4650878906250, -0.1665039062500, 0.0891113281250, -0.0517578125000, 0.0292968750000, -0.0291748046875,
    -0.0083007812500, 0.0148925781250, -0.0266113281250, 0.0476074218750, -0.1022949218750, 0.9721679687500, 0.1373291015625, -0.0594482421875, 0.0332031250000, -0.0196533203125, 0.0109863281250, 0.0017089843750
);

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let ch = gid.x;
    if (ch >= d.c) { return; }
    var s = z[ch];
    var acc = 0.0;
    var peak = 0.0;
    var tpk = 0.0;
    var h: array<f32, 12>;
    let tb = ch * 16u;
    for (var j = 0u; j < 12u; j++) { h[j] = tp[tb + j]; }
    var pos = u32(tp[tb + 12u]) % 12u;
    let base = ch * d.slot;
    let n = min(lens[ch], d.slot);
    for (var i = 0u; i < n; i++) {
        let v = x[base + i];
        peak = max(peak, abs(v));
        h[pos] = v;
        var m = abs(v);
        for (var p = 0u; p < 4u; p++) {
            var y = 0.0;
            for (var q = 0u; q < 12u; q++) {
                y += TPC[p * 12u + q] * h[(pos + 12u - q) % 12u];
            }
            m = max(m, abs(y));
        }
        tpk = max(tpk, m);
        pos = (pos + 1u) % 12u;
        let y = k[0] * v + s.x;
        s.x = k[1] * v - k[3] * y + s.y;
        s.y = k[2] * v - k[4] * y;
        let hp = k[5] * y + s.z;
        s.z = k[6] * y - k[8] * hp + s.w;
        s.w = k[7] * y - k[9] * hp;
        acc += hp * hp;
    }
    z[ch] = s;
    for (var j = 0u; j < 12u; j++) { tp[tb + j] = h[j]; }
    tp[tb + 12u] = f32(pos);
    out[3u * ch] = acc;
    out[3u * ch + 1u] = peak;
    out[3u * ch + 2u] = tpk;
}
