// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! From a request to audio that can be read: finds the file, checks that it is the finished recording, and makes the
//! renderer. It reads files, so it never runs on the audio thread.

use crate::wave::{BeforeRead, WaveFile};
use crate::{BUS_RATE, MOST_CHANNELS};
use std::collections::HashMap;
use std::fmt::{Display, Formatter, Result as Written};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use uuid::Uuid;
use wbs_virtual_clips::{AssetFacts, Clip, Piece, Plan, ReadFailure, Reason, Renderer, Samples, Source, SourceKind, Sources};

/// Gives where the recording with a UUID (Universally Unique Identifier) is now. More than one path: copies of one file.
pub(crate) type Locate = Box<dyn Fn(Uuid) -> Result<Vec<PathBuf>, String> + Send + Sync>;

/// What a player is asked to play.
#[derive(Clone, Debug)]
pub struct Request {
    pub what: What,
    /// The first and the last sample that are played, both included. None: those of the recording or the clip.
    pub first_sample: Option<u64>,
    pub last_sample: Option<u64>,
    /// For each channel of the player, the track of the recording; the first track is 1. None: the tracks in their order,
    /// and one track goes to both sides of a stereo player. A clip names its tracks itself.
    pub tracks: Option<Vec<u16>>,
    /// Read all the audio first and compare it with its checksum. It takes seconds for a long recording.
    pub check_audio: bool,
}

#[derive(Clone, Debug)]
pub enum What {
    Recording(Uuid),
    /// A virtual clip, and the clips that can be in it.
    Clip { clip: Box<Clip>, nested: Vec<Clip> },
}

impl Request {
    pub fn recording(identifier: Uuid) -> Request {
        Request { what: What::Recording(identifier), first_sample: None, last_sample: None, tracks: None, check_audio: false }
    }
}

/// Why something was not done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// There is no such recording, or no such player.
    NotFound(String),
    /// It is there, and cannot be done with it.
    NotPossible(String),
}

impl Display for Refused {
    fn fmt(&self, text: &mut Formatter) -> Written {
        let (Refused::NotFound(reason) | Refused::NotPossible(reason)) = self;
        text.write_str(reason)
    }
}

impl std::error::Error for Refused {}

pub(crate) fn not_possible(reason: impl Into<String>) -> Refused {
    Refused::NotPossible(reason.into())
}

/// Audio that is ready to be read, with what the status tells of it.
pub(crate) struct Programme {
    renderer: Renderer,
    /// For each channel of the player, the track of the renderer.
    channels: Vec<Option<usize>>,
    /// The sample of the renderer that is the first one played.
    offset: u64,
    pub facts: ProgrammeFacts,
}

#[derive(Clone)]
pub(crate) struct ProgrammeFacts {
    pub identifier: Uuid,
    pub is_clip: bool,
    /// Counted in the recording or in the clip, both included.
    pub first_sample: u64,
    pub last_sample: u64,
    pub samples_of_day: Option<u64>,
    pub audio_checked: bool,
    pub files: Vec<Arc<WaveFile>>,
    /// The one recording whose stored loudness is that of this programme, and the gain that the clip gives it. An error is
    /// the reason why there is none.
    pub measured_as: Result<MeasuredAs, String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MeasuredAs {
    pub audio_sha256: String,
    pub gain_decibels: f64,
}

impl ProgrammeFacts {
    pub fn sample_count(&self) -> u64 {
        self.last_sample - self.first_sample + 1
    }
}

impl Programme {
    /// Renders the frames from `position` on (0 is the first one played) into `levels`, one channel after the other, each
    /// `levels.len() / channels` long. `room` is memory that the caller keeps.
    pub fn render(&mut self, position: u64, frame_count: usize, room: &mut Vec<f64>, mut put: impl FnMut(usize, usize, f64)) -> Result<(), ReadFailure> {
        let track_count = self.renderer.plan().track_count();
        room.resize(frame_count * track_count, 0.0);
        if self.renderer.position() != self.offset + position {
            self.renderer.seek(self.offset + position);
        }
        self.renderer.render(room).map_err(|problem| problem.failure)?;
        for (channel, track) in self.channels.iter().enumerate() {
            let Some(track) = track else { continue };
            for (frame, levels) in room.chunks_exact(track_count).enumerate() {
                put(channel, frame, levels[*track]);
            }
        }
        Ok(())
    }
}

/// The recordings of one load. Each file is opened one time, so that what is checked is what is played.
struct Shelf<'library> {
    locate: &'library Locate,
    before_read: Option<BeforeRead>,
    clips: HashMap<Uuid, Clip>,
    check_audio: bool,
    open: Mutex<HashMap<Uuid, Arc<WaveFile>>>,
}

