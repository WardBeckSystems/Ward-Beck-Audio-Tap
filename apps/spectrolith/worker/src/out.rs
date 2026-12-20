// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The writer of the data ring (`spectrolith.ring` + `flows.json`; the layout is apps/spectrolith/src/format.rs).
//!
//! Why: the meters and the spectra go back as a ring in shared memory, as the flows came: the Tap's plugin and a page
//! read the newest slot without a call to the worker.

use crate::format::*;
use crate::rings::Flow;
use memmap2::MmapMut;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

/// The open data ring.
pub struct Out {
    directory: PathBuf,
    map: MmapMut,
    flows: usize,
    spectra: usize,
}

/// Escapes a string for JSON (JavaScript Object Notation). Why: the worker writes flows.json without a JSON crate.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() + 2);
    for character in text.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            c if (c as u32) < 0x20 => escaped.push_str(&format!("\\u{:04x}", c as u32)),
            c => escaped.push(c),
        }
    }
    escaped
}

impl Out {
    /// Makes a new ring for `flows` (the first `spectra` with a spectrum) as generation `generation`: flows.json first,
    /// then the ring file, renamed into place whole. Why: a reader never sees a half-made file.
    pub fn create(directory: &Path, flows: &[&Flow], spectra: usize, generation: u64, rate: u32, name: &str, gpu: bool) -> std::io::Result<Out> {
        fs::create_dir_all(directory)?;
        let list: Vec<String> = flows
            .iter()
            .enumerate()
            .map(|(index, flow)| {
                let spectrum = if index < spectra { index.to_string() } else { "null".into() };
                format!(
                    "{{\"id\":\"{}\",\"domain\":\"{}\",\"channels\":{},\"rate\":{},\"spectrum\":{}}}",
                    escape(&flow.id),
                    escape(&flow.domain),
                    flow.channels,
                    flow.rate,
                    spectrum
                )
            })
            .collect();
        let temporary = directory.join("flows.json.tmp");
        fs::write(&temporary, format!("{{\"gen\":{generation},\"flows\":[{}]}}\n", list.join(",")))?;
        fs::rename(&temporary, directory.join("flows.json"))?;
        let temporary_ring = directory.join("spectrolith.ring.tmp");
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&temporary_ring)?;
        file.set_len(file_bytes(flows.len(), spectra) as u64)?;
        let mut map = unsafe { MmapMut::map_mut(&file)? };
        let put_unsigned_32 = |map_view: &mut MmapMut, offset: usize, value: u32| map_view[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        put_unsigned_32(&mut map, HEADER_MAGIC, MAGIC);
        put_unsigned_32(&mut map, HEADER_VERSION, VERSION);
        put_unsigned_32(&mut map, HEADER_FLOWS, flows.len() as u32);
        put_unsigned_32(&mut map, HEADER_SPECTRA, spectra as u32);
        put_unsigned_32(&mut map, HEADER_BINS, BINS as u32);
        put_unsigned_32(&mut map, HEADER_SLOTS, SLOTS as u32);
        put_unsigned_32(&mut map, HEADER_GRAIN_MICROSECONDS, 20_000);
        put_unsigned_32(&mut map, HEADER_BACKEND, gpu as u32);
        put_unsigned_32(&mut map, HEADER_RATE, rate);
        put_unsigned_32(&mut map, HEADER_RECORD, RECORD as u32);
        map[HEADER_GENERATION..HEADER_GENERATION + 8].copy_from_slice(&generation.to_le_bytes());
        let name_bytes = name.as_bytes();
        let name_bytes_kept = &name_bytes[..name_bytes.len().min(127)];
        map[HEADER_NAME..HEADER_NAME + name_bytes_kept.len()].copy_from_slice(name_bytes_kept);
        fs::rename(&temporary_ring, directory.join("spectrolith.ring"))?;
        Ok(Out { directory: directory.into(), map, flows: flows.len(), spectra })
    }

    /// Sets a u64 of the header.
    pub fn set(&mut self, offset: usize, value: u64) {
        self.map[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    /// Writes grain `sequence`: the flows' records (RECORD f32 each) and the spectra (BINS f32 each), then the slot's sequence,
    /// then the header's sequence. Why: the order lets a reader check that the slot it copied is whole.
    pub fn write(&mut self, sequence: u64, tai: u64, records: &[f32], spectra: &[f32]) {
        let at = slot_at((sequence % SLOTS as u64) as usize, self.flows, self.spectra);
        self.map[at..at + 8].copy_from_slice(&0u64.to_le_bytes());
        self.map[at + 8..at + 16].copy_from_slice(&tai.to_le_bytes());
        let record_bytes: &[u8] = unsafe { std::slice::from_raw_parts(records.as_ptr() as *const u8, records.len() * 4) };
        self.map[at + 16..at + 16 + record_bytes.len()].copy_from_slice(record_bytes);
        let spectrum_bytes: &[u8] = unsafe { std::slice::from_raw_parts(spectra.as_ptr() as *const u8, spectra.len() * 4) };
        let offset = at + 16 + self.flows * RECORD * 4;
        self.map[offset..offset + spectrum_bytes.len()].copy_from_slice(spectrum_bytes);
        std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
        self.map[at..at + 8].copy_from_slice(&sequence.to_le_bytes());
        std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
        self.set(HEADER_SEQUENCE, sequence);
    }

    /// The folder. Why: the log names it.
    pub fn directory(&self) -> &Path {
        &self.directory
    }
}
