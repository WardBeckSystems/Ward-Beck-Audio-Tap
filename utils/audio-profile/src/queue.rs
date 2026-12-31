// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One job at a time, at the lowest priority: in this process by one thread, and on this computer by a lock file.

use crate::measure::{profile_file, Options};
use crate::priority::lower_this_thread;
use crate::report::Profile;
use std::fs::File;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};

/// What the owner of a queue does with each result, on the thread of the queue.
pub type Finished = Box<dyn FnMut(&Path, Result<Profile, String>) + Send>;

/// Opens the lock file that all measuring programs of this user share. The system lets go of the lock when the file closes.
fn lock_file() -> std::io::Result<File> {
    let folder = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|folder| folder.is_dir()).unwrap_or_else(std::env::temp_dir);
    File::options().create(true).append(true).open(folder.join("wbs-audio-profile.lock"))
}

/// Waits until no other program of this user measures, then measures the file at `path`.
///
/// With no lock (a folder that refuses the file) it measures all the same: the lock saves the computer work, it does
/// not make the result right.
pub fn profile_file_alone(path: &Path, options: &Options) -> Result<Profile, String> {
    let held = lock_file().and_then(|file| file.lock().map(|()| file));
    let profile = profile_file(path, options);
    drop(held);
    profile
}

/// A thread that measures the files it is given, one after the other.
pub struct ProfileQueue {
    jobs: Sender<(PathBuf, Options)>,
}

impl ProfileQueue {
    /// Starts the thread. It ends when the queue is dropped and the files it already has are done.
    pub fn start(mut finished: Finished) -> std::io::Result<ProfileQueue> {
        let (jobs, waiting) = channel::<(PathBuf, Options)>();
        std::thread::Builder::new().name("audio-profile".into()).spawn(move || {
            lower_this_thread();
            for (path, options) in waiting {
                // A fault in one file must not stop the files after it.
                let result = catch_unwind(AssertUnwindSafe(|| profile_file_alone(&path, &options)));
                finished(&path, result.unwrap_or_else(|_| Err(format!("{}: the measurement stopped by a fault in the program", path.display()))));
            }
        })?;
        Ok(ProfileQueue { jobs })
    }

    /// Adds a finished recording. It returns at once. An error: the thread has ended.
    pub fn add(&self, path: PathBuf, options: Options) -> Result<(), String> {
        self.jobs.send((path, options)).map_err(|_| "the profile thread has ended".into())
    }
}
