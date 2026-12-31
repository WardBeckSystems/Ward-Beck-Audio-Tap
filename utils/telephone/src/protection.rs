// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The encrypted audio packets of a secure line: SRTP (Secure Real-time Transport Protocol, RFC 3711) with the one
//! suite that every exchange has, AES_CM_128_HMAC_SHA1_80: AES (Advanced Encryption Standard) with a 128 bit key in
//! counter mode over the payload, and the first 80 bits of an HMAC (keyed-Hash Message Authentication Code) with SHA-1
//! (Secure Hash Algorithm 1) over the whole packet. The key of each direction travels in the call's description
//! (session.rs), which is why a secure line also carries its signalling encrypted.
//!
//! Not done: the control packets (the line sends and reads none), a key that changes during a call by its own count
//! (the key derivation rate is zero, as everywhere), and more than one key in a description.

use aes::cipher::{BlockCipherEncrypt, KeyInit};
use aes::Aes128;
use base64::Engine;
use hmac::{Hmac, Mac};
use sha1::Sha1;
use std::collections::HashMap;

/// The name of the suite in a description (RFC 4568).
pub const SUITE: &str = "AES_CM_128_HMAC_SHA1_80";
/// The bytes of the authentication tag at the end of a packet: 80 bits.
const TAG_LENGTH: usize = 10;
/// The senders a receiver follows at most. Why: a far side changes its sender when it moves the call; more is an attack.
const MOST_SENDERS: usize = 4;
/// The packets behind the newest one that are still taken once (RFC 3711, 3.3.2 asks for 64 at least).
const REPLAY_WINDOW: u64 = 64;

/// The key of one direction as it travels in the description: 16 bytes of key and 14 of salt.
#[derive(Clone, Copy, PartialEq)]
pub struct MasterKey {
    key: [u8; 16],
    salt: [u8; 14],
}

/// Never printed: a key in a log line would undo the encryption.
impl std::fmt::Debug for MasterKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("MasterKey(not shown)")
    }
}

impl MasterKey {
    /// A new key from the random source of the system. None when the system gives no random bytes.
    pub fn random() -> Option<MasterKey> {
        let mut bytes = [0u8; 30];
        getrandom::fill(&mut bytes).ok()?;
        MasterKey::from_bytes(&bytes)
    }

    /// The key of 30 bytes: 16 of key, then 14 of salt.
    pub fn from_bytes(bytes: &[u8]) -> Option<MasterKey> {
        let (key, salt) = bytes.split_at_checked(16)?;
        Some(MasterKey { key: key.try_into().ok()?, salt: salt.try_into().ok()? })
    }

    /// Reads the key part of a description line: `inline:` and 40 characters of base64, then perhaps `|` and a
    /// lifetime. Gives None for a key with a key index (`|1:4`): which key a packet has would then be in the packet,
    /// and this line reads no such packets.
    pub fn from_inline(text: &str) -> Option<MasterKey> {
        let mut parts = text.strip_prefix("inline:")?.split('|');
        let bytes = base64::engine::general_purpose::STANDARD.decode(parts.next()?).ok()?;
        if parts.any(|part| part.contains(':')) {
            return None;
        }
        MasterKey::from_bytes(&bytes)
    }

    /// The key part of a description line.
    pub fn inline(&self) -> String {
        let mut bytes = self.key.to_vec();
        bytes.extend_from_slice(&self.salt);
        format!("inline:{}", base64::engine::general_purpose::STANDARD.encode(bytes))
    }
}

/// The counter mode of RFC 3711, 4.1.1: the bytes that are added to the text. `start` is the first counter block with
/// its last two bytes zero; they count the blocks.
fn key_stream(cipher: &Aes128, start: [u8; 16], length: usize) -> Vec<u8> {
    let mut stream = Vec::with_capacity(length + 16);
    let mut counter = 0u16;
    while stream.len() < length {
        let mut block = start;
        block[14..].copy_from_slice(&counter.to_be_bytes());
        let mut block = aes::Block::from(block);
        cipher.encrypt_block(&mut block);
        stream.extend_from_slice(&block);
        counter = counter.wrapping_add(1);
    }
    stream.truncate(length);
    stream
}

/// The key derivation of RFC 3711, 4.3.1 with a rate of zero: `label` 0 gives the encryption key, 1 the authentication
/// key, 2 the salt.
fn derive(master: &MasterKey, label: u8, length: usize) -> Vec<u8> {
    let mut start = [0u8; 16];
    start[..14].copy_from_slice(&master.salt);
    start[7] ^= label;
    key_stream(&Aes128::new(&master.key.into()), start, length)
}

/// The three keys of one direction, made from its master key.
struct SessionKeys {
    cipher: Aes128,
    salt: [u8; 14],
    authentication: Vec<u8>,
}

