// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! `MxlFlow`: one flow that this Tap writes. This file holds what the flow is made of and how it describes itself
//! (flow_def.json, the ring header).
//!
//! Why a separate file: each job of the flow has its own file and, where it has state of its own, its own part:
//! - birth.rs: creation: a new flow, its birth at the first want, the life of its files.
//! - files.rs: `FlowFiles` and `Maps`: the paths, the three files and their memory maps.
//! - write.rs: the writers of samples.
//! - read.rs: the readers of samples and of the header.
//! - clock.rs: `FlowClock`: the lock of the write head to TAI (International Atomic Time) and the dropout counters.
//! - view.rs: `FlowViews`: what the API (Application Programming Interface) shows of the flow.
//!
//! lib.rs re-exports all items. Users: apps/mxl (the engine), the generators, the receivers, the racks and every
//! other plugin that writes a flow.

use super::*;

/// One flow that this engine writes (the program bus or a declared generator).
///
/// Why: each writer in the Tap writes its audio into the MXL (Media eXchange Layer) pool through this type, so that the router, the meters
/// and other processes can read it.
pub struct MxlFlow {
    pub flow_id: String,
    pub label: String,
    pub kind: String,
    pub domain_id: String,
    pub sample_rate: u32,
    pub channel_count: usize,
    pub buffer_length: usize,
    pub quantum: usize,
    /// The paths of the flow's files and the state of those files (files.rs).
    pub(crate) files: FlowFiles,
    /// The maps of the ring. Private memory while the flow is unborn.
    pub maps: RwLock<Maps>,
    pub write_head: AtomicUsize,
    pub(crate) write_sequence: AtomicU64,
    pub(crate) write_lock: Mutex<()>,
    /// The clock lock of the write head and the dropout counters (clock.rs).
    pub(crate) clock: FlowClock,
    /// The waveform bins and the meters of the ring (view.rs).
    pub(crate) views: FlowViews,
}

impl MxlFlow {

    /// Gives the folder of this flow (Python: flow.flow_dir). Why: the scans and the API show it.
    pub fn flow_dir(&self) -> &str {
        &self.files.flow_directory
    }

    /// Gives the flow's flow_def.json object.
    ///
    /// Why: `FlowFiles::create` writes it, and the engine lists an unborn flow (no file yet) with the same fields.
    pub fn flow_def(&self) -> Value {
        json!({
            "domain_id": self.domain_id,
            "flow_id": self.flow_id,
            "label": self.label,
            "media_type": "audio/float32",
            "sample_rate": self.sample_rate,
            "channel_count": self.channel_count,
            "buffer_length": self.buffer_length,
            "quantum": self.quantum,
            "grain_duration_ns": ((self.quantum as f64 / self.sample_rate as f64) * 1_000_000_000.0) as u64,
            "time_epoch": "SMPTE-2059-1-TAI",
            "shm_path": self.files.flow_directory,
            "created_at_tai_ns": current_tai_ns(),
        })
    }

    /// Gives the 64-byte ring header of the flow's present state.
    ///
    /// Why: `FlowFiles::create` writes it into ring.header, and `new` into the private header of an unborn flow.
    #[doc(hidden)]
    pub fn header_bytes(&self) -> [u8; HEADER_SIZE] {
        pack_header(
            self.write_head.load(Ordering::Acquire) as u32,
            self.write_sequence.load(Ordering::Acquire),
            current_tai_ns(),
            self.clock.overruns(),
            self.clock.underruns(),
            self.quantum as u32,
            self.sample_rate,
            self.channel_count as u32,
            self.buffer_length as u32,
        )
    }

    /// Gives the write head (ring position). Why: readers read up to it.
    pub fn write_head(&self) -> usize {
        self.write_head.load(Ordering::Acquire)
    }

    /// Gives the write sequence number (one more for each write). Why: readers see from it that new audio came.
    pub fn write_seq(&self) -> u64 {
        self.write_sequence.load(Ordering::Acquire)
    }
}
