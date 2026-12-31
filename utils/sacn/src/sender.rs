// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sender: one UDP (User Datagram Protocol) socket for all the universes of one source.
//!
//! The rules it keeps (E1.31-2018 §6.6, §6.7):
//! - at most 44 packets a second for each universe (`MINIMUM_INTERVAL`: the DMX512 refresh rate of a full universe);
//! - a changed universe goes at once (inside that limit), then three more times at the full rate;
//! - an unchanged universe then goes only as a keep-alive, each `KEEP_ALIVE` (800 milliseconds; a receiver gives up
//!   after 2.5 seconds of silence);
//! - each universe has its own sequence number, one more for each packet;
//! - at the end of a stream, three packets with the "stream terminated" option, so a receiver lets go at once.
//!
//! Multicast goes to 239.255.hi.lo:5568 with TTL (Time To Live) 1 (the local network), on the network interface that
//! `set_interface` chooses; with no choice, on the one that the system picks. Unicast goes to one address, for a node
//! that does not join groups, or a test on 127.0.0.1; the system's routing picks its interface.

use crate::packet::{encode, encode_discovery, DataPacket, DISCOVERY_UNIVERSE, OPTION_TERMINATED, UNIVERSES_PER_PAGE};
use crate::{multicast_address, valid_universe, Cid, PORT, PRIORITY_DEFAULT};
use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};
use wbs_net::GatedSocket;

/// The shortest time between two packets of one universe: 1/44 second.
pub const MINIMUM_INTERVAL: Duration = Duration::from_micros(22_728);
/// The keep-alive of an unchanged universe.
pub const KEEP_ALIVE: Duration = Duration::from_millis(800);
/// The packets of the same data at the full rate after a change, before the keep-alive.
const REPEATS: u8 = 3;

/// Where the packets go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    /// each universe to its own group 239.255.hi.lo
    Multicast,
    /// every universe to this one address
    Unicast(Ipv4Addr),
}

impl Destination {
    /// Reads "" / "multicast" as Multicast, an IPv4 (Internet Protocol version 4) address as Unicast. An IPv6
    /// (Internet Protocol version 6) address is refused: the socket is IPv4 and could never send to it. Why: the settings
    /// keep the text.
    pub fn parse(text: &str) -> Result<Destination, String> {
        let text = text.trim();
        if text.is_empty() || text.eq_ignore_ascii_case("multicast") {
            return Ok(Destination::Multicast);
        }
        match text.parse::<IpAddr>() {
            Ok(IpAddr::V4(address)) => Ok(Destination::Unicast(address)),
            Ok(IpAddr::V6(_)) => Err(format!("an IPv6 address cannot be used, sACN is sent over IPv4 only: give an IPv4 address, not {text}")),
            Err(_) => Err(format!("not an IPv4 address: {text}")),
        }
    }
}

/// What the sender keeps for one universe.
#[derive(Debug)]
struct UniverseState {
    sequence: u8,
    last: Vec<u8>,
    sent_at: Option<Instant>,
    /// the packets of `last` still to send at the full rate
    repeats: u8,
}

/// The time between two universe discovery announcements (E1.31 E131_UNIVERSE_DISCOVERY_INTERVAL).
pub const DISCOVERY_INTERVAL: Duration = Duration::from_secs(10);

/// The sender of one source (one CID, one name, one priority).
pub struct Sender {
    socket: GatedSocket,
    cid: Cid,
    name: String,
    priority: u8,
    destination: Destination,
    /// the IPv4 address of the network interface of the multicast packets; None = the system picks
    interface: Option<Ipv4Addr>,
    port: u16,
    universe_states: BTreeMap<u16, UniverseState>,
    /// when the universes were last announced (universe discovery)
    announced_at: Option<Instant>,
    /// packets sent since the start (for the face's readout and the tests)
    pub sent: u64,
}