impl SessionKeys {
    fn new(master: &MasterKey) -> SessionKeys {
        let key: [u8; 16] = derive(master, 0, 16).try_into().unwrap_or([0; 16]);
        let salt: [u8; 14] = derive(master, 2, 14).try_into().unwrap_or([0; 14]);
        SessionKeys { cipher: Aes128::new(&key.into()), salt, authentication: derive(master, 1, 20) }
    }

    /// Adds the key stream of packet number `index` of sender `source` to `payload`: the same step encrypts and decrypts.
    fn cipher_payload(&self, source: u32, index: u64, payload: &mut [u8]) {
        let mut start = [0u8; 16];
        start[..14].copy_from_slice(&self.salt);
        for (byte, part) in start[4..8].iter_mut().zip(source.to_be_bytes()) {
            *byte ^= part;
        }
        for (byte, part) in start[8..14].iter_mut().zip(&index.to_be_bytes()[2..]) {
            *byte ^= part;
        }
        let stream = key_stream(&self.cipher, start, payload.len());
        for (byte, added) in payload.iter_mut().zip(stream) {
            *byte ^= added;
        }
    }

    /// The authentication code over the packet and the count of times its sequence number has started again.
    fn code(&self, packet: &[u8], rollover: u32) -> Option<Hmac<Sha1>> {
        let mut code = <Hmac<Sha1> as KeyInit>::new_from_slice(&self.authentication).ok()?;
        code.update(packet);
        code.update(&rollover.to_be_bytes());
        Some(code)
    }
}

/// Where the payload of a packet starts: after the fixed header, the contributing sources and the extension. None for
/// what is not a packet of version 2.
fn payload_start(packet: &[u8]) -> Option<usize> {
    if packet.len() < 12 || packet[0] >> 6 != 2 {
        return None;
    }
    let mut start = 12 + 4 * usize::from(packet[0] & 0x0F);
    if packet[0] & 0x10 != 0 {
        let length = packet.get(start + 2..start + 4)?;
        start += 4 + 4 * usize::from(u16::from_be_bytes([length[0], length[1]]));
    }
    (start <= packet.len()).then_some(start)
}

fn sequence_of(packet: &[u8]) -> u16 {
    u16::from_be_bytes([packet[2], packet[3]])
}

fn source_of(packet: &[u8]) -> u32 {
    u32::from_be_bytes([packet[8], packet[9], packet[10], packet[11]])
}

/// Encrypts the packets that the line sends. One sender source for its whole life: a new audio task takes a new
/// source, so that no key stream is used twice.
pub struct Sender {
    keys: SessionKeys,
    /// The times the sequence number has started again.
    rollover: u32,
    last_sequence: Option<u16>,
}

impl Sender {
    pub fn new(master: &MasterKey) -> Sender {
        Sender { keys: SessionKeys::new(master), rollover: 0, last_sequence: None }
    }

    /// Gives the encrypted packet with its tag. The packets must come with rising sequence numbers, as audio.rs makes
    /// them. None for what is not a packet.
    pub fn protect(&mut self, packet: &[u8]) -> Option<Vec<u8>> {
        let start = payload_start(packet)?;
        let sequence = sequence_of(packet);
        if self.last_sequence.is_some_and(|last| sequence < last) {
            self.rollover = self.rollover.wrapping_add(1);
        }
        self.last_sequence = Some(sequence);
        let index = (u64::from(self.rollover) << 16) | u64::from(sequence);
        let mut protected = packet.to_vec();
        self.keys.cipher_payload(source_of(packet), index, &mut protected[start..]);
        let tag = self.keys.code(&protected, self.rollover)?.finalize().into_bytes();
        protected.extend_from_slice(&tag[..TAG_LENGTH]);
        Some(protected)
    }
}

/// What a receiver knows of one sender.
#[derive(Clone, Copy)]
struct Heard {
    /// The highest packet number that was authentic: the rollover count and the sequence number.
    highest: u64,
    /// One bit for each of the last packets below `highest`, set when it was taken (bit 0: `highest` itself).
    taken: u64,
}

/// Checks and decrypts the packets that the line receives.
pub struct Receiver {
    keys: SessionKeys,
    senders: HashMap<u32, Heard>,
}

impl Receiver {
    pub fn new(master: &MasterKey) -> Receiver {
        Receiver { keys: SessionKeys::new(master), senders: HashMap::new() }
    }

