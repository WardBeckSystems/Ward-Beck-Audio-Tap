// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What every rack module shares (apps/racks, P160.WBSps.ca/rust, COMS.WBSps.ca/rust, Sprockets.WBSps.ca/rust): the MXL reader a module
//! receives through (one of the engine's own flows, or a flow another writer owns), the limits of a pass, the held
//! peaks of its meters, and the poison-proof lock.

/// Demand (#36): a module waits here while nothing wants the Tap.
pub use wbs_common::demand;
use std::sync::{Arc, Mutex};
use wbs_mxl::{engine, MxlFlow};

/// Most channels a module carries.
pub const MAX_CHANNELS: usize = 64;
/// Ring of a module's output flow, seconds (like the engine's).
pub const RING_S: usize = 10;
/// Most frames one pass processes; a reader further behind skips to the live edge.
pub const MAX_BLOCK: usize = 4800;

pub fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where a module reads: one of the engine's own flows, or a flow another writer owns.
pub enum Reader {
    Own(Arc<MxlFlow>),
    Ext(wbs_mxl::ExtFlow),
}

// len is the ring's length, never empty
#[allow(clippy::len_without_is_empty)]
impl Reader {
    pub fn open(id: &str) -> Option<Reader> {
        let e = engine();
        e.flow(id).map(Reader::Own).or_else(|| e.external_flow(id).map(Reader::Ext))
    }
    pub fn label(&self) -> String {
        match self { Reader::Own(f) => f.label.clone(), Reader::Ext(f) => f.label.clone() }
    }
    pub fn channels(&self) -> usize {
        match self { Reader::Own(f) => f.channel_count, Reader::Ext(f) => f.channel_count }
    }
    pub fn rate(&self) -> u32 {
        match self { Reader::Own(f) => f.sample_rate, Reader::Ext(f) => f.sample_rate }
    }
    pub fn len(&self) -> usize {
        match self { Reader::Own(f) => f.buffer_length, Reader::Ext(f) => f.buffer_length }
    }
    pub fn head(&self) -> Option<usize> {
        match self { Reader::Own(f) => Some(f.write_head()), Reader::Ext(f) => f.write_head() }
    }
    pub fn read(&self, start: usize, count: usize) -> Vec<Vec<f32>> {
        // asleep (wbs_common::demand) a module parks here, before it takes its own locks to write
        wbs_common::demand::park();
        match self { Reader::Own(f) => f.read_planar(start, count), Reader::Ext(f) => f.read_planar(start, count) }
    }
}

/// Per-channel peak, held and falling (about 20 dB a second at the pass rate).
pub fn peaks(chans: &[Vec<f32>], held: &mut Vec<f32>) {
    held.resize(chans.len(), 0.0);
    for (h, c) in held.iter_mut().zip(chans) {
        let p = c.iter().fold(0.0f32, |a, v| a.max(v.abs()));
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
