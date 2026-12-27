// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The look-up tables between SDR (Standard Dynamic Range) and HDR (High Dynamic Range) pictures (XTM.WBSps.ca#273),
//! made from the levels of the reports of the ITU (International Telecommunication Union), and their use on v210
//! (10-bit 4:2:2 uncompressed video) lines.
//!
//! - BT.2408: HDR reference white is 203 cd/m², which is 58 % PQ (Perceptual Quantizer) and 75 % HLG (Hybrid
//!   Log-Gamma, on a display of 1000 cd/m²). SDR white (100 %) maps to it, and back.
//! - BT.2390: the roll-off that fits the peak of an HDR picture under SDR white, a Hermite spline in PQ.
//!
//! SDR is BT.709 colour with a display gamma of 2.4; HDR is BT.2020 colour, non-constant luminance. Both are narrow
//! range. A table holds 65 points along the luma and along each colour difference; a pixel is read between them.

/// Where the light of SDR white sits, in cd/m² (BT.2408).
pub const REFERENCE_WHITE: f64 = 203.0;
/// The peak of the display an HLG picture is made for, in cd/m².
const HYBRID_LOG_GAMMA_PEAK: f64 = 1000.0;
/// Points along each side of a table.
const POINTS: usize = 65;

/// How a picture codes light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coding {
    Standard,
    PerceptualQuantizer,
    HybridLogGamma,
}

/// How an HDR picture is brought under SDR white. Going up, both tables are the same: SDR white to 203 cd/m².
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Table {
    /// The BT.2390 roll-off.
    RollOff,
    /// Reference white to 100 %; what is brighter is clipped.
    ReferenceWhite,
}

/// What a table is made from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub input: Coding,
    pub output: Coding,
    pub table: Table,
    /// Gain on the light, in decibels.
    pub gain: f64,
    /// Where the roll-off starts: 0.5 is the report's; larger starts lower.
    pub knee: f64,
    /// The brightest light of the HDR input, in cd/m².
    pub peak: f64,
}

/// PQ signal (0 to 1) of a light in cd/m².
fn quantize(light: f64) -> f64 {
    let power = (light.max(0.0) / 10_000.0).powf(2610.0 / 16384.0);
    ((3424.0 / 4096.0 + 2413.0 / 128.0 * power) / (1.0 + 2392.0 / 128.0 * power)).powf(2523.0 / 32.0)
}

/// Light in cd/m² of a PQ signal.
fn linearize_quantized(signal: f64) -> f64 {
    let power = signal.clamp(0.0, 1.0).powf(32.0 / 2523.0);
    10_000.0 * ((power - 3424.0 / 4096.0).max(0.0) / (2413.0 / 128.0 - 2392.0 / 128.0 * power)).powf(16384.0 / 2610.0)
}

const LOG_SCALE: f64 = 0.178_832_77;
const LOG_OFFSET: f64 = 0.284_668_92;
const LOG_LIFT: f64 = 0.559_910_73;

fn luminance(light: [f64; 3]) -> f64 {
    0.2627 * light[0] + 0.6780 * light[1] + 0.0593 * light[2]
}

/// Display light (BT.2020, cd/m²) of an HLG signal: the curve backwards, then the display's system gamma of 1.2.
fn display_of_hybrid_log_gamma(signal: [f64; 3]) -> [f64; 3] {
    let scene = signal.map(|signal| {
        let signal = signal.clamp(0.0, 1.0);
        if signal <= 0.5 { signal * signal / 3.0 } else { (((signal - LOG_LIFT) / LOG_SCALE).exp() + LOG_OFFSET) / 12.0 }
    });
    let gain = HYBRID_LOG_GAMMA_PEAK * luminance(scene).powf(0.2);
    scene.map(|scene| scene * gain)
}

