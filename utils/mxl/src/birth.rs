// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Rings on want (XTM.WBSps.ca#62): a flow gets its shared-memory files at its first want, not when it is made.
//!
//! A new flow is "unborn". It has no files in /dev/shm and only a 64-byte private header map. Its writer still moves
//! the write head (so that a reader sees that audio comes), but the audio itself is dropped. The flow is born
//! (flow_def.json, ring.header and ring.data are written and mapped) at its first want:
//! - a read of its audio (`read_planar`, a module input, the /pcm of a page or of an AES67 transmitter);
//! - a page that names it (/api/mxl/flow/<id>/levels|slice|waveform, /api/mxl/rings?full=<id>);
//! - `birth()` from any other caller.
//!
//! The house timecode (wbs-ltc-*) is born at once, and with `WBS_RINGS_EAGER=1` every flow is born at once (for
//! external MXL (Media eXchange Layer) readers that expect all flows on disk from the start).
//!
//! Why a separate file: when a flow is made and when it gets its files is one job. The files themselves are in
//! files.rs. Users: every writer (`MxlFlow::new`), the read and write paths, apps/mxl (the routes that name a flow).

use super::*;

/// Gives true when every flow must get its files at once: `WBS_RINGS_EAGER=1`, or a writer's unit test (feature
/// `unlocked-clock`). The unit tests of this crate always test the unborn rings.
///
/// Why: an external MXL reader (apps/mxl-sdk, another process) cannot ask for a flow; it expects every flow on disk.
/// A writer's unit test writes and then reads back, so its ring must exist before the first write. `WBS_RINGS_EAGER=0`
/// wins over the feature: a `cargo test` of the workspace builds the Tap itself with it (Cargo joins the features), and
/// a test that starts that Tap needs it as shipped, with the rings on want (Ward-Beck-Audio-Tap#38).
pub fn rings_eager() -> bool {
    static EAGER: OnceLock<bool> = OnceLock::new();
    *EAGER.get_or_init(|| {
        match std::env::var("WBS_RINGS_EAGER").as_deref().map(str::trim) {
            Ok("1") => true,
            Ok("0") => false,
            _ => cfg!(feature = "unlocked-clock") && !cfg!(test),
        }
    })
}

/// Gives true when an unborn flow writes its flow_def.json at once (with `"unborn": true`), without its ring:
/// `WBS_RINGS_LISTED=1`. The supervisor of a split Tap sets it for each child process.
///
/// Why: in a split Tap (Ward-Beck-Audio-Tap docs/PROCESSES.md) the reader of a flow is often in another process than
/// its writer. The reader lists the flow from this small file, and asks the writer for its ring (`want_remote`). Thus
/// the rings are born on want across the processes, and no process makes all rings at start.
pub fn rings_listed() -> bool {
    static LISTED: OnceLock<bool> = OnceLock::new();
    *LISTED.get_or_init(|| std::env::var("WBS_RINGS_LISTED").is_ok_and(|value| value.trim() == "1"))
}

/// The hook that asks the process that writes `flow_id` to give it its ring now. Why: the host of a split Tap gives it.
pub type RemoteBirth = fn(flow_id: &str);
/// The hook of the host (empty in one process). Why: `want_remote` calls it.
static REMOTE_BIRTH: OnceLock<RemoteBirth> = OnceLock::new();

/// Gives the hook that asks another process for the ring of a flow (one time, by the host). Why: see `RemoteBirth`.
pub fn provide_remote_birth(hook: RemoteBirth) {
    let _ = REMOTE_BIRTH.set(hook);
}