impl Shelf<'_> {
    /// Gives the finished recording `identifier`. `Ok(None)`: there is no file with this identifier.
    fn file(&self, identifier: Uuid) -> Result<Option<Arc<WaveFile>>, String> {
        if let Some(file) = crate::mail::lock(&self.open).get(&identifier) {
            return Ok(Some(file.clone()));
        }
        let (mut good, mut first_reason): (Option<WaveFile>, Option<String>) = (None, None);
        for path in (self.locate)(identifier)? {
            match self.finished(identifier, &path) {
                Ok(file) if good.as_ref().is_some_and(|other| other.headers.audio_sha256 != file.headers.audio_sha256) => {
                    return Err("two files have this identifier and different audio".into());
                }
                Ok(file) => good = good.or(Some(file)),
                Err(reason) => first_reason = first_reason.or(Some(reason)),
            }
        }
        let Some(file) = good.map(Arc::new) else { return first_reason.map_or(Ok(None), Err) };
        crate::mail::lock(&self.open).insert(identifier, file.clone());
        Ok(Some(file))
    }

    /// Opens the file at `path`, when it is the finished recording `identifier`.
    fn finished(&self, identifier: Uuid, path: &std::path::Path) -> Result<WaveFile, String> {
        let mut file = WaveFile::open(path)?;
        if file.headers.identifier != Some(identifier) {
            return Err("the file that was found has another identifier".into());
        }
        if file.headers.audio_sha256.is_none() {
            return Err("it is not finished: it has no checksum yet".into());
        }
        if file.headers.frame_count == 0 {
            return Err("there is no audio in it".into());
        }
        if self.check_audio {
            file.check_audio()?;
        }
        file.before_read = self.before_read.clone();
        Ok(file)
    }
}

struct FileSamples {
    file: Arc<WaveFile>,
    bytes: Vec<u8>,
}

impl Samples for FileSamples {
    fn read(&mut self, first_sample: u64, frames: &mut [f64]) -> Result<(), ReadFailure> {
        self.file.read(first_sample, &mut self.bytes, frames).map_err(|_| ReadFailure::Failed)
    }
}

impl Sources for Shelf<'_> {
    fn asset(&self, identifier: Uuid) -> Result<Option<AssetFacts>, String> {
        Ok(self.file(identifier)?.map(|file| AssetFacts {
            sample_rate: file.headers.sample_rate,
            sample_count: file.headers.frame_count,
            track_count: file.headers.track_count,
            audio_sha256: file.headers.audio_sha256.clone(),
        }))
    }

    fn clip(&self, identifier: Uuid) -> Result<Option<Clip>, String> {
        Ok(self.clips.get(&identifier).cloned())
    }

    fn open(&self, identifier: Uuid) -> Result<Box<dyn Samples>, String> {
        let file = self.file(identifier)?.ok_or("it is gone")?;
        Ok(Box::new(FileSamples { file, bytes: Vec::new() }))
    }
}

/// Checks the part that is asked for against a source of `sample_count` samples.
fn part(request: &Request, sample_count: u64) -> Result<(u64, u64), Refused> {
    let (first, last) = (request.first_sample.unwrap_or(0), request.last_sample.unwrap_or(sample_count - 1));
    if first > last || last >= sample_count {
        return Err(not_possible(format!("samples {first} … {last} are not a part of 0 … {}", sample_count - 1)));
    }
    Ok((first, last))
}

fn check_rate(sample_rate: u32) -> Result<(), Refused> {
    if sample_rate == BUS_RATE {
        return Ok(());
    }
    Err(not_possible(format!("it has {sample_rate} samples a second and the bus has {BUS_RATE}; sample rates are not converted")))
}

/// Gives, for each channel of a player, the one of `track_count` tracks that goes to it.
fn in_order(track_count: usize, channel_count: usize) -> Result<Vec<Option<usize>>, Refused> {
    if track_count > channel_count {
        return Err(not_possible(format!("it has {track_count} tracks and the player has {channel_count} channels; name the tracks")));
    }
    if track_count == 1 && channel_count == 2 {
        return Ok(vec![Some(0); 2]);
    }
    Ok((0..channel_count).map(|channel| Some(channel).filter(|channel| *channel < track_count)).collect())
}

/// Checks the tracks that were named for a recording of `track_count` tracks.
fn check_tracks(tracks: &[u16], track_count: u16, channel_count: usize) -> Result<(), Refused> {
    if tracks.is_empty() || tracks.len() > channel_count {
        return Err(not_possible(format!("name 1 … {channel_count} tracks")));
    }
    match tracks.iter().find(|track| !(1..=track_count).contains(*track)) {
        Some(track) => Err(not_possible(format!("it has no track {track}; it has {track_count}"))),
        None => Ok(()),
    }
}