/// HLG signal of display light.
fn hybrid_log_gamma_of_display(light: [f64; 3]) -> [f64; 3] {
    let relative = light.map(|light| light / HYBRID_LOG_GAMMA_PEAK);
    let brightness = luminance(relative);
    let undo = if brightness > 0.0 { brightness.powf((1.0 - 1.2) / 1.2) } else { 0.0 };
    relative.map(|relative| {
        let scene = (relative * undo).clamp(0.0, 1.0);
        if scene <= 1.0 / 12.0 { (3.0 * scene).sqrt() } else { LOG_SCALE * (12.0 * scene - LOG_OFFSET).ln() + LOG_LIFT }
    })
}

/// The BT.2390 roll-off of one light in cd/m², from a source that reaches `peak` to SDR white.
fn roll_off(light: f64, peak: f64, knee: f64) -> f64 {
    if peak <= REFERENCE_WHITE {
        return light.min(REFERENCE_WHITE);
    }
    let range = quantize(peak);
    let limit = quantize(REFERENCE_WHITE) / range;
    let start = ((1.0 + knee) * limit - knee).max(0.0);
    let signal = (quantize(light) / range).min(1.0);
    if signal <= start {
        return light;
    }
    let position = (signal - start) / (1.0 - start);
    let (square, cube) = (position * position, position * position * position);
    let bent = (2.0 * cube - 3.0 * square + 1.0) * start + (cube - 2.0 * square + position) * (1.0 - start) + (-2.0 * cube + 3.0 * square) * limit;
    linearize_quantized(bent * range)
}

fn matrix(rows: [[f64; 3]; 3], values: [f64; 3]) -> [f64; 3] {
    rows.map(|row| row[0] * values[0] + row[1] * values[1] + row[2] * values[2])
}

/// BT.709 light to BT.2020 light and back (BT.2087).
const WIDEN: [[f64; 3]; 3] = [[0.6274, 0.3293, 0.0433], [0.0691, 0.9195, 0.0114], [0.0164, 0.0880, 0.8956]];
const NARROW: [[f64; 3]; 3] = [[1.6605, -0.5876, -0.0728], [-0.1246, 1.1329, -0.0083], [-0.0182, -0.1006, 1.1187]];

/// The weights of red and blue in the luma of a coding.
fn weights(coding: Coding) -> (f64, f64) {
    match coding {
        Coding::Standard => (0.2126, 0.0722),
        _ => (0.2627, 0.0593),
    }
}

/// One pixel's 10-bit narrow range codes (luma, blue difference, red difference) converted by the settings.
pub fn convert(settings: &Settings, codes: [f64; 3]) -> [f64; 3] {
    let (red_weight, blue_weight) = weights(settings.input);
    let luma = (codes[0] - 64.0) / 876.0;
    let (blue_difference, red_difference) = ((codes[1] - 512.0) / 896.0, (codes[2] - 512.0) / 896.0);
    let red = luma + 2.0 * (1.0 - red_weight) * red_difference;
    let blue = luma + 2.0 * (1.0 - blue_weight) * blue_difference;
    let green = (luma - red_weight * red - blue_weight * blue) / (1.0 - red_weight - blue_weight);
    let signal = [red, green, blue];
    let gain = 10f64.powf(settings.gain / 20.0);
    // To display light in BT.2020 colour.
    let light = match settings.input {
        Coding::Standard => matrix(WIDEN, signal.map(|signal| REFERENCE_WHITE * signal.clamp(0.0, 1.0).powf(2.4))),
        Coding::PerceptualQuantizer => signal.map(linearize_quantized),
        Coding::HybridLogGamma => display_of_hybrid_log_gamma(signal),
    }
    .map(|light| light * gain);
    let signal = match settings.output {
        Coding::Standard => {
            let brightest = light.iter().copied().fold(0.0, f64::max);
            let scale = if settings.table == Table::RollOff && brightest > 0.0 { roll_off(brightest, settings.peak * gain, settings.knee) / brightest } else { 1.0 };
            matrix(NARROW, light.map(|light| light * scale)).map(|light| (light / REFERENCE_WHITE).clamp(0.0, 1.0).powf(1.0 / 2.4))
        }
        Coding::PerceptualQuantizer => light.map(quantize),
        Coding::HybridLogGamma => hybrid_log_gamma_of_display(light),
    };
    let (red_weight, blue_weight) = weights(settings.output);
    let luma = red_weight * signal[0] + (1.0 - red_weight - blue_weight) * signal[1] + blue_weight * signal[2];
    [
        64.0 + 876.0 * luma,
        512.0 + 896.0 * (signal[2] - luma) / (2.0 * (1.0 - blue_weight)),
        512.0 + 896.0 * (signal[0] - luma) / (2.0 * (1.0 - red_weight)),
    ]
    .map(|code| code.clamp(4.0, 1019.0))
}

