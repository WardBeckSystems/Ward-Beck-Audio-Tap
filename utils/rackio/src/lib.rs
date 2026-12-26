// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The parts that every rack module shares (crate wbs-rackio): the MXL (Media eXchange Layer) reader of a module, the limits of a pass,
//! the held peaks of its meters, and a lock that does not fail on a poisoned mutex.
//!
//! Why: each rack module (apps/racks, apps/router, P160, COMS, Sprockets, NDI (Network Device Interface), CLD (Crazy Long Delay, the M423C rack), Faders, A566 and others) reads
//! MXL flows and shows peak meters. This crate gives them one reader and one meter, so that a module does not
//! depend on another module (DOCUMENTATION.md section 4).
//!
//! The reader reads one of the engine's own flows, or a flow that another writer owns.

/// The demand gate (#36). A module waits in it while nothing needs the Tap. Why: re-exported so that modules need only this crate.
pub use wbs_common::demand;
/// Real-time priority for a module's 1 millisecond thread (`rt::promote(rt::PRIO)` as its first line, Tap #34). Why: re-exported so that modules need only this crate.
pub use wbs_common::rt;
/// The dropout counts of the loops (late passes, live-edge jumps). Why: docs/ELASTIC-DSP.md (DSP (Digital Signal Processing)) step 1 (Tap #17).
/// The clock of a mixing module. Why: an input in a loop must not stop the mixer.
pub mod lead;
pub mod manifest;
pub mod dropouts;
/// The pace of a loop: short passes with sound, long ones at rest (Tap #31, #38).
pub mod pace;
use std::sync::{Arc, Mutex};
use wbs_mxl::{engine, MxlFlow};

/// The maximum number of channels that a module carries. Why: the modules size their buffers and checks to it.
pub const MAX_CHANNELS: usize = 64;
/// The ring length of a module's output flow, in seconds (the same as the engine's). Why: a reader that is late by less than this does not lose audio.
pub const RING_S: usize = 10;
/// The maximum number of frames that one pass processes. A reader that is further behind skips to the live edge.
/// Why: a late module catches up at once and does not process old audio.
pub const MAX_BLOCK: usize = 4800;

/// Locks `mutex`. When a thread panicked while it held the lock, it gives the guard all the same.
///
/// Why: one module panic must not stop all the other threads that use the same state.
pub fn lock<Guarded>(mutex: &Mutex<Guarded>) -> std::sync::MutexGuard<'_, Guarded> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The flow that a module reads: one of the engine's own flows, or a flow that another writer owns.
///
/// Why: a module input can be any flow in the MXL pool. The module reads both kinds with the same calls.
pub enum Reader {
    Own(Arc<MxlFlow>),
    Ext(wbs_mxl::ExtFlow),
}

