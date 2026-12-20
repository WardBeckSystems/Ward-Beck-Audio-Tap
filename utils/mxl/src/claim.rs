// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The owner of a flow: one flow has one writer. A flow_def.json names the process that writes the flow (`writer`), and
//! a second Tap (or a test beside it) that makes the same flow is refused while that process runs.
//!
//! Why: two writers of one flow silently broke both. The second one deleted the ring, the first one wrote on into the
//! deleted file, and its readers held a ring that stood still until the Tap started again (Ward-Beck-Audio-Tap#64).
//!
//! The rules:
//! - Free: no flow_def.json, no `writer` in it (an older Tap), or a writer that ended. The kernel's start time goes with
//!   the process id, so a crashed writer's flow is free at once, also when another program has its process id now.
//! - Free: the same Tap. In a Tap split in processes (docs/PROCESSES.md) the supervisor gives its process id to each child
//!   (WBS_RACK_PARENT). A rolling upgrade starts the new process before it stops the old one, and the new one takes the
//!   flows. A child whose supervisor ended is on its way out: its flows are free too.
//! - Else the flow is refused: it stays unborn (it writes no file, its audio is dropped), the log names the owner, and
//!   each second the next write or read asks again. Thus it takes the flow over when the owner ends.
//!
//! Only Linux gives the start time of a process here (/proc); elsewhere every flow is free, as before.
//!
//! Why a separate file: who may write is one question; birth.rs and flow.rs ask it before they touch a file.

use super::*;

/// A process that writes flows: its process id, its start time (clock ticks after the boot) and the process id of its Tap (the
/// supervisor, or itself). Why: the process id alone can belong to another program later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Writer {
    pub pid: u32,
    start: u64,
    tap: u32,
}

/// Gives the start time of `pid`, or None when no such process runs (a zombie does not). Why: see `Writer`.
fn start_of(pid: u32) -> Option<u64> {
    let s = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // "<pid> (<name>) <state> <ppid> …": the name can hold any character, so count from its last ')'.
    let mut f = s.rsplit_once(')')?.1.split_whitespace();
    let state = f.next()?;
    if matches!(state, "Z" | "X") {
        return None;
    }
    f.nth(18)?.parse().ok()
}

impl Writer {
    /// Gives this process as a writer. None where /proc does not tell its start time. Why: `claim` writes it.
    fn me() -> Option<Writer> {
        static ME: OnceLock<Option<Writer>> = OnceLock::new();
        *ME.get_or_init(|| {
            let pid = std::process::id();
            let tap = std::env::var("WBS_RACK_PARENT").ok().and_then(|p| p.trim().parse().ok()).unwrap_or(pid);
            Some(Writer { pid, start: start_of(pid)?, tap })
        })
    }

    /// Reads the writer from a flow_def.json. Why: `owner` asks if it still runs.
    fn of(def: &Value) -> Option<Writer> {
        let n = |k: &str| def["writer"][k].as_u64();
        Some(Writer { pid: n("pid")? as u32, start: n("start")?, tap: n("tap")? as u32 })
    }

    /// Tells if this process may not take the flow of `self`. Why: the rules of the file comment.
    fn bars(&self, me: &Writer) -> bool {
        self.pid != me.pid && self.tap != me.tap && start_of(self.pid) == Some(self.start) && start_of(self.tap).is_some()
    }
}

/// Puts this process into the flow definition `def` as the flow's writer. Why: another Tap reads it there.
pub(crate) fn claim(def: &mut Value) {
    if let Some(w) = Writer::me() {
        def["writer"] = json!({"pid": w.pid, "start": w.start, "tap": w.tap});
    }
}

/// Gives the live writer of another Tap that has the flow with the flow_def.json `def_path`, or None: the flow is free.
/// Why: a flow's files are made, replaced or deleted only when it is free.
pub(crate) fn owner(def_path: &str) -> Option<Writer> {
    let w = Writer::of(&read_json_file(Path::new(def_path))?)?;
    w.bars(&Writer::me()?).then_some(w)
}

/// Tells if the writer named in the flow_def.json at `def_path` still runs (any Tap, this one too). False with no
/// file, no `writer` in it, or a writer that ended. Why: a running writer maps its ring, so the sweep keeps the flow
/// (sweep.rs), also when it writes nothing and holds no lock (a Tap older than the lock).
pub(crate) fn writer_runs(def_path: &Path) -> bool {
    read_json_file(def_path).and_then(|d| Writer::of(&d)).is_some_and(|w| start_of(w.pid) == Some(w.start))
}

/// The time between two questions of a refused flow. Why: the audio threads ask at each write.
const ASK_AGAIN_NS: u64 = 1_000_000_000;

