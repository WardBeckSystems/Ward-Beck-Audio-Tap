// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The parts that every rack module shares (crate wbs-rackio): the MXL reader of a module, the limits of a pass,
//! the held peaks of its meters, and a lock that does not fail on a poisoned mutex.
//!
//! Why: each rack module (apps/racks, apps/router, P160, COMS, Sprockets, NDI, CLD, Faders, A566 and others) reads
//! MXL flows and shows peak meters. This crate gives them one reader and one meter, so that a module does not
//! depend on another module (DOCUMENTATION.md section 4).
//!
//! The reader reads one of the engine's own flows, or a flow that another writer owns.

/// The demand gate (#36). A module waits in it while nothing needs the Tap. Why: re-exported so that modules need only this crate.
pub use wbs_common::demand;
/// Real-time priority for a module's 1 ms thread (`rt::promote(rt::PRIO)` as its first line, Tap #34). Why: re-exported so that modules need only this crate.
pub use wbs_common::rt;
/// The dropout counts of the loops (late passes, live-edge jumps). Why: docs/ELASTIC-DSP.md step 1 (Tap #17).
/// The clock of a mixing module. Why: an input in a loop must not stop the mixer.
pub mod lead;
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

/// Locks `m`. When a thread panicked while it held the lock, it gives the guard all the same.
///
/// Why: one module panic must not stop all the other threads that use the same state.
pub fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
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
        let e = engine();
        e.flow(id).map(Reader::Own).or_else(|| e.external_flow(id).map(Reader::Ext))
    }
    /// Gives the flow's label. Why: the faces show it.
    pub fn label(&self) -> String {
        match self { Reader::Own(f) => f.label.clone(), Reader::Ext(f) => f.label.clone() }
    }
    /// Gives the flow's channel count. Why: the module sizes its buffers to it.
    pub fn channels(&self) -> usize {
        match self { Reader::Own(f) => f.channel_count, Reader::Ext(f) => f.channel_count }
    }
    /// Gives the flow's sample rate in Hz. Why: the module sets its own rate to it.
    pub fn rate(&self) -> u32 {
        match self { Reader::Own(f) => f.sample_rate, Reader::Ext(f) => f.sample_rate }
    }
    /// Gives the length of the flow's ring, in frames. Why: the module keeps its read position in the ring.
    pub fn len(&self) -> usize {
        match self { Reader::Own(f) => f.buffer_length, Reader::Ext(f) => f.buffer_length }
    }
    /// Gives the write head of the flow, or None when an external writer gives none. Why: the module reads up to it.
    pub fn head(&self) -> Option<usize> {
        match self { Reader::Own(f) => Some(f.write_head()), Reader::Ext(f) => f.write_head() }
    }
    /// Gives a watch of the flow's commits (wbs_mxl wake.rs), or None (an unborn flow, the CBC layout, not Linux).
    ///
    /// Why: a module waits for the writer's next commit instead of a sleep-poll of the head (Tap #30).
    pub fn watch(&self) -> Option<wbs_mxl::CommitWatch> {
        match self { Reader::Own(f) => f.watch(), Reader::Ext(f) => f.watch() }
    }
    /// Reads `count` frames from `start`, one Vec for each channel. It waits first while nothing needs the Tap.
    ///
    /// Why: this is the one read call of every module, so the demand gate is in one place.
    pub fn read(&self, start: usize, count: usize) -> Vec<Vec<f32>> {
        // When the Tap sleeps (wbs_common::demand), the module waits here. It waits before it takes its own locks to write.
        wbs_common::demand::park();
        match self { Reader::Own(f) => f.read_planar(start, count), Reader::Ext(f) => f.read_planar(start, count) }
    }
    /// Reads like `read`, into `out` (one buffer for each channel, kept by the caller). An engine flow reads with no
    /// allocation once the buffers have the capacity; an external flow still reads through its own buffers.
    ///
    /// Why: the audio loops read every pass (docs/ELASTIC-DSP.md R4, Tap #17).
    pub fn read_into(&self, start: usize, count: usize, out: &mut Vec<Vec<f32>>) {
        wbs_common::demand::park();
        match self {
            Reader::Own(f) => f.read_planar_into(start, count, out),
            Reader::Ext(f) => {
                let v = f.read_planar(start, count);
                out.resize_with(v.len(), Vec::new);
                for (o, c) in out.iter_mut().zip(v) {
                    o.clear();
                    o.extend_from_slice(&c);
                }
            }
        }
    }
}

/// The idle wait of a module's reader: it sleeps until the source writes again (its next commit), 20 ms at the most.
/// With no watch (a flow with no commit counter), it sleeps `poll` as the modules did before.
///
/// Why: one wake rule for every rack module (Tap #30): wakes follow the audio, and a missed wake costs one block.
/// Use: `let seen = w.seen();` before the module reads the head; `w.wait(seen)` when the head had nothing new.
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
    /// Takes the watch of `r` (a new source). Why: each source has its own ring.header.
    pub fn follow(&mut self, r: &Reader) {
        self.watch = r.watch();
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
        self.watch.as_ref().map_or(0, |w| w.seen())
    }
    /// Sleeps until the next commit after `seen` (20 ms at the most), or `poll` with no watch. A reader with no watch
    /// tries again once a second to take the watch of `r` (an engine flow that was unborn has its header now).
    /// Why: the idle path of every module loop.
    pub fn wait(&mut self, seen: u32, r: &Reader) {
        if self.watch.is_none() && self.tried.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1)) {
            self.follow(r);
            if self.watch.is_some() {
                return; // Look at the head again with the new watch's count.
            }
        }
        match &self.watch {
            Some(w) => {
                w.wait(seen, wbs_mxl::WAKE_TIMEOUT);
            }
            None => std::thread::sleep(self.poll),
        }
    }
}

/// Sets the held peak of each channel: the new peak, or the old peak that falls (approx. 20 dB/s at the pass rate).
///
/// Why: each module meter shows a held peak that falls slowly, the same in all modules.
pub fn peaks(chans: &[Vec<f32>], held: &mut Vec<f32>) {
    held.resize(chans.len(), 0.0);
    for (h, c) in held.iter_mut().zip(chans) {
        let p = c.iter().fold(0.0f32, |a, v| a.max(v.abs()));
        *h = p.max(*h * 0.97);
    }
}

/// Sets the held peaks like `peaks`, from f64 blocks. Why: a loop that mixes in f64 need not copy its block to f32.
pub fn peaks_f64(chans: &[Vec<f64>], held: &mut Vec<f32>) {
    held.resize(chans.len(), 0.0);
    for (h, c) in held.iter_mut().zip(chans) {
        let p = c.iter().fold(0.0f64, |a, v| a.max(v.abs())) as f32;
        *h = p.max(*h * 0.97);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaks_hold_and_fall() {
        let mut h = Vec::new();
        peaks(&[vec![0.5, -0.8], vec![0.1]], &mut h);
        assert_eq!(h, vec![0.8, 0.1]);
        peaks(&[vec![0.0], vec![0.0]], &mut h);
        assert!(h[0] < 0.8 && h[0] > 0.7);
    }
}