// `len` is the length of the ring. The ring is never empty, so there is no `is_empty`.
#[allow(clippy::len_without_is_empty)]
impl Reader {
    /// Opens flow `id`: an engine flow first, else an external flow. Why: the module input names a flow by its id.
    pub fn open(id: &str) -> Option<Reader> {
        let mxl_engine = engine();
        mxl_engine.flow(id).map(Reader::Own).or_else(|| mxl_engine.external_flow(id).map(Reader::Ext))
    }
    /// Gives the flow's label. Why: the faces show it.
    pub fn label(&self) -> String {
        match self { Reader::Own(flow) => flow.label.clone(), Reader::Ext(flow) => flow.label.clone() }
    }
    /// Gives the flow's channel count. Why: the module sizes its buffers to it.
    pub fn channels(&self) -> usize {
        match self { Reader::Own(flow) => flow.channel_count, Reader::Ext(flow) => flow.channel_count }
    }
    /// Gives the flow's sample rate in hertz. Why: the module sets its own rate to it.
    pub fn rate(&self) -> u32 {
        match self { Reader::Own(flow) => flow.sample_rate, Reader::Ext(flow) => flow.sample_rate }
    }
    /// Gives the length of the flow's ring, in frames. Why: the module keeps its read position in the ring.
    pub fn len(&self) -> usize {
        match self { Reader::Own(flow) => flow.buffer_length, Reader::Ext(flow) => flow.buffer_length }
    }
    /// Gives the write head of the flow, or None when an external writer gives none. Why: the module reads up to it.
    pub fn head(&self) -> Option<usize> {
        match self { Reader::Own(flow) => Some(flow.write_head()), Reader::Ext(flow) => flow.write_head() }
    }
    /// Gives a watch of the flow's commits (wbs_mxl wake.rs), or None (an unborn flow, the CBC (Canadian Broadcasting Corporation) layout, not Linux).
    ///
    /// Why: a module waits for the writer's next commit instead of a sleep-poll of the head (Tap #30).
    pub fn watch(&self) -> Option<wbs_mxl::CommitWatch> {
        match self { Reader::Own(flow) => flow.watch(), Reader::Ext(flow) => flow.watch() }
    }
    /// Reads `count` frames from `start`, one vector for each channel. It waits first while nothing needs the Tap.
    ///
    /// Why: this is the one read call of every module, so the demand gate is in one place.
    pub fn read(&self, start: usize, count: usize) -> Vec<Vec<f32>> {
        // When the Tap sleeps (wbs_common::demand), the module waits here. It waits before it takes its own locks to write.
        wbs_common::demand::park();
        match self { Reader::Own(flow) => flow.read_planar(start, count), Reader::Ext(flow) => flow.read_planar(start, count) }
    }
    /// Reads like `read`, into `out` (one buffer for each channel, kept by the caller). An engine flow reads with no
    /// allocation once the buffers have the capacity; an external flow still reads through its own buffers.
    ///
    /// Why: the audio loops read every pass (docs/ELASTIC-DSP.md R4, Tap #17).
    pub fn read_into(&self, start: usize, count: usize, out: &mut Vec<Vec<f32>>) {
        wbs_common::demand::park();
        match self {
            Reader::Own(flow) => flow.read_planar_into(start, count, out),
            Reader::Ext(flow) => {
                let planar = flow.read_planar(start, count);
                out.resize_with(planar.len(), Vec::new);
                for (output_channel, channel) in out.iter_mut().zip(planar) {
                    output_channel.clear();
                    output_channel.extend_from_slice(&channel);
                }
            }
        }
    }
}

/// The idle wait of a module's reader: it sleeps until the source writes again (its next commit), 20 milliseconds at the most.
/// With no watch (a flow with no commit counter), it sleeps `poll` as the modules did before.
///
/// Why: one wake rule for every rack module (Tap #30): wakes follow the audio, and a missed wake costs one block.
/// Use: `let seen = idle_wait.seen();` before the module reads the head; `idle_wait.wait(seen)` when the head had nothing new.
pub struct IdleWait {
    watch: Option<wbs_mxl::CommitWatch>,
    poll: std::time::Duration,
    tried: Option<std::time::Instant>,
}

impl IdleWait {
    /// Makes the wait of a module that polled each `poll` before. Why: with no watch, the module keeps its old pace.
    pub fn new(poll: std::time::Duration) -> IdleWait {
        IdleWait { watch: None, poll, tried: None }
    }
    /// Takes the watch of `reader` (a new source). Why: each source has its own ring.header.
    pub fn follow(&mut self, reader: &Reader) {
        self.watch = reader.watch();
        self.tried = Some(std::time::Instant::now());
    }
    /// Drops the watch (no source). Why: a closed source must not hold its header map.
    pub fn clear(&mut self) {
        self.watch = None;
        self.tried = None;
    }
    /// Gives the commit counter, 0 with no watch. Read it before the head, so that no commit is lost.
    /// Why: `wait` ends at once when a commit came after this look.
    pub fn seen(&self) -> u32 {
        self.watch.as_ref().map_or(0, |watch| watch.seen())
    }
    /// Sleeps until the next commit after `seen` (20 milliseconds at the most), or `poll` with no watch. A reader with
    /// no watch tries again once a second to take the watch of `reader` (an engine flow that was unborn has its header now).
    /// Why: the idle path of every module loop.
    pub fn wait(&mut self, seen: u32, reader: &Reader) {
        if self.watch.is_none() && self.tried.is_none_or(|tried_at| tried_at.elapsed() >= std::time::Duration::from_secs(1)) {
            self.follow(reader);
            if self.watch.is_some() {
                return; // Look at the head again with the new watch's count.
            }
        }
        match &self.watch {
            Some(watch) => {
                watch.wait(seen, wbs_mxl::WAKE_TIMEOUT);
            }
            None => std::thread::sleep(self.poll),
        }
    }
}