impl Sender {
    /// Opens the socket (any local port). Why: one socket sends every universe.
    pub fn new(cid: Cid, name: &str, destination: Destination) -> io::Result<Sender> {
        let socket = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)))?;
        let _ = socket.set_multicast_loop_v4(true);
        Ok(Sender {
            socket: GatedSocket::new(socket.into()).for_module("sacn", wbs_net::Traffic::Announcement),
            cid,
            name: name.into(),
            priority: PRIORITY_DEFAULT,
            destination,
            interface: None,
            port: PORT,
            universe_states: BTreeMap::new(),
            announced_at: None,
            sent: 0,
        })
    }
    /// Sets the UDP port (5568 by default). Why: a test sends to a random port of 127.0.0.1.
    pub fn with_port(mut self, port: u16) -> Sender {
        self.port = port;
        self
    }
    /// Sets the priority (0 … 200).
    pub fn set_priority(&mut self, priority: u8) {
        self.priority = priority.min(crate::PRIORITY_MAXIMUM);
    }
    /// Sets the source name.
    pub fn set_name(&mut self, name: &str) {
        self.name = name.into();
    }
    /// Gives the destination.
    pub fn destination(&self) -> Destination {
        self.destination
    }
    /// Sets the network interface of the multicast packets by its IPv4 address; None = the system picks. The streams
    /// sent before end first (on the old interface). Unicast is not touched.
    ///
    /// An error means that the address is not one of this machine: the caller then drops the sender, so that nothing
    /// leaves on another interface.
    pub fn set_interface(&mut self, interface: Option<Ipv4Addr>) -> io::Result<()> {
        if interface != self.interface {
            self.terminate_all();
            self.socket.set_interface(interface)?;
            self.interface = interface;
        }
        Ok(())
    }
    /// Gives the universes sent so far (and not terminated).
    pub fn universes(&self) -> Vec<u16> {
        self.universe_states.keys().copied().collect()
    }

    /// Gives the socket address of a universe.
    fn address(&self, universe: u16) -> SocketAddr {
        match self.destination {
            Destination::Multicast => SocketAddr::from((multicast_address(universe), self.port)),
            Destination::Unicast(address) => SocketAddr::from((address, self.port)),
        }
    }

    /// Sends one packet of `universe` with `options`, one more on its sequence.
    fn send(&mut self, universe: u16, slots: &[u8], options: u8) -> io::Result<()> {
        let address = self.address(universe);
        let state = self.universe_states.entry(universe).or_insert(UniverseState { sequence: 0, last: Vec::new(), sent_at: None, repeats: 0 });
        let sequence = state.sequence;
        state.sequence = state.sequence.wrapping_add(1);
        let bytes = encode(&DataPacket {
            cid: self.cid, source_name: &self.name, priority: self.priority, sync_address: 0, sequence, options,
            universe, start_code: 0, slots,
        });
        self.socket.send_to(&bytes, address)?;
        self.sent += 1;
        Ok(())
    }

    /// Offers the data of a universe at time `now`. It sends when the data changed (no faster than 44 hertz), during
    /// the repeats after a change, or when the keep-alive is due. Gives true when it sent.
    ///
    /// Why: the caller offers every universe at each tick; the sender keeps the rules of the wire.
    pub fn offer(&mut self, universe: u16, slots: &[u8], now: Instant) -> io::Result<bool> {
        if !valid_universe(universe) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("universe {universe} is not 1 … 63999")));
        }
        let due = match self.universe_states.get_mut(&universe) {
            None => true,
            Some(state) => {
                let since = state.sent_at.map(|sent_at| now.saturating_duration_since(sent_at)).unwrap_or(Duration::MAX);
                if since < MINIMUM_INTERVAL {
                    false
                } else if state.last != slots {
                    state.repeats = REPEATS;
                    true
                } else if state.repeats > 0 {
                    state.repeats -= 1;
                    true
                } else {
                    since >= KEEP_ALIVE
                }
            }
        };
        if !due {
            return Ok(false);
        }
        self.send(universe, slots, 0)?;
        let state = self.universe_states.get_mut(&universe).expect("sent");
        if state.last != slots {
            state.last = slots.to_vec();
            state.repeats = REPEATS;
        }
        state.sent_at = Some(now);
        Ok(true)
    }

    /// Announces the universes being sent (E1.31 universe discovery) when the ten seconds since the last announcement
    /// have passed; the caller calls it at each tick. It goes to the discovery group, or to the one unicast address:
    /// a sender set to unicast puts nothing on multicast. Gives true when it sent.
    pub fn announce(&mut self, now: Instant) -> io::Result<bool> {
        let universes = self.universes();
        if universes.is_empty() || self.announced_at.is_some_and(|announced_at| now.saturating_duration_since(announced_at) < DISCOVERY_INTERVAL) {
            return Ok(false);
        }
        self.announced_at = Some(now);
        let pages: Vec<&[u16]> = universes.chunks(UNIVERSES_PER_PAGE).collect();
        for (page, listed) in pages.iter().enumerate() {
            let bytes = encode_discovery(self.cid, &self.name, listed, page as u8, (pages.len() - 1) as u8);
            self.socket.send_to(&bytes, self.address(DISCOVERY_UNIVERSE))?;
        }
        Ok(true)
    }

    /// Ends the stream of a universe: three packets with "stream terminated" (its last data), then forgets it.
    pub fn terminate(&mut self, universe: u16) -> io::Result<()> {
        let Some(last) = self.universe_states.get(&universe).map(|state| state.last.clone()) else { return Ok(()) };
        for _ in 0..3 {
            self.send(universe, &last, OPTION_TERMINATED)?;
        }
        self.universe_states.remove(&universe);
        Ok(())
    }

    /// Ends every stream. Why: SACN (Streaming Architecture for Control Networks) off, a new destination or a smaller map.
    pub fn terminate_all(&mut self) {
        for universe in self.universes() {
            let _ = self.terminate(universe);
        }
    }

    /// Sets the destination; the streams sent before end first (at the old destination).
    pub fn set_destination(&mut self, destination: Destination) {
        if destination != self.destination {
            self.terminate_all();
            self.destination = destination;
        }
    }
}

