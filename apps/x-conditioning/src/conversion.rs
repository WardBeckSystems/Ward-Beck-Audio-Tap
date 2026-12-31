// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Up, down and cross conversion (XTM.WBSps.ca#281): the steps between two picture formats, what the
//! mxl-frame-rate-converter can do of them, and how long the audio must wait for it.
//!
//! Why: the steps are settled and tested on their own. SCALER 1-2 (scaler.rs, XTM.WBSps.ca#272) drives each step: the
//! scale and rate steps in its GStreamer pipeline, the de-interlace and interlace steps in the Tap's own scan converter
//! (scan.rs), because the MXL (Media eXchange Layer) plugin of GStreamer refuses interlaced flows.

use crate::crop::Raster;
use crate::types::FrameRateConverterLive;

/// HD (High Definition), 720 lines.
pub const HIGH_DEFINITION: Raster = Raster { width: 1280, height: 720 };
/// Full HD (High Definition), 1080 lines.
pub const FULL_HIGH_DEFINITION: Raster = Raster { width: 1920, height: 1080 };
/// Ultra HD (High Definition), 2160 lines.
pub const ULTRA_HIGH_DEFINITION: Raster = Raster { width: 3840, height: 2160 };

/// How the lines of a picture are sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scan {
    Progressive,
    /// Two fields a frame, every second line in each.
    Interlaced,
}

/// Pictures a second as a fraction: the frames of a progressive format, the fields of an interlaced one.
///
/// Why: 1080i50 to 1080p50 has 50 moments of motion on both sides, so only the scan changes.
#[derive(Clone, Copy, Debug)]
pub struct PictureRate {
    pub numerator: u32,
    pub denominator: u32,
}

impl PartialEq for PictureRate {
    /// 50/1 and 50000/1000 are the same rate.
    fn eq(&self, other: &PictureRate) -> bool {
        u64::from(self.numerator) * u64::from(other.denominator) == u64::from(other.numerator) * u64::from(self.denominator)
    }
}

/// One side of a conversion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Format {
    pub raster: Raster,
    pub scan: Scan,
    pub rate: PictureRate,
}

/// One step of a conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Deinterlace,
    Scale,
    RateConvert,
    Interlace,
}

/// The steps from `input` to `output`, in the order they run; none when the two are the same.
///
/// Why: fields cannot be scaled or moved in time as they are, so an interlaced input that needs either is made into
/// whole pictures first, and an interlaced output is made last.
pub fn plan(input: Format, output: Format) -> Vec<Step> {
    let scale = input.raster != output.raster;
    let rate_convert = input.rate != output.rate;
    let through_progressive = scale || rate_convert || input.scan != output.scan;
    let mut steps = Vec::new();
    if input.scan == Scan::Interlaced && through_progressive {
        steps.push(Step::Deinterlace);
    }
    if scale {
        steps.push(Step::Scale);
    }
    if rate_convert {
        steps.push(Step::RateConvert);
    }
    if output.scan == Scan::Interlaced && through_progressive {
        steps.push(Step::Interlace);
    }
    steps
}

/// Tells whether the mxl-frame-rate-converter 1.2.0 does the whole conversion on its own: 1920 x 1080 only, a
/// progressive output, and an interlaced input at 50 or 59.94 fields a second (its README, "Inputs and output").
pub fn frame_rate_converter_does(input: Format, output: Format) -> bool {
    let interlaced_rates = [PictureRate { numerator: 50, denominator: 1 }, PictureRate { numerator: 60_000, denominator: 1001 }];
    input.raster == FULL_HIGH_DEFINITION
        && output.raster == FULL_HIGH_DEFINITION
        && output.scan == Scan::Progressive
        && (input.scan == Scan::Progressive || interlaced_rates.contains(&input.rate))
}

