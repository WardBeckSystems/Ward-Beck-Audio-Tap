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
    dir: PathBuf,
    map: MmapMut,
    flows: usize,
    spectra: usize,
}

/// Escapes a string for JSON. Why: the worker writes flows.json without a JSON crate.
fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

impl Out {
    /// Makes a new ring for `flows` (the first `spectra` with a spectrum) as generation `gen`: flows.json first,
    /// then the ring file, renamed into place whole. Why: a reader never sees a half-made file.
    pub fn create(dir: &Path, flows: &[&Flow], spectra: usize, gen: u64, rate: u32, name: &str, gpu: bool) -> std::io::Result<Out> {
        fs::create_dir_all(dir)?;
        let list: Vec<String> = flows
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let sp = if i < spectra { i.to_string() } else { "null".into() };
                format!(
                    "{{\"id\":\"{}\",\"domain\":\"{}\",\"channels\":{},\"rate\":{},\"spectrum\":{}}}",
                    esc(&f.id),
                    esc(&f.domain),
                    f.channels,
                    f.rate,
                    sp
                )
            })
            .collect();
        let tmp = dir.join("flows.json.tmp");
        fs::write(&tmp, format!("{{\"gen\":{gen},\"flows\":[{}]}}\n", list.join(",")))?;
        fs::rename(&tmp, dir.join("flows.json"))?;
        let tmp = dir.join("spectrolith.ring.tmp");
        let f = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&tmp)?;
        f.set_len(file_bytes(flows.len(), spectra) as u64)?;
        let mut map = unsafe { MmapMut::map_mut(&f)? };
        let put32 = |m: &mut MmapMut, o: usize, v: u32| m[o..o + 4].copy_from_slice(&v.to_le_bytes());
        put32(&mut map, H_MAGIC, MAGIC);
        put32(&mut map, H_VERSION, VERSION);
        put32(&mut map, H_FLOWS, flows.len() as u32);
        put32(&mut map, H_SPECTRA, spectra as u32);
        put32(&mut map, H_BINS, BINS as u32);
        put32(&mut map, H_SLOTS, SLOTS as u32);
        put32(&mut map, H_GRAIN_US, 20_000);
        put32(&mut map, H_BACKEND, gpu as u32);
        put32(&mut map, H_RATE, rate);
        put32(&mut map, H_RECORD, RECORD as u32);
        map[H_GEN..H_GEN + 8].copy_from_slice(&gen.to_le_bytes());
        let nb = name.as_bytes();
        let nb = &nb[..nb.len().min(127)];
        map[H_NAME..H_NAME + nb.len()].copy_from_slice(nb);
        fs::rename(&tmp, dir.join("spectrolith.ring"))?;
        Ok(Out { dir: dir.into(), map, flows: flows.len(), spectra })
    }

    /// Sets a u64 of the header.
    pub fn set(&mut self, o: usize, v: u64) {
        self.map[o..o + 8].copy_from_slice(&v.to_le_bytes());
    }

    /// Writes grain `seq`: the flows' records (RECORD f32 each) and the spectra (BINS f32 each), then the slot's seq,
    /// then the header's seq. Why: the order lets a reader check that the slot it copied is whole.
    pub fn write(&mut self, seq: u64, tai: u64, records: &[f32], spectra: &[f32]) {
        let at = slot_at((seq % SLOTS as u64) as usize, self.flows, self.spectra);
        self.map[at..at + 8].copy_from_slice(&0u64.to_le_bytes());
        self.map[at + 8..at + 16].copy_from_slice(&tai.to_le_bytes());
        let r: &[u8] = unsafe { std::slice::from_raw_parts(records.as_ptr() as *const u8, records.len() * 4) };
        self.map[at + 16..at + 16 + r.len()].copy_from_slice(r);
        let s: &[u8] = unsafe { std::slice::from_raw_parts(spectra.as_ptr() as *const u8, spectra.len() * 4) };
        let o = at + 16 + self.flows * RECORD * 4;
        self.map[o..o + s.len()].copy_from_slice(s);
        std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
        self.map[at..at + 8].copy_from_slice(&seq.to_le_bytes());
        std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
        self.set(H_SEQ, seq);
    }

    /// The folder. Why: the log names it.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}