/// The sample rate that `peaks` and `peaks_f64` count time at, in hertz. Why: the house rate; most modules take no other.
pub const HOUSE_RATE: u32 = 48_000;

/// Sets the held peak of each channel from a block at `HOUSE_RATE`: the new peak, or the old peak that falls for the
/// time of the block (`wbs_mxl::peak_fall`: 20 decibels in 1.7 seconds).
///
/// Why: each module meter shows a held peak that falls slowly, the same in all modules and at all block sizes.
pub fn peaks(channels: &[Vec<f32>], held: &mut Vec<f32>) {
    peaks_at_rate(channels, held, HOUSE_RATE);
}

/// Sets the held peaks like `peaks`, from a block at `sample_rate` hertz.
///
/// Why: a module that takes a source at any rate (a rack, the P160) must not fall faster or slower with it.
pub fn peaks_at_rate(channels: &[Vec<f32>], held: &mut Vec<f32>, sample_rate: u32) {
    held.resize(channels.len(), 0.0);
    for (held_peak, channel) in held.iter_mut().zip(channels) {
        let peak = channel.iter().fold(0.0f32, |largest, sample| largest.max(sample.abs()));
        *held_peak = peak.max(*held_peak * wbs_mxl::peak_fall(channel.len(), sample_rate) as f32);
    }
}

/// Sets the held peaks like `peaks`, from f64 blocks. Why: a loop that mixes in f64 need not copy its block to f32.
pub fn peaks_f64(channels: &[Vec<f64>], held: &mut Vec<f32>) {
    held.resize(channels.len(), 0.0);
    for (held_peak, channel) in held.iter_mut().zip(channels) {
        let peak = channel.iter().fold(0.0f64, |largest, sample| largest.max(sample.abs())) as f32;
        *held_peak = peak.max(*held_peak * wbs_mxl::peak_fall(channel.len(), HOUSE_RATE) as f32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaks_hold_and_fall() {
        let mut held = Vec::new();
        peaks(&[vec![0.5, -0.8], vec![0.1]], &mut held);
        assert_eq!(held, vec![0.8, 0.1]);
        peaks(&[vec![0.0; 256], vec![0.0; 256]], &mut held);
        assert!(held[0] < 0.8 && held[0] > 0.7);
    }

    /// Gives how far a full-scale held peak fell, in decibels, after `frame_total` silent frames in blocks of
    /// `block_size` frames.
    fn fallen_decibels(block_size: usize, frame_total: usize, sample_rate: u32) -> [f32; 2] {
        let (mut single, mut double) = (vec![1.0f32], vec![1.0f32]);
        for _block in 0..frame_total / block_size {
            peaks_at_rate(&[vec![0.0; block_size]], &mut single, sample_rate);
            peaks_f64(&[vec![0.0; block_size]], &mut double);
        }
        [-20.0 * single[0].log10(), -20.0 * double[0].log10()]
    }

    #[test]
    fn the_fall_does_not_depend_on_the_block_size() {
        // 3072 frames is a whole number of blocks of each size; 27 of them are 1.728 seconds at 48 kHz.
        let frame_total = 3072 * 27;
        let expected = 20.0 * (frame_total as f32 / 48_000.0) / 1.7;
        for block_size in [48, 256, 1024] {
            let [single, double] = fallen_decibels(block_size, frame_total, HOUSE_RATE);
            assert!((single - expected).abs() < 0.5, "f32, blocks of {block_size}: {single} decibels, not {expected}");
            assert!((double - expected).abs() < 0.5, "f64, blocks of {block_size}: {double} decibels, not {expected}");
            // The same time at twice the rate is twice the frames, and the same fall.
            let [fast, _] = fallen_decibels(block_size, frame_total * 2, 96_000);
            assert!((fast - expected).abs() < 0.5, "96 kHz, blocks of {block_size}: {fast} decibels, not {expected}");
        }
    }
}
