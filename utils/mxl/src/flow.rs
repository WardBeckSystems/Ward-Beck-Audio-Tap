// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! `MxlFlow`: one flow that this Tap writes. It holds the flow's files, its memory maps, its writers and its readers.
//!
//! Why a separate file: the flow is the core job of the crate. What the API (Application Programming Interface)
//! shows of a flow is in view.rs, and the writer for channels 3 and up is in multichannel.rs. lib.rs re-exports all
//! items. Users: apps/mxl (the engine), the generators, the receivers, the racks and every other plugin that writes a
//! flow.

use super::*;

/// The memory maps of a flow: the writer maps (read and write) and the reader maps (read only).
///
/// Why: the writer writes through `*_writer`. The readers read through the read-only `*_reader` maps, as other
/// processes do.
#[doc(hidden)]
pub struct Maps {
    pub header_writer: *mut u8,
    pub data_writer: *mut u8,
    pub header_reader: *const u8,
    pub data_reader: *const u8,
    pub _hold: Vec<MapHold>,
}

/// Holds one memory map alive. Why: the raw pointers in `Maps` stay valid while the map is held.
#[allow(dead_code)]
#[doc(hidden)]
pub enum MapHold {
    Writable(MmapMut),
    ReadOnly(Mmap),
    /// The shared lock on ring.header while the maps live. Why: the sweep never removes a held flow (sweep.rs).
    Lock(File),
}

// The maps are shared memory. The code uses them through raw pointers. Access from many threads follows the
// lock-free ring contract (one writer, many readers), exactly as in Python.
unsafe impl Send for Maps {}
unsafe impl Sync for Maps {}

impl Maps {
    /// Makes private anonymous maps of `data_size` bytes. Why: a flow uses them when shared memory is not available.
    #[doc(hidden)]
    pub fn anonymous(data_size: usize) -> Maps {
        let mut header_map = MmapMut::map_anon(HEADER_SIZE).expect("anonymous header map");
        let mut data_map = MmapMut::map_anon(data_size.max(1)).expect("anonymous data map");
        let (header_pointer, data_pointer) = (header_map.as_mut_ptr(), data_map.as_mut_ptr());
        Maps {
            header_writer: header_pointer,
            data_writer: data_pointer,
            header_reader: header_pointer,
            data_reader: data_pointer,
            _hold: vec![MapHold::Writable(header_map), MapHold::Writable(data_map)],
        }
    }
}

/// The 720 minimum and maximum waveform bins of channels 1 and 2. Why: the eye (the polar visualizer) draws them.
#[doc(hidden)]
pub struct Bins {
    pub first_channel_minimum: Vec<f64>,
    pub first_channel_maximum: Vec<f64>,
    pub second_channel_minimum: Vec<f64>,
    pub second_channel_maximum: Vec<f64>,
    pub last_bin: i64,
}

/// The meter state of a flow: its read position, and the peak and RMS (Root Mean Square) of each channel (linear).
///
/// Why: the API sends the meters of each flow without a new read of the whole ring.
#[doc(hidden)]
pub struct Meter {
    pub head: usize,
    pub peak: Vec<f64>,
    pub rms: Vec<f64>,
    /// The phase correlation of a stereo flow, −1 … +1 (the green needle of the meters), about 300 milliseconds ballistics.
    pub phase: f64,
}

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
    pub flow_dir: String,
    pub definition_path: String,
    pub header_path: String,
    pub data_path: String,
    pub data_size: usize,
    pub write_head: AtomicUsize,
    pub write_sequence: AtomicU64,
    pub overrun_count: AtomicU32,
    pub underrun_count: AtomicU32,
    pub maps: RwLock<Maps>,
    pub closed: AtomicBool,
    /// The flow has its files and shared-memory maps (birth.rs). An unborn flow drops the audio that it is given.
    pub born: AtomicBool,
    pub bins: Mutex<Bins>,
    pub meter: Mutex<Meter>,
    pub write_lock: Mutex<()>,
    /// The write head is phase-locked to TAI (International Atomic Time), see `clock_position`. It is off in unit tests, which count frames
    /// from 0.
    pub clock_locked: AtomicBool,
    /// Another live Tap writes this flow: the TAI time (nanoseconds) of the next question (claim.rs). 0 = not refused.
    pub refused_until: AtomicU64,
}

/// The maximum slip of a writer from the clock, in seconds. A writer that slips further is set back to the clock.
///
/// Why: small slips stay, so that the audio has no gaps; large slips go, so that the ring stays on TAI.
#[doc(hidden)]
pub const CLOCK_SLIP_MAXIMUM_SECONDS: f64 = 0.050;

