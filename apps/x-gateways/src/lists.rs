// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The lists of the GATEWAYS rings and the stable ids of the flows the Tap names.
//!
//! Why a separate file: the lists are data, apart from the calls (lib.rs).

/// How many modules of each kind the bucket shows. Why: ten modules make a bucket (2 + 2 + 2 + 1 + blanks).
pub const ST2110: usize = 2;
pub const SRT: usize = 2;
pub const SDI: usize = 2;

/// The DeckLink video modes (mxl-decklink `src/config/videomodes.cpp`), the broadcast ones; `auto` (inputs only)
/// first. Why: the FORMAT ring of the X762.
pub const SDI_FORMATS: [&str; 23] = [
    "auto", "PAL", "NTSC", "HD720p50", "HD720p5994", "HD720p60", "HD1080i50", "HD1080i5994", "HD1080p2398", "HD1080p24",
    "HD1080p25", "HD1080p2997", "HD1080p30", "HD1080p50", "HD1080p5994", "HD1080p60", "4K2160p2398", "4K2160p24",
    "4K2160p25", "4K2160p2997", "4K2160p30", "4K2160p50", "4K2160p5994",
];

/// The SRT (Secure Reliable Transport) ports of the ring: the first 16 of the gateway's SRT_PORT_RANGE (9000-9099). Why: the PORT ring.
pub fn srt_ports() -> Vec<u16> {
    (9000..9016).collect()
}

/// The SRT latencies of the orange knob's detents, in milliseconds (libsrt's usual 4 × RTT (Round-Trip Time) range). Why: LATENCY.
pub const SRT_LATENCIES: [u32; 14] = [20, 40, 60, 80, 120, 160, 200, 250, 300, 400, 500, 750, 1000, 2000];

/// Gives a stable UUID (Universally Unique Identifier) for the Tap's name of a flow (`wbs-video-sdi-1`): two FNV-1a hashes, UUID version 8.
///
/// Why: an SDI (Serial Digital Interface) input's flow needs a UUID (mxl-decklink refuses the nil one), and the same input must keep its flow id
/// across restarts, so that every picker that took it still finds it.
pub fn uuid_of(name: &str) -> String {
    let fnv = |seed: u64| name.bytes().fold(seed, |hash, byte| (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3));
    let (first_hash, second_hash) = (fnv(0xcbf2_9ce4_8422_2325), fnv(0x8422_2325_cbf2_9ce4));
    let mut uuid_bytes = [0u8; 16];
    uuid_bytes[..8].copy_from_slice(&first_hash.to_be_bytes());
    uuid_bytes[8..].copy_from_slice(&second_hash.to_be_bytes());
    uuid_bytes[6] = (uuid_bytes[6] & 0x0f) | 0x80;
    uuid_bytes[8] = (uuid_bytes[8] & 0x3f) | 0x80;
    let hexadecimal: String = uuid_bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hexadecimal[0..8], &hexadecimal[8..12], &hexadecimal[12..16], &hexadecimal[16..20], &hexadecimal[20..32])
}

#[cfg(test)]
mod tests {
    /// The UUID is stable, well formed and differs by name.
    #[test]
    fn uuids_are_stable() {
        let first = super::uuid_of("wbs-video-sdi-1");
        assert_eq!(first, super::uuid_of("wbs-video-sdi-1"));
        assert_ne!(first, super::uuid_of("wbs-video-sdi-2"));
        assert_eq!(first.len(), 36);
        assert_eq!(&first[14..15], "8");
    }
}