/// A table: the converted codes at every point, in sixteenths of a code.
pub struct LookUpTable {
    points: Vec<[i32; 3]>,
}

impl LookUpTable {
    pub fn new(settings: &Settings) -> LookUpTable {
        let code = |point: usize| (point * 16).min(1023) as f64;
        let mut points = Vec::with_capacity(POINTS * POINTS * POINTS);
        for luma in 0..POINTS {
            for blue_difference in 0..POINTS {
                for red_difference in 0..POINTS {
                    let out = convert(settings, [code(luma), code(blue_difference), code(red_difference)]);
                    points.push(out.map(|code| (code * 16.0).round() as i32));
                }
            }
        }
        LookUpTable { points }
    }

    /// The codes of one pixel, read between the eight points around it, in sixteenths of a code.
    fn read(&self, luma: u32, blue_difference: u32, red_difference: u32) -> [i32; 3] {
        let at = |code: u32| ((code >> 4) as usize, (code & 15) as i32);
        let ((first, first_part), (second, second_part), (third, third_part)) = (at(luma), at(blue_difference), at(red_difference));
        let corner = (first * POINTS + second) * POINTS + third;
        let mix = |from: [i32; 3], to: [i32; 3], part: i32| [0, 1, 2].map(|channel| from[channel] + (((to[channel] - from[channel]) * part) >> 4));
        let line = |start: usize| mix(self.points[start], self.points[start + 1], third_part);
        let plane = |start: usize| mix(line(start), line(start + POINTS), second_part);
        mix(plane(corner), plane(corner + POINTS * POINTS), first_part)
    }

    /// Converts one v210 line of `width` pixels: four 32-bit words hold six pixels. Two pixels share their chroma, which
    /// takes the mean of the two results.
    pub fn convert_line(&self, input: &[u8], output: &mut [u8], width: usize) {
        for (group, out) in input.chunks_exact(16).zip(output.chunks_exact_mut(16)).take(width.div_ceil(6)) {
            let word = |number: usize| u32::from_le_bytes([group[number * 4], group[number * 4 + 1], group[number * 4 + 2], group[number * 4 + 3]]);
            let (words, ten) = ([word(0), word(1), word(2), word(3)], |value: u32| value & 0x3ff);
            let mut luma = [ten(words[0] >> 10), ten(words[1]), ten(words[1] >> 20), ten(words[2] >> 10), ten(words[3]), ten(words[3] >> 20)];
            let mut blue_difference = [ten(words[0]), ten(words[1] >> 10), ten(words[2] >> 20)];
            let mut red_difference = [ten(words[0] >> 20), ten(words[2]), ten(words[3] >> 10)];
            let code = |value: i32| ((value + 8) >> 4).clamp(4, 1019) as u32;
            for pair in 0..3 {
                let left = self.read(luma[pair * 2], blue_difference[pair], red_difference[pair]);
                let right = self.read(luma[pair * 2 + 1], blue_difference[pair], red_difference[pair]);
                (luma[pair * 2], luma[pair * 2 + 1]) = (code(left[0]), code(right[0]));
                (blue_difference[pair], red_difference[pair]) = (code((left[1] + right[1]) / 2), code((left[2] + right[2]) / 2));
            }
            let packed = [
                blue_difference[0] | luma[0] << 10 | red_difference[0] << 20,
                luma[1] | blue_difference[1] << 10 | luma[2] << 20,
                red_difference[1] | luma[3] << 10 | blue_difference[2] << 20,
                luma[4] | red_difference[2] << 10 | luma[5] << 20,
            ];
            for (bytes, value) in out.chunks_exact_mut(4).zip(packed) {
                bytes.copy_from_slice(&value.to_le_bytes());
            }
        }
    }
}