/// The longest slip that counts as a dropout, in seconds. A longer one is a writer that stopped and started again.
///
/// Why: a Tap that wakes (wbs_common::demand) or a generator turned on must not count as a dropout (Tap #17).
#[doc(hidden)]
pub const DROPOUT_MAXIMUM_SECONDS: f64 = 1.0;

/// Gives the ring position of the sample at TAI time `tai_nanoseconds`: the MXL media time, (TAI × rate) modulo
/// length.
///
/// Why: with a 10 second ring, the head crosses position 0 at each TAI second that ends in 0. Thus the spokes 0 … 9 of
/// the eye are on the downbeat of each second.
pub fn clock_position(tai_nanoseconds: u64, sample_rate: u32, buffer_length: usize) -> usize {
    let index = (tai_nanoseconds as u128 * sample_rate as u128) / 1_000_000_000u128;
    (index % buffer_length as u128) as usize
}

impl MxlFlow {
    /// Makes the flow, unborn: it has no files yet, only a private 64-byte header. Its first want makes the folder
    /// `<shared_memory_base>/<domain_id>/<flow_id>` with flow_def.json, ring.header and ring.data (`birth`, birth.rs). The house
    /// timecode, and every flow with `WBS_RINGS_EAGER=1`, is born at once. The files that an earlier run left for an
    /// unborn flow are deleted.
    ///
    /// Why: every writer of the Tap makes its flow with this call. A Tap with no page open must not map rings that
    /// nothing reads (1.6 gigabytes of /dev/shm, XTM.WBSps.ca#62).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        shared_memory_base: &str,
        domain_id: &str,
        flow_id: &str,
        label: &str,
        sample_rate: u32,
        channel_count: usize,
        buffer_length: usize,
        quantum: usize,
        kind: &str,
    ) -> MxlFlow {
        let flow =
            MxlFlow::make(shared_memory_base, domain_id, flow_id, label, sample_rate, channel_count, buffer_length, quantum, kind);
        if flow.born_at_start() {
            flow.birth();
        } else {
            flow.start_unborn();
        }
        flow
    }

    /// Makes the flow like `new`, but always unborn, also where `new` gives every flow its ring at once
    /// (`rings_eager`). For unit tests of a plugin that acts on the birth of a flow.
    ///
    /// Why: the feature `unlocked-clock` of one crate's tests reaches every crate of a `cargo test` of the workspace
    /// (Cargo joins the features), and there `new` gives a born flow: the test of wbs-venues passed alone and failed
    /// in the release build (Ward-Beck-Audio-Tap#44).
    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub fn new_unborn(
        shared_memory_base: &str,
        domain_id: &str,
        flow_id: &str,
        label: &str,
        sample_rate: u32,
        channel_count: usize,
        buffer_length: usize,
        quantum: usize,
        kind: &str,
    ) -> MxlFlow {
        let flow =
            MxlFlow::make(shared_memory_base, domain_id, flow_id, label, sample_rate, channel_count, buffer_length, quantum, kind);
        flow.start_unborn();
        flow
    }

    /// Clears the files of an earlier run and writes the listing of the unborn flow. It leaves the files of another live
    /// Tap (claim.rs). Why: `new` and `new_unborn`.
    fn start_unborn(&self) {
        if !self.may_have_files() {
            return;
        }
        self.remove_stale_files();
        self.write_listing();
    }

    /// Makes the flow's state in memory, with no file. Why: `new` and `new_unborn` make the same flow.
    #[allow(clippy::too_many_arguments)]
    fn make(
        shared_memory_base: &str,
        domain_id: &str,
        flow_id: &str,
        label: &str,
        sample_rate: u32,
        channel_count: usize,
        buffer_length: usize,
        quantum: usize,
        kind: &str,
    ) -> MxlFlow {
        let flow_directory = join(&join(shared_memory_base, domain_id), flow_id);
        let data_size = channel_count * buffer_length * 4;
        let flow = MxlFlow {
            flow_id: flow_id.to_string(),
            label: label.to_string(),
            kind: kind.to_string(),
            domain_id: domain_id.to_string(),
            sample_rate,
            channel_count,
            buffer_length,
            quantum,
            definition_path: join(&flow_directory, "flow_def.json"),
            header_path: join(&flow_directory, "ring.header"),
            data_path: join(&flow_directory, "ring.data"),
            flow_dir: flow_directory,
            data_size,
            write_head: AtomicUsize::new(0),
            clock_locked: AtomicBool::new(CLOCK_LOCK.load(Ordering::Relaxed)),
            write_sequence: AtomicU64::new(0),
            overrun_count: AtomicU32::new(0),
            underrun_count: AtomicU32::new(0),
            maps: RwLock::new(Maps::anonymous(HEADER_SIZE)),
            closed: AtomicBool::new(false),
            born: AtomicBool::new(false),
            bins: Mutex::new(Bins {
                first_channel_minimum: vec![0.0; BIN_COUNT],
                first_channel_maximum: vec![0.0; BIN_COUNT],
                second_channel_minimum: vec![0.0; BIN_COUNT],
                second_channel_maximum: vec![0.0; BIN_COUNT],
                last_bin: -1,
            }),
            meter: Mutex::new(Meter { head: 0, peak: vec![0.0; channel_count], rms: vec![0.0; channel_count], phase: 0.0 }),
            write_lock: Mutex::new(()),
            refused_until: AtomicU64::new(0),
        };
        // The unborn header shows the flow's format, so that a reader of the header sees a real ring.
        {
            let maps = flow.maps.read().unwrap();
            let header = flow.header_bytes();
            unsafe { std::ptr::copy_nonoverlapping(header.as_ptr(), maps.header_writer, HEADER_SIZE) };
        }
        flow
    }

    /// Gives the folder of this flow (Python: flow.flow_dir). Why: the scans and the API show it.
    pub fn flow_dir(&self) -> &str {
        &self.flow_dir
    }

    /// Gives the flow's flow_def.json object.
    ///
    /// Why: `initialise_files` writes it, and the engine lists an unborn flow (no file yet) with the same fields.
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
            "shm_path": self.flow_dir,
            "created_at_tai_ns": current_tai_ns(),
        })
    }

    /// Gives the 64-byte ring header of the flow's present state.
    ///
    /// Why: `initialise_files` writes it into ring.header, and `new` into the private header of an unborn flow.
    #[doc(hidden)]
    pub fn header_bytes(&self) -> [u8; HEADER_SIZE] {
        pack_header(
            self.write_head.load(Ordering::Acquire) as u32,
            self.write_sequence.load(Ordering::Acquire),
            current_tai_ns(),
            self.overrun_count.load(Ordering::Relaxed),
            self.underrun_count.load(Ordering::Relaxed),
            self.quantum as u32,
            self.sample_rate,
            self.channel_count as u32,
            self.buffer_length as u32,
        )
    }

    /// Writes the three files of the flow and gives their maps.
    ///
    /// Why: `birth` and `ensure_open` make the files. The files are written so that a live map never gets SIGBUS (the bus error
    /// signal).
    #[doc(hidden)]
    pub fn initialise_files(&self) -> std::io::Result<Maps> {
        // Step 0: hold ring.header (made when new) for as long as the maps live. Why: the sweep of idle flows
        // (sweep.rs) never removes a flow that a writer or a reader holds.
        let lock = sweep::hold_new(Path::new(&self.header_path));
        fs::create_dir_all(&self.flow_dir)?;
        // Step 1: flow_def.json.
        let mut definition = self.flow_def();
        claim::claim(&mut definition);
        write_json_file(Path::new(&self.definition_path), &definition)?;

        // Step 2: ring.header (64 bytes).
        let header = self.header_bytes();
        // Write the header in place. Do not truncate it. A map of this header that is still alive (the flow made
        // again, a reader) gets SIGBUS when the file becomes shorter, even for an instant.
        {
            use std::io::Seek;
            let mut header_file =
                OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&self.header_path)?;
            header_file.seek(std::io::SeekFrom::Start(0))?;
            header_file.write_all(&header)?;
        }

        // Step 3: ring.data (channel_count * buffer_length * 4 bytes), not sparse. The file of the right size that is
        // in place now, else a new one; the maps below are of this open file, never of the path again.
        // Why: two writers of one flow at once (two tests of one process, two Taps on one shared memory base) each put their
        // own file in place. A writer that opened the path again after its rename could map the other writer's file
        // of another size, and its first write past that file's end faulted: SIGBUS (Ward-Beck-Audio-Tap#66).
        let in_place = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.data_path)
            .ok()
            .filter(|file| file.metadata().is_ok_and(|metadata| metadata.len() == self.data_size as u64));
        let data_file = match in_place {
            Some(file) => file,
            None => {
                // Make a new file of the new size and rename it over the old file. The maps of the old file keep their
                // own (unlinked) file. A shorter file in place would give them SIGBUS.
                // The new file's name is this writer's own (process and count). Why: with one `ring.data.new`, a
                // second writer's open truncated the first one's new file after its set_len, and the first mapped it.
                static NEW_FILE_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                let temporary_path = format!(
                    "{}.new.{}-{}",
                    self.data_path,
                    std::process::id(),
                    NEW_FILE_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                );
                let made = (|| -> std::io::Result<File> {
                    let mut new_file = OpenOptions::new().read(true).write(true).create_new(true).open(&temporary_path)?;
                    new_file.set_len(self.data_size as u64)?;
                    // Linux reserves the blocks at the start. On other systems, a write of the last byte sets the size.
                    #[cfg(target_os = "linux")]
                    let reserve_result =
                        unsafe { libc::posix_fallocate(new_file.as_raw_fd(), 0, self.data_size as libc::off_t) };
                    #[cfg(not(target_os = "linux"))]
                    let reserve_result = 1;
                    if reserve_result != 0 && self.data_size > 0 {
                        use std::io::Seek;
                        new_file.seek(std::io::SeekFrom::Start(self.data_size as u64 - 1))?;
                        new_file.write_all(&[0u8])?;
                    }
                    fs::rename(&temporary_path, &self.data_path)?;
                    Ok(new_file)
                })();
                if made.is_err() {
                    let _ = fs::remove_file(&temporary_path);
                }
                made?
            }
        };

        // The writer maps. ring.header is written in place and never made shorter, so its path is the same file.
        let header_file = OpenOptions::new().read(true).write(true).open(&self.header_path)?;
        let mut header_writer_map = unsafe { memmap2::MmapOptions::new().len(HEADER_SIZE).map_mut(&header_file)? };
        let mut data_writer_map = unsafe { memmap2::MmapOptions::new().len(self.data_size).map_mut(&data_file)? };
        // The reader maps (PROT_READ, the read-only page protection, so that a reader cannot write), of the same open
        // files.
        let header_reader_map = unsafe { memmap2::MmapOptions::new().len(HEADER_SIZE).map(&header_file)? };
        let data_reader_map = unsafe { memmap2::MmapOptions::new().len(self.data_size).map(&data_file)? };
        let (header_writer, data_writer, header_reader, data_reader) = (
            header_writer_map.as_mut_ptr(),
            data_writer_map.as_mut_ptr(),
            header_reader_map.as_ptr(),
            data_reader_map.as_ptr(),
        );
        let mut hold = vec![
            MapHold::Writable(header_writer_map),
            MapHold::Writable(data_writer_map),
            MapHold::ReadOnly(header_reader_map),
            MapHold::ReadOnly(data_reader_map),
        ];
        hold.extend(lock.map(MapHold::Lock));
        Ok(Maps { header_writer, data_writer, header_reader, data_reader, _hold: hold })
    }

    /// Gives the ring's pages back to the system's shared memory while the Tap sleeps (wbs_common::demand).
    /// The pages stay in /dev/shm, out of this process's resident set. The next access maps them again, with the
    /// same contents. It has an effect only on shared file maps, and only on Linux.
    ///
    /// Why: a sleeping Tap must use as little memory as possible.
    pub fn release_pages(&self) {
        #[cfg(target_os = "linux")]
        {
            let maps = self.maps.read().unwrap();
            if maps._hold.len() < 4 {
                return;
            }
            for data_pointer in [maps.data_writer as *const u8, maps.data_reader] {
                unsafe {
                    libc::madvise(data_pointer as *mut libc::c_void, self.data_size, libc::MADV_DONTNEED);
                }
            }
        }
    }

    /// Gives true when a write can go ahead (wbs_common::demand::may_write). While the Tap sleeps, the writer waits
    /// and writes nothing. The house timecode (wbs-ltc-*) is always written (TC100 UTC (Coordinated Universal Time) is always on).
    ///
    /// Why: no writes while nothing needs the Tap, except the timecode that all recordings carry.
    pub fn may_write(&self) -> bool {
        self.flow_id.starts_with("wbs-ltc") || util::demand::may_write()
    }

    /// Makes the files and maps again when the flow was closed (Python: ensure_open). It does not give an unborn
    /// flow its files: only a want does that (`birth`). A refused flow asks again (claim.rs), also with no new want: the
    /// readers of the writer that ended hold its ring.
    ///
    /// Why: each read and write calls it, so that a closed flow opens again at its next use.
    pub fn ensure_open(&self) {
        if self.is_born() && self.closed.swap(false, Ordering::AcqRel) {
            if let Ok(maps) = self.initialise_files() {
                *self.maps.write().unwrap() = maps;
            }
        } else if self.refused_until.load(Ordering::Relaxed) != 0 {
            self.birth();
        }
    }

    /// Marks the maps closed. The next access makes them again (Python: close()).
    ///
    /// Why: a writer can stop its flow. The maps stay alive, so that readers in other threads never fault.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    /// Sets the phase lock of the write head to TAI on or off (on by default outside tests).
    ///
    /// Why: a writer that sets its own head position (for example a test) turns the lock off.
    pub fn set_clock_locked(&self, on: bool) {
        self.clock_locked.store(on, Ordering::Relaxed);
    }

    /// Gives the write head (ring position). Why: readers read up to it.
    pub fn write_head(&self) -> usize {
        self.write_head.load(Ordering::Acquire)
    }

    /// Gives the write sequence number (one more for each write). Why: readers see from it that new audio came.
    pub fn write_seq(&self) -> u64 {
        self.write_sequence.load(Ordering::Acquire)
    }

    /// Reads `count` frames of channel `channel` from frame `start` through the PROT_READ map. The read continues at the
    /// start of the ring after its end.
    ///
    /// Why: the meters, the snapshots and `read_planar` read one channel at a time.
    #[doc(hidden)]
    pub fn read_channel(&self, maps: &Maps, channel: usize, start: usize, count: usize) -> Vec<f32> {
        let mut out = Vec::new();
        self.read_channel_into(maps, channel, start, count, &mut out);
        out
    }

    /// Reads like `read_channel`, into `out` (its length becomes `count`). It does not allocate once `out` has the
    /// capacity.
    ///
    /// Why: an audio loop keeps one buffer for each channel and reads into it each pass (docs/ELASTIC-DSP.md R4).
    #[doc(hidden)]
    pub fn read_channel_into(&self, maps: &Maps, channel: usize, start: usize, count: usize, out: &mut Vec<f32>) {
        out.clear();
        out.resize(count, 0.0);
        if !self.is_born() {
            return;
        }
        let ring_length = self.buffer_length;
        let base = channel * ring_length * 4;
        let mut position = start % ring_length.max(1);
        let mut at = 0usize;
        while at < count {
            let take = (count - at).min(ring_length - position);
            for (frame_index, sample) in out[at..at + take].iter_mut().enumerate() {
                // The ring is Float32 LE (little-endian); a read of 4 bytes needs no alignment.
                let bytes = unsafe {
                    std::ptr::read_unaligned(maps.data_reader.add(base + (position + frame_index) * 4) as *const [u8; 4])
                };
                *sample = f32::from_le_bytes(bytes);
            }
            at += take;
            position = 0;
        }
    }

    /// Appends `count` frames of channel `channel` from frame `start`, as raw Float32 LE bytes, to `out`.
    ///
    /// Why: a sender that sends the raw bytes does not need to change them to f32 and back.
    #[doc(hidden)]
    pub fn read_raw(&self, maps: &Maps, channel: usize, start: usize, count: usize, out: &mut Vec<u8>) {
        if !self.is_born() {
            out.resize(out.len() + count * 4, 0);
            return;
        }
        let ring_length = self.buffer_length;
        let base = channel * ring_length * 4;
        let mut position = start % ring_length.max(1);
        let mut left = count;
        while left > 0 {
            let take = left.min(ring_length - position);
            let at = out.len();
            out.resize(at + take * 4, 0);
            unsafe {
                std::ptr::copy_nonoverlapping(maps.data_reader.add(base + position * 4), out.as_mut_ptr().add(at), take * 4);
            }
            left -= take;
            position = 0;
        }
    }

    /// Reads the frames [start, start+count) of the ring, one vector for each channel, through the read-only map
    /// (Python: flow._reader_mm slices). `count` is limited to the ring length.
    ///
    /// A read is a want: an unborn flow is born here, and its ring is silent until its writer writes again.
    ///
    /// Why: this is the planar read of every module that reads an engine flow.
    pub fn read_planar(&self, start: usize, count: usize) -> Vec<Vec<f32>> {
        let mut out = Vec::new();
        self.read_planar_into(start, count, &mut out);
        out
    }

    /// Reads like `read_planar`, into `out`: one buffer for each channel, kept from pass to pass. It does not
    /// allocate once the buffers have the capacity.
    ///
    /// Why: the audio loops read every pass; a new vector for each read is allocator jitter that grows with the channel
    /// count (docs/ELASTIC-DSP.md R4, Tap #17).
    pub fn read_planar_into(&self, start: usize, count: usize, out: &mut Vec<Vec<f32>>) {
        self.birth();
        let count = count.min(self.buffer_length);
        let maps = self.maps.read().unwrap();
        out.resize_with(self.channel_count, Vec::new);
        for (channel, channel_buffer) in out.iter_mut().enumerate() {
            self.read_channel_into(&maps, channel, start, count, channel_buffer);
        }
    }

    /// Writes `values` (as Float32 LE) into channel `channel` at ring position `position`. The segment must not pass the ring end.
    ///
    /// Why: the writers split a write at the ring end into two segments.
    #[doc(hidden)]
    /// An unborn flow drops the samples (it has no ring yet).
    pub fn write_segment(&self, maps: &Maps, channel: usize, position: usize, values: &[f64]) {
        if !self.is_born() {
            return;
        }
        let offset = channel * self.buffer_length * 4 + position * 4;
        // Each sample straight into the map: no buffer on the heap (docs/ELASTIC-DSP.md R4).
        for (sample_index, &value) in values.iter().enumerate() {
            unsafe {
                std::ptr::write_unaligned(
                    maps.data_writer.add(offset + sample_index * 4) as *mut [u8; 4],
                    (value as f32).to_le_bytes(),
                )
            };
        }
    }

    /// Gives the head for `frame_count` new frames on a clock-locked flow: `head`, or the clock's place when the writer
    /// slipped more than `CLOCK_SLIP_MAXIMUM_SECONDS`. A slip counts as a dropout in the header: behind the clock (a gap) is an
    /// underrun, ahead of it is an overrun.
    ///
    /// Why: a writer that slips loses or repeats audio. Before Tap #17 nothing counted it (docs/ELASTIC-DSP.md R6);
    /// the counts are in the shared header, so every process and GET /api/mxl see them (GET, the
    /// HTTP (Hypertext Transfer Protocol) read).
    #[doc(hidden)]
    pub fn clock_head(&self, maps: &Maps, head: usize, frame_count: usize) -> usize {
        if !self.clock_locked.load(Ordering::Relaxed) {
            return head;
        }
        let ring_length = self.buffer_length;
        // These frames end now. Their place is immediately behind the clock's ring position.
        let now = clock_position(current_tai_ns(), self.sample_rate, ring_length);
        let want = (now + ring_length - frame_count % ring_length) % ring_length;
        let ahead = (head as i64 - want as i64).rem_euclid(ring_length as i64);
        let behind = ring_length as i64 - ahead;
        let slip = ahead.min(behind) as f64 / self.sample_rate as f64;
        if slip <= CLOCK_SLIP_MAXIMUM_SECONDS {
            return head;
        }
        // The first write of a flow (sequence 0) starts on the clock: that is no dropout. Nor is a slip of more than
        // DROPOUT_MAXIMUM_SECONDS: the writer had stopped (the Tap asleep, a generator off), and starts again on the clock.
        if self.write_sequence.load(Ordering::Acquire) > 0 && slip <= DROPOUT_MAXIMUM_SECONDS {
            self.count_dropout(maps, ahead < behind);
        }
        want
    }

    /// Counts one dropout of the writer: an overrun (`ahead`: the writer wrote past the clock) or an underrun (it fell
    /// behind), in the atomics and in the shared header (bytes 32 and 36).
    ///
    /// Why: the counts must reach readers in other processes (one process per rack) and the API.
    #[doc(hidden)]
    pub fn count_dropout(&self, maps: &Maps, ahead: bool) {
        let (counter, offset) = if ahead { (&self.overrun_count, 32) } else { (&self.underrun_count, 36) };
        let total = counter.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        unsafe { std::ptr::copy_nonoverlapping(total.to_le_bytes().as_ptr(), maps.header_writer.add(offset), 4) };
    }

    /// Counts one underrun from a reader that writes this flow: it fell more than a block behind its input and jumped
    /// to the live edge, so this flow has a gap.
    ///
    /// Why: the module loops (wbs-rackio `dropouts`) count their jumps on the flow that carries the gap, where every
    /// process sees it.
    pub fn count_underrun(&self) {
        let maps = self.maps.read().unwrap();
        self.count_dropout(&maps, false);
    }

    /// Writes de-interleaved stereo samples (changed to Float32) into the ring. Then it updates the 720 minimum and
    /// maximum bins, moves the write head and writes the head, the sequence and the TAI time into the header.
    ///
    /// Why: this is the writer of the stereo flows (the program bus and the stereo generators).
    pub fn write_frames(&self, first_channel: &[f64], second_channel: &[f64]) {
        if !self.may_write() {
            return;
        }
        self.ensure_open();
        let frame_count = first_channel.len().min(second_channel.len());
        if frame_count == 0 {
            return;
        }
        let _write_guard = self.write_lock.lock().unwrap();
        let maps = self.maps.read().unwrap();
        let mut head = self.write_head.load(Ordering::Acquire);
        let ring_length = self.buffer_length;
        head = self.clock_head(&maps, head, frame_count);
        let channels = [&first_channel[..frame_count], &second_channel[..frame_count]];
        for (channel, data) in channels.iter().enumerate().take(self.channel_count) {
            if head + frame_count <= ring_length {
                self.write_segment(&maps, channel, head, data);
            } else {
                let first_length = ring_length - head;
                self.write_segment(&maps, channel, head, &data[..first_length]);
                self.write_segment(&maps, channel, 0, &data[first_length..]);
            }
        }

        // The writer resets a bin when the write head enters it for the first time. Thus each bin always holds the
        // newest (about 13.9 milliseconds) ring data at that ring position. An unborn flow keeps no bins (no history).
        if self.is_born() {
            let mut bins = self.bins.lock().unwrap();
            let frames_per_bin = ring_length as f64 / BIN_COUNT as f64;
            let mut frame_index = 0usize;
            while frame_index < frame_count {
                let position = (head + frame_index) % ring_length;
                let bin_index = ((position as f64 / frames_per_bin) as usize) % BIN_COUNT;
                let bin_end = ring_length.min(((bin_index + 1) as f64 * frames_per_bin) as usize);
                let run = (frame_count - frame_index).min((bin_end as i64 - position as i64).max(1) as usize);
                let first_samples = &first_channel[frame_index..frame_index + run];
                let second_samples = &second_channel[frame_index..frame_index + run];
                if bin_index as i64 != bins.last_bin {
                    bins.first_channel_minimum[bin_index] = 0.0;
                    bins.first_channel_maximum[bin_index] = 0.0;
                    bins.second_channel_minimum[bin_index] = 0.0;
                    bins.second_channel_maximum[bin_index] = 0.0;
                    bins.last_bin = bin_index as i64;
                }
                bins.first_channel_minimum[bin_index] =
                    python_round(python_minimum(bins.first_channel_minimum[bin_index], sequence_minimum(first_samples)), 5);
                bins.first_channel_maximum[bin_index] =
                    python_round(python_maximum(bins.first_channel_maximum[bin_index], sequence_maximum(first_samples)), 5);
                bins.second_channel_minimum[bin_index] =
                    python_round(python_minimum(bins.second_channel_minimum[bin_index], sequence_minimum(second_samples)), 5);
                bins.second_channel_maximum[bin_index] =
                    python_round(python_maximum(bins.second_channel_maximum[bin_index], sequence_maximum(second_samples)), 5);
                frame_index += run;
            }
        }

        let new_head = (head + frame_count) % ring_length;
        self.write_head.store(new_head, Ordering::Release);
        let sequence = self.write_sequence.fetch_add(1, Ordering::AcqRel) + 1;
        let tai = current_tai_ns();
        unsafe {
            std::ptr::copy_nonoverlapping((new_head as u32).to_le_bytes().as_ptr(), maps.header_writer.add(8), 4);
            std::ptr::copy_nonoverlapping(sequence.to_le_bytes().as_ptr(), maps.header_writer.add(16), 8);
            std::ptr::copy_nonoverlapping(tai.to_le_bytes().as_ptr(), maps.header_writer.add(24), 8);
        }
        // The head is in the header: wake the readers that wait for it (wake.rs).
        wake::commit(maps.header_writer);
    }

    /// Silences the ring: sets the shared-memory data, the waveform bins and the meters to zero.
    ///
    /// Why: a stopped generator must leave silence, not its last 10 seconds of audio.
    pub fn clear(&self) {
        self.ensure_open();
        let _write_guard = self.write_lock.lock().unwrap();
        {
            let maps = self.maps.read().unwrap();
            if self.is_born() {
                unsafe { std::ptr::write_bytes(maps.data_writer, 0, self.data_size) };
            }
        }
        let mut guard = self.bins.lock().unwrap();
        let bins = &mut *guard;
        for bin_values in [
            &mut bins.first_channel_minimum,
            &mut bins.first_channel_maximum,
            &mut bins.second_channel_minimum,
            &mut bins.second_channel_maximum,
        ] {
            bin_values.iter_mut().for_each(|bin_value| *bin_value = 0.0);
        }
        bins.last_bin = -1;
        let mut meter = self.meter.lock().unwrap();
        meter.head = self.write_head();
        meter.peak = vec![0.0; self.channel_count];
        meter.rms = vec![0.0; self.channel_count];
    }

    /// Reads the ring header through the PROT_READ map. Why: the API and the readers show the writer's state.
    pub fn header(&self) -> RingHeader {
        self.ensure_open();
        let maps = self.maps.read().unwrap();
        let mut header_bytes = [0u8; HEADER_SIZE];
        unsafe { std::ptr::copy_nonoverlapping(maps.header_reader, header_bytes.as_mut_ptr(), HEADER_SIZE) };
        unpack_header(&header_bytes)
    }

    /// Gives the ring header as the JSON (JavaScript Object Notation) object of the Python read_header(). Why: the API keeps the Python form.
    pub fn read_header(&self) -> Value {
        let header = self.header();
        json!({
            "magic": format!("{:#x}", header.magic),
            "version": header.version,
            "write_head": header.write_head,
            "write_seq": header.write_seq,
            "tai_timestamp_ns": header.tai_timestamp_ns,
            "overrun_count": header.overrun_count,
            "underrun_count": header.underrun_count,
            "quantum": header.quantum,
            "sample_rate": header.sample_rate,
            "channel_count": header.channel_count,
            "buffer_length": header.buffer_length,
        })
    }
}