impl Drop for Sender {
    /// A dropped sender ends its streams, so no receiver waits 2.5 seconds on it.
    fn drop(&mut self) {
        self.terminate_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse;

    /// A receiver on 127.0.0.1 at a random port (never the multicast group), and a sender aimed at it.
    fn pair() -> (UdpSocket, Sender) {
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        let port = receiver.local_addr().unwrap().port();
        let sender = Sender::new(Cid::random(), "WBS TEST", Destination::Unicast("127.0.0.1".parse().unwrap())).unwrap().with_port(port);
        (receiver, sender)
    }

    fn receive(receiver: &UdpSocket) -> crate::Parsed {
        let mut datagram = [0u8; 700];
        let byte_count = receiver.recv(&mut datagram).unwrap();
        parse(&datagram[..byte_count]).unwrap()
    }

    /// Nothing to announce sends nothing; then the universes go at once, and again only after ten seconds.
    #[test]
    fn announces_every_ten_seconds() {
        let (receiver, mut sender) = pair();
        let start = Instant::now();
        assert!(!sender.announce(start).unwrap());
        sender.offer(7, &[1; 3], start).unwrap();
        receive(&receiver);
        assert!(sender.announce(start).unwrap());
        let mut datagram = [0u8; 700];
        let byte_count = receiver.recv(&mut datagram).unwrap();
        assert_eq!(&datagram[118..byte_count], &[0, 0, 0, 7]);
        assert!(!sender.announce(start + Duration::from_secs(9)).unwrap());
        assert!(sender.announce(start + DISCOVERY_INTERVAL).unwrap());
    }

    /// Change, 3 repeats, then silence until the keep-alive; the 44 hertz limit holds; sequence counts up.
    #[test]
    fn rate_limit_repeats_and_keep_alive() {
        let (receiver, mut sender) = pair();
        let start = Instant::now();
        let data = vec![9u8; 6];
        assert!(sender.offer(7, &data, start).unwrap());
        assert!(!sender.offer(7, &[1u8; 6], start + Duration::from_millis(10)).unwrap(), "44 Hz limit");
        let mut time = start;
        for _ in 0..3 {
            time += MINIMUM_INTERVAL;
            assert!(sender.offer(7, &data, time).unwrap(), "repeat after a change");
        }
        time += MINIMUM_INTERVAL;
        assert!(!sender.offer(7, &data, time).unwrap(), "unchanged: quiet");
        assert!(sender.offer(7, &data, time + KEEP_ALIVE).unwrap(), "keep-alive");
        let sequences: Vec<u8> = (0..5).map(|_| receive(&receiver).sequence).collect();
        assert_eq!(sequences, [0, 1, 2, 3, 4]);
        assert_eq!(sender.sent, 5);
    }

    /// The data arrives byte for byte with the universe and the name; terminate sends three terminated packets.
    #[test]
    fn data_arrives_and_terminate_ends_it() {
        let (receiver, mut sender) = pair();
        sender.set_priority(150);
        let data: Vec<u8> = (0..512).map(|slot_index| (slot_index * 7) as u8).collect();
        sender.offer(300, &data, Instant::now()).unwrap();
        let packet = receive(&receiver);
        assert_eq!((packet.universe, packet.priority, packet.source_name.as_str(), packet.slots), (300, 150, "WBS TEST", data.clone()));
        sender.terminate(300).unwrap();
        for _ in 0..3 {
            let packet = receive(&receiver);
            assert_eq!(packet.options & OPTION_TERMINATED, OPTION_TERMINATED);
            assert_eq!(packet.slots, data);
        }
        assert!(sender.universes().is_empty());
        assert!(sender.offer(0, &data, Instant::now()).is_err(), "universe 0 is reserved");
    }

    /// The interface is set on the socket; None gives the choice back to the system; an address that this machine does
    /// not have is an error. (RFC (Request For Comments) 5737 keeps 192.0.2.0/24 for documents: no machine has it.)
    #[test]
    fn interface_is_set_on_the_socket() {
        let mut sender = Sender::new(Cid::random(), "WBS TEST", Destination::Multicast).unwrap();
        sender.set_interface(Some(Ipv4Addr::LOCALHOST)).unwrap();
        assert_eq!(sender.socket.socket().multicast_if_v4().unwrap(), Ipv4Addr::LOCALHOST);
        sender.set_interface(None).unwrap();
        assert_eq!(sender.socket.socket().multicast_if_v4().unwrap(), Ipv4Addr::UNSPECIFIED);
        assert!(sender.set_interface(Some(Ipv4Addr::new(192, 0, 2, 1))).is_err());
    }

    /// On a wired adapter the multicast packet is byte for byte the packet of the standard; on a wireless one nothing
    /// leaves and the error says why; when the adapter is opened the stream goes on. The loopback stands for both, so
    /// nothing goes to a real interface.
    #[test]
    fn a_wireless_adapter_sends_nothing() {
        use wbs_net::{set_adapters_for_test, Medium, NetworkAdapter};
        let _serial = wbs_common::profile::serial();
        let adapter = |medium| Some(vec![NetworkAdapter::new(1, "test0", medium, &[Ipv4Addr::LOCALHOST])]);
        let receiver = UdpSocket::bind("0.0.0.0:0").unwrap();
        receiver.join_multicast_v4(&multicast_address(7), &Ipv4Addr::LOCALHOST).unwrap();
        receiver.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
        let cid = Cid::random();
        let start = Instant::now();
        set_adapters_for_test(adapter(Medium::Wired));
        let mut sender = Sender::new(cid, "WBS TEST", Destination::Multicast).unwrap().with_port(receiver.local_addr().unwrap().port());
        sender.set_interface(Some(Ipv4Addr::LOCALHOST)).unwrap();
        assert!(sender.offer(7, &[1; 512], start).unwrap());
        let mut datagram = [0u8; 700];
        let byte_count = receiver.recv(&mut datagram).unwrap();
        let expected = encode(&DataPacket { cid, source_name: "WBS TEST", priority: PRIORITY_DEFAULT, sync_address: 0, sequence: 0, options: 0, universe: 7, start_code: 0, slots: &[1; 512] });
        assert_eq!(&datagram[..byte_count], &expected[..]);

        set_adapters_for_test(adapter(Medium::Wireless));
        let refusal = sender.offer(7, &[2; 512], start + Duration::from_secs(1)).unwrap_err();
        assert!(refusal.to_string().contains("test0 is wireless"), "{refusal}");
        assert!(receiver.recv(&mut datagram).is_err(), "nothing was sent");
        assert_eq!(sender.sent, 1);

        set_adapters_for_test(adapter(Medium::Wired));
        assert!(sender.offer(7, &[2; 512], start + Duration::from_secs(2)).unwrap());
        assert!(receiver.recv(&mut datagram).is_ok());
        set_adapters_for_test(None);
    }

    /// The destination text: empty = multicast, an IPv4 address = unicast, an IPv6 address or other text an error.
    #[test]
    fn destination_parse() {
        assert_eq!(Destination::parse("").unwrap(), Destination::Multicast);
        assert_eq!(Destination::parse("10.0.0.9").unwrap(), Destination::Unicast("10.0.0.9".parse().unwrap()));
        assert!(Destination::parse("nowhere").is_err());
        for text in ["::1", "fe80::1", "2001:db8::9", "::ffff:10.0.0.9"] {
            let message = Destination::parse(text).unwrap_err();
            assert!(message.contains("IPv6 address cannot be used") && message.contains(text), "{message}");
        }
    }
}