/// The recording that a clip of one piece plays, when the loudness of the one tells that of the other.
fn measured_clip(clip: &Clip, shelf: &Shelf) -> Result<MeasuredAs, String> {
    let [piece] = clip.pieces.as_slice() else { return Err("a clip of more than one piece has no stored loudness".into()) };
    if piece.source.kind == SourceKind::Clip {
        return Err("a clip in a clip has no stored loudness".into());
    }
    let file = shelf.file(piece.source.uuid)?.ok_or("the recording is gone")?;
    let tracks: Vec<Option<u16>> = (1..=file.headers.track_count).map(Some).collect();
    measured_tracks(&file, piece.tracks == tracks || (file.headers.track_count == 1 && piece.tracks == [Some(1); 2]), piece.gain_decibels.unwrap_or(0.0))
}

fn measured_tracks(file: &WaveFile, plays_all_in_order: bool, gain_decibels: f64) -> Result<MeasuredAs, String> {
    if !plays_all_in_order {
        return Err("the stored loudness is of all the tracks, and these are others".into());
    }
    Ok(MeasuredAs { audio_sha256: file.headers.audio_sha256.clone().unwrap_or_default(), gain_decibels })
}

/// Finds, checks and opens what `request` asks for, for a player of `channel_count` channels.
pub(crate) fn open(request: &Request, locate: &Locate, before_read: Option<BeforeRead>, channel_count: usize) -> Result<Programme, Refused> {
    debug_assert!(channel_count <= MOST_CHANNELS);
    let mut shelf = Shelf { locate, before_read, clips: HashMap::new(), check_audio: request.check_audio, open: Mutex::default() };
    match &request.what {
        What::Recording(identifier) => open_recording(request, *identifier, &shelf, channel_count),
        What::Clip { clip, nested } => {
            shelf.clips = nested.iter().map(|clip| (clip.uuid, clip.clone())).collect();
            open_clip(request, clip, &shelf, channel_count)
        }
    }
}

fn open_recording(request: &Request, identifier: Uuid, shelf: &Shelf, channel_count: usize) -> Result<Programme, Refused> {
    let named = |reason: String| format!("recording {identifier}: {reason}");
    let file = shelf.file(identifier).map_err(|reason| not_possible(named(reason)))?.ok_or_else(|| Refused::NotFound(named("no file with this identifier was found".into())))?;
    let headers = &file.headers;
    check_rate(headers.sample_rate)?;
    let (first_sample, last_sample) = part(request, headers.frame_count)?;
    let (tracks, channels) = match &request.tracks {
        Some(tracks) => {
            check_tracks(tracks, headers.track_count, channel_count)?;
            (tracks.clone(), in_order(tracks.len(), channel_count)?)
        }
        None => ((1..=headers.track_count).collect(), in_order(usize::from(headers.track_count), channel_count)?),
    };
    let plays_all_in_order = tracks.iter().copied().eq(1..=headers.track_count);
    let measured_as = measured_tracks(&file, plays_all_in_order, 0.0);
    let mut source = Source::new(SourceKind::Asset, identifier, headers.sample_rate);
    source.audio_sha256 = headers.audio_sha256.clone();
    // The identifier of this clip is never written: it only has to be one.
    let clip = Clip {
        uuid: identifier,
        name: None,
        sample_rate: headers.sample_rate,
        timecode_origin_samples: None,
        pieces: vec![Piece::new(source, first_sample, last_sample, tracks.into_iter().map(Some).collect())],
        other: Default::default(),
    };
    let facts = ProgrammeFacts {
        identifier,
        is_clip: false,
        first_sample,
        last_sample,
        samples_of_day: headers.samples_of_day,
        audio_checked: request.check_audio,
        files: vec![file.clone()],
        measured_as,
    };
    Ok(Programme { renderer: renderer(&clip, shelf)?, channels, offset: 0, facts })
}

fn open_clip(request: &Request, clip: &Clip, shelf: &Shelf, channel_count: usize) -> Result<Programme, Refused> {
    if request.tracks.is_some() {
        return Err(not_possible("a clip names its tracks itself"));
    }
    check_rate(clip.sample_rate)?;
    let renderer = renderer(clip, shelf)?;
    let (first_sample, last_sample) = part(request, renderer.plan().sample_count())?;
    // On its own line: the lock is let go before the next question to the shelf.
    let files = crate::mail::lock(&shelf.open).values().cloned().collect();
    let facts = ProgrammeFacts {
        identifier: clip.uuid,
        is_clip: true,
        first_sample,
        last_sample,
        samples_of_day: clip.timecode_origin_samples,
        audio_checked: request.check_audio,
        files,
        measured_as: measured_clip(clip, shelf),
    };
    Ok(Programme { channels: in_order(renderer.plan().track_count(), channel_count)?, renderer, offset: first_sample, facts })
}

fn renderer(clip: &Clip, shelf: &Shelf) -> Result<Renderer, Refused> {
    let refuse = |refusal: wbs_virtual_clips::Refusal| match refusal.reason {
        Reason::Missing(_) => Refused::NotFound(refusal.to_string()),
        _ => not_possible(refusal.to_string()),
    };
    let plan = Plan::make(clip, shelf).map_err(refuse)?;
    Renderer::new(plan, shelf, crate::stream::CHUNK_FRAMES).map_err(refuse)
}