    /// The whole packet number that a sequence number most likely has (RFC 3711, 3.3.1).
    fn estimate(highest: u64, sequence: u16) -> u64 {
        let (rollover, last) = (highest >> 16, (highest & 0xFFFF) as u16);
        let guessed = if last < 0x8000 {
            if sequence > last && sequence - last > 0x8000 { rollover.wrapping_sub(1) } else { rollover }
        } else if last - 0x8000 > sequence {
            rollover + 1
        } else {
            rollover
        };
        ((guessed & 0xFFFF_FFFF) << 16) | u64::from(sequence)
    }

    /// Gives the plain packet. None for a packet that is not authentic, that came before (a replay), that is too old,
    /// or that is cut short: such a packet changes nothing here.
    pub fn unprotect(&mut self, protected: &[u8]) -> Option<Vec<u8>> {
        let length = protected.len().checked_sub(TAG_LENGTH)?;
        let (packet, tag) = protected.split_at(length);
        let start = payload_start(packet)?;
        let (source, sequence) = (source_of(packet), sequence_of(packet));
        let heard = self.senders.get(&source).copied();
        let index = heard.map_or(u64::from(sequence), |heard| Receiver::estimate(heard.highest, sequence));
        if let Some(heard) = heard {
            let behind = heard.highest.saturating_sub(index);
            if index <= heard.highest && (behind >= REPLAY_WINDOW || heard.taken & (1 << behind) != 0) {
                return None;
            }
        }
        // compared in constant time by the library
        self.keys.code(packet, (index >> 16) as u32)?.verify_truncated_left(tag).ok()?;
        let heard = match heard {
            Some(heard) if index > heard.highest => {
                let step = index - heard.highest;
                Heard { highest: index, taken: if step >= REPLAY_WINDOW { 1 } else { (heard.taken << step) | 1 } }
            }
            Some(heard) => Heard { taken: heard.taken | (1 << (heard.highest - index)), ..heard },
            None => {
                if self.senders.len() >= MOST_SENDERS {
                    self.senders.clear();
                }
                Heard { highest: index, taken: 1 }
            }
        };
        self.senders.insert(source, heard);
        let mut plain = packet.to_vec();
        self.keys.cipher_payload(source, index, &mut plain[start..]);
        Some(plain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hexadecimal: &str) -> Vec<u8> {
        let digits: Vec<u8> = hexadecimal.chars().filter_map(|character| character.to_digit(16)).map(|digit| digit as u8).collect();
        digits.chunks(2).map(|pair| pair[0] << 4 | pair[1]).collect()
    }

    /// RFC 3711, appendix B.3.
    fn master() -> MasterKey {
        let mut both = bytes("E1F97A0D3E018BE0D64FA32C06DE4139");
        both.extend(bytes("0EC675AD498AFEEBB6960B3AABE6"));
        MasterKey::from_bytes(&both).unwrap()
    }

    #[test]
    fn the_session_keys_are_those_of_the_standard() {
        // RFC 3711, appendix B.3: key derivation
        assert_eq!(derive(&master(), 0, 16), bytes("C61E7A93744F39EE10734AFE3FF7A087"));
        assert_eq!(derive(&master(), 2, 14), bytes("30CBBC08863D8C85D49DB34A9AE1"));
        let authentication = derive(&master(), 1, 94);
        let expected = "CEBE321F6FF7716B6FD4AB49AF256A156D38BAA48F0A0ACF3C34E2359E6CDBCEE049646C43D9327AD175578EF72270986371C10C9A369AC2F94A8C5FBCDDDC256D6E919A48B610EF17C2041E474035766B68642C59BBFC2F34DB60DBDFB2";
        assert_eq!(authentication, bytes(expected));
    }

    #[test]
    fn the_key_stream_is_that_of_the_standard() {
        // RFC 3711, appendix B.2: the session key and salt are given; sender source, rollover and sequence are zero
        let cipher = Aes128::new_from_slice(&bytes("2B7E151628AED2A6ABF7158809CF4F3C")).unwrap();
        let mut start = [0u8; 16];
        start[..14].copy_from_slice(&bytes("F0F1F2F3F4F5F6F7F8F9FAFBFCFD"));
        let stream = key_stream(&cipher, start, 16 * 0xFF02);
        let block = |number: usize| stream[16 * number..16 * number + 16].to_vec();
        assert_eq!(block(0), bytes("E03EAD0935C95E80E166B16DD92B4EB4"));
        assert_eq!(block(1), bytes("D23513162B02D0F72A43A2FE4A5F97AB"));
        assert_eq!(block(2), bytes("41E95B3BB0A2E8DD477901E4FCA894C0"));
        assert_eq!(block(0xFEFF), bytes("EC8CDF7398607CB0F2D21675EA9EA1E4"));
        assert_eq!(block(0xFF00), bytes("362B7C3C6773516318A077D7FC5073AE"));
        assert_eq!(block(0xFF01), bytes("6A2CC3787889374FBEB4C81B17BA6C44"));
    }

    #[test]
    fn a_whole_packet_is_that_of_the_reference_library() {
        // the test packet of libsrtp (srtp_driver.c, srtp_validate), which uses the master key of RFC 3711, appendix B.3
        let plain = bytes("800F1234DECAFBADCAFEBABEABABABABABABABABABABABABABABABAB");
        let protected = bytes("800F1234DECAFBADCAFEBABE4E55DC4CE79978D88CA4D215949D2402B78D6ACC99EA179B8DBB");
        assert_eq!(Sender::new(&master()).protect(&plain), Some(protected.clone()));
        assert_eq!(Receiver::new(&master()).unprotect(&protected), Some(plain));
    }

    fn packet(sequence: u16, source: u32) -> Vec<u8> {
        crate::packet::build(9, sequence, u32::from(sequence) * 160, source, &[sequence as u8; 160])
    }

    #[test]
    fn a_changed_packet_a_replay_and_a_wrong_key_are_refused() {
        let (mut sender, mut receiver) = (Sender::new(&master()), Receiver::new(&master()));
        let first = sender.protect(&packet(1, 7)).unwrap();
        assert_ne!(first[12..172], packet(1, 7)[12..], "the payload is not readable");
        assert_eq!(first[..12], packet(1, 7)[..12], "the header stays plain");
        for place in [1, 20, first.len() - 1] {
            let mut changed = first.clone();
            changed[place] ^= 1;
            assert_eq!(receiver.unprotect(&changed), None, "byte {place}");
        }
        assert_eq!(receiver.unprotect(&first[..first.len() - 1]), None, "cut short");
        assert_eq!(receiver.unprotect(&packet(1, 7)), None, "a plain packet");
        assert_eq!(receiver.unprotect(&first), Some(packet(1, 7)));
        assert_eq!(receiver.unprotect(&first), None, "the same packet again");
        let other = MasterKey::from_bytes(&[5; 30]).unwrap();
        assert_eq!(Receiver::new(&other).unprotect(&first), None, "another key");
    }

    #[test]
    fn packets_out_of_order_and_past_the_wrap_of_the_sequence_are_read() {
        let (mut sender, mut receiver) = (Sender::new(&master()), Receiver::new(&master()));
        let mut held = None;
        // four times around the 16 bit sequence number; every 1000th packet comes two packets late
        for count in 0..200_000u32 {
            let sequence = (65_000 + count) as u16;
            let protected = sender.protect(&packet(sequence, 9)).unwrap();
            if count % 1000 == 500 {
                held = Some((count + 2, sequence, protected));
                continue;
            }
            assert_eq!(receiver.unprotect(&protected), Some(packet(sequence, 9)), "packet {count}");
            if let Some((_, late, protected)) = held.take_if(|(due, _, _)| *due == count) {
                assert_eq!(receiver.unprotect(&protected), Some(packet(late, 9)), "late packet before {count}");
                assert_eq!(receiver.unprotect(&protected), None, "and only once");
            }
        }
        assert_eq!(sender.rollover, 4);
    }

    #[test]
    fn a_packet_older_than_the_window_is_refused_and_a_new_sender_is_followed() {
        let (mut sender, mut receiver) = (Sender::new(&master()), Receiver::new(&master()));
        let old = sender.protect(&packet(10, 1)).unwrap();
        for sequence in 11..=80 {
            let protected = sender.protect(&packet(sequence, 1)).unwrap();
            assert!(receiver.unprotect(&protected).is_some());
        }
        assert_eq!(receiver.unprotect(&old), None, "70 packets late");
        // the far side moved the call: another sender source, its numbers from the start
        let mut moved = Sender::new(&master());
        assert_eq!(receiver.unprotect(&moved.protect(&packet(0, 2)).unwrap()), Some(packet(0, 2)));
    }

    #[test]
    fn the_key_of_a_description_reads_back_and_is_never_printed() {
        let key = master();
        assert_eq!(key.inline(), "inline:4fl6DT4Bi+DWT6MsBt5BOQ7Gda1Jiv7rtpYLOqvm");
        assert_eq!(MasterKey::from_inline(&key.inline()), Some(key));
        assert_eq!(MasterKey::from_inline(&format!("{}|2^31", key.inline())), Some(key), "a lifetime is allowed");
        assert_eq!(MasterKey::from_inline(&format!("{}|2^31|1:4", key.inline())), None, "a key index is not read");
        assert_eq!(MasterKey::from_inline("inline:c2hvcnQ="), None, "too short");
        assert_eq!(MasterKey::from_inline(&key.inline()[7..]), None);
        assert_eq!(format!("{key:?}"), "MasterKey(not shown)");
        assert_ne!(MasterKey::random(), MasterKey::random());
    }
}
