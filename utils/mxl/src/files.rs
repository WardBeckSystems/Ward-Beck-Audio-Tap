// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The files of a flow (flow_def.json, ring.header, ring.data) and their memory maps.
//!
//! Why a separate file: how the files are made, held and deleted without a fault in a reader is one job. When a flow
//! gets them is in birth.rs, and who may write them is in claim.rs.

use super::*;

/// The memory maps of a flow: the writer maps (read and write) and the reader maps (read only).
///
/// Why: the writer writes through `*_writer`. The readers read through the read-only `*_reader` maps, as other
/// processes do.
#[doc(hidden)]
pub struct Maps {
    pub header_writer: *mut u8,
    pub data_writer: *mut u8,
    pub header_reader: *const u8,
    pub data_reader: *const u8,
    pub _hold: Vec<MapHold>,
}

/// Holds one memory map alive. Why: the raw pointers in `Maps` stay valid while the map is held.
#[allow(dead_code)]
#[doc(hidden)]
pub enum MapHold {
    Writable(MmapMut),
    ReadOnly(Mmap),
    /// The shared lock on ring.header while the maps live. Why: the sweep never removes a held flow (sweep.rs).
    Lock(File),
}

// The maps are shared memory. The code uses them through raw pointers. Access from many threads follows the
// lock-free ring contract (one writer, many readers), exactly as in Python.
unsafe impl Send for Maps {}
unsafe impl Sync for Maps {}

impl Maps {
    /// Makes private anonymous maps of `data_size` bytes. Why: a flow uses them when shared memory is not available.
    #[doc(hidden)]
    pub fn anonymous(data_size: usize) -> Maps {
        let mut header_map = MmapMut::map_anon(HEADER_SIZE).expect("anonymous header map");
        let mut data_map = MmapMut::map_anon(data_size.max(1)).expect("anonymous data map");
        let (header_pointer, data_pointer) = (header_map.as_mut_ptr(), data_map.as_mut_ptr());
        Maps {
            header_writer: header_pointer,
            data_writer: data_pointer,
            header_reader: header_pointer,
            data_reader: data_pointer,
            _hold: vec![MapHold::Writable(header_map), MapHold::Writable(data_map)],
        }
    }
}

/// The paths of a flow's files and the state of those files.
pub(crate) struct FlowFiles {
    pub flow_directory: String,
    pub definition_path: String,
    pub header_path: String,
    pub data_path: String,
    pub data_size: usize,
    /// The flow was closed: its next use makes the maps again.
    pub closed: AtomicBool,
    /// The flow has its files and shared-memory maps (birth.rs). An unborn flow drops the audio that it is given.
    pub born: AtomicBool,
    /// Another live Tap writes this flow: the TAI (International Atomic Time) time (nanoseconds) of the next question (claim.rs). 0 = not refused.
    pub refused_until: AtomicU64,
}

impl FlowFiles {
    /// Gives the files of the flow in `flow_directory`, with a ring of `data_size` bytes. It touches no file.
    pub(crate) fn new(flow_directory: String, data_size: usize) -> FlowFiles {
        FlowFiles {
            definition_path: join(&flow_directory, "flow_def.json"),
            header_path: join(&flow_directory, "ring.header"),
            data_path: join(&flow_directory, "ring.data"),
            flow_directory,
            data_size,
            closed: AtomicBool::new(false),
            born: AtomicBool::new(false),
            refused_until: AtomicU64::new(0),
        }
    }

    /// Gives true when the flow has its files and its shared-memory maps.
    pub(crate) fn is_born(&self) -> bool {
        self.born.load(Ordering::Acquire)
    }

