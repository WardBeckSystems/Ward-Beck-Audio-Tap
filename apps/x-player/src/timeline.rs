// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The times of the player: which sample of sound belongs to which frame of picture, and the v210 (the 10-bit 4:2:2
//! picture coding of MXL (Media eXchange Layer) video flows) picture sizes.
//!
//! Why: picture and sound start on one frame boundary and stay together. Both are placed from the frame index since the
//! epoch of the TAI (International Atomic Time) clock, so there is no second clock that could drift. A frame of a
//! 30000/1001 picture is not a whole number of samples; rounding each boundary once keeps every boundary within half a
//! sample of its true time, however long the player runs.
//!
//! Used by: channel.rs, media.rs, output.rs.

/// The sample rate of the sound, hertz.
pub const SAMPLE_RATE: u64 = 48_000;

/// One picture format of the output. Why: every file is scaled and converted to it, so that a take needs no new flow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoFormat {
    pub name: &'static str,
    pub width: usize,
    pub height: usize,
    /// Frames each second, as a fraction.
    pub rate_numerator: u64,
    pub rate_denominator: u64,
}

const fn video_format(name: &'static str, width: usize, height: usize, rate_numerator: u64, rate_denominator: u64) -> VideoFormat {
    VideoFormat { name, width, height, rate_numerator, rate_denominator }
}

/// The formats that can be chosen; the first is the default.
pub const FORMATS: [VideoFormat; 8] = [
    video_format("1920x1080p25", 1920, 1080, 25, 1),
    video_format("1920x1080p29.97", 1920, 1080, 30000, 1001),
    video_format("1920x1080p50", 1920, 1080, 50, 1),
    video_format("1920x1080p59.94", 1920, 1080, 60000, 1001),
    video_format("1280x720p25", 1280, 720, 25, 1),
    video_format("1280x720p50", 1280, 720, 50, 1),
    video_format("1280x720p59.94", 1280, 720, 60000, 1001),
    video_format("640x360p25", 640, 360, 25, 1),
];

/// Gives the names of the formats. Why: the API (Application Programming Interface) and the parameters list them.
pub fn format_names() -> Vec<&'static str> {
    FORMATS.iter().map(|format| format.name).collect()
}

/// Gives the format of a name.
pub fn format_named(name: &str) -> Option<VideoFormat> {
    FORMATS.iter().copied().find(|format| format.name == name)
}

impl VideoFormat {
    /// The first sample of frame `frame` (both counted from the epoch), rounded to the nearest sample.
    pub fn sample_of_frame(&self, frame: u64) -> u64 {
        let numerator = u128::from(self.rate_numerator);
        ((u128::from(frame) * u128::from(SAMPLE_RATE) * u128::from(self.rate_denominator) + numerator / 2) / numerator) as u64
    }

    /// The frame that is on at `nanoseconds` since the epoch.
    pub fn frame_at(&self, nanoseconds: u64) -> u64 {
        (u128::from(nanoseconds) * u128::from(self.rate_numerator) / (u128::from(self.rate_denominator) * 1_000_000_000)) as u64
    }

    /// The time at which frame `frame` begins, nanoseconds since the epoch (rounded up, so that `frame_at` of it is
    /// `frame`).
    pub fn nanoseconds_of_frame(&self, frame: u64) -> u64 {
        (u128::from(frame) * u128::from(self.rate_denominator) * 1_000_000_000).div_ceil(u128::from(self.rate_numerator)) as u64
    }

    /// The seconds that `frames` frames last.
    pub fn seconds(&self, frames: u64) -> f64 {
        frames as f64 * self.rate_denominator as f64 / self.rate_numerator as f64
    }

    /// The number of frames that hold `samples` samples of sound, the last one rounded up.
    pub fn frames_holding(&self, samples: u64) -> u64 {
        (u128::from(samples) * u128::from(self.rate_numerator)).div_ceil(u128::from(SAMPLE_RATE) * u128::from(self.rate_denominator)) as u64
    }

    /// The bytes of one v210 line: six pixels in sixteen bytes, each line a multiple of 48 pixels.
    pub fn line_bytes(&self) -> usize {
        self.width.div_ceil(48) * 128
    }

    /// The bytes of one v210 picture.
    pub fn picture_bytes(&self) -> usize {
        self.line_bytes() * self.height
    }

    /// A black picture: luma 64 and both colour differences 512, the black of 10-bit video.
    pub fn black_picture(&self) -> Vec<u8> {
        const LUMA: u32 = 64;
        const CHROMA: u32 = 512;
        let outer = CHROMA | (LUMA << 10) | (CHROMA << 20);
        let inner = LUMA | (CHROMA << 10) | (LUMA << 20);
        [outer, inner].iter().flat_map(|word| word.to_le_bytes()).cycle().take(self.picture_bytes()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_of_25_is_1920_samples_and_a_frame_of_29_97_averages_1601_6() {
        let format = format_named("1920x1080p25").expect("format");
        assert_eq!(format.sample_of_frame(1001) - format.sample_of_frame(1000), 1920);
        let format = format_named("1920x1080p29.97").expect("format");
        let start = 53_000_000_000;
        let lengths: Vec<u64> = (start..start + 5).map(|frame| format.sample_of_frame(frame + 1) - format.sample_of_frame(frame)).collect();
        assert_eq!(lengths.iter().sum::<u64>(), 8008, "{lengths:?}");
        assert!(lengths.iter().all(|length| (1601..=1602).contains(length)));
    }

    #[test]
    fn a_frame_begins_at_the_time_of_its_index() {
        for format in FORMATS {
            let frame = 53_000_000_123;
            let nanoseconds = format.nanoseconds_of_frame(frame);
            assert_eq!(format.frame_at(nanoseconds), frame, "{}", format.name);
            assert_eq!(format.frame_at(nanoseconds - 1), frame - 1, "{}", format.name);
        }
    }

    #[test]
    fn sound_is_held_by_whole_frames() {
        let format = format_named("640x360p25").expect("format");
        assert_eq!((format.frames_holding(1920), format.frames_holding(1921), format.frames_holding(0)), (1, 2, 0));
    }

    #[test]
    fn a_black_picture_has_the_size_of_the_format() {
        let format = format_named("640x360p25").expect("format");
        assert_eq!(format.picture_bytes(), 1792 * 360);
        assert_eq!(format.black_picture().len(), format.picture_bytes());
    }
}
