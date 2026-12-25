// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A small zlib (RFC 1950) / DEFLATE (RFC 1951) decoder for compressed SAP (Session Announcement Protocol)
//! payloads (Python: zlib.decompress).
//! It decodes stored, fixed and dynamic Huffman blocks, and checks the Adler-32.
//!
//! Why a separate file: to inflate is one job, apart from the SAP parser. sap.rs (here) and the AoIP (Audio over Internet Protocol) listener
//! call
//! `zlib_decompress`. It moved here from apps/aoip so Discovery's SAP listener reads compressed packets too. The
//! Tap needs no zlib library for this.

/// The most bytes that one stream can unpack to. Why: any host on the network can send a small datagram that unpacks
/// to tens of megabytes. A real SDP (Session Description Protocol) is a few kilobytes.
pub const MAXIMUM_INFLATED_BYTES: usize = 65536;

/// Gives Err when `added` more bytes would take `out` past MAXIMUM_INFLATED_BYTES. Why: each write asks first.
fn check_room(out: &[u8], added: usize) -> Result<(), String> {
    if added > MAXIMUM_INFLATED_BYTES - out.len() {
        return Err("inflated data too large".into());
    }
    Ok(())
}

/// A reader of the bits of a DEFLATE stream, LSB (Least Significant Bit) first. Why: DEFLATE packs its codes in bits,
/// not bytes.
struct Bits<'a> {
    data: &'a [u8],
    position: usize,
    bit: u32,
    bit_count: u32,
}

impl<'a> Bits<'a> {
    /// Loads bytes until `wanted` bits are ready. Gives Err at the end of the data. Why: `get` and
    /// `HuffmanTable::decode`.
    fn need(&mut self, wanted: u32) -> Result<(), String> {
        while self.bit_count < wanted {
            let byte = *self.data.get(self.position).ok_or("incomplete or truncated stream")?;
            self.position += 1;
            self.bit |= (byte as u32) << self.bit_count;
            self.bit_count += 8;
        }
        Ok(())
    }
    /// Reads `wanted` bits. Why: the block headers, the extra bits and the code lengths.
    fn get(&mut self, wanted: u32) -> Result<u32, String> {
        if wanted == 0 {
            return Ok(0);
        }
        self.need(wanted)?;
        let value = self.bit & ((1u32 << wanted) - 1);
        self.bit >>= wanted;
        self.bit_count -= wanted;
        Ok(value)
    }
    /// Skips to the next byte. Why: a stored block starts on a byte.
    fn align(&mut self) {
        self.bit = 0;
        self.bit_count = 0;
    }
}

