// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! When a flow last advanced: the one test of a live writer that readers share.
//!
//! Why a separate file: a writer that died leaves its ring behind, full of its last audio. A reader tells it from a
//! live one by a number that moves at each commit; each reader keeps its own time limit (Ward-Beck-Audio-Tap#135).
//! A time stamp alone cannot do it: the libmxl continuous writer moves its head index and sets no write time.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::*;

/// Gives a number that changes each time the writer of another process commits: the write sequence of a Ward-Beck ring,
/// the absolute head index of a libmxl flow. None when the flow is gone.
///
/// Why: the ring position cannot tell it: a writer of whole ring lengths leaves it where it was.
pub fn write_marker(flow: &ExtFlow) -> Option<u64> {
    if !flow.is_native() {
        return flow.write_index();
    }
    let mut header_bytes = [0u8; HEADER_SIZE];
    File::open(flow.dir.join("ring.header")).ok()?.read_exact(&mut header_bytes).ok()?;
    Some(unpack_header(&header_bytes).write_seq)
}

/// The write marker of one flow as one reader saw it, and when it last changed.
///
/// Why: a flow seen for the first time does not count as live: its ring can hold audio of any age. So a reader needs
/// two looks, with a commit between them.
#[derive(Clone, Copy, Debug)]
pub struct WriteWatch {
    marker: u64,
    changed: Option<Instant>,
}

impl WriteWatch {
    /// The first look at a flow.
    pub fn new(marker: u64) -> WriteWatch {
        WriteWatch { marker, changed: None }
    }

    /// Looks again: tells if the marker changed less than `limit` before `now`.
    pub fn live(&mut self, marker: u64, now: Instant, limit: Duration) -> bool {
        if self.marker != marker {
            *self = WriteWatch { marker, changed: Some(now) };
        }
        self.changed.is_some_and(|changed| now.saturating_duration_since(changed) < limit)
    }
}

/// The watch of the head index of one libmxl continuous flow, with its `data` file held open.
///
/// Why: a reader on an audio path looks each millisecond, and must not open a file each time. A writer that made its
/// flow again has a new file, so a flow that stands still is opened again, at most one time each `limit`.
pub struct HeadWatch {
    path: PathBuf,
    file: Option<File>,
    opened: Instant,
    watch: Option<WriteWatch>,
}

impl HeadWatch {
    /// The watch of the flow in `folder`. It looks at nothing yet.
    pub fn new(folder: &Path) -> HeadWatch {
        let path = folder.join("data");
        HeadWatch { file: File::open(&path).ok(), path, opened: Instant::now(), watch: None }
    }

    /// Tells if this watches the flow in `folder`. Why: a flow id can move to another folder.
    pub fn watches(&self, folder: &Path) -> bool {
        self.path.parent() == Some(folder)
    }

    /// One look at the head of the held file.
    fn look(&mut self, now: Instant, limit: Duration) -> bool {
        let mut bytes = [0u8; 8];
        if self.file.as_ref().is_none_or(|file| held::read_at(file, &mut bytes, 0xC8).is_err()) {
            return false;
        }
        let head_index = u64::from_le_bytes(bytes);
        self.watch.get_or_insert_with(|| WriteWatch::new(head_index)).live(head_index, now, limit)
    }

    /// Tells if the head index moved less than `limit` before `now`.
    pub fn live(&mut self, now: Instant, limit: Duration) -> bool {
        if self.look(now, limit) {
            return true;
        }
        if now.saturating_duration_since(self.opened) < limit {
            return false;
        }
        self.opened = now;
        self.file = File::open(&self.path).ok();
        self.look(now, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_millis(500);

    /// A flow is live only while its marker changes: not at first sight, not `LIMIT` after the last change, and again
    /// at the next change.
    #[test]
    fn advance_stop_and_restart() {
        let start = Instant::now();
        let mut watch = WriteWatch::new(7);
        assert!(!watch.live(7, start, LIMIT), "first sight");
        assert!(watch.live(8, start + LIMIT, LIMIT), "it wrote");
        assert!(watch.live(8, start + LIMIT * 3 / 2, LIMIT), "a short pause");
        assert!(!watch.live(8, start + LIMIT * 2, LIMIT), "stopped");
        assert!(watch.live(9, start + LIMIT * 3, LIMIT), "it writes again");
    }

    /// The marker of a Ward-Beck ring of another process moves with each write, also one of a whole ring length. A new
    /// ring that nothing wrote (marker 0) is not live.
    #[test]
    fn a_write_moves_the_marker() {
        let base = std::env::temp_dir().join(format!("wbs-mxl-marker-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let flow = MxlFlow::new(&base.to_string_lossy(), "dom", "wbs-flow-marker", "MARKER", 48000, 1, 4800, 256, "generator");
        flow.set_clock_locked(false);
        flow.birth();
        let external = ExtFlow::native("wbs-flow-marker", "MARKER", "dom", PathBuf::from(flow.flow_dir())).expect("ring.header");
        let before = write_marker(&external).expect("write sequence");
        assert_eq!(before, 0, "nothing wrote yet");
        assert!(!WriteWatch::new(before).live(before, Instant::now(), LIMIT));
        write_planar(&flow, &[vec![0.25; 4800]]);
        assert_eq!(external.write_head(), Some(0), "a whole ring length: the same position");
        assert_ne!(write_marker(&external), Some(before));
        let _ = fs::remove_dir_all(&base);
    }

    /// The head watch of a libmxl flow follows its head, and finds the new file of a flow made again.
    #[test]
    fn a_head_watch_follows_a_flow_made_again() {
        let folder = std::env::temp_dir().join(format!("wbs-mxl-head-watch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let commit = |head_index: u64| {
            let mut data = vec![0u8; 2064];
            data[0xC8..0xD0].copy_from_slice(&head_index.to_le_bytes());
            let next = folder.join("data.next");
            fs::write(&next, data).unwrap();
            fs::rename(next, folder.join("data")).unwrap();
        };
        commit(480);
        let start = Instant::now();
        let mut watch = HeadWatch::new(&folder);
        assert!(watch.watches(&folder));
        assert!(!watch.live(start, LIMIT), "first sight");
        commit(960);
        assert!(watch.live(start + LIMIT * 2, LIMIT), "the new file is opened");
        assert!(!watch.live(start + LIMIT * 4, LIMIT), "stopped");
        let _ = fs::remove_dir_all(&folder);
    }
}
