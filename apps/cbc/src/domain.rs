// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL domain and the clip of the CBC test stack, made before POWER starts the containers (Tap #11).
//!
//! - The domain: `/dev/shm/mxl/domain_1` with `domain_def.json`, and `/dev/shm/mxl/domain-wbs-test-signals`. The
//!   compose file binds both folders into the containers. /dev/shm is empty after each boot.
//! - The clip: the file player plays `mxl-hands-on/docker/exercise-4/data/Clips/sizzle.ts`. The Tap copies it from
//!   the mxl-hands-on submodule when it is there. In an installed Tap (the `lab/` folder of the package) the Tap fetches
//!   it once from the cbcrc/mxl-hands-on repository (89 MB: too big for the package).
//!
//! Why a separate file: the files that the containers need are one job, apart from the docker commands (stack.rs).
//! start-mxl-demo.sh does the same steps when it runs without the Tap.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// The domain_def.json of exercise 4 (mxl-hands-on/docker/exercise-4/domain_def.json).
/// Why: an installed `lab/` folder may not have the file; the domain is the same in all copies.
const DOMAIN_DEF: &str = r#"{
    "id":"61ef9b5c-98c1-4f98-9def-1d61ee9a4fdb",
    "label":"exercise-4",
    "description":"mxl-domain-hands-on-exercise-4"
}
"#;
/// The folder of exercise 4 in the stack folder. Why: the compose file binds its Clips folder.
const EX4: &str = "mxl-hands-on/docker/exercise-4";
/// The clip in the mxl-hands-on repository, at the commit of the submodule. Why: an installed Tap fetches it.
const CLIP_URL: &str = "https://raw.githubusercontent.com/cbcrc/mxl-hands-on/e437053d3e6c067f8538917f3b163b7588563042/build-images/sizzle.ts";

/// Makes the MXL domain under `shm` (`/dev/shm` on the machine): domain_1 with its domain_def.json, and
/// domain-wbs-test-signals. It uses the domain_def.json of `dir` when there is one.
///
/// Why: the compose file binds these folders, and docker refuses a bind of a folder that is not there.
pub fn make(dir: &Path, shm: &Path) -> Result<(), String> {
    let mxl = shm.join("mxl");
    let d1 = mxl.join("domain_1");
    for d in [&d1, &mxl.join("domain-wbs-test-signals"), &dir.join(EX4).join("data/Clips")] {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let def = std::fs::read_to_string(dir.join(EX4).join("domain_def.json")).unwrap_or_else(|_| DOMAIN_DEF.into());
    let f = d1.join("domain_def.json");
    std::fs::write(&f, def).map_err(|e| format!("{}: {e}", f.display()))
}

/// Gives the clip file of the file player in the stack folder `dir`. Why: clip() and the tests use it.
pub fn clip_path(dir: &Path) -> PathBuf {
    dir.join(EX4).join("data/Clips/sizzle.ts")
}

/// Puts the clip in place when it is missing: a copy from the submodule, else a download (logged with `say`).
/// A failed download is logged and passes: the other applications run with no clip.
///
/// Why: the file player needs the clip; the package does not carry it (decision of Tap #11: fetch on first POWER).
pub fn clip(dir: &Path, say: &dyn Fn(String)) {
    let to = clip_path(dir);
    if to.is_file() {
        return;
    }
    let from = dir.join("mxl-hands-on/build-images/sizzle.ts");
    if from.is_file() {
        say("Copying demo sizzle clip...".into());
        if let Err(e) = std::fs::copy(&from, &to) {
            say(format!("clip not copied: {e}"));
        }
        return;
    }
    say(format!("Fetching the demo clip (89 MB) from {CLIP_URL}"));
    match fetch(CLIP_URL, &to) {
        Ok(n) => say(format!("clip fetched: {} MB", n / 1_000_000)),
        Err(e) => say(format!("clip not fetched ({e}): the file player has no clip")),
    }
}

/// Downloads `url` to `to` through `<to>.part`, then a rename. Gives the size.
/// Why: a broken download must not leave half a clip that looks whole.
fn fetch(url: &str, to: &Path) -> Result<u64, String> {
    let part = to.with_extension("ts.part");
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(1800)).build();
    let resp = agent.get(url).call().map_err(|e| crate::error_str(&e))?;
    let mut f = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    let n = std::io::copy(&mut resp.into_reader(), &mut f).map_err(|e| e.to_string());
    let n = n.and_then(|n| std::fs::rename(&part, to).map(|_| n).map_err(|e| e.to_string()));
    if n.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_made_with_the_builtin_def() {
        let t = std::env::temp_dir().join(format!("wbs-cbc-domain-{}", std::process::id()));
        let (dir, shm) = (t.join("lab"), t.join("shm"));
        make(&dir, &shm).unwrap();
        assert_eq!(std::fs::read_to_string(shm.join("mxl/domain_1/domain_def.json")).unwrap(), DOMAIN_DEF);
        assert!(shm.join("mxl/domain-wbs-test-signals").is_dir());
        assert!(clip_path(&dir).parent().unwrap().is_dir(), "the Clips folder that compose binds");
        // The submodule's file wins over the built-in one.
        std::fs::write(dir.join(EX4).join("domain_def.json"), "{}").unwrap();
        make(&dir, &shm).unwrap();
        assert_eq!(std::fs::read_to_string(shm.join("mxl/domain_1/domain_def.json")).unwrap(), "{}");
        // The clip comes from the submodule when it is there (no download).
        std::fs::create_dir_all(dir.join("mxl-hands-on/build-images")).unwrap();
        std::fs::write(dir.join("mxl-hands-on/build-images/sizzle.ts"), "ts").unwrap();
        clip(&dir, &|_| {});
        assert_eq!(std::fs::read_to_string(clip_path(&dir)).unwrap(), "ts");
        let _ = std::fs::remove_dir_all(&t);
    }
}
