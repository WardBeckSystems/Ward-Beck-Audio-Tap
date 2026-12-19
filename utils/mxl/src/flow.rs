// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! `MxlFlow`: one flow that this Tap writes. It holds the flow's files, its memory maps, its writers and its readers.
//!
//! Why a separate file: the flow is the core job of the crate. What the API shows of a flow is in view.rs, and the
//! writer for channels 3 and up is in multichannel.rs. lib.rs re-exports all items. Users: apps/mxl (the engine),
//! the generators, the receivers, the racks and every other plugin that writes a flow.

use super::*;

/// The memory maps of a flow: the writer maps (read and write) and the reader maps (read only).
///
/// Why: the writer writes through `*_w`. The readers read through the read-only `*_r` maps, as other processes do.
#[doc(hidden)]
pub struct Maps {
    pub hdr_w: *mut u8,
    pub data_w: *mut u8,
    pub hdr_r: *const u8,
    pub data_r: *const u8,
    pub _hold: Vec<MapHold>,
}

/// Holds one memory map alive. Why: the raw pointers in `Maps` stay valid while the map is held.
#[allow(dead_code)]
#[doc(hidden)]
pub enum MapHold {
    Mut(MmapMut),
    Ro(Mmap),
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
    pub fn anon(data_size: usize) -> Maps {
        let mut h = MmapMut::map_anon(HEADER_SIZE).expect("anonymous header map");
        let mut d = MmapMut::map_anon(data_size.max(1)).expect("anonymous data map");
        let (hp, dp) = (h.as_mut_ptr(), d.as_mut_ptr());
        Maps { hdr_w: hp, data_w: dp, hdr_r: hp, data_r: dp, _hold: vec![MapHold::Mut(h), MapHold::Mut(d)] }
    }
}

/// The 720 min/max waveform bins of channels 1 and 2. Why: the eye (the polar visualizer) draws them.
#[doc(hidden)]
pub struct Bins {
    pub ch0_min: Vec<f64>,
    pub ch0_max: Vec<f64>,
    pub ch1_min: Vec<f64>,
    pub ch1_max: Vec<f64>,
    pub last_bin: i64,
}

/// The meter state of a flow: its read position, and the peak and RMS of each channel (linear).
///
/// Why: the API sends the meters of each flow without a new read of the whole ring.
#[doc(hidden)]
pub struct Meter {
    pub head: usize,
    pub peak: Vec<f64>,
    pub rms: Vec<f64>,
    /// The phase correlation of a stereo flow, −1 … +1 (the green needle of the meters), approx. 300 ms ballistics.
    pub phase: f64,
}

/// One flow that this engine writes (the program bus or a declared generator).
///
/// Why: each writer in the Tap writes its audio into the MXL pool through this type, so that the router, the meters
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
    pub def_path: String,
    pub header_path: String,
    pub data_path: String,
    pub data_size: usize,
    pub write_head: AtomicUsize,
    pub write_seq: AtomicU64,
    pub overrun_count: AtomicU32,
    pub underrun_count: AtomicU32,
    pub maps: RwLock<Maps>,
    pub closed: AtomicBool,
    /// The flow has its files and shared-memory maps (birth.rs). An unborn flow drops the audio that it is given.
    pub born: AtomicBool,
    pub bins: Mutex<Bins>,
    pub meter: Mutex<Meter>,
    pub write_lock: Mutex<()>,
    /// The write head is phase-locked to TAI (see `clock_position`). It is off in unit tests, which count frames
    /// from 0.
    pub clock_locked: AtomicBool,
    /// Another live Tap writes this flow: the TAI time (ns) of the next question (claim.rs). 0 = not refused.
    pub refused_until: AtomicU64,
}

/// The maximum slip of a writer from the clock, in seconds. A writer that slips further is set back to the clock.
///
/// Why: small slips stay, so that the audio has no gaps; large slips go, so that the ring stays on TAI.
#[doc(hidden)]
pub const CLOCK_SLIP_MAX_S: f64 = 0.050;

/// The longest slip that counts as a dropout, in seconds. A longer one is a writer that stopped and started again.
///
/// Why: a Tap that wakes (wbs_common::demand) or a generator turned on must not count as a dropout (Tap #17).
#[doc(hidden)]
pub const DROPOUT_MAX_S: f64 = 1.0;