thread_local! {
    /// True while this thread looks up facts only (`facts_only`). Why: `want_remote` then asks for nothing.
    static FACTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `look`, which finds flows only for their facts (label, channels, rate): no flow is asked for its ring.
///
/// Why: a list of all flows (the NMOS (Networked Media Open Specifications) node, the AES67 transmitters, DISCOVERY) asked each flow for its ring, so every
/// ring was made at the start and every place ran its worker, with nobody listening (Ward-Beck-Audio-Tap#38).
pub fn facts_only<Answer>(look: impl FnOnce() -> Answer) -> Answer {
    let was = FACTS.replace(true);
    let answer = look();
    FACTS.set(was);
    answer
}

/// Asks the writer of the unborn flow `flow_id` (in another process) for its ring, at most one time each 2 s for each
/// flow, on a short thread of its own (the caller never waits). Does nothing without the hook (one process).
///
/// Why: a finder (the engine's `external_flow`, the shared-memory finder of a process) calls it when it sees the
/// flow_def.json of a flow with no ring. The ring is there at its next look.
pub fn want_remote(flow_id: &str) {
    if FACTS.get() {
        return;
    }
    let Some(hook) = REMOTE_BIRTH.get().copied() else { return };
    static ASKED: Mutex<Option<std::collections::HashMap<String, std::time::Instant>>> = Mutex::new(None);
    {
        let mut asked = ASKED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let asked_at = asked.get_or_insert_with(Default::default);
        if asked_at.get(flow_id).is_some_and(|asked_time| asked_time.elapsed() < std::time::Duration::from_secs(2)) {
            return;
        }
        if asked_at.len() > 4096 {
            asked_at.clear();
        }
        asked_at.insert(flow_id.to_string(), std::time::Instant::now());
    }
    let id = flow_id.to_string();
    let _ = std::thread::Builder::new().name("mxl-want".into()).spawn(move || hook(&id));
}

/// Gives the flow `flow_id` of this process its ring, when this process writes it (a registered flow). Gives true
/// when it does. Why: the host answers the want of another process (`/__rack/birth`) with it.
pub fn birth_local(flow_id: &str) -> bool {
    match registered_flows().into_iter().find(|flow| flow.flow_id == flow_id).or_else(|| engine().flow(flow_id)) {
        Some(flow) => {
            flow.birth();
            true
        }
        None => false,
    }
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
        if !self.files.may_have_files(&self.flow_id) {
            return;
        }
        self.files.remove_stale_files();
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
        let files = FlowFiles::new(join(&join(shared_memory_base, domain_id), flow_id), channel_count * buffer_length * 4);
        let flow = MxlFlow {
            flow_id: flow_id.to_string(),
            label: label.to_string(),
            kind: kind.to_string(),
            domain_id: domain_id.to_string(),
            sample_rate,
            channel_count,
            buffer_length,
            quantum,
            files,
            maps: RwLock::new(Maps::anonymous(HEADER_SIZE)),
            write_head: AtomicUsize::new(0),
            write_sequence: AtomicU64::new(0),
            write_lock: Mutex::new(()),
            clock: FlowClock::new(),
            views: FlowViews::new(channel_count),
        };
        // The unborn header shows the flow's format, so that a reader of the header sees a real ring.
        {
            let maps = flow.maps.read().unwrap();
            let header = flow.header_bytes();
            unsafe { std::ptr::copy_nonoverlapping(header.as_ptr(), maps.header_writer, HEADER_SIZE) };
        }
        flow
    }

    /// Gives true when the flow is born at once: the house timecode, or every flow with `rings_eager()`.
    ///
    /// Why: TC100 UTC (Coordinated Universal Time) is always on and every recording carries it, so its ring must always exist.
    pub(crate) fn born_at_start(&self) -> bool {
        self.flow_id.starts_with("wbs-ltc") || rings_eager()
    }

    /// Gives true when the flow has its files and its shared-memory maps.
    ///
    /// Why: the read and write paths drop or zero the audio of an unborn flow, and the lists show the state.
    pub fn is_born(&self) -> bool {
        self.files.is_born()
    }

    /// Makes the flow's files and maps now, if it has none (and opens it again if it was closed). A second call
    /// does nothing more. A flow that another live Tap writes stays unborn (claim.rs). When shared memory is not available, the flow uses private memory and logs a message.
    ///
    /// Why: a want (a read, a page, a transmitter) calls it, so that only the flows that are used take /dev/shm.
    pub fn birth(&self) {
        if self.is_born() {
            self.ensure_open();
            return;
        }
        let mut maps = self.maps.write().unwrap();
        if self.files.born.load(Ordering::Acquire) || !self.files.may_have_files(&self.flow_id) {
            return;
        }
        *maps = match self.make_files() {
            Ok(maps) => maps,
            Err(error) => {
                eprintln!("[MXL] {}: shared memory unavailable ({}); using private memory", self.files.flow_directory, error);
                Maps::anonymous(self.files.data_size)
            }
        };
        // The flag changes under the write lock: a reader that holds the maps sees the flag that goes with them.
        self.files.closed.store(false, Ordering::Release);
        self.files.born.store(true, Ordering::Release);
    }

    /// Writes the flow_def.json of an unborn flow (with `"unborn": true`, no ring) when `rings_listed()`. Errors are
    /// ignored. Why: see `rings_listed`.
    pub(crate) fn write_listing(&self) {
        if !rings_listed() {
            return;
        }
        let mut definition = self.flow_def();
        claim::claim(&mut definition);
        definition["unborn"] = Value::Bool(true);
        if fs::create_dir_all(&self.files.flow_directory).is_ok() {
            let _ = write_json_file(Path::new(&self.files.definition_path), &definition);
        }
    }

    /// Writes the files of the flow's present state and gives their maps (`FlowFiles::create`).
    pub(crate) fn make_files(&self) -> std::io::Result<Maps> {
        self.files.create(self.flow_def(), self.header_bytes())
    }

    /// Makes the files and maps again when the flow was closed (Python: ensure_open). It does not give an unborn
    /// flow its files: only a want does that (`birth`). A refused flow asks again (claim.rs), also with no new want: the
    /// readers of the writer that ended hold its ring.
    ///
    /// Why: each read and write calls it, so that a closed flow opens again at its next use.
    pub fn ensure_open(&self) {
        if self.is_born() && self.files.closed.swap(false, Ordering::AcqRel) {
            if let Ok(maps) = self.make_files() {
                *self.maps.write().unwrap() = maps;
            }
        } else if self.files.refused_until.load(Ordering::Relaxed) != 0 {
            self.birth();
        }
    }

    /// Marks the maps closed. The next access makes them again (Python: close()).
    ///
    /// Why: a writer can stop its flow. The maps stay alive, so that readers in other threads never fault.
    pub fn close(&self) {
        self.files.closed.store(true, Ordering::Release);
    }

    /// Gives the ring's pages back to the system's shared memory while the Tap sleeps (wbs_common::demand).
    /// The pages stay in /dev/shm, out of this process's resident set. The next access maps them again, with the
    /// same contents. It has an effect only on shared file maps, and only on Linux.
    ///
    /// Why: a sleeping Tap must use as little memory as possible.
    pub fn release_pages(&self) {
        self.files.release_pages(&self.maps.read().unwrap());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives a new empty shared memory base for one test. Why: the tests must not touch /dev/shm/mxl of the live Tap.
    fn base(name: &str) -> String {
        let folder = std::env::temp_dir().join(format!("wbs-mxl-birth-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder.to_string_lossy().into_owned()
    }

    #[test]
    fn no_files_until_birth_and_writes_before_birth_are_dropped() {
        let base = base("want");
        let flow = MxlFlow::new(&base, "dom", "wbs-flow-test", "TEST", 48000, 2, 4800, 256, "generator");
        assert!(!flow.is_born());
        assert!(!Path::new(&flow.files.data_path).exists() && !Path::new(&flow.files.definition_path).exists(), "no files before birth");
        // Unborn: the head moves (readers see audio come), the samples are dropped.
        flow.set_clock_locked(false);
        write_planar(&flow, &[vec![0.5; 100], vec![-0.5; 100]]);
        assert_eq!(flow.write_head(), 100);
        assert_eq!(flow.header().channel_count, 2, "the private header shows the format");
        assert!(flow.read_planar(0, 100).iter().all(|channel| channel.iter().all(|&sample| sample == 0.0)), "writes before birth are dropped");
        // The read was a want: the flow is born, with its files.
        assert!(flow.is_born());
        assert!(Path::new(&flow.files.data_path).exists() && Path::new(&flow.files.definition_path).exists());
        assert_eq!(fs::metadata(&flow.files.data_path).unwrap().len(), 2 * 4800 * 4);
        write_planar(&flow, &[vec![0.25; 50], vec![-0.25; 50]]);
        let planar = flow.read_planar(100, 50);
        assert!(planar[0].iter().all(|&sample| sample == 0.25) && planar[1].iter().all(|&sample| sample == -0.25), "writes after birth stay");
        let _ = fs::remove_dir_all(&base);
    }

    /// A look for the facts asks no writer for a ring; a reader's look does. Why: Ward-Beck-Audio-Tap#38.
    #[test]
    fn facts_want_no_ring() {
        static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());
        provide_remote_birth(|id| ASKED.lock().unwrap().push(id.to_string()));
        assert_eq!(facts_only(|| { want_remote("wbs-facts"); 7 }), 7);
        want_remote("wbs-read");
        let start = std::time::Instant::now();
        while ASKED.lock().unwrap().is_empty() && start.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(*ASKED.lock().unwrap(), ["wbs-read"]);
    }

    #[test]
    fn an_unborn_flow_deletes_the_last_runs_files() {
        let base = base("stale");
        let old = MxlFlow::new(&base, "dom", "wbs-flow-old", "OLD", 48000, 1, 480, 256, "generator");
        old.birth();
        assert!(Path::new(&old.files.data_path).exists());
        drop(old);
        let flow = MxlFlow::new(&base, "dom", "wbs-flow-old", "OLD", 48000, 1, 480, 256, "generator");
        assert!(!Path::new(&flow.files.data_path).exists() && !Path::new(&flow.files.flow_directory).exists(), "the last run's ring is gone");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn the_house_timecode_is_born_at_once() {
        let base = base("ltc");
        let flow = MxlFlow::new(&base, "dom", "wbs-ltc-test", "LTC", 48000, 1, 480, 256, "generator");
        assert!(flow.is_born() && Path::new(&flow.files.data_path).exists());
        let _ = fs::remove_dir_all(&base);
    }
}
