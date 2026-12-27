// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The repair datagrams of an output: FEC (Forward Error Correction) of SMPTE (Society of Motion Picture and
//! Television Engineers) ST 2022-1
//! ([XTM.WBSps.ca#275](https://github.com/WardBeckSystems/XTM.WBSps.ca/issues/275)).
//!
//! The media datagrams are laid in a matrix of `columns` × `rows`. Each column and each row gets one repair datagram:
//! the XOR (exclusive or) of its members. Column repairs go to the port 2 above the stream, row repairs to the port
//! 4 above. receive.rs reads them back.
//!
//! No socket here: the caller sends what [`Protector::add`] gives.

/// The RTP (Real-time Transport Protocol) payload type of a repair datagram.
const PAYLOAD_TYPE: u8 = 96;
/// The port of the column repairs, above the port of the stream.
pub const COLUMN_PORT: u16 = 2;
/// The port of the row repairs, above the port of the stream.
pub const ROW_PORT: u16 = 4;

/// The XOR of the datagrams of one column or row so far.
#[derive(Clone, Default)]
struct Sum {
    base: u16,
    count: u8,
    length: u16,
    timestamp: u32,
    payload: Vec<u8>,
}

impl Sum {
    fn add(&mut self, number: u16, timestamp: u32, payload: &[u8]) {
        if self.count == 0 {
            *self = Sum { base: number, ..Sum::default() };
        }
        self.count += 1;
        self.length ^= payload.len() as u16;
        self.timestamp ^= timestamp;
        self.payload.resize(self.payload.len().max(payload.len()), 0);
        for (sum, byte) in self.payload.iter_mut().zip(payload) {
            *sum ^= byte;
        }
    }
}

/// Makes the repair datagrams of one stream.
pub struct Protector {
    columns: u8,
    rows: u8,
    /// The place of the next media datagram in the matrix.
    place: u16,
    column_sums: Vec<Sum>,
    row_sum: Sum,
    sequence_numbers: [u16; 2],
}

impl Protector {
    /// A matrix of `columns` (1 to 20) × `rows` (4 to 20), at most 100 datagrams: the limits of ST 2022-1.
    pub fn new(columns: u8, rows: u8) -> Result<Self, String> {
        if !(1..=20).contains(&columns) || !(4..=20).contains(&rows) || u16::from(columns) * u16::from(rows) > 100 {
            return Err("forward error correction: 1 to 20 columns, 4 to 20 rows, 100 datagrams at most".into());
        }
        Ok(Self { columns, rows, place: 0, column_sums: vec![Sum::default(); columns.into()], row_sum: Sum::default(), sequence_numbers: [0; 2] })
    }

    /// Takes a media datagram that was sent (its sequence number, time stamp and payload) and gives the repair
    /// datagrams that it completes, each with the port above the stream where it goes.
    pub fn add(&mut self, number: u16, timestamp: u32, payload: &[u8]) -> Vec<(u16, Vec<u8>)> {
        let (columns, rows) = (u16::from(self.columns), u16::from(self.rows));
        let column = usize::from(self.place % columns);
        self.column_sums[column].add(number, timestamp, payload);
        self.row_sum.add(number, timestamp, payload);
        self.place = (self.place + 1) % (columns * rows);
        let mut out = Vec::new();
        if self.row_sum.count == self.columns {
            let sum = std::mem::take(&mut self.row_sum);
            out.push((ROW_PORT, self.datagram(true, &sum, 1, self.columns)));
        }
        if self.column_sums[column].count == self.rows {
            let sum = std::mem::take(&mut self.column_sums[column]);
            out.push((COLUMN_PORT, self.datagram(false, &sum, self.columns, self.rows)));
        }
        out
    }

    fn datagram(&mut self, row: bool, sum: &Sum, offset: u8, count: u8) -> Vec<u8> {
        let sequence = &mut self.sequence_numbers[usize::from(row)];
        let mut bytes = vec![0x80, PAYLOAD_TYPE];
        bytes.extend(sequence.to_be_bytes());
        *sequence = sequence.wrapping_add(1);
        bytes.extend([0; 8]); // time stamp and source: not used
        bytes.extend(sum.base.to_be_bytes());
        bytes.extend(sum.length.to_be_bytes());
        // The extension bit, the payload type of the members (33, transport stream, when their count is odd), mask 0.
        bytes.extend([0x80 | if count % 2 == 1 { 33 } else { 0 }, 0, 0, 0]);
        bytes.extend(sum.timestamp.to_be_bytes());
        bytes.extend([if row { 0x40 } else { 0 }, offset, count, 0]);
        bytes.extend_from_slice(&sum.payload);
        bytes
    }
}
