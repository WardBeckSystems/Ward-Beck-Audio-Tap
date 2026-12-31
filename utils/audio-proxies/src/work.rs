// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The work: one queue, one thread at the lowest priority, one recording at a time.
//!
//! A job reads the source two times: first for the peaks and the picture, which are then ready, and then for the listening
//! proxy, which takes much longer. Each time the checksum of the audio is counted and compared with the one that the
//! recorder stored: what was made of other audio is thrown away. A job can be cancelled between two blocks.

use crate::cache::{self, checksum_text, is_apart, peaks_name, Cache, Key, PartWriter, Record, Room};
use crate::expiry::{may_go, Guard};
use crate::listening::{not_possible, ListeningMaker};
use crate::peaks::{file_size, PeakMaker, LEVELS};
use crate::picture::{self, PictureMaker};
use crate::wave::{Source, Witness};
use crate::Settings;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use uuid::Uuid;

/// About how many bytes of audio are read at a time.
const BLOCK_SIZE: usize = 1 << 20;

/// Why a job stopped.
#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    /// The source cannot be used as it is. The same file is not tried again by itself.
    Source(String),
    /// The cache could not be written. It is tried again later.
    Cache(String),
    /// Somebody stopped it. It is not tried again until it is asked for.
    Cancelled,
}

impl Trouble {
    pub fn text(&self) -> String {
        match self {
            Trouble::Source(reason) | Trouble::Cache(reason) => reason.clone(),
            Trouble::Cancelled => "cancelled".into(),
        }
    }
}

impl From<String> for Trouble {
    fn from(reason: String) -> Trouble {
        Trouble::Source(reason)
    }
}

/// Turns an error of a write into the cache into the trouble of the job.
fn not_written(error: std::io::Error) -> Trouble {
    Trouble::Cache(format!("the cache cannot be written: {error}"))
}

/// The running job, as the other threads see it.
#[derive(Default)]
pub struct Progress {
    pub cancelled: AtomicBool,
    /// The bytes of audio that were read, and all that are to be read.
    pub done: AtomicU64,
    pub total: AtomicU64,
}

/// Gives the thread that calls it the lowest priority for the processor and the disk.
///
/// Why: the audio, the recorder and the pages come first. Only Linux gives one thread a priority in this way: on another
/// system the thread has the normal one.
pub fn lower_priority() {
    #[cfg(target_os = "linux")]
    {
        const WHO_THREAD: libc::c_int = 1;
        const IDLE_CLASS: libc::c_int = 3 << 13;
        // SAFETY: two system calls with plain numbers; 0 is the thread that calls. A refusal changes nothing.
        unsafe {
            libc::setpriority(libc::PRIO_PROCESS, 0, 19);
            libc::syscall(libc::SYS_ioprio_set, WHO_THREAD, 0, IDLE_CLASS);
        }
    }
}

/// One job: the source that is read, and where the files go.
pub struct Job<'job> {
    pub cache: &'job Cache,
    pub settings: &'job Settings,
    pub progress: &'job Progress,
    pub guard: &'job Guard,
    /// Tells if somebody reads the proxies of a recording now.
    pub is_read: &'job dyn Fn(Uuid) -> bool,
}

