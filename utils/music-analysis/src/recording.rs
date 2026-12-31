// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A finished recording as one channel of samples. The file is only read.

use std::path::Path;
use wbs_audio_profile::wave::WaveReader;

/// The frames of one read.
const FRAMES_AT_ONCE: usize = 1 << 14;

/// How much of a recording was heard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Heard {
    pub seconds: f64,
    /// False: the recording is longer than that.
    pub is_whole: bool,
}

/// An open WAVE file at its first sample.
pub struct Recording(WaveReader);

impl Recording {
    pub fn open(path: &Path) -> Result<Recording, String> {
        // Before it is opened: to open a pipe would wait for ever.
        if !path.is_file() {
            return Err("there is no such file".into());
        }
        WaveReader::open(path).map(Recording)
    }

    pub fn sample_rate(&self) -> u32 {
        self.0.format.rate
    }

    /// Gives the mean of the channels to `take`, block after block, for at most `most_seconds`. It asks `stop` before each block.
    pub fn listen(mut self, most_seconds: u32, stop: &dyn Fn() -> bool, mut take: impl FnMut(&[f32])) -> Result<Heard, String> {
        let rate = self.sample_rate();
        let most_frames = u64::from(most_seconds) * u64::from(rate);
        let mut channels = vec![Vec::new(); self.0.format.channel_count];
        let (mut frames, mut mono) = (0u64, Vec::new());
        let is_whole = loop {
            if stop() {
                return Err("stopped".into());
            }
            // One frame more than is wanted would tell that the recording goes on.
            let wanted = (most_frames - frames).min(FRAMES_AT_ONCE as u64) as usize;
            let count = self.0.read(wanted.max(1), &mut channels)?;
            if wanted == 0 || count == 0 {
                break count == 0;
            }
            mono.clear();
            // A damaged float sample is silence, not the end of every sum.
            mono.extend((0..count).map(|frame| (channels.iter().map(|channel| channel[frame]).sum::<f64>() / channels.len() as f64) as f32).map(|sample| if sample.is_finite() { sample.clamp(-8.0, 8.0) } else { 0.0 }));
            take(&mono);
            frames += count as u64;
        };
        Ok(Heard { seconds: frames as f64 / f64::from(rate), is_whole })
    }
}
