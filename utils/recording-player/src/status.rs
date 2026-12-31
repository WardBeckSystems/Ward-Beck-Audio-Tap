// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What a bank tells of itself.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BankStatus {
    pub sample_rate: u32,
    pub channels: usize,
    pub players: Vec<PlayerStatus>,
    /// None: nothing is compared.
    pub compare: Option<CompareStatus>,
    /// How often the audio thread was held up so long that all players moved together.
    pub stalls: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PlayerStatus {
    /// The first player is 1.
    pub player: usize,
    /// "empty", "stopped", "cueing" (it starts when enough was read), "playing", "ended" or "failed".
    pub state: &'static str,
    /// The UUID (Universally Unique Identifier) of the recording or of the clip.
    pub uuid: Option<String>,
    /// "recording" or "clip".
    pub kind: Option<&'static str>,
    /// The part that is loaded, both included, counted in the recording or the clip.
    pub first_sample: Option<u64>,
    pub last_sample: Option<u64>,
    /// The next sample that is heard. At the end it is the one after the last.
    pub position: Option<u64>,
    /// The samples from midnight to sample 0. None: the recording or the clip does not say.
    pub samples_of_day: Option<u64>,
    /// The first and the last sample of the loop.
    #[serde(rename = "loop")]
    pub looped: Option<[u64; 2]>,
    /// The samples that were silent because they were not read in time, since the load.
    pub late_samples: u64,
    /// The samples that are in memory before the audio thread.
    pub samples_ahead: u64,
    /// All the audio was read and compared with its checksum at the load. False: only the headers were.
    pub audio_checked: bool,
    /// The file is not where it was found. The open file plays on; it cannot be loaded again.
    pub file_moved: bool,
    #[serde(rename = "match")]
    pub matching: MatchStatus,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MatchStatus {
    pub on: bool,
    /// "off", "empty", "matched" or "not measured": that one plays with no gain.
    pub state: &'static str,
    /// What the player does to the sound now, decibels.
    pub gain_decibels: f64,
    /// The loudness that it then plays at, LUFS (Loudness Units relative to Full Scale). None: not known.
    pub loudness: Option<f64>,
    /// It plays under the target, because its true peak is at the ceiling.
    pub held_by_peak: bool,
    /// Why it was not measured.
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CompareStatus {
    /// The two players, and the one of them that is heard.
    pub players: [usize; 2],
    pub chosen: usize,
    /// Both roll, and started or moved together: they stay at one distance to the sample.
    pub aligned: bool,
    /// The position of the second player less that of the first one, while they are aligned and have no loop.
    pub distance: Option<i64>,
    /// Both play at one loudness.
    pub equally_loud: bool,
}