/// A canonical Huffman table. Why: the fixed and dynamic blocks code their symbols with it.
struct HuffmanTable {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffmanTable {
    /// Makes the table from the code lengths. Why: RFC (Request for Comments) 1951 gives the codes by their lengths only.
    fn new(lengths: &[u8]) -> HuffmanTable {
        let mut counts = [0u16; 16];
        for &length in lengths {
            counts[length as usize] += 1;
        }
        counts[0] = 0;
        let mut offsets = [0u16; 16];
        for length in 1..16 {
            offsets[length] = offsets[length - 1] + counts[length - 1];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length != 0 {
                symbols[offsets[length as usize] as usize] = symbol as u16;
                offsets[length as usize] += 1;
            }
        }
        HuffmanTable { counts, symbols }
    }
    /// Reads one symbol. Gives Err for a code that is not in the table. Why: `codes` and the dynamic header.
    fn decode(&self, bits: &mut Bits) -> Result<u16, String> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for length in 1..16 {
            code |= bits.get(1)? as i32;
            let count = self.counts[length] as i32;
            if code - count < first {
                return self
                    .symbols
                    .get((index + (code - first)) as usize)
                    .copied()
                    .ok_or_else(|| "invalid code".to_string());
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err("invalid code".into())
    }
}

/// The base lengths of the length codes 257 … 285 (RFC 1951). Why: `codes`.
const LENGTH_BASES: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
/// The extra bits of the length codes. Why: `codes`.
const LENGTH_EXTRA_BITS: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
/// The base distances of the distance codes 0 … 29 (RFC 1951). Why: `codes`.
const DISTANCE_BASES: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
/// The extra bits of the distance codes. Why: `codes`.
const DISTANCE_EXTRA_BITS: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

/// Decodes the literals and the (length, distance) pairs of one Huffman block into `out`.
///
/// Why: the fixed and the dynamic blocks share this loop.
fn codes(bits: &mut Bits, out: &mut Vec<u8>, literal_table: &HuffmanTable, distance_table: &HuffmanTable) -> Result<(), String> {
    loop {
        let symbol = literal_table.decode(bits)? as usize;
        if symbol < 256 {
            check_room(out, 1)?;
            out.push(symbol as u8);
        } else if symbol == 256 {
            return Ok(());
        } else {
            let length_code = symbol - 257;
            if length_code >= 29 {
                return Err("invalid literal/length code".into());
            }
            let length = LENGTH_BASES[length_code] as usize + bits.get(LENGTH_EXTRA_BITS[length_code] as u32)? as usize;
            let distance_code = distance_table.decode(bits)? as usize;
            if distance_code >= 30 {
                return Err("invalid distance code".into());
            }
            let distance = DISTANCE_BASES[distance_code] as usize + bits.get(DISTANCE_EXTRA_BITS[distance_code] as u32)? as usize;
            if distance > out.len() {
                return Err("invalid distance too far back".into());
            }
            check_room(out, length)?;
            let start = out.len() - distance;
            for copied in 0..length {
                let byte = out[start + copied];
                out.push(byte);
            }
        }
    }
}

/// Decodes a raw DEFLATE stream. Gives (bytes, bytes read), or Err past MAXIMUM_INFLATED_BYTES. Why: `zlib_decompress` checks the Adler-32 after it.
pub fn inflate_raw(data: &[u8]) -> Result<(Vec<u8>, usize), String> {
    let mut bits = Bits { data, position: 0, bit: 0, bit_count: 0 };
    let mut out = Vec::new();
    loop {
        let last = bits.get(1)?;
        match bits.get(2)? {
            0 => {
                bits.align();
                let position = bits.position;
                if position + 4 > data.len() {
                    return Err("incomplete or truncated stream".into());
                }
                let length = u16::from_le_bytes([data[position], data[position + 1]]) as usize;
                let length_complement = u16::from_le_bytes([data[position + 2], data[position + 3]]) as usize;
                if length != (!length_complement & 0xFFFF) {
                    return Err("invalid stored block lengths".into());
                }
                if position + 4 + length > data.len() {
                    return Err("incomplete or truncated stream".into());
                }
                check_room(&out, length)?;
                out.extend_from_slice(&data[position + 4..position + 4 + length]);
                bits.position = position + 4 + length;
            }
            1 => {
                let mut lengths = [0u8; 288];
                for (symbol, length) in lengths.iter_mut().enumerate() {
                    *length = match symbol {
                        0..=143 => 8,
                        144..=255 => 9,
                        256..=279 => 7,
                        _ => 8,
                    };
                }
                let literal_table = HuffmanTable::new(&lengths);
                let distance_table = HuffmanTable::new(&[5u8; 30]);
                codes(&mut bits, &mut out, &literal_table, &distance_table)?;
            }
            2 => {
                let literal_count = bits.get(5)? as usize + 257;
                let distance_count = bits.get(5)? as usize + 1;
                let code_length_count = bits.get(4)? as usize + 4;
                /// The order of the code length codes (RFC 1951). Why: the dynamic block header.
                const CODE_LENGTH_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
                let mut code_lengths = [0u8; 19];
                for &order in CODE_LENGTH_ORDER.iter().take(code_length_count) {
                    code_lengths[order] = bits.get(3)? as u8;
                }
                let code_length_table = HuffmanTable::new(&code_lengths);
                let mut lengths = vec![0u8; literal_count + distance_count];
                let mut filled = 0;
                while filled < literal_count + distance_count {
                    let symbol = code_length_table.decode(&mut bits)?;
                    let (value, repeat) = match symbol {
                        0..=15 => (symbol as u8, 1),
                        16 => {
                            if filled == 0 {
                                return Err("invalid bit length repeat".into());
                            }
                            (lengths[filled - 1], 3 + bits.get(2)? as usize)
                        }
                        17 => (0, 3 + bits.get(3)? as usize),
                        _ => (0, 11 + bits.get(7)? as usize),
                    };
                    if filled + repeat > literal_count + distance_count {
                        return Err("invalid bit length repeat".into());
                    }
                    for _ in 0..repeat {
                        lengths[filled] = value;
                        filled += 1;
                    }
                }
                let literal_table = HuffmanTable::new(&lengths[..literal_count]);
                let distance_table = HuffmanTable::new(&lengths[literal_count..]);
                codes(&mut bits, &mut out, &literal_table, &distance_table)?;
            }
            _ => return Err("invalid block type".into()),
        }
        if last == 1 {
            break;
        }
    }
    Ok((out, bits.position))
}

/// Gives the Adler-32 of `data`. Why: the zlib trailer.
fn adler32(data: &[u8]) -> u32 {
    let (mut low_sum, mut high_sum) = (1u32, 0u32);
    for &byte in data {
        low_sum = (low_sum + byte as u32) % 65521;
        high_sum = (high_sum + low_sum) % 65521;
    }
    (high_sum << 16) | low_sum
}

/// Decodes zlib data, as Python zlib.decompress(data) does (zlib wrapper). Gives Err for bad data.
///
/// Why: a SAP packet can have a compressed SDP (Session Description Protocol).
pub fn zlib_decompress(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 2 {
        return Err("incomplete or truncated stream".into());
    }
    let (compression_method, flags) = (data[0], data[1]);
    if compression_method & 0x0F != 8 || !((compression_method as u16) << 8 | flags as u16).is_multiple_of(31) {
        return Err("incorrect header check".into());
    }
    if flags & 0x20 != 0 {
        return Err("need dictionary".into());
    }
    let (out, used) = inflate_raw(&data[2..])?;
    let trailer = 2 + used;
    if trailer + 4 > data.len() {
        return Err("incomplete or truncated stream".into());
    }
    let want = u32::from_be_bytes([data[trailer], data[trailer + 1], data[trailer + 2], data[trailer + 3]]);
    if want != adler32(&out) {
        return Err("incorrect data check".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decodes a hexadecimal string. Why: the test vectors are hexadecimal.
    fn hexadecimal(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|position| u8::from_str_radix(&text[position..position + 2], 16).unwrap()).collect()
    }

    /// Gives the first sample text. Why: the test vectors compress it.
    fn sample1() -> Vec<u8> {
        let mut sample = b"v=0\r\ns=hello hello hello hello\r\n".repeat(20);
        sample.extend(0u8..=255);
        sample
    }

    /// Gives the second sample text. Why: the test vectors compress it.
    fn sample2() -> Vec<u8> {
        (0..60)
            .map(|line_index| {
                format!("a=x-line:{} some text here {}", line_index, "abcdefghij".chars().nth(line_index % 10).unwrap().to_string().repeat(line_index % 7))
            })
            .collect::<Vec<_>>()
            .join("\r\n")
            .into_bytes()
    }

    // Python zlib.compress made these at levels 0 (stored), 1 (fixed) and 9 (dynamic).
    const Z0: &str = "78010180037ffc763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a763d300d0a733d68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f0d0a000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f606162636465666768696a6b6c6d6e6f707172737475767778797a7b7c7d7e7f808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9fa0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b7b8b9babbbcbdbebfc0c1c2c3c4c5c6c7c8c9cacbcccdcecfd0d1d2d3d4d5d6d7d8d9dadbdcdddedfe0e1e2e3e4e5e6e7e8e9eaebecedeeeff0f1f2f3f4f5f6f7f8f9fafbfcfdfeffe58c5064";
    const Z1: &str = "78012bb335e0e52ab6cd48cdc9c957c02079b9ca46e547c38786e9838191899985958d9d83938b9b87978f5f4050485844544c5c42524a5a46564e5e4151495945554d5d43534b5b47574fdfc0d0c8d8c4d4ccdcc2d2cadac6d6cedec1d1c9d9c5d5cdddc3d3cbdbc7d7cf3f2030283824342c3c22322a3a26362e3e2131293925352d3d23332b3b27372fbfa0b0a8b8a4b4acbca2b2aabaa6b6aebea1b1a9b9a5b5adbda3b3abbba7b7af7fc2c44993a74c9d367dc6cc59b3e7cc9d377fc1c2458b972c5db67cc5ca55abd7ac5db77ec3c64d9bb76cddb67dc7ce5dbbf7ecddb7ffc0c143878f1c3d76fcc4c953a7cf9c3d77fec2c54b97af5cbd76fdc6cd5bb7efdcbd77ffc1c3478f9f3c7df6fcc5cb57afdfbc7df7fec3c74f9fbf7cfdf6fdc7cf5fbffffcfdf71f00e58c5064";
    const Z2: &str = "78da7d95cb0ac2301045f782ffd01f106c9afa023f26b6d15a7c80baf0f3ad827092b964b6e76ee6f44e1af6efc5e57c8bbb65f5bc5f63f58aef5735c447ace6b3f06775ce0e802e875d07dae4b4ef7b609fe3380d789bf3e3771058e581d36f90581716dbe4ec0cb8cde138d28911164220b7d2a6614088eb1277b59297faab7de9b3597ba4421db1f1360c03b975370d03c2df9828744a616ad1d585fd9c35482aec11abea91cbea31a0abc78452985a749bd27ed6202f4bd82356fd2397f56340b78f0979bd89c5a62decd75883a4c21eb1ea1fb9ac1f9f1edd3e26e4092716bd2bece7ad4152618f58f58f5cd68f01dd3e26e4092716fdb6b05f6b0d920a7bc4aa7fe4b27e0ce8f631a1ff1eb4d8ae4afb5983a4c21eb1eadf07e4ef6e1c";

    #[test]
    fn stored_fixed_dynamic() {
        assert_eq!(zlib_decompress(&hexadecimal(Z0)).unwrap(), sample1());
        assert_eq!(zlib_decompress(&hexadecimal(Z1)).unwrap(), sample1());
        assert_eq!(zlib_decompress(&hexadecimal(Z2)).unwrap(), sample2());
    }

    /// Makes a zlib stream of one stored block and `byte_count` zero bytes (at most 65535).
    fn stored(byte_count: usize) -> Vec<u8> {
        let length = (byte_count as u16).to_le_bytes();
        let complement = (!(byte_count as u16)).to_le_bytes();
        let mut stream = vec![0x78, 0x01, 0x01, length[0], length[1], complement[0], complement[1]];
        stream.resize(stream.len() + byte_count, 0);
        stream.extend_from_slice(&adler32(&vec![0; byte_count]).to_be_bytes());
        stream
    }

    /// Makes a raw DEFLATE stream (one fixed block) that unpacks to 1 + 258 x `copies` zero bytes, then `literals`
    /// zero bytes. Why: a small stream that unpacks to much more, as a hostile packet does.
    fn bomb(copies: usize, literals: usize) -> Vec<u8> {
        let mut bits: Vec<u8> = vec![1, 1, 0]; // the last block, of the fixed type (1, low bit first)
        let literal_zero = [0, 0, 1, 1, 0, 0, 0, 0];
        bits.extend(literal_zero);
        for _ in 0..copies {
            bits.extend([1, 1, 0, 0, 0, 1, 0, 1]); // length code 285: 258 bytes
            bits.extend([0; 5]); // distance code 0: one byte back
        }
        for _ in 0..literals {
            bits.extend(literal_zero);
        }
        bits.extend([0; 7]); // end of block
        bits.chunks(8).map(|chunk| chunk.iter().enumerate().fold(0u8, |byte, (place, &bit)| byte | bit << place)).collect()
    }

    #[test]
    fn output_has_a_maximum() {
        // 1 + 258 x 254 = 65533 bytes, then 3 literals make exactly 65536.
        assert_eq!(inflate_raw(&bomb(254, 3)).unwrap().0.len(), MAXIMUM_INFLATED_BYTES);
        assert!(inflate_raw(&bomb(254, 4)).unwrap_err().contains("too large"), "one literal too many");
        assert!(inflate_raw(&bomb(255, 0)).unwrap_err().contains("too large"), "one copy too many");
        let hostile = bomb(30_000, 0);
        assert!(hostile.len() < 65_507, "it fits in one datagram, and unpacks to 7 megabytes");
        assert!(inflate_raw(&hostile).unwrap_err().contains("too large"));
        assert_eq!(zlib_decompress(&stored(65535)).unwrap().len(), 65535);
        // Two stored blocks of 40000 bytes: the second one goes past the maximum.
        let mut two_blocks = vec![0x00, 0x40, 0x9C, 0xBF, 0x63];
        two_blocks.resize(two_blocks.len() + 40_000, 0);
        two_blocks.extend([0x01, 0x40, 0x9C, 0xBF, 0x63]);
        two_blocks.resize(two_blocks.len() + 40_000, 0);
        assert!(inflate_raw(&two_blocks).unwrap_err().contains("too large"));
    }

    #[test]
    fn rejects_bad_input() {
        assert!(zlib_decompress(b"\x00\x00garbage").is_err());
        let mut compressed = hexadecimal(Z1);
        let length = compressed.len();
        compressed[length - 1] ^= 1;
        assert!(zlib_decompress(&compressed).is_err());
    }
}
