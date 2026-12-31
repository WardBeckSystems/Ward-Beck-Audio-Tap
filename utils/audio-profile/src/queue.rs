// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One job at a time, at the lowest priority: in this process by one thread, and on this computer by a lock file.

use crate::measure::{profile_file, profile_file_unless_stopped, Options};
use crate::priority::lower_this_thread;
use crate::report::Profile;
use std::fs::File;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::time::Duration;

/// How long a measurement that has to wait sleeps before it asks again.
const ASK_AGAIN: Duration = Duration::from_millis(200);

/// What a measurement does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    GoOn,
    /// Something else has the disk or the processors now.
    Wait,
    Stop,
}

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

/// Takes the lock, and waits as long as `next` wants. Err: `next` said stop. `Ok(None)`: this folder has no locks.
fn turn(next: &mut dyn FnMut() -> Step) -> Result<Option<File>, ()> {
    loop {
        match next() {
            Step::Stop => return Err(()),
            Step::Wait => {}
            Step::GoOn => {
                let Ok(file) = lock_file() else { return Ok(None) };
                match file.try_lock() {
                    Ok(()) => return Ok(Some(file)),
                    Err(std::fs::TryLockError::Error(_)) => return Ok(None),
                    Err(std::fs::TryLockError::WouldBlock) => {}
                }
            }
        }
        std::thread::sleep(ASK_AGAIN);
    }
}

/// Measures the file at `path` when no other program of this user measures. It asks `next` before it starts and after each
/// second of audio. While it waits, another program can measure. None: `next` said stop.
pub fn profile_file_in_turns(path: &Path, options: &Options, next: &mut dyn FnMut() -> Step) -> Result<Option<Profile>, String> {
    let Ok(mut held) = turn(next) else { return Ok(None) };
    let mut may_go_on = || match next() {
        Step::GoOn => true,
        Step::Stop => false,
        Step::Wait => {
            held = None;
            turn(next).map(|lock| held = lock).is_ok()
        }
    };
    profile_file_unless_stopped(path, options, &mut may_go_on)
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
