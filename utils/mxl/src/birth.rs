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
//! external MXL readers that expect all flows on disk from the start).
//!
//! Why a separate file: when a flow gets its files is one job. The files and the writers are in flow.rs.
//! Users: flow.rs (`MxlFlow::new`, the read and write paths), apps/mxl (the routes that name a flow).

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
    *LISTED.get_or_init(|| std::env::var("WBS_RINGS_LISTED").is_ok_and(|v| v.trim() == "1"))
}

/// The hook that asks the process that writes `flow_id` to give it its ring now. Why: the host of a split Tap gives it.
pub type RemoteBirth = fn(flow_id: &str);
/// The hook of the host (empty in one process). Why: `want_remote` calls it.
static REMOTE_BIRTH: OnceLock<RemoteBirth> = OnceLock::new();

/// Gives the hook that asks another process for the ring of a flow (one time, by the host). Why: see `RemoteBirth`.
pub fn provide_remote_birth(f: RemoteBirth) {
    let _ = REMOTE_BIRTH.set(f);
}

thread_local! {
    /// True while this thread looks up facts only (`facts_only`). Why: `want_remote` then asks for nothing.
    static FACTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `look`, which finds flows only for their facts (label, channels, rate): no flow is asked for its ring.
///
/// Why: a list of all flows (the NMOS node, the AES67 transmitters, DISCOVERY) asked each flow for its ring, so every
/// ring was made at the start and every place ran its worker, with nobody listening (Ward-Beck-Audio-Tap#38).
pub fn facts_only<T>(look: impl FnOnce() -> T) -> T {
    let was = FACTS.replace(true);
    let t = look();
    FACTS.set(was);
    t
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
    let Some(f) = REMOTE_BIRTH.get().copied() else { return };
    static ASKED: Mutex<Option<std::collections::HashMap<String, std::time::Instant>>> = Mutex::new(None);
    {
        let mut a = ASKED.lock().unwrap_or_else(|e| e.into_inner());
        let m = a.get_or_insert_with(Default::default);
        if m.get(flow_id).is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(2)) {
            return;
        }
        if m.len() > 4096 {
            m.clear();
        }
        m.insert(flow_id.to_string(), std::time::Instant::now());
    }
    let id = flow_id.to_string();
    let _ = std::thread::Builder::new().name("mxl-want".into()).spawn(move || f(&id));
}

/// Gives the flow `flow_id` of this process its ring, when this process writes it (a registered flow). Gives true
/// when it does. Why: the host answers the want of another process (`/__rack/birth`) with it.
pub fn birth_local(flow_id: &str) -> bool {
    match registered_flows().into_iter().find(|f| f.flow_id == flow_id).or_else(|| engine().flow(flow_id)) {
        Some(f) => {
            f.birth();
            true
        }
        None => false,
    }
}

impl MxlFlow {
    /// Writes the flow_def.json of an unborn flow (with `"unborn": true`, no ring) when `rings_listed()`. Errors are
    /// ignored. Why: see `rings_listed`.
    pub(crate) fn write_listing(&self) {
        if !rings_listed() {
            return;
        }
        let mut def = self.flow_def();
        claim::claim(&mut def);
        def["unborn"] = Value::Bool(true);
        if fs::create_dir_all(&self.flow_dir).is_ok() {
            let _ = write_json_file(Path::new(&self.definition_path), &def);
        }
    }

    /// Gives true when the flow has its files and its shared-memory maps.
    ///
    /// Why: the read and write paths drop or zero the audio of an unborn flow, and the lists show the state.
    pub fn is_born(&self) -> bool {
        self.born.load(Ordering::Acquire)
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
        if self.born.load(Ordering::Acquire) || !self.may_have_files() {
            return;
        }
        *maps = match self.initialise_files() {
            Ok(m) => m,
            Err(e) => {
                eprintln!("[MXL] {}: shared memory unavailable ({}); using private memory", self.flow_dir, e);
                Maps::anonymous(self.data_size)
            }
        };
        // The flag changes under the write lock: a reader that holds the maps sees the flag that goes with them.
        self.closed.store(false, Ordering::Release);
        self.born.store(true, Ordering::Release);
    }

