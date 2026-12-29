// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One output of the player: the clip on air, the clip cued, and what each frame shows and sounds.
//!
//! Why: every change is made on a frame boundary, and the sound of a frame is cut from the clip by the same frame
//! count as its picture, so that a take, a loop and a follow-on are sample exact with no gap. It holds no clock and
//! writes nothing, so it is tested frame by frame.
//!
//! Used by: player.rs (which clip is cued), output.rs (one `tick` for each frame).

use crate::media::{Clip, Fetch, Picture};
use crate::timeline::VideoFormat;

/// What happened at a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The cued clip went on air.
    Started,
    /// The clip on air ended and no clip followed it.
    Finished,
}

/// The clip on air.
struct Running {
    clip: Clip,
    /// The frame at which the clip began.
    start: u64,
    /// The offset of the last frame that was shown.
    offset: u64,
}

/// One frame of the output.
pub struct Frame {
    pub picture: Picture,
    /// The sound of this frame, interleaved stereo.
    pub sound: Vec<f32>,
    pub event: Option<Event>,
}

/// One output.
pub struct Channel {
    pub format: VideoFormat,
    running: Option<Running>,
    pub cued: Option<Clip>,
    /// The take was pushed: the cued clip starts at the next frame.
    pub take: bool,
    /// The cued clip follows the clip on air without a gap.
    pub follow_on: bool,
    /// A clip held in memory starts again at its end.
    pub looping: bool,
    /// MATCH: each clip that starts is brought to the target loudness.
    pub match_loudness: bool,
    /// The gain of the clip on air, set when it started, so that a sound never steps in level.
    gain: f32,
    /// Frames that showed the picture before again because the decoder was behind.
    pub late_frames: u64,
    black: Picture,
}

impl Channel {
    pub fn new(format: VideoFormat) -> Channel {
        Channel { format, running: None, cued: None, take: false, follow_on: false, looping: false, match_loudness: true, gain: 1.0, late_frames: 0, black: Picture::new(format.black_picture()) }
    }

    /// Makes the black picture of the present format. Why: the format changed.
    pub fn clear_black(&mut self) {
        self.black = Picture::new(self.format.black_picture());
    }

    /// True while a clip is on air.
    pub fn on_air(&self) -> bool {
        self.running.is_some()
    }

    /// The name of the clip on air, the frames shown and the length (the decoded length, else the file's own word).
    pub fn progress(&self) -> Option<(&str, u64, u64)> {
        let running = self.running.as_ref()?;
        let length = running.clip.frames().unwrap_or_else(|| running.clip.estimated_frames.max(running.offset + 1));
        Some((&running.clip.name, running.offset, length))
    }

    /// Takes the clip off air at once; the cued clip stays.
    pub fn stop(&mut self) {
        self.running = None;
        self.take = false;
    }

    /// Takes the clip off air and cues it again from its start, when it is held in memory.
    pub fn rewind(&mut self) {
        if let Some(running) = self.running.take() {
            if running.clip.can_rewind() && self.cued.is_none() {
                self.cued = Some(running.clip);
            }
        }
        self.take = false;
    }

    /// Puts the cued clip on air from frame `frame`.
    fn start_cued(&mut self, frame: u64) -> bool {
        let Some(clip) = self.cued.take() else { return false };
        self.gain = if self.match_loudness { 10f64.powf(clip.match_gain_decibels / 20.0) as f32 } else { 1.0 };
        self.running = Some(Running { clip, start: frame, offset: 0 });
        self.take = false;
        true
    }

    /// Gives the picture and the sound of frame `frame`. Frames are asked in rising order.
    pub fn tick(&mut self, frame: u64) -> Frame {
        let mut event = None;
        if self.take && self.start_cued(frame) {
            event = Some(Event::Started);
        }
        // two passes at most: the clip on air, then the clip that follows or repeats it
        for _ in 0..2 {
            let Some(running) = self.running.as_mut() else { break };
            let offset = frame.saturating_sub(running.start);
            let picture = match running.clip.picture(offset) {
                Fetch::Picture(picture) => picture,
                Fetch::Late(picture) => {
                    self.late_frames += 1;
                    picture
                }
                Fetch::End => {
                    let length = running.clip.frames().unwrap_or(0);
                    if self.looping && running.clip.can_rewind() && length > 0 {
                        running.start += length * (offset / length);
                        continue;
                    }
                    if self.follow_on && self.start_cued(frame) {
                        event = Some(Event::Started);
                        continue;
                    }
                    self.running = None;
                    event = Some(Event::Finished);
                    break;
                }
            };
            running.offset = offset;
            let sound = sound_of_frame(&running.clip.sound, self.format, running.start, frame, self.gain);
            return Frame { picture, sound, event };
        }
        let samples = (self.format.sample_of_frame(frame + 1) - self.format.sample_of_frame(frame)) as usize;
        Frame { picture: self.black.clone(), sound: vec![0.0; samples * 2], event }
    }
}

/// The interleaved stereo sound of frame `frame` of a clip that began at frame `start`, silence after its end.
fn sound_of_frame(sound: &[f32], format: VideoFormat, start: u64, frame: u64, gain: f32) -> Vec<f32> {
    let began = format.sample_of_frame(start);
    let first = (format.sample_of_frame(frame) - began) as usize * 2;
    let end = (format.sample_of_frame(frame + 1) - began) as usize * 2;
    (first..end).map(|position| sound.get(position).map_or(0.0, |sample| sample * gain)).collect()
}

#[cfg(test)]
mod tests;