impl Job<'_> {
    /// Makes what the cache does not have yet of the recording at `path`. It gives the key when the source could be read.
    pub fn run(&self, path: &Path) -> Result<Key, Trouble> {
        let source = Source::open(path)?;
        let checksum = source.stored_checksum.clone().ok_or_else(|| Trouble::Source(crate::NOT_FINISHED.into()))?;
        let key = Key { identifier: source.identifier, checksum };
        if !is_apart(&self.cache.folder, path) {
            return Err(Trouble::Cache("the cache folder is beside the recording or around it: choose another folder".into()));
        }
        // Before anything is made: a job that fails afterwards throws away all that has no record.
        if self.still_good(&source, &key).is_none() {
            self.check_replaced(&key, self.cache.has_anything(&key))?;
        }
        self.cache.make_folder(&key).map_err(Trouble::Cache)?;
        let result = self.make(&source, &key);
        if result.is_err() {
            self.cache.delete_unfinished(&key);
        }
        result.map(|()| key)
    }

    /// Gives the record of what the cache has, when it is of the source as it is now.
    fn still_good(&self, source: &Source, key: &Key) -> Option<Record> {
        self.cache.record(key).filter(|record| record.is_of(source) && record.parts.contains_key(cache::PICTURE))
    }

    fn make(&self, source: &Source, key: &Key) -> Result<(), Trouble> {
        let have = self.still_good(source, key);
        let no_listening = not_possible(&source.format);
        let reads = u64::from(have.is_none()) + u64::from(no_listening.is_none());
        self.progress.total.store(reads * source.frames() * source.format.frame_size() as u64, Ordering::Relaxed);
        let mut record = match have {
            Some(record) => record,
            None => {
                // What is there is of another state of the source, or damaged.
                self.cache.delete(key);
                self.cache.make_folder(key).map_err(Trouble::Cache)?;
                let mut record = Record {
                    source: source.witness.clone(),
                    sample_rate: source.format.sample_rate,
                    channels: source.format.channels,
                    frames: source.frames(),
                    parts: Default::default(),
                    bit_rate: self.settings.bit_rate,
                    no_listening: no_listening.clone(),
                };
                self.make_peaks(source, key, &mut record)?;
                self.cache.save_record(key, &record).map_err(not_written)?;
                record
            }
        };
        if no_listening.is_none() && (!record.parts.contains_key(cache::LISTENING) || record.bit_rate != self.settings.bit_rate) {
            self.check_replaced(key, self.cache.has(key, cache::LISTENING))?;
            self.make_listening(source, key, &mut record)?;
            self.cache.save_record(key, &record).map_err(not_written)?;
        }
        Ok(())
    }

    /// Checks that what is there may be replaced. Nothing there: nobody is asked.
    fn check_replaced(&self, key: &Key, is_there: bool) -> Result<(), Trouble> {
        if !is_there {
            return Ok(());
        }
        may_go(self.guard, key.identifier).map_err(|reason| Trouble::Cache(format!("the older proxies are not replaced: {reason}")))
    }

    /// Checks that `needed` bytes fit below the size limit and leave the free space of the disk that is kept.
    fn make_room(&self, key: &Key, needed: u64) -> Result<(), Trouble> {
        // Another recording can only be in work before or after this job: there is one thread.
        let may_go = |other: &Key| self.settings.expire_days.is_some() && !(self.is_read)(other.identifier) && may_go(self.guard, other.identifier).is_ok();
        match self.cache.make_room(key, needed, self.settings.size_limit, may_go) {
            Room::Made => {}
            Room::Never => return Err(Trouble::Cache("the proxies of this recording are larger than the size limit of the cache".into())),
            Room::Full if self.settings.expire_days.is_none() => return Err(Trouble::Cache("the cache is full, and nothing is deleted by itself: set WBS_PROXY_EXPIRE_DAYS, or let the old ones expire".into())),
            Room::Full => return Err(Trouble::Cache("the cache is full, and the rest of it is in use or under a legal hold".into())),
        }
        match cache::free_space(&self.cache.folder) {
            Some(free) if free < needed.saturating_add(self.settings.free_space) => Err(Trouble::Cache("the disk of the cache is almost full".into())),
            _ => Ok(()),
        }
    }

    /// Reads all the audio and gives each block to `take`. Then it checks that this is the audio that was recorded, and
    /// that the file did not change on the way.
    fn read(&self, source: &Source, key: &Key, mut take: impl FnMut(&[u8]) -> std::io::Result<()>) -> Result<(), Trouble> {
        // Whole points of the finest zoom level in each block.
        let points = (BLOCK_SIZE / source.format.frame_size() / LEVELS[0] as usize).max(1);
        let mut checksum = Sha256::new();
        source.read_audio(points * LEVELS[0] as usize, |bytes| {
            if self.progress.cancelled.load(Ordering::Relaxed) {
                return Err(Trouble::Cancelled);
            }
            checksum.update(bytes);
            self.progress.done.fetch_add(bytes.len() as u64, Ordering::Relaxed);
            take(bytes).map_err(not_written)
        })?;
        if checksum_text(checksum) != key.checksum || !source.is_unchanged() {
            return Err(Trouble::Source("the audio is not the audio that was recorded: its checksum is different".into()));
        }
        Ok(())
    }

    /// Makes the peak files and the picture.
    fn make_peaks(&self, source: &Source, key: &Key, record: &mut Record) -> Result<(), Trouble> {
        let (frames, channels) = (source.frames(), source.format.channels);
        self.make_room(key, LEVELS.iter().map(|level| file_size(frames, channels, *level)).sum::<u64>() + picture::largest_size(channels))?;
        let files: Vec<PartWriter> = LEVELS.iter().map(|level| self.cache.create(key, &peaks_name(*level))).collect::<Result<_, _>>().map_err(not_written)?;
        let mut peaks = PeakMaker::new(source.format, frames, files).map_err(not_written)?;
        let mut picture = PictureMaker::new(frames, channels);
        self.read(source, key, |bytes| peaks.add(bytes, |pairs| picture.add(pairs)))?;
        for (file, level) in peaks.finish().map_err(not_written)?.into_iter().zip(LEVELS) {
            self.keep(key, &peaks_name(level), file, record)?;
        }
        let mut file = self.cache.create(key, cache::PICTURE).map_err(not_written)?;
        std::io::Write::write_all(&mut file, &picture.finish()).map_err(not_written)?;
        self.keep(key, cache::PICTURE, file, record)
    }

    /// Makes the listening proxy.
    fn make_listening(&self, source: &Source, key: &Key, record: &mut Record) -> Result<(), Trouble> {
        let bit_rate = self.settings.bit_rate;
        // The bit rate is a mean, and the pages take some: a third more.
        let expected = source.frames() * u64::from(bit_rate) / 8 / u64::from(source.format.sample_rate);
        self.make_room(key, expected + expected / 3 + (1 << 16))?;
        let file = self.cache.create(key, cache::LISTENING).map_err(not_written)?;
        let mut listening = ListeningMaker::new(source.format, bit_rate, &key.identifier, &key.checksum, file).map_err(not_written)?;
        self.read(source, key, |bytes| listening.add(bytes))?;
        let file = listening.finish().map_err(not_written)?;
        record.bit_rate = bit_rate;
        self.keep(key, cache::LISTENING, file, record)
    }

    fn keep(&self, key: &Key, name: &str, file: PartWriter, record: &mut Record) -> Result<(), Trouble> {
        let part = self.cache.keep(key, name, file).map_err(not_written)?;
        record.parts.insert(name.into(), part);
        Ok(())
    }
}

/// Why the last job of a recording stopped, and of which file. Why the file: a changed one is worth another try.
#[derive(Clone, Debug)]
pub struct Failure {
    pub trouble: Trouble,
    pub source: Option<Witness>,
    pub at: std::time::Instant,
}

impl Progress {
    /// Gives how much of the work is done, from 0 to 1.
    pub fn part_done(&self) -> f64 {
        let total = self.total.load(Ordering::Relaxed);
        if total == 0 { 0.0 } else { (self.done.load(Ordering::Relaxed) as f64 / total as f64).min(1.0) }
    }
}