/// Gives the ring position of the sample at TAI time `tai_ns`: the MXL media time, (TAI × rate) mod length.
///
/// Why: with a 10 s ring, the head crosses position 0 at each TAI second that ends in 0. Thus the spokes 0 … 9 of
/// the eye are on the downbeat of each second.
pub fn clock_position(tai_ns: u64, sample_rate: u32, buffer_length: usize) -> usize {
    let index = (tai_ns as u128 * sample_rate as u128) / 1_000_000_000u128;
    (index % buffer_length as u128) as usize
}

impl MxlFlow {
    /// Makes the flow, unborn: it has no files yet, only a private 64-byte header. Its first want makes the folder
    /// `<shm_base>/<domain_id>/<flow_id>` with flow_def.json, ring.header and ring.data (`birth`, birth.rs). The house
    /// timecode, and every flow with `WBS_RINGS_EAGER=1`, is born at once. The files that an earlier run left for an
    /// unborn flow are deleted.
    ///
    /// Why: every writer of the Tap makes its flow with this call. A Tap with no page open must not map rings that
    /// nothing reads (1.6 GB of /dev/shm, XTM.WBSps.ca#62).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        shm_base: &str,
        domain_id: &str,
        flow_id: &str,
        label: &str,
        sample_rate: u32,
        channel_count: usize,
        buffer_length: usize,
        quantum: usize,
        kind: &str,
    ) -> MxlFlow {
        let f = MxlFlow::make(shm_base, domain_id, flow_id, label, sample_rate, channel_count, buffer_length, quantum, kind);
        if f.born_at_start() {
            f.birth();
        } else {
            f.start_unborn();
        }
        f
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
        shm_base: &str,
        domain_id: &str,
        flow_id: &str,
        label: &str,
        sample_rate: u32,
        channel_count: usize,
        buffer_length: usize,
        quantum: usize,
        kind: &str,
    ) -> MxlFlow {
        let f = MxlFlow::make(shm_base, domain_id, flow_id, label, sample_rate, channel_count, buffer_length, quantum, kind);
        f.start_unborn();
        f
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
        shm_base: &str,
        domain_id: &str,
        flow_id: &str,
        label: &str,
        sample_rate: u32,
        channel_count: usize,
        buffer_length: usize,
        quantum: usize,
        kind: &str,
    ) -> MxlFlow {
        let flow_dir = join(&join(shm_base, domain_id), flow_id);
        let data_size = channel_count * buffer_length * 4;
        let f = MxlFlow {
            flow_id: flow_id.to_string(),
            label: label.to_string(),
            kind: kind.to_string(),
            domain_id: domain_id.to_string(),
            sample_rate,
            channel_count,
            buffer_length,
            quantum,
            def_path: join(&flow_dir, "flow_def.json"),
            header_path: join(&flow_dir, "ring.header"),
            data_path: join(&flow_dir, "ring.data"),
            flow_dir,
            data_size,
            write_head: AtomicUsize::new(0),
            clock_locked: AtomicBool::new(CLOCK_LOCK.load(Ordering::Relaxed)),
            write_seq: AtomicU64::new(0),
            overrun_count: AtomicU32::new(0),
            underrun_count: AtomicU32::new(0),
            maps: RwLock::new(Maps::anon(HEADER_SIZE)),
            closed: AtomicBool::new(false),
            born: AtomicBool::new(false),
            bins: Mutex::new(Bins {
                ch0_min: vec![0.0; NUM_BINS],
                ch0_max: vec![0.0; NUM_BINS],
                ch1_min: vec![0.0; NUM_BINS],
                ch1_max: vec![0.0; NUM_BINS],
                last_bin: -1,
            }),
            meter: Mutex::new(Meter { head: 0, peak: vec![0.0; channel_count], rms: vec![0.0; channel_count], phase: 0.0 }),
            write_lock: Mutex::new(()),
            refused_until: AtomicU64::new(0),
        };
        // The unborn header shows the flow's format, so that a reader of the header sees a real ring.
        {
            let maps = f.maps.read().unwrap();
            let hdr = f.header_bytes();
            unsafe { std::ptr::copy_nonoverlapping(hdr.as_ptr(), maps.hdr_w, HEADER_SIZE) };
        }
        f
    }

    /// Gives the folder of this flow (Python: flow.flow_dir). Why: the scans and the API show it.
    pub fn flow_dir(&self) -> &str {
        &self.flow_dir
    }

    /// Gives the flow's flow_def.json object.
    ///
    /// Why: `init_files` writes it, and the engine lists an unborn flow (no file yet) with the same fields.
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
    /// Why: `init_files` writes it into ring.header, and `new` into the private header of an unborn flow.
    #[doc(hidden)]
    pub fn header_bytes(&self) -> [u8; HEADER_SIZE] {
        pack_header(
            self.write_head.load(Ordering::Acquire) as u32,
            self.write_seq.load(Ordering::Acquire),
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
    /// Why: `birth` and `ensure_open` make the files. The files are written so that a live map never gets SIGBUS.
    #[doc(hidden)]
    pub fn init_files(&self) -> std::io::Result<Maps> {
        // Step 0: hold ring.header (made when new) for as long as the maps live. Why: the sweep of idle flows
        // (sweep.rs) never removes a flow that a writer or a reader holds.
        let lock = sweep::hold_new(Path::new(&self.header_path));
        fs::create_dir_all(&self.flow_dir)?;
        // Step 1: flow_def.json.
        let mut def = self.flow_def();
        claim::claim(&mut def);
        write_json_file(Path::new(&self.def_path), &def)?;

        // Step 2: ring.header (64 bytes).
        let hdr = self.header_bytes();
        // Write the header in place. Do not truncate it. A map of this header that is still alive (the flow made
        // again, a reader) gets SIGBUS when the file becomes shorter, even for an instant.
        {
            use std::io::Seek;
            let mut f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&self.header_path)?;
            f.seek(std::io::SeekFrom::Start(0))?;
            f.write_all(&hdr)?;
        }

        // Step 3: ring.data (channel_count * buffer_length * 4 bytes), not sparse. The file of the right size that is
        // in place now, else a new one; the maps below are of this open file, never of the path again.
        // Why: two writers of one flow at once (two tests of one process, two Taps on one shm base) each put their
        // own file in place. A writer that opened the path again after its rename could map the other writer's file
        // of another size, and its first write past that file's end faulted: SIGBUS (Ward-Beck-Audio-Tap#66).
        let in_place = OpenOptions::new().read(true).write(true).open(&self.data_path).ok().filter(|f| f.metadata().is_ok_and(|m| m.len() == self.data_size as u64));
        let fd = match in_place {
            Some(f) => f,
            None => {
                // Make a new file of the new size and rename it over the old file. The maps of the old file keep their
                // own (unlinked) file. A shorter file in place would give them SIGBUS.
                // The new file's name is this writer's own (process and count). Why: with one `ring.data.new`, a
                // second writer's open truncated the first one's new file after its set_len, and the first mapped it.
                static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                let tmp = format!("{}.new.{}-{}", self.data_path, std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
                let made = (|| -> std::io::Result<File> {
                    let mut f = OpenOptions::new().read(true).write(true).create_new(true).open(&tmp)?;
                    f.set_len(self.data_size as u64)?;
                    // Linux reserves the blocks at the start. On other systems, a write of the last byte sets the size.
                    #[cfg(target_os = "linux")]
                    let r = unsafe { libc::posix_fallocate(f.as_raw_fd(), 0, self.data_size as libc::off_t) };
                    #[cfg(not(target_os = "linux"))]
                    let r = 1;
                    if r != 0 && self.data_size > 0 {
                        use std::io::Seek;
                        f.seek(std::io::SeekFrom::Start(self.data_size as u64 - 1))?;
                        f.write_all(&[0u8])?;
                    }
                    fs::rename(&tmp, &self.data_path)?;
                    Ok(f)
                })();
                if made.is_err() {
                    let _ = fs::remove_file(&tmp);
                }
                made?
            }
        };

        // The writer maps. ring.header is written in place and never made shorter, so its path is the same file.
        let fh = OpenOptions::new().read(true).write(true).open(&self.header_path)?;
        let mut hw = unsafe { memmap2::MmapOptions::new().len(HEADER_SIZE).map_mut(&fh)? };
        let mut dw = unsafe { memmap2::MmapOptions::new().len(self.data_size).map_mut(&fd)? };
        // The reader maps (PROT_READ, so that a reader cannot write), of the same open files.
        let hr = unsafe { memmap2::MmapOptions::new().len(HEADER_SIZE).map(&fh)? };
        let dr = unsafe { memmap2::MmapOptions::new().len(self.data_size).map(&fd)? };
        let (hw_p, dw_p, hr_p, dr_p) = (hw.as_mut_ptr(), dw.as_mut_ptr(), hr.as_ptr(), dr.as_ptr());
        let mut hold = vec![MapHold::Mut(hw), MapHold::Mut(dw), MapHold::Ro(hr), MapHold::Ro(dr)];
        hold.extend(lock.map(MapHold::Lock));
        Ok(Maps { hdr_w: hw_p, data_w: dw_p, hdr_r: hr_p, data_r: dr_p, _hold: hold })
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
            for p in [maps.data_w as *const u8, maps.data_r] {
                unsafe {
                    libc::madvise(p as *mut libc::c_void, self.data_size, libc::MADV_DONTNEED);
                }
            }
        }
    }

    /// Gives true when a write can go ahead (wbs_common::demand::may_write). While the Tap sleeps, the writer waits
    /// and writes nothing. The house timecode (wbs-ltc-*) is always written (TC100 UTC is always on).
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
            if let Ok(m) = self.init_files() {
                *self.maps.write().unwrap() = m;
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
        self.write_seq.load(Ordering::Acquire)
    }

    /// Reads `count` frames of channel `ch` from frame `start` through the PROT_READ map. The read continues at the
    /// start of the ring after its end.
    ///
    /// Why: the meters, the snapshots and `read_planar` read one channel at a time.
    #[doc(hidden)]
    pub fn read_channel(&self, maps: &Maps, ch: usize, start: usize, count: usize) -> Vec<f32> {
        let mut out = Vec::new();
        self.read_channel_into(maps, ch, start, count, &mut out);
        out
    }

    /// Reads like `read_channel`, into `out` (its length becomes `count`). It does not allocate once `out` has the
    /// capacity.
    ///
    /// Why: an audio loop keeps one buffer for each channel and reads into it each pass (docs/ELASTIC-DSP.md R4).
    #[doc(hidden)]
    pub fn read_channel_into(&self, maps: &Maps, ch: usize, start: usize, count: usize, out: &mut Vec<f32>) {
        out.clear();
        out.resize(count, 0.0);
        if !self.is_born() {
            return;
        }
        let l = self.buffer_length;
        let base = ch * l * 4;
        let mut pos = start % l.max(1);
        let mut at = 0usize;
        while at < count {
            let take = (count - at).min(l - pos);
            for (i, o) in out[at..at + take].iter_mut().enumerate() {
                // The ring is Float32 LE; a read of 4 bytes needs no alignment.
                let b = unsafe { std::ptr::read_unaligned(maps.data_r.add(base + (pos + i) * 4) as *const [u8; 4]) };
                *o = f32::from_le_bytes(b);
            }
            at += take;
            pos = 0;
        }
    }

    /// Appends `count` frames of channel `ch` from frame `start`, as raw Float32 LE bytes, to `out`.
    ///
    /// Why: a sender that sends the raw bytes does not need to change them to f32 and back.
    #[doc(hidden)]
    pub fn read_raw(&self, maps: &Maps, ch: usize, start: usize, count: usize, out: &mut Vec<u8>) {
        if !self.is_born() {
            out.resize(out.len() + count * 4, 0);
            return;
        }
        let l = self.buffer_length;
        let base = ch * l * 4;
        let mut pos = start % l.max(1);
        let mut left = count;
        while left > 0 {
            let take = left.min(l - pos);
            let at = out.len();
            out.resize(at + take * 4, 0);
            unsafe {
                std::ptr::copy_nonoverlapping(maps.data_r.add(base + pos * 4), out.as_mut_ptr().add(at), take * 4);
            }
            left -= take;
            pos = 0;
        }
    }

    /// Reads the frames [start, start+count) of the ring, one Vec for each channel, through the read-only map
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
    /// Why: the audio loops read every pass; a new Vec for each read is allocator jitter that grows with the channel
    /// count (docs/ELASTIC-DSP.md R4, Tap #17).
    pub fn read_planar_into(&self, start: usize, count: usize, out: &mut Vec<Vec<f32>>) {
        self.birth();
        let count = count.min(self.buffer_length);
        let maps = self.maps.read().unwrap();
        out.resize_with(self.channel_count, Vec::new);
        for (c, o) in out.iter_mut().enumerate() {
            self.read_channel_into(&maps, c, start, count, o);
        }
    }

    /// Writes `vals` (as Float32 LE) into channel `ch` at ring position `pos`. The segment must not pass the ring end.
    ///
    /// Why: the writers split a write at the ring end into two segments.
    #[doc(hidden)]
    /// An unborn flow drops the samples (it has no ring yet).
    pub fn write_seg(&self, maps: &Maps, ch: usize, pos: usize, vals: &[f64]) {
        if !self.is_born() {
            return;
        }
        let off = ch * self.buffer_length * 4 + pos * 4;
        // Each sample straight into the map: no buffer on the heap (docs/ELASTIC-DSP.md R4).
        for (i, &v) in vals.iter().enumerate() {
            unsafe { std::ptr::write_unaligned(maps.data_w.add(off + i * 4) as *mut [u8; 4], (v as f32).to_le_bytes()) };
        }
    }

    /// Gives the head for `n` new frames on a clock-locked flow: `head`, or the clock's place when the writer slipped
    /// more than `CLOCK_SLIP_MAX_S`. A slip counts as a dropout in the header: behind the clock (a gap) is an
    /// underrun, ahead of it is an overrun.
    ///
    /// Why: a writer that slips loses or repeats audio. Before Tap #17 nothing counted it (docs/ELASTIC-DSP.md R6);
    /// the counts are in the shared header, so every process and GET /api/mxl see them.
    #[doc(hidden)]
    pub fn clock_head(&self, maps: &Maps, head: usize, n: usize) -> usize {
        if !self.clock_locked.load(Ordering::Relaxed) {
            return head;
        }
        let buf_len = self.buffer_length;
        // These n frames end now. Their place is immediately behind the clock's ring position.
        let now = clock_position(current_tai_ns(), self.sample_rate, buf_len);
        let want = (now + buf_len - n % buf_len) % buf_len;
        let ahead = (head as i64 - want as i64).rem_euclid(buf_len as i64);
        let behind = buf_len as i64 - ahead;
        let slip = ahead.min(behind) as f64 / self.sample_rate as f64;
        if slip <= CLOCK_SLIP_MAX_S {
            return head;
        }
        // The first write of a flow (sequence 0) starts on the clock: that is no dropout. Nor is a slip of more than
        // DROPOUT_MAX_S: the writer had stopped (the Tap asleep, a generator off), and starts again on the clock.
        if self.write_seq.load(Ordering::Acquire) > 0 && slip <= DROPOUT_MAX_S {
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
        let (c, off) = if ahead { (&self.overrun_count, 32) } else { (&self.underrun_count, 36) };
        let v = c.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        unsafe { std::ptr::copy_nonoverlapping(v.to_le_bytes().as_ptr(), maps.hdr_w.add(off), 4) };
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

    /// Writes de-interleaved stereo samples (changed to Float32) into the ring. Then it updates the 720 min/max
    /// bins, moves the write head and writes the head, the sequence and the TAI time into the header.
    ///
    /// Why: this is the writer of the stereo flows (the program bus and the stereo generators).
    pub fn write_frames(&self, ch0: &[f64], ch1: &[f64]) {
        if !self.may_write() {
            return;
        }
        self.ensure_open();
        let n = ch0.len().min(ch1.len());
        if n == 0 {
            return;
        }
        let _w = self.write_lock.lock().unwrap();
        let maps = self.maps.read().unwrap();
        let mut head = self.write_head.load(Ordering::Acquire);
        let buf_len = self.buffer_length;
        head = self.clock_head(&maps, head, n);
        let chans = [&ch0[..n], &ch1[..n]];
        for (c, data) in chans.iter().enumerate().take(self.channel_count) {
            if head + n <= buf_len {
                self.write_seg(&maps, c, head, data);
            } else {
                let l1 = buf_len - head;
                self.write_seg(&maps, c, head, &data[..l1]);
                self.write_seg(&maps, c, 0, &data[l1..]);
            }
        }

        // The writer resets a bin when the write head enters it for the first time. Thus each bin always holds the
        // newest approx. 13.9 ms of ring data at that ring position. An unborn flow keeps no bins (no history).
        if self.is_born() {
            let mut b = self.bins.lock().unwrap();
            let fpb = buf_len as f64 / NUM_BINS as f64;
            let mut i = 0usize;
            while i < n {
                let pos = (head + i) % buf_len;
                let bi = ((pos as f64 / fpb) as usize) % NUM_BINS;
                let bin_end = buf_len.min(((bi + 1) as f64 * fpb) as usize);
                let run = (n - i).min((bin_end as i64 - pos as i64).max(1) as usize);
                let s0 = &ch0[i..i + run];
                let s1 = &ch1[i..i + run];
                if bi as i64 != b.last_bin {
                    b.ch0_min[bi] = 0.0;
                    b.ch0_max[bi] = 0.0;
                    b.ch1_min[bi] = 0.0;
                    b.ch1_max[bi] = 0.0;
                    b.last_bin = bi as i64;
                }
                b.ch0_min[bi] = py_round(py_min(b.ch0_min[bi], seq_min(s0)), 5);
                b.ch0_max[bi] = py_round(py_max(b.ch0_max[bi], seq_max(s0)), 5);
                b.ch1_min[bi] = py_round(py_min(b.ch1_min[bi], seq_min(s1)), 5);
                b.ch1_max[bi] = py_round(py_max(b.ch1_max[bi], seq_max(s1)), 5);
                i += run;
            }
        }

        let new_head = (head + n) % buf_len;
        self.write_head.store(new_head, Ordering::Release);
        let seq = self.write_seq.fetch_add(1, Ordering::AcqRel) + 1;
        let tai = current_tai_ns();
        unsafe {
            std::ptr::copy_nonoverlapping((new_head as u32).to_le_bytes().as_ptr(), maps.hdr_w.add(8), 4);
            std::ptr::copy_nonoverlapping(seq.to_le_bytes().as_ptr(), maps.hdr_w.add(16), 8);
            std::ptr::copy_nonoverlapping(tai.to_le_bytes().as_ptr(), maps.hdr_w.add(24), 8);
        }
        // The head is in the header: wake the readers that wait for it (wake.rs).
        wake::commit(maps.hdr_w);
    }

    /// Silences the ring: sets the shared-memory data, the waveform bins and the meters to zero.
    ///
    /// Why: a stopped generator must leave silence, not its last 10 s of audio.
    pub fn clear(&self) {
        self.ensure_open();
        let _w = self.write_lock.lock().unwrap();
        {
            let maps = self.maps.read().unwrap();
            if self.is_born() {
                unsafe { std::ptr::write_bytes(maps.data_w, 0, self.data_size) };
            }
        }
        let mut guard = self.bins.lock().unwrap();
        let b = &mut *guard;
        for v in [&mut b.ch0_min, &mut b.ch0_max, &mut b.ch1_min, &mut b.ch1_max] {
            v.iter_mut().for_each(|x| *x = 0.0);
        }
        b.last_bin = -1;
        let mut m = self.meter.lock().unwrap();
        m.head = self.write_head();
        m.peak = vec![0.0; self.channel_count];
        m.rms = vec![0.0; self.channel_count];
    }

    /// Reads the ring header through the PROT_READ map. Why: the API and the readers show the writer's state.
    pub fn header(&self) -> RingHeader {
        self.ensure_open();
        let maps = self.maps.read().unwrap();
        let mut h = [0u8; HEADER_SIZE];
        unsafe { std::ptr::copy_nonoverlapping(maps.hdr_r, h.as_mut_ptr(), HEADER_SIZE) };
        unpack_header(&h)
    }

    /// Gives the ring header as the JSON object of the Python read_header(). Why: the API keeps the Python form.
    pub fn read_header(&self) -> Value {
        let h = self.header();
        json!({
            "magic": format!("{:#x}", h.magic),
            "version": h.version,
            "write_head": h.write_head,
            "write_seq": h.write_seq,
            "tai_timestamp_ns": h.tai_timestamp_ns,
            "overrun_count": h.overrun_count,
            "underrun_count": h.underrun_count,
            "quantum": h.quantum,
            "sample_rate": h.sample_rate,
            "channel_count": h.channel_count,
            "buffer_length": h.buffer_length,
        })
    }
}

/// Writes planar samples of any channel count into `flow`'s ring, with the head phase-locked to TAI.
///
/// Why: the generators write their flows with it. The waveform bins take channels 1 and 2
/// (channel 1 two times for a mono flow).
pub fn write_planar(flow: &MxlFlow, chans: &[Vec<f64>]) {
    if !flow.may_write() {
        return;
    }
    flow.ensure_open();
    let n = chans.iter().map(|c| c.len()).min().unwrap_or(0);
    if n == 0 || chans.is_empty() {
        return;
    }
    let _w = flow.write_lock.lock().unwrap();
    let maps = flow.maps.read().unwrap();
    let buf_len = flow.buffer_length;
    let mut head = flow.write_head.load(Ordering::Acquire);
    head = flow.clock_head(&maps, head, n);
    for (c, data) in chans.iter().enumerate().take(flow.channel_count) {
        let data = &data[..n];
        if head + n <= buf_len {
            flow.write_seg(&maps, c, head, data);
        } else {
            let l1 = buf_len - head;
            flow.write_seg(&maps, c, head, &data[..l1]);
            flow.write_seg(&maps, c, 0, &data[l1..]);
        }
    }
    if flow.is_born() {
        let mut b = flow.bins.lock().unwrap();
        let fpb = buf_len as f64 / NUM_BINS as f64;
        let mut i = 0usize;
        while i < n {
            let pos = (head + i) % buf_len;
            let bi = ((pos as f64 / fpb) as usize) % NUM_BINS;
            let bin_end = buf_len.min(((bi + 1) as f64 * fpb) as usize);
            let run = (n - i).min((bin_end as i64 - pos as i64).max(1) as usize);
            let s0 = &chans[0][i..i + run];
            let s1 = &chans[chans.len().min(2) - 1][i..i + run];
            if bi as i64 != b.last_bin {
                b.ch0_min[bi] = 0.0;
                b.ch0_max[bi] = 0.0;
                b.ch1_min[bi] = 0.0;
                b.ch1_max[bi] = 0.0;
                b.last_bin = bi as i64;
            }
            b.ch0_min[bi] = py_round(py_min(b.ch0_min[bi], seq_min(s0)), 5);
            b.ch0_max[bi] = py_round(py_max(b.ch0_max[bi], seq_max(s0)), 5);
            b.ch1_min[bi] = py_round(py_min(b.ch1_min[bi], seq_min(s1)), 5);
            b.ch1_max[bi] = py_round(py_max(b.ch1_max[bi], seq_max(s1)), 5);
            i += run;
        }
    }
    let new_head = (head + n) % buf_len;
    flow.write_head.store(new_head, Ordering::Release);
    let seq = flow.write_seq.fetch_add(1, Ordering::AcqRel) + 1;
    let tai = current_tai_ns();
    unsafe {
        std::ptr::copy_nonoverlapping((new_head as u32).to_le_bytes().as_ptr(), maps.hdr_w.add(8), 4);
        std::ptr::copy_nonoverlapping(seq.to_le_bytes().as_ptr(), maps.hdr_w.add(16), 8);
        std::ptr::copy_nonoverlapping(tai.to_le_bytes().as_ptr(), maps.hdr_w.add(24), 8);
    }
    // The head is in the header: wake the readers that wait for it (wake.rs).
    wake::commit(maps.hdr_w);
}

/// Writes planar samples whose first sample is sample `start` of the TAI media clock (samples since the epoch at
/// the flow's rate). The head goes to the position of these samples first.
///
/// Why: the ring position and the AES67 timestamps are then the samples' own time. The LTC generators need this,
/// because each of their samples is a time of day.
pub fn write_planar_at(flow: &MxlFlow, start: u64, chans: &[Vec<f64>]) {
    flow.ensure_open();
    flow.write_head.store((start % flow.buffer_length as u64) as usize, Ordering::Release);
    write_planar(flow, chans);
}


/// The start value of the clock lock of new flows. New flows lock their head to the TAI clock.
///
/// Why: the unit tests of a writer build this library with the feature `unlocked-clock` (a dev-dependency). Their
/// samples then go where the test puts them.
static CLOCK_LOCK: AtomicBool = AtomicBool::new(!cfg!(any(test, feature = "unlocked-clock")));
