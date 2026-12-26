// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL (Media eXchange Layer) ring library (crate wbs-mxl, a shell library in utils/mxl): the EBU (European Broadcasting Union) DMF (Dynamic Media Facility (EBU)) / MXL shared-memory ring format
//! and its writer.
//!
//! The format:
//! - Domains and flows are folders under utility::shm_base(): `<domain>/<flow>/`.
//! - Each flow has a 64-byte "MXL1" header (ring.header) and planar Float32 channels (ring.data).
//! - The write head is indexed to TAI (International Atomic Time).
//!
//! Why: every application and module that writes or reads a flow uses this crate. None of them uses the MXL
//! application (apps/mxl: the engine and its /api/mxl routes). The rule is "plugins depend only on the shell and the
//! shell libraries".
//!
//! This file holds the constants of the format. Other files:
//! - flow.rs: `MxlFlow`, one flow that this Tap writes: what it is made of and how it describes itself.
//! - birth.rs: creation; rings on want: a flow gets its files at its first want (`birth`), not when it is made.
//! - files.rs: the three files of a flow and their memory maps.
//! - write.rs: the writers of samples.
//! - read.rs: the readers of samples and of the header.
//! - clock.rs: the lock of the write head to TAI and the dropout counters.
//! - view.rs: what the API (Application Programming Interface) shows of a flow: the waveform bins, the meters, the ring snapshot, the sample slices.
//! - clocked.rs: `ClockedWriter`, a running cursor on the TAI media clock for the receivers (AES67, NDI (Network Device Interface)), with slips.
//! - external_flow.rs: `ExtFlow`, a flow that another writer owns.
//! - ringmap.rs: `RingMap`, a reader's own map of a ring of another process, read at the live edge (Tap #82).
//! - home.rs: the home domain (`engine()`), the flow finder (`Locate`) and the registered flows.
//! - header.rs: the 64-byte ring header and the 2064-byte MXL data header.
//! - ids.rs: the Ward-Beck Test Signal UUIDs.
//! - helpers.rs: the helpers that copy the Python engine's numbers and files.
//! - liveness.rs: when a flow last advanced, the test of a live writer that readers share (Ward-Beck-Audio-Tap#135).
//! - sweep.rs: the sweep of idle flows: a flow no writer touched for a day and no process holds goes (Tap #79).
//! - wake.rs: the commit wake: the writer wakes the readers that wait for its next commit (Tap #30).
#![allow(clippy::too_many_arguments)]

mod birth;
mod claim;
mod clock;
mod clocked;
mod external_flow;
mod files;
mod flow;
mod held;
mod header;
mod helpers;
mod home;
mod ids;
mod liveness;
mod read;
mod ringmap;
mod sweep;
mod view;
#[cfg(test)]
mod dropout_tests;
mod wake;
mod write;
pub use birth::*;
pub use clock::{clock_position, CLOCK_SLIP_MAXIMUM_SECONDS, DROPOUT_MAXIMUM_SECONDS};
pub use clocked::*;
pub use external_flow::*;
pub use files::{MapHold, Maps};
pub use flow::*;
pub use held::HeldRing;
pub use header::*;
pub use helpers::*;
pub use home::*;
pub use ids::*;
pub use liveness::{write_marker, HeadWatch, WriteWatch};
pub use ringmap::RingMap;
pub use view::{peak_fall, METER_STALL, SNAPSHOT_WINDOW};
pub use sweep::{sweep_every_from_environment, sweep_idle_flows, sweep_idle_from_environment, sweep_line, Swept, SWEEP_EVERY, SWEEP_IDLE};
pub use wake::*;
pub use write::{write_planar, write_planar_at};

use memmap2::{Mmap, MmapMut};
use serde_json::{json, Value};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
#[cfg(target_os = "linux")]
use std::os::unix::io::AsRawFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use wbs_common::{self as util};

use clock::FlowClock;
use files::FlowFiles;
use view::FlowViews;

/// ASCII (American Standard Code for Information Interchange) 'MXL1'. Why: the first 4 bytes of each ring.header; a reader checks them.
pub const HEADER_MAGIC: u32 = 0x4D58_4C31;
/// The size of the ring header: exactly 64 bytes, aligned (struct `<IIIIQQIIIIII8s`). Why: the readers map this size.
pub const HEADER_SIZE: usize = 64;
pub use wbs_common::{current_tai_ns, TAI_OFFSET_SEC};
/// The number of waveform bins of the 10-second polar visualizer (72 bins/s). Why: the eye draws one segment for each bin.
pub const BIN_COUNT: usize = 720;
/// The folder of the Ward-Beck Test Signals domain. Why: the generators write their flows into it.
pub const WBS_TEST_SIGNALS_DOMAIN_FOLDER: &str = "domain-wbs-test-signals";
/// The first digits of each Ward-Beck Test Signal UUID (Universally Unique Identifier). Why: `wbs_uuid` starts each UUID with it.
pub const WBS_UUID_PREFIX: &str = "25030";
/// The label of the Ward-Beck Test Signals domain. Why: the pages show it.
pub const WBS_TEST_SIGNALS_DOMAIN_LABEL: &str = "Ward-Beck Test Signals";
/// The number of frames in each synthesized Test Signals grain. Why: the generators write grains of this size.
pub const TEST_SIGNAL_FRAMES: usize = 19456;
/// The id of the engine's own domain. Why: the home domain is this domain when the MXL application is not loaded.
pub const ENGINE_DOMAIN_ID: &str = "domain-wbs-dmf-01";
/// The default audio source of the engine (a monitor source). Why: the engine captures it when no source is set.
pub const DEFAULT_SOURCE: &str = "wbs_meter_tap.monitor";