/// The audio delay that matches the converter's picture: the delay it reports while it passes a picture (input
/// "running" or "holding"), else 0. It delays by that much even when input and output are the same format.
///
/// Why: with no converter or no picture there is nothing to wait for.
pub fn alignment_milliseconds(live: Option<&FrameRateConverterLive>) -> f64 {
    match live {
        Some(live) if matches!(live.input_state.as_str(), "running" | "holding") && live.delay_milliseconds.is_finite() => live.delay_milliseconds.max(0.0),
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RASTERS: [Raster; 3] = [HIGH_DEFINITION, FULL_HIGH_DEFINITION, ULTRA_HIGH_DEFINITION];
    const FIFTY: PictureRate = PictureRate { numerator: 50, denominator: 1 };
    const NEARLY_SIXTY: PictureRate = PictureRate { numerator: 60_000, denominator: 1001 };

    /// A progressive format.
    fn progressive(raster: Raster, rate: PictureRate) -> Format {
        Format { raster, scan: Scan::Progressive, rate }
    }

    /// An interlaced format; `rate` is in fields a second.
    fn interlaced(raster: Raster, rate: PictureRate) -> Format {
        Format { raster, scan: Scan::Interlaced, rate }
    }

    /// Every raster pair: scaled when the two differ, nothing when they are the same.
    #[test]
    fn all_raster_pairs() {
        for input in RASTERS {
            for output in RASTERS {
                let expected = if input == output { vec![] } else { vec![Step::Scale] };
                assert_eq!(plan(progressive(input, FIFTY), progressive(output, FIFTY)), expected);
            }
        }
    }

    /// Scan and rate: 1080i50 to 1080p50 only deinterlaces, and an interlaced output is made last.
    #[test]
    fn scan_and_rate() {
        let full = FULL_HIGH_DEFINITION;
        assert_eq!(plan(interlaced(full, FIFTY), progressive(full, FIFTY)), [Step::Deinterlace]);
        assert_eq!(plan(progressive(full, FIFTY), interlaced(full, FIFTY)), [Step::Interlace]);
        assert_eq!(plan(interlaced(full, FIFTY), interlaced(full, FIFTY)), []);
        assert_eq!(plan(progressive(full, PictureRate { numerator: 50_000, denominator: 1000 }), progressive(full, FIFTY)), []);
        assert_eq!(plan(interlaced(full, NEARLY_SIXTY), interlaced(ULTRA_HIGH_DEFINITION, FIFTY)), [Step::Deinterlace, Step::Scale, Step::RateConvert, Step::Interlace]);
    }

    /// What the frame rate converter does alone, and what still needs a scaler.
    #[test]
    fn frame_rate_converter_limits() {
        let full = FULL_HIGH_DEFINITION;
        assert!(frame_rate_converter_does(interlaced(full, NEARLY_SIXTY), progressive(full, FIFTY)));
        assert!(frame_rate_converter_does(progressive(full, NEARLY_SIXTY), progressive(full, FIFTY)));
        assert!(!frame_rate_converter_does(progressive(HIGH_DEFINITION, FIFTY), progressive(full, FIFTY)));
        assert!(!frame_rate_converter_does(progressive(full, FIFTY), progressive(ULTRA_HIGH_DEFINITION, FIFTY)));
        assert!(!frame_rate_converter_does(progressive(full, FIFTY), interlaced(full, FIFTY)));
        assert!(!frame_rate_converter_does(interlaced(full, PictureRate { numerator: 60, denominator: 1 }), progressive(full, FIFTY)));
    }

    /// The audio waits only while the converter passes a picture.
    #[test]
    fn audio_delay_follows_the_converter() {
        let live = |state: &str, delay_milliseconds| FrameRateConverterLive { input_state: state.into(), delay_milliseconds, ..Default::default() };
        assert_eq!(alignment_milliseconds(Some(&live("running", 100.0))), 100.0);
        assert_eq!(alignment_milliseconds(Some(&live("holding", 60.0))), 60.0);
        for state in ["not_routed", "waiting", "no_signal", "format_mismatch", ""] {
            assert_eq!(alignment_milliseconds(Some(&live(state, 60.0))), 0.0);
        }
        assert_eq!(alignment_milliseconds(Some(&live("running", f64::NAN))), 0.0);
        assert_eq!(alignment_milliseconds(None), 0.0);
    }
}
