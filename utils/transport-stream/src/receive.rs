// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The network input: the datagrams of one stream on one or two paths become the stream again, in order.
//!
//! RTP (Real-time Transport Protocol, RFC (Request For Comments) 3550): each datagram has a sequence number. A buffer
//! holds each datagram for a set time, so that late ones, the other path's copy and repaired ones fit in. The first
//! copy of a number wins: that is the seamless two-path protection of SMPTE (Society of Motion Picture and Television
//! Engineers) ST 2022-7. FEC (Forward Error Correction) of SMPTE ST 2022-1 repairs what both paths lost: a FEC
//! datagram is the XOR (exclusive or) of a row or a column of the media datagrams, so one missing datagram of it can
//! be made again; rows and columns are tried in turn until nothing more comes back.
//!
//! Bare UDP (User Datagram Protocol) has no numbers: the first path is passed on at once, and the second one only
//! while the first is silent.
//!
//! No socket and no clock here: the caller gives each datagram with its time in seconds.

use std::collections::{BTreeMap, VecDeque};

/// The released datagrams that are kept for repairs. Why: a FEC matrix of ST 2022-1 has at most 100 datagrams.
const KEPT_FOR_REPAIR: u64 = 400;
/// A jump of the sequence number larger than this is a new sender, not a loss.
const LARGEST_JUMP: u64 = 3000;
/// The most FEC datagrams that wait.
const MOST_REPAIR_DATAGRAMS: usize = 200;
/// The first extended sequence number. Why: room below it, so that no subtraction goes under zero.
const FIRST_NUMBER: u64 = 1 << 32;
/// The silence of the first bare UDP path after which the second one is used, seconds.
const BARE_SILENCE: f64 = 0.1;

/// What the protection did, counted from the start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReceiveCounters {
    /// Media datagrams that came in on each path.
    pub path_datagrams: [u64; 2],
    /// Datagrams missing on each path that the other path or FEC had.
    pub path_missing: [u64; 2],
    /// Copies and datagrams that came after their place was passed.
    pub duplicates: u64,
    /// Datagrams that FEC made again.
    pub recovered: u64,
    /// Datagrams that never came: the stream has a hole.
    pub lost: u64,
    /// FEC datagrams that came in.
    pub repair_datagrams: u64,
    /// Datagrams that are not RTP or FEC.
    pub malformed: u64,
}

/// The parts of one RTP datagram.
struct Real<'datagram> {
    payload_type: u8,
    sequence_number: u16,
    payload: &'datagram [u8],
}

/// Reads an RTP header. No field is trusted.
fn parse(datagram: &[u8]) -> Option<Real<'_>> {
    let first = *datagram.first()?;
    if datagram.len() < 12 || first >> 6 != 2 {
        return None;
    }
    let mut start = 12 + 4 * (first & 0x0f) as usize;
    if first & 0x10 != 0 {
        let words = datagram.get(start + 2..start + 4)?;
        start += 4 + 4 * u16::from_be_bytes([words[0], words[1]]) as usize;
    }
    let mut end = datagram.len();
    if first & 0x20 != 0 {
        end = end.checked_sub(datagram[end - 1] as usize)?;
    }
    Some(Real { payload_type: datagram[1] & 0x7f, sequence_number: u16::from_be_bytes([datagram[2], datagram[3]]), payload: datagram.get(start..end)? })
}

/// A media datagram in the buffer.
struct Held {
    payload_type: u8,
    payload: Vec<u8>,
    arrived: f64,
    /// which paths brought it
    paths: [bool; 2],
}

/// One FEC datagram that waits until it can repair, or is too old.
struct Repair {
    base: u64,
    offset: u64,
    count: u64,
    length: u16,
    payload_type: u8,
    data: Vec<u8>,
}

/// The receive buffer of one stream.
pub struct Receiver {
    /// how long each datagram is held, seconds
    latency: f64,
    /// the next number to give out
    next: Option<u64>,
    highest: u64,
    held: BTreeMap<u64, Held>,
    released: BTreeMap<u64, Held>,
    repairs: VecDeque<Repair>,
    bare: VecDeque<Vec<u8>>,
    first_path_heard: f64,
    paths_used: [bool; 2],
    counters: ReceiveCounters,
}

impl Receiver {
    /// Makes an empty buffer that holds each datagram `latency` seconds.
    pub fn new(latency: f64) -> Self {
        Self { latency, next: None, highest: 0, held: BTreeMap::new(), released: BTreeMap::new(), repairs: VecDeque::new(), bare: VecDeque::new(), first_path_heard: f64::MIN, paths_used: [false; 2], counters: ReceiveCounters::default() }
    }

    /// The counters.
    pub fn counters(&self) -> ReceiveCounters {
        self.counters
    }

    /// Takes a bare UDP datagram of path `path` (0 or 1).
    pub fn bare(&mut self, path: usize, datagram: &[u8], now: f64) {
        let path = path.min(1);
        self.counters.path_datagrams[path] += 1;
        if path == 0 {
            self.first_path_heard = now;
        } else if now - self.first_path_heard < BARE_SILENCE {
            return;
        }
        self.bare.push_back(datagram.to_vec());
    }