    /// Gives true when the flow is born at once: the house timecode, or every flow with `rings_eager()`.
    ///
    /// Why: TC100 UTC is always on and every recording carries it, so its ring must always exist.
    pub(crate) fn born_at_start(&self) -> bool {
        self.flow_id.starts_with("wbs-ltc") || rings_eager()
    }

    /// Deletes the files that an earlier run left in this flow's folder (flow_def.json, ring.header, ring.data),
    /// and the folder when it is then empty. Errors are ignored.
    ///
    /// Why: an unborn flow must not keep the rings of the last run in /dev/shm (1.6 GB on 2026-12-12). External
    /// readers must see only the flows that are born. Maps of these files that are still alive keep their own
    /// (unlinked) files, so they never fault.
    pub(crate) fn remove_stale_files(&self) {
        for p in [&self.data_path, &self.header_path, &self.definition_path] {
            let _ = fs::remove_file(p);
        }
        sweep::remove_new_data(std::path::Path::new(&self.flow_dir));
        let _ = fs::remove_dir(&self.flow_dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives a new empty shm base for one test. Why: the tests must not touch /dev/shm/mxl of the live Tap.
    fn base(name: &str) -> String {
        let d = std::env::temp_dir().join(format!("wbs-mxl-birth-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d.to_string_lossy().into_owned()
    }

    #[test]
    fn no_files_until_birth_and_writes_before_birth_are_dropped() {
        let b = base("want");
        let f = MxlFlow::new(&b, "dom", "wbs-flow-test", "TEST", 48000, 2, 4800, 256, "generator");
        assert!(!f.is_born());
        assert!(!Path::new(&f.data_path).exists() && !Path::new(&f.definition_path).exists(), "no files before birth");
        // Unborn: the head moves (readers see audio come), the samples are dropped.
        f.set_clock_locked(false);
        write_planar(&f, &[vec![0.5; 100], vec![-0.5; 100]]);
        assert_eq!(f.write_head(), 100);
        assert_eq!(f.header().channel_count, 2, "the private header shows the format");
        assert!(f.read_planar(0, 100).iter().all(|c| c.iter().all(|&v| v == 0.0)), "writes before birth are dropped");
        // The read was a want: the flow is born, with its files.
        assert!(f.is_born());
        assert!(Path::new(&f.data_path).exists() && Path::new(&f.definition_path).exists());
        assert_eq!(fs::metadata(&f.data_path).unwrap().len(), 2 * 4800 * 4);
        write_planar(&f, &[vec![0.25; 50], vec![-0.25; 50]]);
        let p = f.read_planar(100, 50);
        assert!(p[0].iter().all(|&v| v == 0.25) && p[1].iter().all(|&v| v == -0.25), "writes after birth stay");
        let _ = fs::remove_dir_all(&b);
    }

    /// A look for the facts asks no writer for a ring; a reader's look does. Why: Ward-Beck-Audio-Tap#38.
    #[test]
    fn facts_want_no_ring() {
        static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());
        provide_remote_birth(|id| ASKED.lock().unwrap().push(id.to_string()));
        assert_eq!(facts_only(|| { want_remote("wbs-facts"); 7 }), 7);
        want_remote("wbs-read");
        let t = std::time::Instant::now();
        while ASKED.lock().unwrap().is_empty() && t.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(*ASKED.lock().unwrap(), ["wbs-read"]);
    }

    #[test]
    fn an_unborn_flow_deletes_the_last_runs_files() {
        let b = base("stale");
        let old = MxlFlow::new(&b, "dom", "wbs-flow-old", "OLD", 48000, 1, 480, 256, "generator");
        old.birth();
        assert!(Path::new(&old.data_path).exists());
        drop(old);
        let f = MxlFlow::new(&b, "dom", "wbs-flow-old", "OLD", 48000, 1, 480, 256, "generator");
        assert!(!Path::new(&f.data_path).exists() && !Path::new(&f.flow_dir).exists(), "the last run's ring is gone");
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn the_house_timecode_is_born_at_once() {
        let b = base("ltc");
        let f = MxlFlow::new(&b, "dom", "wbs-ltc-test", "LTC", 48000, 1, 480, 256, "generator");
        assert!(f.is_born() && Path::new(&f.data_path).exists());
        let _ = fs::remove_dir_all(&b);
    }
}
