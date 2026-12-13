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
/// A writer's unit test writes and then reads back, so its ring must exist before the first write.
pub fn rings_eager() -> bool {
    static EAGER: OnceLock<bool> = OnceLock::new();
    *EAGER.get_or_init(|| {
        (cfg!(feature = "unlocked-clock") && !cfg!(test)) || std::env::var("WBS_RINGS_EAGER").is_ok_and(|v| v.trim() == "1")
    })
}

impl MxlFlow {
    /// Gives true when the flow has its files and its shared-memory maps.
    ///
    /// Why: the read and write paths drop or zero the audio of an unborn flow, and the lists show the state.
    pub fn is_born(&self) -> bool {
        self.born.load(Ordering::Acquire)
    }

    /// Makes the flow's files and maps now, if it has none (and opens it again if it was closed). A second call
    /// does nothing more. When shared memory is not available, the flow uses private memory and logs a message.
    ///
    /// Why: a want (a read, a page, a transmitter) calls it, so that only the flows that are used take /dev/shm.
    pub fn birth(&self) {
        if self.is_born() {
            self.ensure_open();
            return;
        }
        let mut maps = self.maps.write().unwrap();
        if self.born.load(Ordering::Acquire) {
            return;
        }
        *maps = match self.init_files() {
            Ok(m) => m,
            Err(e) => {
                eprintln!("[MXL] {}: shared memory unavailable ({}); using private memory", self.flow_dir, e);
                Maps::anon(self.data_size)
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
        for p in [&self.data_path, &format!("{}.new", self.data_path), &self.header_path, &self.def_path] {
            let _ = fs::remove_file(p);
        }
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
        assert!(!Path::new(&f.data_path).exists() && !Path::new(&f.def_path).exists(), "no files before birth");
        // Unborn: the head moves (readers see audio come), the samples are dropped.
        f.set_clock_locked(false);
        write_planar(&f, &[vec![0.5; 100], vec![-0.5; 100]]);
        assert_eq!(f.write_head(), 100);
        assert_eq!(f.header().channel_count, 2, "the private header shows the format");
        assert!(f.read_planar(0, 100).iter().all(|c| c.iter().all(|&v| v == 0.0)), "writes before birth are dropped");
        // The read was a want: the flow is born, with its files.
        assert!(f.is_born());
        assert!(Path::new(&f.data_path).exists() && Path::new(&f.def_path).exists());
        assert_eq!(fs::metadata(&f.data_path).unwrap().len(), 2 * 4800 * 4);
        write_planar(&f, &[vec![0.25; 50], vec![-0.25; 50]]);
        let p = f.read_planar(100, 50);
        assert!(p[0].iter().all(|&v| v == 0.25) && p[1].iter().all(|&v| v == -0.25), "writes after birth stay");
        let _ = fs::remove_dir_all(&b);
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
