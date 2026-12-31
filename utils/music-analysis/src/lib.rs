// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What can be heard in a finished recording: its tempo and its key (WardBeckSystems/WBSps.ca-Site-building-tools#151).
//!
//! - Each value has a confidence from 0 to 1, or it is unknown, with the reason. Noise, speech and a single note have
//!   neither a tempo nor a key, and nothing is made up for them.
//! - A tempo can be heard at half or at double its speed. Nobody can tell which one is meant from the sound alone.
//! - `similarity` is a trial, apart from the rest: which recordings sound alike.
//!
//! The work takes long and reads the disk: call `analyse` on a thread of its own, never near the audio. The live tempo of
//! a flow is in apps/bpm, which has its detector from here.

pub mod detector;
mod key;
mod recording;
pub mod similarity;
mod spectrum;
mod tempo;
#[cfg(test)]
mod test_sounds;

pub use key::{Key, KeyListener};
pub use recording::{Heard, Recording};
pub use tempo::{Tempo, TempoListener};
pub use wbs_audio_profile::lower_this_thread;

use std::path::Path;

/// The number of this way of working. It goes up when the same recording can give another answer.
pub const VERSION: u32 = 1;

/// The tempo and the key of a recording. An error is the reason why it is not known.
#[derive(Clone, Debug, PartialEq)]
pub struct Music {
    pub tempo: Result<Tempo, String>,
    pub key: Result<Key, String>,
    pub heard: Heard,
}

/// Listens to the WAVE file at `path`, at most to its first `most_seconds`. An error: it cannot be read, or `stop` said so.
pub fn analyse(path: &Path, most_seconds: u32, stop: &dyn Fn() -> bool) -> Result<Music, String> {
    let recording = Recording::open(path)?;
    let (mut tempo, mut key) = (TempoListener::new(recording.sample_rate()), KeyListener::new(recording.sample_rate()));
    let heard = recording.listen(most_seconds, stop, |mono| {
        tempo.push(mono);
        key.push(mono);
    })?;
    Ok(Music { tempo: tempo.finish(), key: key.finish(), heard })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_sounds::{Folder, Song};

    #[test]
    fn a_file_gives_its_tempo_and_its_key() {
        let folder = Folder::new("file");
        let song = Song { beats_per_minute: 96.0, tonic: 2, is_minor: true, ..Song::default() };
        let path = folder.wave("song.wav", 48_000, &song.play(48_000, 24.0));
        let music = analyse(&path, 600, &|| false).unwrap();
        assert!((music.tempo.unwrap().beats_per_minute - 96.0).abs() < 1.0);
        let key = music.key.unwrap();
        assert_eq!((key.tonic, key.is_minor), (2, true));
        assert!(music.heard.is_whole && (music.heard.seconds - 24.0).abs() < 0.01);
        let first = analyse(&path, 12, &|| false).unwrap().heard;
        assert!(!first.is_whole && (first.seconds - 12.0).abs() < 0.01, "{first:?}");
        assert_eq!(analyse(&path, 600, &|| true), Err("stopped".into()));
        assert!(analyse(&folder.0.join("no.wav"), 600, &|| false).is_err());
    }
}
