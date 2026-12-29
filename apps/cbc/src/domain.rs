// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL (Media eXchange Layer) domain and the clip of the CBC (Canadian Broadcasting Corporation) test stack, made
//! before POWER starts the containers (Tap issue 11).
//!
//! - The domain: `/dev/shm/mxl/domain_1` with `domain_def.json`, and `/dev/shm/mxl/domain-wbs-test-signals`. The
//!   compose file binds both folders into the containers. /dev/shm is empty after each boot.
//! - The clip: the file player plays `SUB MODULE - mxl-hands-on/docker/exercise-4/data/Clips/sizzle.ts`. The Tap copies it from
//!   the mxl-hands-on submodule when it is there. In an installed Tap (the `lab/` folder of the package) the Tap fetches
//!   it once from the cbcrc/mxl-hands-on repository (89 megabytes: too big for the package).
//!
//! Why a separate file: the files that the containers need are one job, apart from the docker commands (stack.rs).
//! start-mxl-demo.sh does the same steps when it runs without the Tap.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// The domain_def.json of exercise 4 (mxl-hands-on/docker/exercise-4/domain_def.json).
/// Why: an installed `lab/` folder may not have the file; the domain is the same in all copies.
const DOMAIN_DEFINITION: &str = r#"{
    "id":"61ef9b5c-98c1-4f98-9def-1d61ee9a4fdb",
    "label":"exercise-4",
    "description":"mxl-domain-hands-on-exercise-4"
}
"#;
/// The folder of exercise 4 in the stack folder. Why: the compose file binds its Clips folder.
const EXERCISE_4: &str = "SUB MODULE - mxl-hands-on/docker/exercise-4";
/// The clip in the mxl-hands-on repository, at the commit of the submodule. Why: an installed Tap fetches it.
const CLIP_URL: &str = "https://raw.githubusercontent.com/cbcrc/mxl-hands-on/e437053d3e6c067f8538917f3b163b7588563042/build-images/sizzle.ts";

/// Makes the MXL domain under `shared_memory` (`/dev/shm` on the machine): domain_1 with its domain_def.json, and
/// domain-wbs-test-signals. It uses the domain_def.json of `stack_folder` when there is one.
///
/// Why: the compose file binds these folders, and docker refuses a bind of a folder that is not there.
pub fn make(stack_folder: &Path, shared_memory: &Path) -> Result<(), String> {
    let mxl = shared_memory.join("mxl");
    let domain_1 = mxl.join("domain_1");
    if !wbs_common::claim_private_folder(&mxl) {
        return Err(format!("{}: not this user's own folder", mxl.display()));
    }
    for folder in [&domain_1, &mxl.join("domain-wbs-test-signals"), &stack_folder.join(EXERCISE_4).join("data/Clips")] {
        std::fs::create_dir_all(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    }
    let definition = std::fs::read_to_string(stack_folder.join(EXERCISE_4).join("domain_def.json")).unwrap_or_else(|_| DOMAIN_DEFINITION.into());
    let path = domain_1.join("domain_def.json");
    std::fs::write(&path, definition).map_err(|error| format!("{}: {error}", path.display()))
}

/// Gives the clip file of the file player in the stack folder `stack_folder`. Why: clip() and the tests use it.
pub fn clip_path(stack_folder: &Path) -> PathBuf {
    stack_folder.join(EXERCISE_4).join("data/Clips/sizzle.ts")
}

/// Puts the clip in place when it is missing: a copy from the submodule, else a download (logged with `say`).
/// A failed download is logged and passes: the other applications run with no clip.
///
/// Why: the file player needs the clip; the package does not carry it (decision of Tap issue 11: fetch on first POWER).
pub fn clip(stack_folder: &Path, say: &dyn Fn(String)) {
    let to = clip_path(stack_folder);
    if to.is_file() {
        return;
    }
    let from = stack_folder.join("SUB MODULE - mxl-hands-on/build-images/sizzle.ts");
    if from.is_file() {
        say("Copying demo sizzle clip...".into());
        if let Err(error) = std::fs::copy(&from, &to) {
            say(format!("clip not copied: {error}"));
        }
        return;
    }
    say(format!("Fetching the demo clip (89 MB) from {CLIP_URL}"));
    match fetch(CLIP_URL, &to) {
        Ok(byte_count) => say(format!("clip fetched: {} MB", byte_count / 1_000_000)),
        Err(error) => say(format!("clip not fetched ({error}): the file player has no clip")),
    }
}

/// Downloads `url` to `to` through `<to>.part`, then a rename. Gives the size.
/// Why: a broken download must not leave half a clip that looks whole.
fn fetch(url: &str, to: &Path) -> Result<u64, String> {
    let part = to.with_extension("ts.part");
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(1800)).build();
    let response = agent.get(url).call().map_err(|error| crate::error_text(&error))?;
    let mut file = std::fs::File::create(&part).map_err(|error| format!("{}: {error}", part.display()))?;
    let copied = std::io::copy(&mut response.into_reader(), &mut file).map_err(|error| error.to_string());
    let copied = copied.and_then(|copied| std::fs::rename(&part, to).map(|_| copied).map_err(|error| error.to_string()));
    if copied.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    copied
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_made_with_the_builtin_definition() {
        let scratch = std::env::temp_dir().join(format!("wbs-cbc-domain-{}", std::process::id()));
        let (stack_folder, shared_memory) = (scratch.join("lab"), scratch.join("shm"));
        make(&stack_folder, &shared_memory).unwrap();
        assert_eq!(std::fs::read_to_string(shared_memory.join("mxl/domain_1/domain_def.json")).unwrap(), DOMAIN_DEFINITION);
        assert!(shared_memory.join("mxl/domain-wbs-test-signals").is_dir());
        assert!(clip_path(&stack_folder).parent().unwrap().is_dir(), "the Clips folder that compose binds");
        // The submodule's file wins over the built-in one.
        std::fs::write(stack_folder.join(EXERCISE_4).join("domain_def.json"), "{}").unwrap();
        make(&stack_folder, &shared_memory).unwrap();
        assert_eq!(std::fs::read_to_string(shared_memory.join("mxl/domain_1/domain_def.json")).unwrap(), "{}");
        // The clip comes from the submodule when it is there (no download).
        std::fs::create_dir_all(stack_folder.join("SUB MODULE - mxl-hands-on/build-images")).unwrap();
        std::fs::write(stack_folder.join("SUB MODULE - mxl-hands-on/build-images/sizzle.ts"), "ts").unwrap();
        clip(&stack_folder, &|_| {});
        assert_eq!(std::fs::read_to_string(clip_path(&stack_folder)).unwrap(), "ts");
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[cfg(unix)]
    #[test]
    fn domain_is_not_made_through_a_link() {
        let scratch = std::env::temp_dir().join(format!("wbs-cbc-domain-link-{}", std::process::id()));
        let (elsewhere, shared_memory) = (scratch.join("elsewhere"), scratch.join("shm"));
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::create_dir_all(&shared_memory).unwrap();
        std::os::unix::fs::symlink(&elsewhere, shared_memory.join("mxl")).unwrap();
        assert!(make(&scratch.join("lab"), &shared_memory).is_err());
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0, "nothing was made through the link");
        let _ = std::fs::remove_dir_all(&scratch);
    }
}
