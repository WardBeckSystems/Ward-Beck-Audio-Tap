// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plan of a clip: checked against its sources, and laid out on one timeline with the nested clips opened up.
//!
//! What it does: each clip is checked once, the inner ones first. Then the tree of clips becomes one list of spans, each
//! a part of one recording. A nested clip leaves only its envelope (gain and fades), which its spans keep.

use crate::sources::{AssetFacts, Sources};
use crate::{Clip, Fade, Piece, Reason, Refusal, Shape, Source, SourceKind, MOST_LEVELS, MOST_PLANNED_PIECES, MOST_SAMPLES, MOST_TRACKS};
use std::collections::HashMap;
use uuid::Uuid;

/// A recording that a plan reads.
#[derive(Clone, Debug, PartialEq)]
pub struct UsedAsset {
    pub uuid: Uuid,
    pub facts: AssetFacts,
    /// Each piece that uses it has a checksum, and the recording has the same one. False: it is not known whether the
    /// audio is still the same.
    pub proven_unchanged: bool,
}

/// A clip that is ready to be rendered.
#[derive(Clone, Debug)]
pub struct Plan {
    sample_rate: u32,
    sample_count: u64,
    track_count: usize,
    pub(crate) assets: Vec<UsedAsset>,
    /// By their start.
    pub(crate) spans: Vec<Span>,
    /// For each span, the latest end of it and of those before it. It only goes up, so it can be searched.
    pub(crate) latest_ends: Vec<i64>,
    pub(crate) envelopes: Vec<Envelope>,
    /// Which tracks a span takes. Many spans have the same choice, so each choice is kept once.
    pub(crate) track_choices: Vec<Vec<Option<u16>>>,
}

/// A part of one recording on the timeline of the outer clip: the samples `start … end - 1` of the clip.
#[derive(Clone, Debug)]
pub(crate) struct Span {
    pub start: i64,
    pub end: i64,
    /// The sample of the recording that is heard at `start`.
    pub first_sample: u64,
    pub asset: usize,
    pub track_choice: usize,
    pub envelope: usize,
}

/// The gain and the edges of one piece. It can start before the timeline, when the outer clip uses only its later part.
#[derive(Clone, Debug)]
pub(crate) struct Envelope {
    pub start: i64,
    pub sample_count: i64,
    pub gain: f64,
    pub rise: Edge,
    pub fall: Edge,
    /// The envelope of the piece that holds the clip that this piece is in.
    pub outer: Option<usize>,
}

/// One edge of a piece: a number of samples (0 for a cut), and the shape.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Edge {
    pub samples: i64,
    pub shape: Shape,
    pub crossfade: bool,
}

impl Edge {
    fn of(fade: Option<&Fade>, crossfade: Option<&Fade>) -> Edge {
        let used = crossfade.or(fade);
        Edge { samples: used.map_or(0, |fade| fade.samples as i64), shape: used.map_or(Shape::Linear, |fade| fade.shape), crossfade: crossfade.is_some() }
    }
}

impl Envelope {
    /// Gives what sample `position` of the timeline is multiplied by.
    ///
    /// A fade is that of an export of SPROCKETS: the first sample of a fade in and the last one of a fade out are
    /// silent. In a crossfade the piece that goes out counts from the start of the crossfade, as the one that comes in
    /// does, so that the two levels at each sample belong together.
    pub fn factor(&self, position: i64) -> f64 {
        let at = position - self.start;
        let to_end = self.sample_count - 1 - at;
        let part = |samples: i64, edge: Edge| samples as f64 / edge.samples as f64;
        let rise = if at < self.rise.samples { self.rise.shape.rising(part(at, self.rise)) } else { 1.0 };
        let fall = if to_end >= self.fall.samples {
            1.0
        } else if self.fall.crossfade {
            self.fall.shape.falling(part(self.fall.samples - 1 - to_end, self.fall))
        } else {
            self.fall.shape.rising(part(to_end, self.fall))
        };
        self.gain * rise * fall
    }

    /// Tells whether the factor is the gain alone for all samples `start … end - 1` of the timeline.
    pub fn is_flat(&self, start: i64, end: i64) -> bool {
        start - self.start >= self.rise.samples && self.start + self.sample_count - end >= self.fall.samples
    }
}

/// A clip that passed its checks.
struct Checked {
    clip: Clip,
    starts: Vec<u64>,
    sample_count: u64,
    /// The levels of clips from this one down.
    levels: usize,
}

/// What a source has, whichever kind it is.
struct Real<'source> {
    sample_rate: u32,
    sample_count: u64,
    track_count: usize,
    checksum: Option<&'source str>,
}

struct Checker<'sources> {
    sources: &'sources dyn Sources,
    clips: HashMap<Uuid, Checked>,
    assets: Vec<UsedAsset>,
    asset_places: HashMap<Uuid, usize>,
    /// The clips from the outer one to the one that is being checked.
    way: Vec<Uuid>,
}

