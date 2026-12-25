// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The readers of a flow that this Tap writes: the samples, the header and the watch of the commits.
//!
//! Why a separate file: reading is a different job from writing (write.rs). Users: the modules that read an engine
//! flow, view.rs and apps/mxl.

use super::*;

impl MxlFlow {
    /// Reads `count` frames of channel `channel` from frame `start` through the PROT_READ map. The read continues at the
    /// start of the ring after its end.
    ///
    /// Why: the meters, the snapshots and `read_planar` read one channel at a time.
    #[doc(hidden)]
    pub fn read_channel(&self, maps: &Maps, channel: usize, start: usize, count: usize) -> Vec<f32> {
        let mut out = Vec::new();
        self.read_channel_into(maps, channel, start, count, &mut out);
        out
    }

    /// Reads like `read_channel`, into `out` (its length becomes `count`). It does not allocate once `out` has the
    /// capacity.
    ///
    /// Why: an audio loop keeps one buffer for each channel and reads into it each pass (docs/ELASTIC-DSP.md R4).
    #[doc(hidden)]
    pub fn read_channel_into(&self, maps: &Maps, channel: usize, start: usize, count: usize, out: &mut Vec<f32>) {
        out.clear();
        out.resize(count, 0.0);
        if !self.is_born() {
            return;
        }
        let ring_length = self.buffer_length;
        let base = channel * ring_length * 4;
        let mut position = start % ring_length.max(1);
        let mut at = 0usize;
        while at < count {
            let take = (count - at).min(ring_length - position);
            for (frame_index, sample) in out[at..at + take].iter_mut().enumerate() {
                // The ring is Float32 LE (little-endian); a read of 4 bytes needs no alignment.
                let bytes = unsafe {
                    std::ptr::read_unaligned(maps.data_reader.add(base + (position + frame_index) * 4) as *const [u8; 4])
                };
                *sample = f32::from_le_bytes(bytes);
            }
            at += take;
            position = 0;
        }
    }

    /// Appends `count` frames of channel `channel` from frame `start`, as raw Float32 LE bytes, to `out`.
    ///
    /// Why: a sender that sends the raw bytes does not need to change them to f32 and back.
    #[doc(hidden)]
    pub fn read_raw(&self, maps: &Maps, channel: usize, start: usize, count: usize, out: &mut Vec<u8>) {
        if !self.is_born() {
            out.resize(out.len() + count * 4, 0);
            return;
        }
        let ring_length = self.buffer_length;
        let base = channel * ring_length * 4;
        let mut position = start % ring_length.max(1);
        let mut left = count;
        while left > 0 {
            let take = left.min(ring_length - position);
            let at = out.len();
            out.resize(at + take * 4, 0);
            unsafe {
                std::ptr::copy_nonoverlapping(maps.data_reader.add(base + position * 4), out.as_mut_ptr().add(at), take * 4);
            }
            left -= take;
            position = 0;
        }
    }

    /// Reads the frames [start, start+count) of the ring, one vector for each channel, through the read-only map
    /// (Python: flow._reader_mm slices). `count` is limited to the ring length.
    ///
    /// A read is a want: an unborn flow is born here, and its ring is silent until its writer writes again.
    ///
    /// Why: this is the planar read of every module that reads an engine flow.
    pub fn read_planar(&self, start: usize, count: usize) -> Vec<Vec<f32>> {
        let mut out = Vec::new();
        self.read_planar_into(start, count, &mut out);
        out
    }

    /// Reads like `read_planar`, into `out`: one buffer for each channel, kept from pass to pass. It does not
    /// allocate once the buffers have the capacity.
    ///
    /// Why: the audio loops read every pass; a new vector for each read is allocator jitter that grows with the channel
    /// count (docs/ELASTIC-DSP.md R4, Tap #17).
    pub fn read_planar_into(&self, start: usize, count: usize, out: &mut Vec<Vec<f32>>) {
        self.birth();
        let count = count.min(self.buffer_length);
        let maps = self.maps.read().unwrap();
        out.resize_with(self.channel_count, Vec::new);
        for (channel, channel_buffer) in out.iter_mut().enumerate() {
            self.read_channel_into(&maps, channel, start, count, channel_buffer);
        }
    }

    /// Reads the ring header through the PROT_READ map. Why: the API (Application Programming Interface) and the readers show the writer's state.
    pub fn header(&self) -> RingHeader {
        self.ensure_open();
        let maps = self.maps.read().unwrap();
        let mut header_bytes = [0u8; HEADER_SIZE];
        unsafe { std::ptr::copy_nonoverlapping(maps.header_reader, header_bytes.as_mut_ptr(), HEADER_SIZE) };
        unpack_header(&header_bytes)
    }

    /// Gives the ring header as the JSON (JavaScript Object Notation) object of the Python read_header(). Why: the API keeps the Python form.
    pub fn read_header(&self) -> Value {
        let header = self.header();
        json!({
            "magic": format!("{:#x}", header.magic),
            "version": header.version,
            "write_head": header.write_head,
            "write_seq": header.write_seq,
            "tai_timestamp_ns": header.tai_timestamp_ns,
            "overrun_count": header.overrun_count,
            "underrun_count": header.underrun_count,
            "quantum": header.quantum,
            "sample_rate": header.sample_rate,
            "channel_count": header.channel_count,
            "buffer_length": header.buffer_length,
        })
    }

    /// Gives a watch of this flow's commits, or None while the flow is unborn (it has no ring.header file yet).
    ///
    /// Why: a reader of an engine flow waits for its commits as a reader in another process does.
    pub fn watch(&self) -> Option<CommitWatch> {
        if self.is_born() { CommitWatch::open(Path::new(&self.files.header_path)) } else { None }
    }
}
