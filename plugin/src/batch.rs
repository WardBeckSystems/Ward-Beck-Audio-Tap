// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Bit Spitter batch: a set of unusual AES67 flows in the IPv4 multicast blocks.
//!
//! - Only 224/4. Never 240/4 Class E, never 224.0.0/24 link-local, never 239.69 (the TAP's own set).
//! - Each flow is its own MXL (Media eXchange Layer) flow (mxl) and its own transmitter (aes67, /api/batch).
//!
//! Why a separate file: the mxl and aes67 apps both use this table. It is here one time, so that neither app
//! depends on the other.
//!
//! Group: `<block 1>.<block 2>.<host octet 4>.1`, so two TAPs never use the same group. The exception is
//! 234/8 (RFC 6034 unicast-prefix-based): 234.<host /24>, the one group that the prefix owns.

use std::net::Ipv4Addr;

/// One batch flow. Why: the mxl app makes its MXL flow, and the aes67 app makes its transmitter.
pub struct BatchFlow {
    /// The short key: the MXL flow is `wbs-flow-batch-<key>`. The transmitter has the same id.
    pub key: &'static str,
    /// The name of the transmitter (SDP (Session Description Protocol) s=): its block.
    pub name: &'static str,
    /// The first two octets of the block (234: the unicast prefix, see `group`).
    pub block: [u8; 2],
    pub channels: usize,
    pub rate: u32,
    /// Frames per packet (6 = 125 µs, 12 = 250 µs, 16 = 333 µs, 48 = 1 millisecond, 192 = 4 milliseconds at
    /// 48 kHz).
    pub frames: usize,
}

/// Makes one BatchFlow. Why: the table FLOWS stays one line for each flow.
const fn batch_flow(key: &'static str, name: &'static str, block: [u8; 2], channels: usize, rate: u32, frames: usize) -> BatchFlow {
    BatchFlow { key, name, block, channels, rate, frames }
}

/// The batch, by block: local scope, organisation-local, the rest of 239/8, then SSM (Source-Specific Multicast), GLOP / AD-HOC,
/// unicast-prefix and the reserved middle (225-231, RFC 5771). Each packet fits in one Ethernet frame.
///
/// Why: the batch tests a receiver with each multicast block, channel count, rate and packet time.
pub const FLOWS: [BatchFlow; 14] = [
    batch_flow("239-255", "Batch 239.255 local", [239, 255], 2, 48000, 48),
    batch_flow("239-254", "Batch 239.254 local", [239, 254], 8, 44100, 48),
    batch_flow("239-253", "Batch 239.253 local", [239, 253], 1, 48000, 192),
    batch_flow("239-192", "Batch 239.192 org", [239, 192], 4, 48000, 48),
    batch_flow("239-193", "Batch 239.193 org", [239, 193], 16, 48000, 12),
    batch_flow("239-195", "Batch 239.195 org", [239, 195], 6, 48000, 16),
    batch_flow("239-1", "Batch 239.1 plant", [239, 1], 8, 48000, 6),
    batch_flow("239-100", "Batch 239.100 plant", [239, 100], 2, 96000, 96),
    batch_flow("232-10", "Batch 232 SSM", [232, 10], 2, 48000, 48),
    batch_flow("233-252", "Batch 233.252 ad hoc", [233, 252], 4, 88200, 96),
    batch_flow("224-3", "Batch 224.3 ad hoc", [224, 3], 5, 48000, 48),
    batch_flow("234", "Batch 234 prefix", [234, 0], 3, 48000, 48),
    batch_flow("228-20", "Batch 228 reserved", [228, 20], 2, 48000, 12),
    batch_flow("230-30", "Batch 230 reserved", [230, 30], 1, 96000, 48),
];

impl BatchFlow {
    /// Gives the MXL flow id `wbs-flow-batch-<key>`. Why: the mxl and aes67 apps must use the same id.
    pub fn flow_id(&self) -> String {
        format!("wbs-flow-batch-{}", self.key)
    }

    /// Gives the multicast group of the flow for a TAP at `host`. Why: two TAPs must not send to the same group.
    pub fn group(&self, host: Ipv4Addr) -> Ipv4Addr {
        let host_octets = host.octets();
        if self.block[0] == 234 {
            return Ipv4Addr::new(234, host_octets[0], host_octets[1], host_octets[2]);
        }
        Ipv4Addr::new(self.block[0], self.block[1], host_octets[3], 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_multicast_only_and_unique() {
        for host in [Ipv4Addr::new(192, 168, 1, 50), Ipv4Addr::new(10, 0, 0, 7), Ipv4Addr::LOCALHOST] {
            let groups: Vec<Ipv4Addr> = FLOWS.iter().map(|flow| flow.group(host)).collect();
            for (flow, group) in FLOWS.iter().zip(&groups) {
                let octets = group.octets();
                assert!((224..=239).contains(&octets[0]), "{} {group}: not multicast", flow.key);
                assert!(!(octets[0] == 224 && octets[1] == 0 && octets[2] == 0), "{group}: link-local");
                assert!(!(octets[0] == 239 && octets[1] == 69), "{group}: the TAP's own 239.69");
                assert!(!(octets[0] == 239 && octets[1] == 255 && octets[2] == 255), "{group}: SAP");
            }
            let mut unique = groups.clone();
            unique.sort();
            unique.dedup();
            assert_eq!(unique.len(), groups.len(), "groups unique");
        }
    }

    #[test]
    fn ethernet_macs_do_not_alias() {
        // 01:00:5e + the low 23 bits: 32 groups share a MAC (Media Access Control) address. The batch must not share
        // one with the TAP's own 239.69.<host>.<flow> or with each other (234 follows the host, so the test leaves it
        // out).
        let host = Ipv4Addr::new(192, 168, 1, 50);
        let mac = |group: Ipv4Addr| {
            let octets = group.octets();
            ((octets[1] & 0x7f) as u32) << 16 | (octets[2] as u32) << 8 | octets[3] as u32
        };
        let mut addresses: Vec<u32> = FLOWS.iter().filter(|flow| flow.block[0] != 234).map(|flow| mac(flow.group(host))).collect();
        addresses.extend((1..=254).map(|last_octet| mac(Ipv4Addr::new(239, 69, 50, last_octet))));
        let address_count = addresses.len();
        addresses.sort();
        addresses.dedup();
        assert_eq!(addresses.len(), address_count);
    }

    #[test]
    fn every_packet_fits_one_frame() {
        for flow in &FLOWS {
            assert!(12 + flow.frames * flow.channels * 3 <= 1440, "{}", flow.key);
            assert!(flow.channels >= 1 && flow.frames >= 6);
        }
    }
}