impl Checker<'_> {
    /// Checks `clip`, and first the clips in it. The number of levels is limited, so this cannot fill the stack.
    fn check(&mut self, clip: Clip) -> Result<(), Refusal> {
        let (starts, sample_count) = clip.starts()?;
        self.way.push(clip.uuid);
        let mut levels = 1;
        for (index, piece) in clip.pieces.iter().enumerate() {
            let below = match piece.source.kind {
                SourceKind::Asset => self.check_asset(clip.sample_rate, piece).map_err(|reason| reason.at(clip.uuid, index))?,
                SourceKind::Clip => self.check_nested(&clip, index)?,
            };
            levels = levels.max(1 + below);
        }
        self.way.pop();
        self.clips.insert(clip.uuid, Checked { clip, starts, sample_count, levels });
        Ok(())
    }

    /// Checks the clip that piece `index` of `clip` points at. Gives its levels.
    fn check_nested(&mut self, clip: &Clip, index: usize) -> Result<usize, Refusal> {
        let (piece, refuse) = (&clip.pieces[index], |reason: Reason| reason.at(clip.uuid, index));
        let wanted = piece.source.uuid;
        if let Some(from) = self.way.iter().position(|uuid| *uuid == wanted) {
            return Err(refuse(Reason::Loop(self.way[from..].iter().copied().chain([wanted]).collect())));
        }
        if !self.clips.contains_key(&wanted) {
            if self.way.len() >= MOST_LEVELS {
                return Err(refuse(Reason::too_many_levels()));
            }
            let nested = self.sources.clip(wanted).map_err(|why| refuse(Reason::Unreadable(wanted, why)))?.ok_or_else(|| refuse(Reason::Missing(wanted)))?;
            if nested.uuid != wanted {
                return Err(refuse(Reason::Unreadable(wanted, format!("clip {} was given in its place", nested.uuid))));
            }
            self.check(nested)?;
        }
        let nested = &self.clips[&wanted];
        // A clip that was checked before, on a shorter way.
        if self.way.len() + nested.levels > MOST_LEVELS {
            return Err(refuse(Reason::too_many_levels()));
        }
        let real = Real { sample_rate: nested.clip.sample_rate, sample_count: nested.sample_count, track_count: nested.clip.track_count(), checksum: None };
        check_piece(clip.sample_rate, piece, &real).map_err(refuse)?;
        Ok(nested.levels)
    }

    /// Checks the recording that `piece` points at. Gives its levels of clips: none.
    fn check_asset(&mut self, clip_rate: u32, piece: &Piece) -> Result<usize, Reason> {
        let wanted = piece.source.uuid;
        let place = match self.asset_places.get(&wanted) {
            Some(place) => *place,
            None => {
                let facts = self.sources.asset(wanted).map_err(|why| Reason::Unreadable(wanted, why))?.ok_or(Reason::Missing(wanted))?;
                if facts.track_count == 0 || usize::from(facts.track_count) > MOST_TRACKS {
                    return Err(Reason::too_many_tracks());
                }
                self.assets.push(UsedAsset { uuid: wanted, facts, proven_unchanged: true });
                self.asset_places.insert(wanted, self.assets.len() - 1);
                self.assets.len() - 1
            }
        };
        let asset = &mut self.assets[place];
        let facts = &asset.facts;
        let real = Real { sample_rate: facts.sample_rate, sample_count: facts.sample_count, track_count: usize::from(facts.track_count), checksum: facts.audio_sha256.as_deref() };
        let proven = check_piece(clip_rate, piece, &real)?;
        asset.proven_unchanged &= proven;
        Ok(0)
    }
}

/// Checks `piece` against its source. Tells whether the checksums prove that the audio is the same.
fn check_piece(clip_rate: u32, piece: &Piece, real: &Real) -> Result<bool, Reason> {
    let Source { uuid: source, sample_rate, audio_sha256, .. } = &piece.source;
    let source = *source;
    if real.sample_rate != *sample_rate {
        return Err(Reason::Changed(source, format!("it had {sample_rate} samples a second and has {}", real.sample_rate)));
    }
    if real.sample_rate != clip_rate {
        return Err(Reason::OtherRate { source, source_rate: real.sample_rate, clip_rate });
    }
    let same = audio_sha256.as_deref().zip(real.checksum).map(|(then, now)| then.eq_ignore_ascii_case(now));
    if same == Some(false) {
        return Err(Reason::Changed(source, "its audio has another checksum".into()));
    }
    if piece.last_sample >= real.sample_count {
        return Err(Reason::AfterTheEnd { source, last_sample: piece.last_sample, sample_count: real.sample_count });
    }
    match piece.tracks.iter().flatten().find(|track| usize::from(**track) > real.track_count) {
        Some(track) => Err(Reason::NoSuchTrack { source, track: *track, track_count: real.track_count }),
        None => Ok(same == Some(true)),
    }
}