/// The bytes of a v210 line: groups of 48 pixels take 128 bytes.
pub fn line_bytes(width: usize) -> usize {
    width.div_ceil(48) * 128
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(input: Coding, output: Coding, table: Table) -> Settings {
        Settings { input, output, table, gain: 0.0, knee: 0.5, peak: 1000.0 }
    }

    fn grey(settings: &Settings, code: f64) -> f64 {
        let out = convert(settings, [code, 512.0, 512.0]);
        assert!((out[1] - 512.0).abs() < 1.0 && (out[2] - 512.0).abs() < 1.0, "grey stays grey: {out:?}");
        out[0].round()
    }

    /// BT.2408: SDR white is 58 % PQ (code 572) and 75 % HLG (code 721), and comes back as 100 %.
    #[test]
    fn reference_white_matches_the_report() {
        let up = |output| grey(&settings(Coding::Standard, output, Table::ReferenceWhite), 940.0);
        assert!((up(Coding::PerceptualQuantizer) - 572.0).abs() <= 1.0);
        assert!((up(Coding::HybridLogGamma) - 721.0).abs() <= 1.0);
        assert!((grey(&settings(Coding::PerceptualQuantizer, Coding::Standard, Table::ReferenceWhite), 573.0) - 940.0).abs() <= 2.0);
        assert!((grey(&settings(Coding::HybridLogGamma, Coding::Standard, Table::ReferenceWhite), 721.0) - 940.0).abs() <= 2.0);
    }

    /// The roll-off puts the source's peak (1000 cd/m², PQ code 723) on SDR white, keeps the darks and never falls.
    #[test]
    fn the_roll_off_ends_on_white() {
        let roll = settings(Coding::PerceptualQuantizer, Coding::Standard, Table::RollOff);
        let clip = settings(Coding::PerceptualQuantizer, Coding::Standard, Table::ReferenceWhite);
        assert!((grey(&roll, 723.0) - 940.0).abs() <= 2.0);
        assert_eq!(grey(&roll, 396.0), grey(&clip, 396.0));
        assert!(grey(&roll, 572.0) < 940.0 - 50.0, "reference white sits under SDR white");
        let mut last = 0.0;
        for code in (64..=940).step_by(4) {
            let now = grey(&roll, f64::from(code));
            assert!(now >= last, "{code}");
            last = now;
        }
    }

    #[test]
    fn gain_and_knee_move_the_picture() {
        let roll = settings(Coding::PerceptualQuantizer, Coding::Standard, Table::RollOff);
        assert!(grey(&Settings { gain: -6.0, ..roll }, 396.0) < grey(&roll, 396.0));
        assert!(grey(&Settings { knee: 1.5, ..roll }, 500.0) < grey(&roll, 500.0));
    }

    /// The table with its points 16 codes apart stays close to the exact conversion on greys.
    #[test]
    fn the_table_follows_the_curve_on_a_line() {
        for (input, output) in [(Coding::Standard, Coding::PerceptualQuantizer), (Coding::PerceptualQuantizer, Coding::Standard), (Coding::Standard, Coding::HybridLogGamma)] {
            let settings = settings(input, output, Table::RollOff);
            let table = LookUpTable::new(&settings);
            for code in [200u32, 396, 573, 721, 940] {
                let words = [512 | code << 10 | 512 << 20, code | 512 << 10 | code << 20, 512 | code << 10 | 512 << 20, code | 512 << 10 | code << 20];
                let line: Vec<u8> = words.iter().flat_map(|word: &u32| word.to_le_bytes()).collect();
                let mut out = vec![0; 16];
                table.convert_line(&line, &mut out, 6);
                let luma = f64::from(u32::from_le_bytes([out[0], out[1], out[2], out[3]]) >> 10 & 0x3ff);
                let exact = convert(&settings, [f64::from(code), 512.0, 512.0])[0];
                assert!((luma - exact).abs() <= 4.0, "{input:?} to {output:?} at {code}: {luma} against {exact}");
            }
        }
    }
}
