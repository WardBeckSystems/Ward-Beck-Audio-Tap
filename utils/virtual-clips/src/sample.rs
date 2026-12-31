// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! 24-bit samples, as SPROCKETS records and exports them. The renderer works with numbers from -1 to 1 in 64-bit
//! floating point, in which each 24-bit sample is exact.

/// The distance from silence to full scale.
const SCALE: f64 = 8_388_608.0;

/// Gives the level of a 24-bit sample.
pub fn from_24_bits(sample: i32) -> f64 {
    f64::from(sample) / SCALE
}

/// Gives the nearest 24-bit sample, and whether the level was too loud and is held at full scale.
pub fn to_24_bits(level: f64) -> (i32, bool) {
    let rounded = (level * SCALE).round();
    let held = rounded.clamp(-SCALE, SCALE - 1.0);
    (held as i32, rounded != held && !rounded.is_nan())
}

/// Writes `levels` as 24-bit samples, the lowest byte first, as a WAVE file has them. `bytes` has three bytes for each
/// level. Gives the number of samples that were too loud.
pub fn write_24_bits(levels: &[f64], bytes: &mut [u8]) -> u64 {
    let mut too_loud = 0;
    for (level, sample) in levels.iter().zip(bytes.chunks_exact_mut(3)) {
        let (value, held) = to_24_bits(*level);
        too_loud += u64::from(held);
        sample.copy_from_slice(&value.to_le_bytes()[..3]);
    }
    too_loud
}
