// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! sACN (Streaming Architecture for Control Networks): ANSI (American National Standards Institute) E1.31-2018,
//! "Lightweight streaming protocol for transport of DMX512 using ACN" (Architecture for Control Networks) (crate
//! wbs-sacn).
//!
//! Why: the user (2026-12-19: "in the pod 22, I would like the ability to express this as SACN lighting", "the number
//! of lights as fixtures", "each is a COLOUR", "AND THE DMX gets generated for all the VU meters"). (DMX (Digital
//! Multiplex lighting control), VU (Volume Unit).) The meters'
//! lamps go out as DMX fixtures (apps/x-meter-sacn), and the LIGHTING bucket drives the studio rig (apps/x-lighting).
//! Both send through this one sender.
//!
//! - packet.rs: the E1.31 data packet (root layer, framing layer, DMP (Device Management Protocol (E1.31 layer))
//!   layer), built and read byte for byte.
//! - claim.rs: which universes a source sends, so that another source of the Tap keeps off them.
//! - cid.rs: the CID (the source's UUID (Universally Unique Identifier), 16 bytes), made once and kept by the caller.
//! - sender.rs: one UDP (User Datagram Protocol) socket, the universe → 239.255.hi.lo:5568 multicast groups (or one
//!   unicast address), the 44 hertz limit for each universe, the keep-alive of an unchanged universe, the sequence numbers and the three
//!   "stream terminated" packets at the end.
//!
//! One dependency: `socket2`, to set the network interface of the multicast packets (the standard library cannot).

mod cid;
mod claim;
mod packet;
mod sender;

pub use cid::Cid;
pub use claim::{claimed, Claim, CLAIM_LIFETIME};
pub use packet::{encode, encode_discovery, parse, DataPacket, Parsed, DISCOVERY_UNIVERSE, OPTION_FORCE_SYNCHRONISATION, OPTION_PREVIEW, OPTION_TERMINATED, UNIVERSES_PER_PAGE};
pub use sender::{Destination, Sender, DISCOVERY_INTERVAL, KEEP_ALIVE, MINIMUM_INTERVAL};

/// The UDP port of sACN (ACN_SDT_MULTICAST_PORT, E1.31 §9.3.1).
pub const PORT: u16 = 5568;
/// The lowest data universe (E1.31 §9.1.1: 0 and 64000 … 65535 are reserved; 64214 is the discovery universe).
pub const UNIVERSE_MINIMUM: u16 = 1;
/// The highest data universe.
pub const UNIVERSE_MAXIMUM: u16 = 63999;
/// The DMX512 slots of one universe (after the START code).
pub const SLOTS: usize = 512;
/// The default priority of a source (E1.31 §6.2.3: 0 … 200, default 100).
pub const PRIORITY_DEFAULT: u8 = 100;
/// The highest priority.
pub const PRIORITY_MAXIMUM: u8 = 200;

/// Gives the IPv4 multicast group of a universe: 239.255.hi.lo (E1.31 §9.3.1).
///
/// Why: a receiver joins the group of each universe that it wants; the sender sends there.
pub fn multicast_address(universe: u16) -> std::net::Ipv4Addr {
    std::net::Ipv4Addr::new(239, 255, (universe >> 8) as u8, (universe & 0xff) as u8)
}

/// Tells if `universe` is a data universe (1 … 63999). Why: the settings and the sender refuse the reserved ones.
pub fn valid_universe(universe: u16) -> bool {
    (UNIVERSE_MINIMUM..=UNIVERSE_MAXIMUM).contains(&universe)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Universe 1 is 239.255.0.1, 256 is 239.255.1.0, 63999 is 239.255.249.255 (E1.31 Table 9-10 form).
    #[test]
    fn universes_map_to_their_groups() {
        assert_eq!(multicast_address(1).to_string(), "239.255.0.1");
        assert_eq!(multicast_address(256).to_string(), "239.255.1.0");
        assert_eq!(multicast_address(63999).to_string(), "239.255.249.255");
        assert!(!valid_universe(0) && valid_universe(1) && valid_universe(63999) && !valid_universe(64214));
    }
}
