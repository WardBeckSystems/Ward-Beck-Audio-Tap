// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Art-Net: the second way the rig leaves the Tap (XTM (Ward-Beck XTM console) issue 206: "Tap sACN / Art-Net sender").
//!
//! The ArtDmx packet of Art-Net 4 over UDP (User Datagram Protocol) port 6454, DMX (Digital Multiplex lighting control)
//! slots 1 … 512, to one node's IPv4 address: Art-Net 4 has ArtDmx unicast, so without an address nothing is sent.
//! The Port-Address is the universe number itself (universe 101 is Net 0, Sub-Net 6, Universe 5). There is no
//! discovery (`ArtPoll`), no priority and no stream termination.
//!
//! A changed universe goes at once (at most 44 packets a second), an unchanged one each 800 milliseconds.

use std::collections::BTreeMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Instant;
use wbs_net::GatedSocket;

/// The UDP port of Art-Net.
pub const PORT: u16 = 6454;
/// The highest Port-Address (15 bits).
pub const PORT_ADDRESS_MAXIMUM: u16 = 32767;

/// Builds one ArtDmx packet for a full universe.
pub fn encode(universe: u16, sequence: u8, slots: &[u8; 512]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(18 + slots.len());
    packet.extend_from_slice(b"Art-Net\0");
    packet.extend_from_slice(&0x5000u16.to_le_bytes()); // OpDmx, low byte first
    packet.extend_from_slice(&[0, 14, sequence, 0]); // protocol version 14, sequence, physical port
    packet.extend_from_slice(&universe.to_le_bytes()); // Sub-Net and Universe, then Net
    packet.extend_from_slice(&(slots.len() as u16).to_be_bytes());
    packet.extend_from_slice(slots);
    packet
}

/// What the sender keeps for one universe.
struct UniverseState {
    sequence: u8,
    last: [u8; 512],
    sent_at: Instant,
}

/// The sender: one socket, one node.
pub struct Sender {
    socket: GatedSocket,
    node: SocketAddr,
    universe_states: BTreeMap<u16, UniverseState>,
    /// packets sent since the sender was made
    pub sent: u64,
}

impl Sender {
    /// Opens the socket (any local port) for one node.
    pub fn new(node: Ipv4Addr) -> io::Result<Sender> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        Ok(Sender { socket: GatedSocket::new(socket.into()).for_module("art-net", wbs_net::Traffic::Announcement), node: SocketAddr::from((node, PORT)), universe_states: BTreeMap::new(), sent: 0 })
    }
    /// Sets the UDP port. Why: a test sends to a random port of 127.0.0.1.
    pub fn with_port(mut self, port: u16) -> Sender {
        self.node.set_port(port);
        self
    }
    /// Sets the node; a new node gets every universe at once.
    pub fn set_node(&mut self, node: Ipv4Addr) {
        if self.node.ip() != node {
            self.node.set_ip(node.into());
            self.universe_states.clear();
        }
    }
    /// Offers the data of a universe at time `now`: sent when it changed or the keep-alive is due.
    pub fn offer(&mut self, universe: u16, slots: &[u8; 512], now: Instant) -> io::Result<bool> {
        if universe > PORT_ADDRESS_MAXIMUM {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("Art-Net has no universe {universe}")));
        }
        let previous = self.universe_states.get(&universe);
        if let Some(state) = previous {
            let since = now.saturating_duration_since(state.sent_at);
            if since < wbs_sacn::MINIMUM_INTERVAL || (&state.last == slots && since < wbs_sacn::KEEP_ALIVE) {
                return Ok(false);
            }
        }
        // the sequence runs 1 … 255: 0 would tell the node to ignore it
        let sequence = previous.map_or(1, |state| state.sequence % 255 + 1);
        self.socket.send_to(&encode(universe, sequence, slots), self.node)?;
        self.universe_states.insert(universe, UniverseState { sequence, last: *slots, sent_at: now });
        self.sent += 1;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// The header byte for byte: "Art-Net", OpDmx, version 14, sequence, the Port-Address and the length of 512 slots.
    #[test]
    fn the_packet_byte_for_byte() {
        let packet = encode(0x0165, 7, &[9; 512]);
        assert_eq!(packet[..18], [b'A', b'r', b't', b'-', b'N', b'e', b't', 0, 0x00, 0x50, 0, 14, 7, 0, 0x65, 0x01, 0x02, 0x00]);
        assert_eq!((packet.len(), packet[18], packet[529]), (530, 9, 9));
    }

    /// Change at once (inside the 44 hertz limit), silence, keep-alive; the sequence skips 0.
    #[test]
    fn change_keep_alive_and_sequence() {
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        let mut sender = Sender::new(Ipv4Addr::LOCALHOST).unwrap().with_port(receiver.local_addr().unwrap().port());
        let start = Instant::now();
        let mut buffer = [0u8; 600];
        // each packet is read at once, so that the receiver's buffer never fills
        let mut sequence_received = || {
            receiver.recv(&mut buffer).unwrap();
            buffer[12]
        };
        assert!(sender.offer(101, &[1; 512], start).unwrap());
        assert_eq!(sequence_received(), 1);
        assert!(!sender.offer(101, &[2; 512], start + Duration::from_millis(10)).unwrap(), "44 Hz limit");
        assert!(!sender.offer(101, &[1; 512], start + Duration::from_millis(100)).unwrap(), "unchanged: quiet");
        let mut time = start + wbs_sacn::KEEP_ALIVE;
        assert!(sender.offer(101, &[1; 512], time).unwrap(), "keep-alive");
        assert_eq!(sequence_received(), 2);
        let mut sequences = Vec::new();
        for turn in 0..254 {
            time += wbs_sacn::MINIMUM_INTERVAL;
            assert!(sender.offer(101, &[(turn % 2) as u8 + 3; 512], time).unwrap());
            sequences.push(sequence_received());
        }
        assert_eq!((sequences[252], sequences[253]), (255, 1));
        assert!(sender.offer(PORT_ADDRESS_MAXIMUM + 1, &[0; 512], time).is_err());
    }
}
