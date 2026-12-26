// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The rectangle a scaler cuts out of a picture: the largest one of an aspect ratio, or a free one (XTM.WBSps.ca#272).
//!
//! Why: the geometry is the same whichever outside scaler is chosen (shared with XTM.WBSps.ca#281), so it is settled and
//! tested on its own. No scaler is driven yet: there is no parameter and no face for it.
//!
//! Pixels are taken as square. Every edge lands on an even pixel and an even line: 4:2:2 chroma is shared by a pair of
//! pixels, and an interlaced picture keeps its field order.

/// A picture size in pixels. Why: the input raster of a crop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Raster {
    pub width: u32,
    pub height: u32,
}

/// The part of a picture that is kept. Why: what a scaler is told to cut out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rectangle {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

/// An aspect ratio, width to height. Why: a preset key recalls one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AspectRatio {
    pub label: &'static str,
    pub width: u32,
    pub height: u32,
}

/// The ratio presets: wide, the two vertical ones and square.
pub const ASPECT_RATIOS: &[AspectRatio] = &[
    AspectRatio { label: "16:9", width: 16, height: 9 },
    AspectRatio { label: "9:16", width: 9, height: 16 },
    AspectRatio { label: "4:5", width: 4, height: 5 },
    AspectRatio { label: "1:1", width: 1, height: 1 },
];

/// Rounds down to an even number.
fn even(value: u32) -> u32 {
    value & !1
}

/// The even number nearest to `numerator / denominator`, at least 2 and at most `limit` (itself even).
fn nearest_even(numerator: u64, denominator: u64, limit: u32) -> u32 {
    let half = (numerator + denominator) / (2 * denominator);
    half.saturating_mul(2).clamp(2, u64::from(limit)) as u32
}

/// Where a side of `size` starts so that it is centred on `centre`, moved as far as needed to stay inside `limit`.
fn start(centre: u32, size: u32, limit: u32) -> u32 {
    even(centre.saturating_sub(size / 2).min(limit - size))
}

/// The free crop: `wanted` made even, no larger than the input and moved inside it. None for an input under 2 x 2.
///
/// Why: the X, Y, width and height knobs may ask for more than the picture holds.
pub fn fit_rectangle(input: Raster, wanted: Rectangle) -> Option<Rectangle> {
    let (input_width, input_height) = (even(input.width), even(input.height));
    if input_width < 2 || input_height < 2 {
        return None;
    }
    let width = even(wanted.width.min(input_width)).max(2);
    let height = even(wanted.height.min(input_height)).max(2);
    let left = even(wanted.left.min(input_width - width));
    let top = even(wanted.top.min(input_height - height));
    Some(Rectangle { left, top, width, height })
}

/// The largest rectangle of `ratio` inside `input`, centred on (`centre_across`, `centre_down`) as far as the picture
/// allows. None for an input under 2 x 2 or a ratio with a zero side.
///
/// Why: a ratio key keeps one side of the picture whole and cuts the other; the centre follows the subject.
pub fn crop_rectangle(input: Raster, ratio: AspectRatio, centre_across: u32, centre_down: u32) -> Option<Rectangle> {
    let (input_width, input_height) = (even(input.width), even(input.height));
    if input_width < 2 || input_height < 2 || ratio.width == 0 || ratio.height == 0 {
        return None;
    }
    let (ratio_width, ratio_height) = (u64::from(ratio.width), u64::from(ratio.height));
    let input_is_wider = u64::from(input_width) * ratio_height > u64::from(input_height) * ratio_width;
    let (width, height) = if input_is_wider {
        (nearest_even(u64::from(input_height) * ratio_width, ratio_height, input_width), input_height)
    } else {
        (input_width, nearest_even(u64::from(input_width) * ratio_height, ratio_width, input_height))
    };
    Some(Rectangle { left: start(centre_across, width, input_width), top: start(centre_down, height, input_height), width, height })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL_HIGH_DEFINITION: Raster = Raster { width: 1920, height: 1080 };

    /// The preset of `label`.
    fn ratio(label: &str) -> AspectRatio {
        *ASPECT_RATIOS.iter().find(|ratio| ratio.label == label).expect("a preset")
    }

    /// A rectangle from its four numbers.
    fn rectangle(left: u32, top: u32, width: u32, height: u32) -> Rectangle {
        Rectangle { left, top, width, height }
    }

    /// Each preset from a 1920 x 1080 picture, centred: the height stays whole and the width is even.
    #[test]
    fn presets_from_a_wide_picture() {
        let crop = |label| crop_rectangle(FULL_HIGH_DEFINITION, ratio(label), 960, 540).unwrap();
        assert_eq!(crop("16:9"), rectangle(0, 0, 1920, 1080));
        assert_eq!(crop("9:16"), rectangle(656, 0, 608, 1080));
        assert_eq!(crop("4:5"), rectangle(528, 0, 864, 1080));
        assert_eq!(crop("1:1"), rectangle(420, 0, 1080, 1080));
    }

    /// A vertical picture to 16:9 keeps its width and cuts its height.
    #[test]
    fn wide_from_a_vertical_picture() {
        let input = Raster { width: 1080, height: 1920 };
        assert_eq!(crop_rectangle(input, ratio("16:9"), 540, 960), Some(rectangle(0, 656, 1080, 608)));
    }

    /// A centre near or past an edge leaves the rectangle against that edge.
    #[test]
    fn centre_is_kept_inside_the_picture() {
        assert_eq!(crop_rectangle(FULL_HIGH_DEFINITION, ratio("1:1"), 0, 0), Some(rectangle(0, 0, 1080, 1080)));
        assert_eq!(crop_rectangle(FULL_HIGH_DEFINITION, ratio("1:1"), u32::MAX, u32::MAX), Some(rectangle(840, 0, 1080, 1080)));
    }

    /// A free crop is made even and moved inside the picture.
    #[test]
    fn free_crop_is_even_and_inside() {
        assert_eq!(fit_rectangle(FULL_HIGH_DEFINITION, rectangle(101, 51, 641, 361)), Some(rectangle(100, 50, 640, 360)));
        assert_eq!(fit_rectangle(FULL_HIGH_DEFINITION, rectangle(1800, 1000, 640, 360)), Some(rectangle(1280, 720, 640, 360)));
        assert_eq!(fit_rectangle(FULL_HIGH_DEFINITION, rectangle(9, 9, 0, 9999)), Some(rectangle(8, 0, 2, 1080)));
    }

    /// No picture or no ratio gives nothing.
    #[test]
    fn nothing_to_crop() {
        let empty = Raster { width: 1, height: 1080 };
        assert_eq!(crop_rectangle(empty, ratio("1:1"), 0, 0), None);
        assert_eq!(fit_rectangle(empty, rectangle(0, 0, 2, 2)), None);
        assert_eq!(crop_rectangle(FULL_HIGH_DEFINITION, AspectRatio { label: "0:1", width: 0, height: 1 }, 0, 0), None);
    }
}
