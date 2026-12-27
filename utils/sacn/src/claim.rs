// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Which universes a source of this computer sends, as a small file in a folder that the sources share.
//!
//! Why: two sources of one Tap can be given the same universe, and a lighting desk then merges them. The sources can run
//! in different processes, so one cannot ask the other in memory. A source writes its claim while it sends; another
//! reads it and keeps off. A claim that is not written again goes stale, so a process that died holds nothing.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// How long a claim holds after it was last written.
pub const CLAIM_LIFETIME: Duration = Duration::from_secs(5);
/// How often an unchanged claim is written again.
const REFRESH: Duration = Duration::from_secs(1);

/// Gives the file of the claim of `source`.
fn claim_path(folder: &Path, source: &str) -> PathBuf {
    folder.join(format!("sacn-universes-{source}.txt"))
}

/// The claim of one source. Why a value: it writes only when the universes change or the refresh is due, and it takes
/// the file away when the source stops.
pub struct Claim {
    path: PathBuf,
    written: Option<(String, Instant)>,
}

impl Claim {
    /// Makes the claim of `source` in `folder`; nothing is written yet.
    pub fn new(folder: &Path, source: &str) -> Claim {
        Claim { path: claim_path(folder, source), written: None }
    }

    /// Says that `universes` are sent now. A write error is ignored.
    pub fn hold(&mut self, universes: &[u16], now: Instant) {
        let text = universes.iter().map(u16::to_string).collect::<Vec<_>>().join(" ");
        if self.written.as_ref().is_some_and(|(last, at)| *last == text && now.duration_since(*at) < REFRESH) {
            return;
        }
        // written beside, then renamed: a reader never sees half a claim
        let beside = self.path.with_extension("new");
        if std::fs::write(&beside, &text).and_then(|()| std::fs::rename(&beside, &self.path)).is_ok() {
            self.written = Some((text, now));
        }
    }

    /// Takes the claim away. A claim that this process never wrote is left alone.
    pub fn release(&mut self) {
        if self.written.take().is_some() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Gives the universes that `source` claims in `folder`: none when it has no claim, or a stale one.
pub fn claimed(folder: &Path, source: &str) -> BTreeSet<u16> {
    let path = claim_path(folder, source);
    let age = std::fs::metadata(&path).and_then(|metadata| metadata.modified()).ok().and_then(|modified| SystemTime::now().duration_since(modified).ok());
    if age.is_some_and(|age| age >= CLAIM_LIFETIME) {
        return BTreeSet::new();
    }
    std::fs::read_to_string(&path).map(|text| text.split_whitespace().filter_map(|word| word.parse().ok()).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A held claim is read by another; a released or a stale one is not.
    #[test]
    fn claims_hold_and_go() {
        let folder = std::env::temp_dir().join(format!("wbs-sacn-claim-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut claim = Claim::new(&folder, "lighting");
        assert!(claimed(&folder, "lighting").is_empty());
        claim.hold(&[101, 102], Instant::now());
        assert_eq!(claimed(&folder, "lighting"), BTreeSet::from([101, 102]));
        assert!(claimed(&folder, "meters").is_empty());
        let old = SystemTime::now() - CLAIM_LIFETIME * 2;
        std::fs::File::options().write(true).open(claim_path(&folder, "lighting")).unwrap().set_modified(old).unwrap();
        assert!(claimed(&folder, "lighting").is_empty(), "stale");
        claim.release();
        assert!(!claim_path(&folder, "lighting").exists());
        let _ = std::fs::remove_dir_all(&folder);
    }
}