    /// The number near `highest` whose low 16 bits are `sequence_number`.
    fn extend(&self, sequence_number: u16) -> u64 {
        if self.next.is_none() && self.held.is_empty() {
            return FIRST_NUMBER + sequence_number as u64;
        }
        let near = (self.highest & !0xffff) | sequence_number as u64;
        [near.wrapping_sub(0x10000), near, near + 0x10000].into_iter().min_by_key(|number| number.abs_diff(self.highest)).unwrap_or(near)
    }

    /// Takes an RTP media datagram of path `path` (0 or 1).
    pub fn media(&mut self, path: usize, datagram: &[u8], now: f64) {
        let path = path.min(1);
        let Some(real) = parse(datagram) else {
            self.counters.malformed += 1;
            return;
        };
        self.counters.path_datagrams[path] += 1;
        self.paths_used[path] = true;
        let mut number = self.extend(real.sequence_number);
        if number.abs_diff(self.highest) > LARGEST_JUMP && (self.next.is_some() || !self.held.is_empty()) {
            // a new sender: start again from here
            self.next = None;
            self.held.clear();
            self.released.clear();
            self.repairs.clear();
            number = FIRST_NUMBER + real.sequence_number as u64;
            self.highest = number;
        }
        if let Some(held) = self.held.get_mut(&number).or_else(|| self.released.get_mut(&number)) {
            held.paths[path] = true;
            self.counters.duplicates += 1;
            return;
        }
        if self.next.is_some_and(|next| number < next) {
            self.counters.duplicates += 1;
            return;
        }
        self.highest = self.highest.max(number);
        let mut paths = [false; 2];
        paths[path] = true;
        self.held.insert(number, Held { payload_type: real.payload_type, payload: real.payload.to_vec(), arrived: now, paths });
        self.repair(now);
    }

    /// Takes a FEC datagram of SMPTE ST 2022-1 (row or column).
    pub fn repair_datagram(&mut self, datagram: &[u8], now: f64) {
        let Some(header) = parse(datagram).and_then(|real| real.payload.get(..16).map(|header| (header, &real.payload[16..]))) else {
            self.counters.malformed += 1;
            return;
        };
        let (header, data) = header;
        self.counters.repair_datagrams += 1;
        let (offset, count) = (header[13] as u64, header[14] as u64);
        if offset == 0 || count == 0 || offset * count > KEPT_FOR_REPAIR || self.next.is_none() && self.held.is_empty() {
            return;
        }
        let base = self.extend(u16::from_be_bytes([header[0], header[1]]));
        self.repairs.push_back(Repair { base, offset, count, length: u16::from_be_bytes([header[2], header[3]]), payload_type: header[4] & 0x7f, data: data.to_vec() });
        if self.repairs.len() > MOST_REPAIR_DATAGRAMS {
            self.repairs.pop_front();
        }
        self.repair(now);
    }

    /// Makes each missing datagram that a FEC datagram can give, until no more come back.
    fn repair(&mut self, now: f64) {
        loop {
            let mut made = None;
            for (position, repair) in self.repairs.iter().enumerate() {
                let numbers = (0..repair.count).map(|step| repair.base + step * repair.offset);
                let mut missing = numbers.clone().filter(|number| !self.held.contains_key(number) && !self.released.contains_key(number));
                let (Some(number), None) = (missing.next(), missing.next()) else { continue };
                if self.next.is_some_and(|next| number < next) || number > self.highest + repair.count * repair.offset {
                    continue;
                }
                let (mut length, mut payload_type, mut data) = (repair.length, repair.payload_type, repair.data.clone());
                for other in numbers.filter(|other| *other != number) {
                    let Some(held) = self.held.get(&other).or_else(|| self.released.get(&other)) else { continue };
                    length ^= held.payload.len() as u16;
                    payload_type ^= held.payload_type;
                    for (byte, more) in data.iter_mut().zip(&held.payload) {
                        *byte ^= more;
                    }
                }
                if length as usize <= data.len() {
                    data.truncate(length as usize);
                    made = Some((position, number, Held { payload_type, payload: data, arrived: now, paths: [false; 2] }));
                    break;
                }
            }
            let Some((position, number, held)) = made else { return };
            self.repairs.remove(position);
            self.highest = self.highest.max(number);
            self.held.insert(number, held);
            self.counters.recovered += 1;
        }
    }

    /// The payloads whose time has come, in order. A hole that nothing filled in time is counted and passed.
    pub fn take(&mut self, now: f64) -> Vec<Vec<u8>> {
        let mut out: Vec<Vec<u8>> = self.bare.drain(..).collect();
        while let Some((&first, held)) = self.held.iter().next() {
            if now - held.arrived < self.latency {
                break;
            }
            let next = self.next.unwrap_or(first);
            self.counters.lost += first - next.min(first);
            let Some(held) = self.held.remove(&first) else { break };
            for path in 0..2 {
                if self.paths_used[path] && !held.paths[path] {
                    self.counters.path_missing[path] += 1;
                }
            }
            out.push(held.payload.clone());
            self.released.insert(first, held);
            self.next = Some(first + 1);
        }
        if let Some(next) = self.next {
            self.released.retain(|number, _| *number + KEPT_FOR_REPAIR >= next);
            self.repairs.retain(|repair| repair.base + repair.count * repair.offset >= next);
        }
        out
    }
}

#[cfg(test)]
#[path = "receive_tests.rs"]
mod tests;
