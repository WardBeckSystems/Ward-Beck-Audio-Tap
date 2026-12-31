// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Ogg pages that hold the Opus packets of the listening proxy (RFC (Request for Comments) 3533 and 7845), and a part
//! of such a file by time.
//!
//! Why written here: no crate of the Tap writes Ogg, and pages with whole packets only are little work.

use std::io::{Read, Seek, SeekFrom, Write};

/// The most parts of 255 bytes in one page.
const MOST_PARTS: usize = 255;
/// A new page starts after this many packets of 20 milliseconds: one second. Why: a part by time starts at a page.
const PACKETS_IN_PAGE: usize = 50;
/// The size of a page header before its table of parts.
const PAGE_HEADER: usize = 27;
/// The page flags: the first page of a stream, and the last one.
const FIRST: u8 = 2;
const LAST: u8 = 4;
/// Opus counts time in samples at this rate, whatever the rate of the audio.
pub const TIME_RATE: u64 = 48_000;
/// Where the first page says how many samples a player leaves out at the start. The times of the pages count them.
const DELAY_AT: std::ops::Range<usize> = PAGE_HEADER + 1 + 10..PAGE_HEADER + 1 + 12;

/// Gives the check number of a page: a cyclic redundancy check with the polynomial 0x04C11DB7, highest bit first.
fn check_number(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut entry = 0;
        while entry < 256 {
            let mut value = (entry as u32) << 24;
            let mut bit = 0;
            while bit < 8 {
                value = if value & 0x8000_0000 != 0 { value << 1 ^ 0x04C1_1DB7 } else { value << 1 };
                bit += 1;
            }
            table[entry] = value;
            entry += 1;
        }
        table
    };
    bytes.iter().fold(0, |value, byte| value << 8 ^ TABLE[(value >> 24) as usize ^ usize::from(*byte)])
}

/// Gives `page` the sequence number `sequence` and the check number that goes with it.
fn seal(page: &mut [u8], sequence: u32) {
    page[18..22].copy_from_slice(&sequence.to_le_bytes());
    page[22..26].fill(0);
    let check = check_number(page);
    page[22..26].copy_from_slice(&check.to_le_bytes());
}

/// Writes packets as an Ogg stream.
pub struct PageWriter<Output: Write> {
    output: Output,
    serial: u32,
    sequence: u32,
    /// The table of parts and the packets of the page that is being filled, and how many packets it has.
    parts: Vec<u8>,
    content: Vec<u8>,
    packets: usize,
    /// The time at the end of the newest packet.
    time: u64,
}

impl<Output: Write> PageWriter<Output> {
    pub fn new(output: Output, serial: u32) -> PageWriter<Output> {
        PageWriter { output, serial, sequence: 0, parts: Vec::new(), content: Vec::new(), packets: 0, time: 0 }
    }

    /// Adds a packet that ends at `time`. The two header packets have time 0 and a page each.
    pub fn packet(&mut self, packet: &[u8], time: u64) -> std::io::Result<()> {
        let parts = packet.len() / 255 + 1;
        if self.packets >= PACKETS_IN_PAGE || self.parts.len() + parts > MOST_PARTS || (self.packets > 0 && self.time == 0) {
            self.write_page(0)?;
        }
        self.parts.extend(std::iter::repeat_n(255, parts - 1));
        self.parts.push((packet.len() % 255) as u8);
        self.content.extend(packet);
        self.packets += 1;
        self.time = time;
        Ok(())
    }

    fn write_page(&mut self, flags: u8) -> std::io::Result<()> {
        let mut page = b"OggS\0".to_vec();
        page.push(if self.sequence == 0 { flags | FIRST } else { flags });
        page.extend(self.time.to_le_bytes());
        page.extend(self.serial.to_le_bytes());
        page.extend([0; 8]);
        page.push(self.parts.len() as u8);
        page.append(&mut self.parts);
        page.append(&mut self.content);
        seal(&mut page, self.sequence);
        self.sequence += 1;
        self.packets = 0;
        self.output.write_all(&page)
    }

    /// Writes the last page and gives the file back.
    pub fn finish(mut self) -> std::io::Result<Output> {
        self.write_page(LAST)?;
        self.output.flush()?;
        Ok(self.output)
    }
}

/// Reads the next page of `file` with its header: the time at its end, and its bytes when `wanted` says so for that time.
fn next_page(file: &mut (impl Read + Seek), wanted: impl FnOnce(u64) -> bool) -> std::io::Result<Option<(u64, Option<Vec<u8>>)>> {
    let mut page = vec![0u8; PAGE_HEADER];
    match file.read_exact(&mut page) {
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        result => result?,
    }
    if &page[..4] != b"OggS" {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut parts = vec![0u8; usize::from(page[26])];
    file.read_exact(&mut parts)?;
    let size: usize = parts.iter().map(|part| usize::from(*part)).sum();
    let time = page[6..14].iter().rev().fold(0, |value, byte| value << 8 | u64::from(*byte));
    if !wanted(time) {
        file.seek(SeekFrom::Current(size as i64))?;
        return Ok(Some((time, None)));
    }
    page.append(&mut parts);
    let start = page.len();
    page.resize(start + size, 0);
    file.read_exact(&mut page[start..])?;
    Ok(Some((time, Some(page))))
}

/// Gives a playable part of an Ogg Opus file made here: its two header pages, then the pages with audio between `from`
/// and `to`, in samples of TIME_RATE. The part starts and ends at a page, so it can hold up to one second more on each side.
/// None: it is longer than `most` bytes, and no more of it is read.
pub fn part(file: &mut (impl Read + Seek), from: u64, to: u64, most: usize) -> std::io::Result<Option<Vec<u8>>> {
    let (mut out, mut sequence, mut page_start, mut to) = (Vec::new(), 0u32, 0u64, to);
    while page_start < to {
        let start = page_start;
        let Some((time, page)) = next_page(file, |time| time == 0 || (time > from && start < to))? else { break };
        page_start = time;
        if let Some(mut page) = page {
            if sequence == 0 {
                let delay = page.get(DELAY_AT).map_or(0, |bytes| u16::from_le_bytes([bytes[0], bytes[1]]));
                to = to.saturating_add(u64::from(delay));
            }
            seal(&mut page, sequence);
            sequence += 1;
            out.append(&mut page);
            if out.len() > most {
                return Ok(None);
            }
        }
    }
    Ok(Some(out))
}