/// Writes planar samples of any channel count into `flow`'s ring, with the head phase-locked to TAI.
///
/// Why: the generators write their flows with it. The waveform bins take channels 1 and 2
/// (channel 1 two times for a mono flow).
pub fn write_planar(flow: &MxlFlow, channels: &[Vec<f64>]) {
    if !flow.may_write() {
        return;
    }
    flow.ensure_open();
    let frame_count = channels.iter().map(|channel| channel.len()).min().unwrap_or(0);
    if frame_count == 0 || channels.is_empty() {
        return;
    }
    let _write_guard = flow.write_lock.lock().unwrap();
    let maps = flow.maps.read().unwrap();
    let ring_length = flow.buffer_length;
    let mut head = flow.write_head.load(Ordering::Acquire);
    head = flow.clock_head(&maps, head, frame_count);
    for (channel, data) in channels.iter().enumerate().take(flow.channel_count) {
        let data = &data[..frame_count];
        if head + frame_count <= ring_length {
            flow.write_segment(&maps, channel, head, data);
        } else {
            let first_length = ring_length - head;
            flow.write_segment(&maps, channel, head, &data[..first_length]);
            flow.write_segment(&maps, channel, 0, &data[first_length..]);
        }
    }
    if flow.is_born() {
        let mut bins = flow.bins.lock().unwrap();
        let frames_per_bin = ring_length as f64 / BIN_COUNT as f64;
        let mut frame_index = 0usize;
        while frame_index < frame_count {
            let position = (head + frame_index) % ring_length;
            let bin_index = ((position as f64 / frames_per_bin) as usize) % BIN_COUNT;
            let bin_end = ring_length.min(((bin_index + 1) as f64 * frames_per_bin) as usize);
            let run = (frame_count - frame_index).min((bin_end as i64 - position as i64).max(1) as usize);
            let first_samples = &channels[0][frame_index..frame_index + run];
            let second_samples = &channels[channels.len().min(2) - 1][frame_index..frame_index + run];
            if bin_index as i64 != bins.last_bin {
                bins.first_channel_minimum[bin_index] = 0.0;
                bins.first_channel_maximum[bin_index] = 0.0;
                bins.second_channel_minimum[bin_index] = 0.0;
                bins.second_channel_maximum[bin_index] = 0.0;
                bins.last_bin = bin_index as i64;
            }
            bins.first_channel_minimum[bin_index] =
                python_round(python_minimum(bins.first_channel_minimum[bin_index], sequence_minimum(first_samples)), 5);
            bins.first_channel_maximum[bin_index] =
                python_round(python_maximum(bins.first_channel_maximum[bin_index], sequence_maximum(first_samples)), 5);
            bins.second_channel_minimum[bin_index] =
                python_round(python_minimum(bins.second_channel_minimum[bin_index], sequence_minimum(second_samples)), 5);
            bins.second_channel_maximum[bin_index] =
                python_round(python_maximum(bins.second_channel_maximum[bin_index], sequence_maximum(second_samples)), 5);
            frame_index += run;
        }
    }
    let new_head = (head + frame_count) % ring_length;
    flow.write_head.store(new_head, Ordering::Release);
    let sequence = flow.write_sequence.fetch_add(1, Ordering::AcqRel) + 1;
    let tai = current_tai_ns();
    unsafe {
        std::ptr::copy_nonoverlapping((new_head as u32).to_le_bytes().as_ptr(), maps.header_writer.add(8), 4);
        std::ptr::copy_nonoverlapping(sequence.to_le_bytes().as_ptr(), maps.header_writer.add(16), 8);
        std::ptr::copy_nonoverlapping(tai.to_le_bytes().as_ptr(), maps.header_writer.add(24), 8);
    }
    // The head is in the header: wake the readers that wait for it (wake.rs).
    wake::commit(maps.header_writer);
}

/// Writes planar samples whose first sample is sample `start` of the TAI media clock (samples since the epoch at
/// the flow's rate). The head goes to the position of these samples first.
///
/// Why: the ring position and the AES67 (Audio Engineering Society standard 67) timestamps are then the samples' own time. The LTC (Linear
/// Timecode) generators need this,
/// because each of their samples is a time of day.
pub fn write_planar_at(flow: &MxlFlow, start: u64, channels: &[Vec<f64>]) {
    flow.ensure_open();
    flow.write_head.store((start % flow.buffer_length as u64) as usize, Ordering::Release);
    write_planar(flow, channels);
}


/// The start value of the clock lock of new flows. New flows lock their head to the TAI clock.
///
/// Why: the unit tests of a writer build this library with the feature `unlocked-clock` (a dev-dependency). Their
/// samples then go where the test puts them.
static CLOCK_LOCK: AtomicBool = AtomicBool::new(!cfg!(any(test, feature = "unlocked-clock")));
