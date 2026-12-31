// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Makes the samples of a plan, block by block. All memory is taken when the renderer is made.
//!
//! The samples do not depend on the size of the blocks, nor on where the rendering started: an export and a player give
//! the same sound.

use crate::plan::{Envelope, Plan, Span};
use crate::sources::{ReadFailure, Samples, Sources};
use crate::{Reason, Refusal};
use uuid::Uuid;

/// The most frames that are read at one time. A larger block is made in steps of this.
const MOST_FRAMES_AT_ONCE: usize = 1 << 14;

/// A block that could not be made: which recording, and why. It holds no text, so that it takes no memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadProblem {
    pub asset: Uuid,
    pub failure: ReadFailure,
}

pub struct Renderer {
    plan: Plan,
    /// One for each recording of the plan, in the same order.
    readers: Vec<Box<dyn Samples>>,
    /// Room for the frames of one recording.
    source_frames: Vec<f64>,
    frames_at_once: usize,
    position: u64,
}

impl Renderer {
    /// Opens the recordings of `plan`. `block_frames` is the usual size of a block, in frames.
    pub fn new(plan: Plan, sources: &dyn Sources, block_frames: usize) -> Result<Renderer, Refusal> {
        let open = |uuid: Uuid| sources.open(uuid).map_err(|why| Reason::Unreadable(uuid, why).alone());
        let readers = plan.assets.iter().map(|asset| open(asset.uuid)).collect::<Result<Vec<_>, _>>()?;
        let frames_at_once = block_frames.clamp(1, MOST_FRAMES_AT_ONCE);
        let most_tracks = plan.assets.iter().map(|asset| usize::from(asset.facts.track_count)).max().unwrap_or(0);
        Ok(Renderer { source_frames: vec![0.0; frames_at_once * most_tracks], plan, readers, frames_at_once, position: 0 })
    }

    pub fn plan(&self) -> &Plan { &self.plan }
    /// Gives the sample of the clip that the next block starts with.
    pub fn position(&self) -> u64 { self.position }

    /// Goes to sample `position` of the clip, or to its end when that is after it.
    pub fn seek(&mut self, position: u64) {
        self.position = position.min(self.plan.sample_count());
    }

    /// Fills `output` with the next frames, all tracks of the clip side by side, and gives their number. After the end
    /// of the clip there is silence, and the number is smaller than the room in `output`; at the end it is 0.
    ///
    /// Levels can be over 1: they are not held here, because only the receiver knows its limit.
    ///
    /// When a recording cannot be read, the whole of `output` is silent and the position stays. The caller asks again,
    /// goes on with [`Renderer::seek`], or stops.
    pub fn render(&mut self, output: &mut [f64]) -> Result<usize, ReadProblem> {
        output.fill(0.0);
        let track_count = self.plan.track_count();
        let left = usize::try_from(self.plan.sample_count() - self.position).unwrap_or(usize::MAX);
        let frame_count = left.min(output.len() / track_count);
        let mut position = self.position as i64;
        for block in output[..frame_count * track_count].chunks_mut(self.frames_at_once * track_count) {
            if let Err(problem) = self.add_spans(position, block) {
                output.fill(0.0);
                return Err(problem);
            }
            position += (block.len() / track_count) as i64;
        }
        self.position = position as u64;
        Ok(frame_count)
    }

    /// Adds each span that is heard in `block`, which starts at `position` of the timeline.
    fn add_spans(&mut self, position: i64, block: &mut [f64]) -> Result<(), ReadProblem> {
        let Renderer { plan, readers, source_frames, .. } = self;
        let track_count = plan.track_count();
        let block_end = position + (block.len() / track_count) as i64;
        let first = plan.latest_ends.partition_point(|end| *end <= position);
        for span in plan.spans[first..].iter().take_while(|span| span.start < block_end) {
            let (start, end) = (span.start.max(position), span.end.min(block_end));
            let tracks = &plan.track_choices[span.track_choice];
            if start >= end || tracks.iter().all(Option::is_none) {
                continue;
            }
            let asset = &plan.assets[span.asset];
            let source_tracks = usize::from(asset.facts.track_count);
            let frames = &mut source_frames[..(end - start) as usize * source_tracks];
            readers[span.asset].read(span.first_sample + (start - span.start) as u64, frames).map_err(|failure| ReadProblem { asset: asset.uuid, failure })?;
            let part = &mut block[(start - position) as usize * track_count..(end - position) as usize * track_count];
            let level = Level::of(&plan.envelopes, span, start, end);
            for (offset, (frame, source_frame)) in part.chunks_exact_mut(track_count).zip(frames.chunks_exact(source_tracks)).enumerate() {
                let factor = level.at(start + offset as i64);
                for (sample, track) in frame.iter_mut().zip(tracks) {
                    if let Some(track) = track {
                        *sample += source_frame[usize::from(*track) - 1] * factor;
                    }
                }
            }
        }
        Ok(())
    }
}

/// The level of a part of a span: one number where no fade is heard, which is nearly everywhere.
enum Level<'plan> {
    Flat(f64),
    Moving(&'plan [Envelope], usize),
}

impl Level<'_> {
    fn of<'plan>(envelopes: &'plan [Envelope], span: &Span, start: i64, end: i64) -> Level<'plan> {
        let moving = Level::Moving(envelopes, span.envelope);
        if outwards(envelopes, span.envelope).all(|envelope| envelope.is_flat(start, end)) { Level::Flat(moving.at(start)) } else { moving }
    }

    fn at(&self, position: i64) -> f64 {
        match self {
            Level::Flat(factor) => *factor,
            Level::Moving(envelopes, innermost) => outwards(envelopes, *innermost).map(|envelope| envelope.factor(position)).product(),
        }
    }
}

/// Gives envelope `innermost`, then the one around it, to the outermost.
fn outwards(envelopes: &[Envelope], innermost: usize) -> impl Iterator<Item = &Envelope> {
    std::iter::successors(envelopes.get(innermost), |envelope| envelope.outer.and_then(|outer| envelopes.get(outer)))
}