    /// Writes the three files of the flow and gives their maps. `definition` is the flow's flow_def.json object and
    /// `header` the 64 bytes of its ring.header.
    ///
    /// Why: `birth` and `ensure_open` make the files. The files are written so that a live map never gets SIGBUS (the bus error
    /// signal).
    pub(crate) fn create(&self, mut definition: Value, header: [u8; HEADER_SIZE]) -> std::io::Result<Maps> {
        // Step 0: hold ring.header (made when new) for as long as the maps live. Why: the sweep of idle flows
        // (sweep.rs) never removes a flow that a writer or a reader holds.
        let lock = sweep::hold_new(Path::new(&self.header_path));
        fs::create_dir_all(&self.flow_directory)?;
        // Step 1: flow_def.json.
        claim::claim(&mut definition);
        write_json_file(Path::new(&self.definition_path), &definition)?;

        // Step 2: ring.header (64 bytes).
        // Write the header in place. Do not truncate it. A map of this header that is still alive (the flow made
        // again, a reader) gets SIGBUS when the file becomes shorter, even for an instant.
        {
            use std::io::Seek;
            let mut header_file =
                wbs_common::open_options_without_links().read(true).write(true).create(true).truncate(false).open(&self.header_path)?;
            header_file.seek(std::io::SeekFrom::Start(0))?;
            header_file.write_all(&header)?;
        }

        // Step 3: ring.data (channel_count * buffer_length * 4 bytes), not sparse. The file of the right size that is
        // in place now, else a new one; the maps below are of this open file, never of the path again.
        // Why: two writers of one flow at once (two tests of one process, two Taps on one shared memory base) each put their
        // own file in place. A writer that opened the path again after its rename could map the other writer's file
        // of another size, and its first write past that file's end faulted: SIGBUS (Ward-Beck-Audio-Tap#66).
        let in_place = wbs_common::open_options_without_links()
            .read(true)
            .write(true)
            .open(&self.data_path)
            .ok()
            .filter(|file| file.metadata().is_ok_and(|metadata| metadata.len() == self.data_size as u64));
        let data_file = match in_place {
            Some(file) => file,
            None => {
                // Make a new file of the new size and rename it over the old file. The maps of the old file keep their
                // own (unlinked) file. A shorter file in place would give them SIGBUS.
                // The new file's name is this writer's own (process and count). Why: with one `ring.data.new`, a
                // second writer's open truncated the first one's new file after its set_len, and the first mapped it.
                static NEW_FILE_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                let temporary_path = format!(
                    "{}.new.{}-{}",
                    self.data_path,
                    std::process::id(),
                    NEW_FILE_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                );
                let made = (|| -> std::io::Result<File> {
                    let mut new_file = wbs_common::open_options_without_links().read(true).write(true).create_new(true).open(&temporary_path)?;
                    new_file.set_len(self.data_size as u64)?;
                    // Linux reserves the blocks at the start. On other systems, a write of the last byte sets the size.
                    #[cfg(target_os = "linux")]
                    let reserve_result =
                        unsafe { libc::posix_fallocate(new_file.as_raw_fd(), 0, self.data_size as libc::off_t) };
                    #[cfg(not(target_os = "linux"))]
                    let reserve_result = 1;
                    if reserve_result != 0 && self.data_size > 0 {
                        use std::io::Seek;
                        new_file.seek(std::io::SeekFrom::Start(self.data_size as u64 - 1))?;
                        new_file.write_all(&[0u8])?;
                    }
                    fs::rename(&temporary_path, &self.data_path)?;
                    Ok(new_file)
                })();
                if made.is_err() {
                    let _ = fs::remove_file(&temporary_path);
                }
                made?
            }
        };

        // The writer maps. ring.header is written in place and never made shorter, so its path is the same file.
        let header_file = wbs_common::open_options_without_links().read(true).write(true).open(&self.header_path)?;
        let mut header_writer_map = unsafe { memmap2::MmapOptions::new().len(HEADER_SIZE).map_mut(&header_file)? };
        let mut data_writer_map = unsafe { memmap2::MmapOptions::new().len(self.data_size).map_mut(&data_file)? };
        // The reader maps (PROT_READ, the read-only page protection, so that a reader cannot write), of the same open
        // files.
        let header_reader_map = unsafe { memmap2::MmapOptions::new().len(HEADER_SIZE).map(&header_file)? };
        let data_reader_map = unsafe { memmap2::MmapOptions::new().len(self.data_size).map(&data_file)? };
        let (header_writer, data_writer, header_reader, data_reader) = (
            header_writer_map.as_mut_ptr(),
            data_writer_map.as_mut_ptr(),
            header_reader_map.as_ptr(),
            data_reader_map.as_ptr(),
        );
        let mut hold = vec![
            MapHold::Writable(header_writer_map),
            MapHold::Writable(data_writer_map),
            MapHold::ReadOnly(header_reader_map),
            MapHold::ReadOnly(data_reader_map),
        ];
        hold.extend(lock.map(MapHold::Lock));
        Ok(Maps { header_writer, data_writer, header_reader, data_reader, _hold: hold })
    }

    /// Gives the pages of the data maps in `maps` back to the system (see `MxlFlow::release_pages`).
    pub(crate) fn release_pages(&self, maps: &Maps) {
        #[cfg(not(target_os = "linux"))]
        let _ = maps;
        #[cfg(target_os = "linux")]
        {
            if maps._hold.len() < 4 {
                return;
            }
            for data_pointer in [maps.data_writer as *const u8, maps.data_reader] {
                unsafe {
                    libc::madvise(data_pointer as *mut libc::c_void, self.data_size, libc::MADV_DONTNEED);
                }
            }
        }
    }

    /// Deletes the files that an earlier run left in this flow's folder (flow_def.json, ring.header, ring.data),
    /// and the folder when it is then empty. Errors are ignored.
    ///
    /// Why: an unborn flow must not keep the rings of the last run in /dev/shm (1.6 GB on 2026-12-12). External
    /// readers must see only the flows that are born. Maps of these files that are still alive keep their own
    /// (unlinked) files, so they never fault.
    pub(crate) fn remove_stale_files(&self) {
        for path in [&self.data_path, &self.header_path, &self.definition_path] {
            let _ = fs::remove_file(path);
        }
        sweep::remove_new_data(std::path::Path::new(&self.flow_directory));
        let _ = fs::remove_dir(&self.flow_directory);
    }
}