impl MxlFlow {
    /// Tells if this flow may have its files now; a refusal is logged one time with the owner's process id, and the next
    /// question reads the file again only after a second. Why: `birth` and `new` call it before they touch a file.
    pub(crate) fn may_have_files(&self) -> bool {
        let (next, now) = (self.refused_until.load(Ordering::Relaxed), current_tai_ns());
        // A clock that was set back must not hold the question for long.
        if next > now && next - now <= ASK_AGAIN_NS {
            return false;
        }
        let Some(w) = owner(&self.definition_path) else {
            if self.refused_until.swap(0, Ordering::Relaxed) != 0 {
                wbs_log::info("mxl", &format!("{}: its other writer ended; this Tap writes it now", self.flow_id));
            }
            return true;
        };
        if self.refused_until.swap(now + ASK_AGAIN_NS, Ordering::Relaxed) == 0 {
            wbs_log::error("mxl", &format!("{}: refused, the process {} of another Tap writes it ({}); this Tap writes it when that one ends", self.flow_id, w.pid, self.flow_dir));
        }
        false
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};

    fn base(name: &str) -> String {
        let d = std::env::temp_dir().join(format!("wbs-mxl-claim-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d.to_string_lossy().into_owned()
    }

    fn flow(b: &str) -> MxlFlow {
        let f = MxlFlow::new(b, "dom", "wbs-flow-one", "ONE", 48000, 1, 480, 256, "generator");
        f.set_clock_locked(false);
        f
    }

    /// The other Tap: this test program again, which writes the flow 0.75 until it is killed.
    struct Other(Child);
    impl Drop for Other {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn other(b: &str, parent: Option<u32>) -> Other {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "claim::tests::the_other_writer", "--ignored"]).env("CLAIM_TEST_BASE", b).stdout(Stdio::null()).stderr(Stdio::null());
        if let Some(p) = parent {
            c.env("WBS_RACK_PARENT", p.to_string());
        }
        let o = Other(c.spawn().unwrap());
        let t = std::time::Instant::now();
        while !Path::new(b).join("ready").exists() {
            assert!(t.elapsed().as_secs() < 20, "the other writer starts");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        o
    }

    /// Not a test: the process that `other` starts. Why: an owner must be a real process that can crash.
    #[test]
    #[ignore]
    fn the_other_writer() {
        let Ok(b) = std::env::var("CLAIM_TEST_BASE") else { return };
        let f = flow(&b);
        f.birth();
        write_planar(&f, &[vec![0.75; 480]]);
        fs::write(Path::new(&b).join("ready"), "").unwrap();
        std::thread::sleep(std::time::Duration::from_secs(60));
    }

    fn data(f: &MxlFlow) -> (u64, Vec<u8>) {
        use std::os::unix::fs::MetadataExt;
        (fs::metadata(&f.data_path).unwrap().ino(), fs::read(&f.data_path).unwrap())
    }

    #[test]
    fn a_second_writer_is_refused_until_the_first_one_ends() {
        let b = base("refused");
        let mut o = other(&b, None);
        let pid = o.0.id();
        // A new flow, its want and its writes leave the other one's files alone.
        let f = flow(&b);
        let before = data(&f);
        assert_eq!(before.1[..4], 0.75f32.to_le_bytes());
        f.birth();
        write_planar(&f, &[vec![0.1; 480]]);
        assert!(!f.is_born());
        assert_eq!(data(&f), before, "the live flow is untouched");
        assert_eq!(read_json_file(Path::new(&f.definition_path)).unwrap()["writer"]["pid"], pid);
        let (_, log) = wbs_log::tail_since(0, 1000);
        assert!(log.iter().any(|l| l.contains("wbs-flow-one: refused") && l.contains(&format!("process {pid} "))), "the log names the owner: {log:?}");

        // The owner crashes: a new writer has the flow at once, and the refused one after a second.
        o.0.kill().unwrap();
        let _ = o.0.wait();
        assert!(owner(&f.definition_path).is_none());
        std::thread::sleep(std::time::Duration::from_millis(1050));
        write_planar(&f, &[vec![0.1; 480]]);
        assert!(f.is_born(), "the refused writer takes the flow over");
        assert_eq!(read_json_file(Path::new(&f.definition_path)).unwrap()["writer"]["pid"], std::process::id());
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn a_crashed_writers_flow_is_taken_over_at_once() {
        let b = base("crash");
        let mut o = other(&b, None);
        // Killed, but not yet waited for (a zombie): it writes no more.
        o.0.kill().unwrap();
        let t = std::time::Instant::now();
        while start_of(o.0.id()).is_some() && t.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let f = flow(&b);
        f.birth();
        assert!(f.is_born());
        assert!(data(&f).1.iter().all(|&x| x == 0), "a fresh ring, not the last run's");
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn the_same_tap_hands_a_flow_over() {
        let b = base("roll");
        // The old process of this Tap still runs (a rolling upgrade): this one takes the flow.
        let _o = other(&b, Some(std::process::id()));
        let f = flow(&b);
        f.birth();
        assert!(f.is_born());
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn a_child_without_its_supervisor_does_not_hold_a_flow() {
        let me = Writer::me().unwrap();
        let mut gone = Command::new("true").spawn().unwrap();
        gone.wait().unwrap();
        let live = Command::new("sleep").arg("30").spawn().map(Other).unwrap();
        let pid = live.0.id();
        let w = Writer { pid, start: start_of(pid).unwrap(), tap: pid };
        assert!(w.bars(&me));
        assert!(!Writer { tap: gone.id(), ..w }.bars(&me), "its supervisor ended");
        assert!(!Writer { start: w.start + 1, ..w }.bars(&me), "another program has the PID now");
    }
}
