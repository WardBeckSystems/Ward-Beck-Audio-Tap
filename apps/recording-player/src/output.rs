// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The audio thread of the players: it writes one flow for each player and one for the comparison, on the media clock.

use crate::{CHANNELS, COMPARE_FLOW, FLOW, PLAYERS};
use std::sync::Arc;
use std::time::Duration;
use wbs_mxl::{engine, media_now, write_planar_at, MxlFlow};
use wbs_rackio::block_loop::BlockWorker;
use wbs_rackio::pace::MIXER_REST;
use wbs_recording_player::{AudioSide, Output, BUS_RATE};

/// The length of the ring of each flow, in seconds.
const RING_SECONDS: usize = 2;
/// The time between two passes while a player plays.
const PASS: Duration = Duration::from_millis(5);

struct Flows(Vec<Arc<MxlFlow>>);

impl Output for Flows {
    fn write(&mut self, place: usize, at: u64, channels: &[Vec<f64>]) {
        write_planar_at(&self.0[place], at, channels);
    }
}

/// The audio side of the players with its flows.
pub struct FlowWorker {
    audio: AudioSide,
    flows: Flows,
}

impl FlowWorker {
    pub(crate) fn new(audio: AudioSide) -> FlowWorker {
        let home = engine();
        let flow = |name: &str, label: &str| {
            let flow = Arc::new(MxlFlow::new(&home.shared_memory_base_folder(), &home.domain_id(), name, label, BUS_RATE, CHANNELS, BUS_RATE as usize * RING_SECONDS, 256, "generator"));
            wbs_mxl::register_flow(flow.clone());
            flow
        };
        let mut flows: Vec<_> = (1..=PLAYERS).map(|player| flow(&format!("{FLOW}{player}"), &format!("RECORDING {player}"))).collect();
        flows.push(flow(COMPARE_FLOW, "RECORDING COMPARE"));
        FlowWorker { audio, flows: Flows(flows) }
    }

    /// The flows of the players, and after them that of the comparison.
    pub fn flows(&self) -> &[Arc<MxlFlow>] {
        &self.flows.0
    }

    /// Writes what is due until sample `now` of the media clock.
    pub fn pass_at(&mut self, now: u64) -> usize {
        self.audio.pass(now, &mut self.flows)
    }
}

impl BlockWorker for FlowWorker {
    /// The flows are written only while the Tap is awake. The players then go on where they were.
    const SLEEPS_WITH_THE_TAP: bool = true;

    fn rewire(&mut self) {}

    fn mix_block(&mut self) -> Duration {
        self.pass_at(media_now(BUS_RATE));
        if self.audio.is_busy() { PASS } else { MIXER_REST }
    }
}
