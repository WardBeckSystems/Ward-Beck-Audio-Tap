// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the two outputs really play, told to the as-run log (WardBeckSystems/WBSps.ca-Site-building-tools#169).
//!
//! It looks at an output before and after each frame, and changes nothing. In the frame it takes no memory, opens no file
//! and never waits (wbs_as_run). What was played is counted from the sound that each frame gave.
//!
//! Used by: player.rs (`tick`, `arrived`).

use super::{DECK, LOOP};
use crate::channel::{Channel, Event as Happened, Frame};
use crate::timeline::SAMPLE_RATE;
use wbs_as_run::{time_now, Airing, Event, Failure};

/// The name of this player in the as-run log.
pub(super) const PLAYER: &str = "avplayer";

/// One output: its airing, and the frame of the file that was shown last.
struct Watched {
    airing: Airing,
    offset: u64,
}

pub(super) struct Watch([Watched; 2]);

impl Watch {
    pub(super) fn new() -> Watch {
        Watch([DECK, LOOP].map(|channel| Watched { airing: Airing::new(PLAYER, &crate::output::engine_flow(channel), SAMPLE_RATE as u32), offset: 0 }))
    }

    /// Looks at the output before its next frame. Gives whether a PLAY or NEXT that waits takes the place of the file on air.
    pub(super) fn before(&mut self, channel: usize, state: &Channel) -> bool {
        let airing = &mut self.0[channel].airing;
        // Only STOP takes a file off air between two frames.
        if !state.on_air() {
            airing.finish(Event::Stopped);
        }
        state.take && state.cued.is_some()
    }

    /// Tells what the frame `output` played.
    pub(super) fn after(&mut self, channel: usize, state: &Channel, output: &Frame, is_taken: bool) {
        let Watched { airing, offset } = &mut self.0[channel];
        let time = time_now();
        if output.event.is_some() {
            // The file before is over by itself, unless the operator took the next one.
            airing.finish(if is_taken { Event::Cut } else { Event::Ended });
        }
        let Some((name, shown, _)) = state.progress() else { return };
        if output.event == Some(Happened::Started) {
            airing.start(name, None, None, time);
        } else if shown < *offset {
            airing.repeat();
        }
        *offset = shown;
        airing.play(output.sound.len() as u64 / 2, time);
    }

    /// Tells that `file` could not be opened, when it was to go on air: PLAY waited for it, or it was to follow the file on
    /// air. A file that was only cued was not to be played yet.
    pub(super) fn not_opened(&mut self, channel: usize, state: &Channel, file: &str) {
        if state.take || (state.follow_on && state.on_air()) {
            self.0[channel].failed_beside(file);
        }
    }
}

impl Watched {
    /// Tells a failure while another file can be on air here, so not through its airing.
    fn failed_beside(&self, file: &str) {
        Airing::new(PLAYER, self.airing.output(), SAMPLE_RATE as u32).fail(file, Failure::NotReadable, time_now());
    }
}

#[cfg(test)]
mod tests;
