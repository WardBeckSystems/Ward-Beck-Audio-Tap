// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Fields of any number of bits, read and written in order.

use crate::{DecodeError, EncodeError};

/// Reads fields from bytes and tells when they run out.
pub(crate) struct Reader<'bytes> {
    bytes: &'bytes [u8],
    /// The next bit, counted from the first byte.
    position: usize,
}

impl<'bytes> Reader<'bytes> {
    pub(crate) fn new(bytes: &'bytes [u8]) -> Self {
        Reader { bytes, position: 0 }
    }

    /// Reads a field of up to 64 bits. `field` is its name in the standard, for the error.
    pub(crate) fn bits(&mut self, field: &'static str, count: usize) -> Result<u64, DecodeError> {
        if self.position + count > self.bytes.len() * 8 {
            return Err(DecodeError::Truncated(field));
        }
        let mut value = 0;
        for position in self.position..self.position + count {
            value = value << 1 | u64::from(self.bytes[position / 8] >> (7 - position % 8) & 1);
        }
        self.position += count;
        Ok(value)
    }

    pub(crate) fn flag(&mut self, field: &'static str) -> Result<bool, DecodeError> {
        Ok(self.bits(field, 1)? != 0)
    }

    pub(crate) fn byte(&mut self, field: &'static str) -> Result<u8, DecodeError> {
        Ok(self.bits(field, 8)? as u8)
    }

    pub(crate) fn word(&mut self, field: &'static str) -> Result<u16, DecodeError> {
        Ok(self.bits(field, 16)? as u16)
    }

    pub(crate) fn double_word(&mut self, field: &'static str) -> Result<u32, DecodeError> {
        Ok(self.bits(field, 32)? as u32)
    }

    /// Reads whole bytes. The position must be at the start of a byte.
    pub(crate) fn take(&mut self, field: &'static str, count: usize) -> Result<&'bytes [u8], DecodeError> {
        let taken = self.rest().get(..count).ok_or(DecodeError::Truncated(field))?;
        self.position += count * 8;
        Ok(taken)
    }

    /// Gives the bytes that are not read yet.
    pub(crate) fn rest(&self) -> &'bytes [u8] {
        &self.bytes[self.position.div_ceil(8)..]
    }

    /// Gives the number of bytes read.
    pub(crate) fn bytes_read(&self) -> usize {
        self.position.div_ceil(8)
    }
}

/// Writes fields into bytes and refuses a value that does not fit its field.
#[derive(Default)]
pub(crate) struct Writer {
    bytes: Vec<u8>,
    /// The bits of the last byte that are still free.
    free: usize,
}

impl Writer {
    /// Writes a field of up to 63 bits. `field` is its name in the standard, for the error.
    pub(crate) fn bits(&mut self, field: &'static str, value: u64, count: usize) -> Result<(), EncodeError> {
        if value >> count != 0 {
            return Err(EncodeError::OutOfRange { field, value, maximum: (1 << count) - 1 });
        }
        for shift in (0..count).rev() {
            if self.free == 0 {
                self.bytes.push(0);
                self.free = 8;
            }
            self.free -= 1;
            if let Some(last) = self.bytes.last_mut() {
                *last |= ((value >> shift & 1) as u8) << self.free;
            }
        }
        Ok(())
    }

    /// Writes reserved bits: all ones.
    pub(crate) fn reserved(&mut self, count: usize) -> Result<(), EncodeError> {
        self.bits("reserved", (1 << count) - 1, count)
    }

    pub(crate) fn flag(&mut self, value: bool) -> Result<(), EncodeError> {
        self.bits("flag", u64::from(value), 1)
    }

    /// Adds whole bytes. The writer must be at the start of a byte.
    pub(crate) fn bytes(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    /// Writes a length and then the bytes that it counts.
    pub(crate) fn counted(&mut self, field: &'static str, length_bits: usize, bytes: &[u8]) -> Result<(), EncodeError> {
        self.bits(field, bytes.len() as u64, length_bits)?;
        self.bytes(bytes);
        Ok(())
    }

    pub(crate) fn finish(self) -> Vec<u8> {
        self.bytes
    }
}