/// Where a clip lies on the timeline of the outer clip.
struct Place {
    /// The position of the first sample of the clip; before the timeline when the clip is used from a later sample on.
    origin: i64,
    /// The part of the timeline in which the clip is heard.
    start: i64,
    end: i64,
    /// For each track of the outer clip, the track of this clip.
    tracks: Vec<Option<u16>>,
    envelope: Option<usize>,
}

struct Layout<'checked> {
    checker: &'checked Checker<'checked>,
    spans: Vec<Span>,
    envelopes: Vec<Envelope>,
    track_choices: Vec<Vec<Option<u16>>>,
    choice_places: HashMap<Vec<Option<u16>>, usize>,
}

impl Layout<'_> {
    /// Adds the spans of `clip`, as far as they are heard.
    fn add(&mut self, clip: Uuid, place: &Place) -> Result<(), Refusal> {
        let checked = &self.checker.clips[&clip];
        let pieces = &checked.clip.pieces;
        let piece_start = |index: usize| place.origin + checked.starts[index] as i64;
        // The starts and the ends of the pieces only go up, so the first piece that is heard is found by a search.
        let after_first = checked.starts.partition_point(|start| place.origin + *start as i64 <= place.start);
        // A crossfade can make the piece before that one heard as well, and only that one.
        for index in after_first.saturating_sub(2)..pieces.len() {
            let (piece, piece_begin) = (&pieces[index], piece_start(index));
            let (start, end) = (piece_begin.max(place.start), (piece_begin + piece.sample_count() as i64).min(place.end));
            if piece_begin >= place.end {
                break;
            }
            if start >= end {
                continue;
            }
            if self.envelopes.len() >= MOST_PLANNED_PIECES {
                return Err(Reason::too_many_planned().at(clip, index));
            }
            self.envelopes.push(Envelope {
                start: piece_begin,
                sample_count: piece.sample_count() as i64,
                gain: 10f64.powf(piece.gain_decibels.unwrap_or(0.0) / 20.0),
                rise: Edge::of(piece.fade_in.as_ref(), piece.crossfade_before.as_ref()),
                fall: Edge::of(piece.fade_out.as_ref(), pieces.get(index + 1).and_then(|after| after.crossfade_before.as_ref())),
                outer: place.envelope,
            });
            let envelope = self.envelopes.len() - 1;
            let tracks: Vec<Option<u16>> = place.tracks.iter().map(|track| track.and_then(|track| piece.tracks[usize::from(track) - 1])).collect();
            let origin = piece_begin - piece.first_sample as i64;
            match piece.source.kind {
                SourceKind::Clip => self.add(piece.source.uuid, &Place { origin, start, end, tracks, envelope: Some(envelope) })?,
                SourceKind::Asset => {
                    let (asset, track_choice) = (self.checker.asset_places[&piece.source.uuid], self.track_choice(tracks));
                    self.spans.push(Span { start, end, first_sample: (start - origin) as u64, asset, track_choice, envelope });
                }
            }
        }
        Ok(())
    }

    fn track_choice(&mut self, tracks: Vec<Option<u16>>) -> usize {
        *self.choice_places.entry(tracks).or_insert_with_key(|tracks| {
            self.track_choices.push(tracks.clone());
            self.track_choices.len() - 1
        })
    }
}

impl Plan {
    /// Checks `clip` against its sources and lays it out. It can take time: `sources` may read files.
    pub fn make(clip: &Clip, sources: &dyn Sources) -> Result<Plan, Refusal> {
        let mut checker = Checker { sources, clips: HashMap::new(), assets: Vec::new(), asset_places: HashMap::new(), way: Vec::new() };
        checker.check(clip.clone())?;
        let checked = &checker.clips[&clip.uuid];
        let (sample_count, track_count) = (checked.sample_count, clip.track_count());
        debug_assert!(sample_count <= MOST_SAMPLES);
        let mut layout = Layout { checker: &checker, spans: Vec::new(), envelopes: Vec::new(), track_choices: Vec::new(), choice_places: HashMap::new() };
        let tracks = (1..=track_count as u16).map(Some).collect();
        layout.add(clip.uuid, &Place { origin: 0, start: 0, end: sample_count as i64, tracks, envelope: None })?;
        let Layout { mut spans, envelopes, track_choices, .. } = layout;
        spans.sort_by_key(|span| span.start);
        let latest_ends = spans.iter().scan(0, |latest, span| { *latest = span.end.max(*latest); Some(*latest) }).collect();
        Ok(Plan { sample_rate: clip.sample_rate, sample_count, track_count, assets: checker.assets, spans, latest_ends, envelopes, track_choices })
    }

    pub fn sample_rate(&self) -> u32 { self.sample_rate }
    /// Gives the length of the clip: the samples of each track.
    pub fn sample_count(&self) -> u64 { self.sample_count }
    pub fn track_count(&self) -> usize { self.track_count }
    /// Gives each recording that the clip points at, once, with those of the nested clips.
    pub fn assets(&self) -> &[UsedAsset] { &self.assets }
}
