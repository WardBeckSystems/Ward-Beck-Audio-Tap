// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sender: one UDP socket for all the universes of one source.
//!
//! The rules it keeps (E1.31-2018 §6.6, §6.7):
//! - at most 44 packets a second for each universe (`MIN_INTERVAL`: the DMX512 refresh rate of a full universe);
//! - a changed universe goes at once (inside that limit), then three more times at the full rate;
//! - an unchanged universe then goes only as a keep-alive, each `KEEP_ALIVE` (800 ms; a receiver gives up after
//!   2.5 s of silence);
//! - each universe has its own sequence number, one more for each packet;
//! - at the end of a stream, three packets with the "stream terminated" option, so a receiver lets go at once.
//!
//! Multicast goes to 239.255.hi.lo:5568 with the system's default interface and TTL (1: the local network). Unicast
//! goes to one address, for a node that does not join groups, or a test on 127.0.0.1.

use crate::packet::{encode, DataPacket, OPT_TERMINATED};
use crate::{multicast_addr, valid_universe, Cid, PORT, PRIORITY_DEFAULT};
use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

/// The shortest time between two packets of one universe: 1/44 s.
pub const MIN_INTERVAL: Duration = Duration::from_micros(22_728);
/// The keep-alive of an unchanged universe.
pub const KEEP_ALIVE: Duration = Duration::from_millis(800);
/// The packets of the same data at the full rate after a change, before the keep-alive.
const REPEATS: u8 = 3;

/// Where the packets go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dest {
    /// each universe to its own group 239.255.hi.lo
    Multicast,
    /// every universe to this one address
    Unicast(IpAddr),
}

impl Dest {
    /// Reads "" / "multicast" as Multicast, an IP address as Unicast. Why: the settings keep the text.
    pub fn parse(s: &str) -> Result<Dest, String> {
        let s = s.trim();
        if s.is_empty() || s.eq_ignore_ascii_case("multicast") {
            return Ok(Dest::Multicast);
        }
        s.parse::<IpAddr>().map(Dest::Unicast).map_err(|_| format!("not an IP address: {s}"))
    }
}

/// What the sender keeps for one universe.
#[derive(Debug)]
struct Uni {
    seq: u8,
    last: Vec<u8>,
    sent_at: Option<Instant>,
    /// the packets of `last` still to send at the full rate
    repeats: u8,
}

/// The sender of one source (one CID, one name, one priority).
pub struct Sender {
    sock: UdpSocket,
    cid: Cid,
    name: String,
    priority: u8,
    dest: Dest,
    port: u16,
    unis: BTreeMap<u16, Uni>,
    /// packets sent since the start (for the face's readout and the tests)
    pub sent: u64,
}

impl Sender {
    /// Opens the socket (any local port). Why: one socket sends every universe.
    pub fn new(cid: Cid, name: &str, dest: Dest) -> io::Result<Sender> {
        let sock = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)))?;
        let _ = sock.set_multicast_loop_v4(true);
        Ok(Sender { sock, cid, name: name.into(), priority: PRIORITY_DEFAULT, dest, port: PORT, unis: BTreeMap::new(), sent: 0 })
    }
    /// Sets the UDP port (5568 by default). Why: a test sends to a random port of 127.0.0.1.
    pub fn with_port(mut self, port: u16) -> Sender {
        self.port = port;
        self
    }
    /// Sets the priority (0 … 200).
    pub fn set_priority(&mut self, p: u8) {
        self.priority = p.min(crate::PRIORITY_MAX);
    }
    /// Sets the source name.
    pub fn set_name(&mut self, n: &str) {
        self.name = n.into();
    }
    /// Gives the destination.
    pub fn dest(&self) -> Dest {
        self.dest
    }
    /// Gives the universes sent so far (and not terminated).
    pub fn universes(&self) -> Vec<u16> {
        self.unis.keys().copied().collect()
    }

    /// Gives the socket address of a universe.
    fn addr(&self, universe: u16) -> SocketAddr {
        match self.dest {
            Dest::Multicast => SocketAddr::from((multicast_addr(universe), self.port)),
            Dest::Unicast(ip) => SocketAddr::new(ip, self.port),
        }
    }

    /// Sends one packet of `universe` with `options`, one more on its sequence.
    fn send(&mut self, universe: u16, slots: &[u8], options: u8) -> io::Result<()> {
        let addr = self.addr(universe);
        let u = self.unis.entry(universe).or_insert(Uni { seq: 0, last: Vec::new(), sent_at: None, repeats: 0 });
        let seq = u.seq;
        u.seq = u.seq.wrapping_add(1);
        let b = encode(&DataPacket {
            cid: self.cid, source_name: &self.name, priority: self.priority, sync_address: 0, sequence: seq, options,
            universe, start_code: 0, slots,
        });
        self.sock.send_to(&b, addr)?;
        self.sent += 1;
        Ok(())
    }

    /// Offers the data of a universe at time `now`. It sends when the data changed (no faster than 44 Hz), during
    /// the repeats after a change, or when the keep-alive is due. Gives true when it sent.
    ///
    /// Why: the caller offers every universe at each tick; the sender keeps the rules of the wire.
    pub fn offer(&mut self, universe: u16, slots: &[u8], now: Instant) -> io::Result<bool> {
        if !valid_universe(universe) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("universe {universe} is not 1 … 63999")));
        }
        let due = match self.unis.get_mut(&universe) {
            None => true,
            Some(u) => {
                let since = u.sent_at.map(|t| now.saturating_duration_since(t)).unwrap_or(Duration::MAX);
                if since < MIN_INTERVAL {
                    false
                } else if u.last != slots {
                    u.repeats = REPEATS;
                    true
                } else if u.repeats > 0 {
                    u.repeats -= 1;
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
        let u = self.unis.get_mut(&universe).expect("sent");
        if u.last != slots {
            u.last = slots.to_vec();
            u.repeats = REPEATS;
        }
        u.sent_at = Some(now);
        Ok(true)
    }

    /// Ends the stream of a universe: three packets with "stream terminated" (its last data), then forgets it.
    pub fn terminate(&mut self, universe: u16) -> io::Result<()> {
        let Some(last) = self.unis.get(&universe).map(|u| u.last.clone()) else { return Ok(()) };
        for _ in 0..3 {
            self.send(universe, &last, OPT_TERMINATED)?;
        }
        self.unis.remove(&universe);
        Ok(())
    }

    /// Ends every stream. Why: SACN off, a new destination or a smaller map.
    pub fn terminate_all(&mut self) {
        for u in self.universes() {
            let _ = self.terminate(u);
        }
    }

    /// Sets the destination; the streams sent before end first (at the old destination).
    pub fn set_dest(&mut self, d: Dest) {
        if d != self.dest {
            self.terminate_all();
            self.dest = d;
        }
    }
}

impl Drop for Sender {
    /// A dropped sender ends its streams, so no receiver waits 2.5 s on it.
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
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        let port = rx.local_addr().unwrap().port();
        let tx = Sender::new(Cid::random(), "WBS TEST", Dest::Unicast("127.0.0.1".parse().unwrap())).unwrap().with_port(port);
        (rx, tx)
    }

    fn recv(rx: &UdpSocket) -> crate::Parsed {
        let mut b = [0u8; 700];
        let n = rx.recv(&mut b).unwrap();
        parse(&b[..n]).unwrap()
    }

    /// Change, 3 repeats, then silence until the keep-alive; the 44 Hz limit holds; sequence counts up.
    #[test]
    fn rate_limit_repeats_and_keep_alive() {
        let (rx, mut tx) = pair();
        let t0 = Instant::now();
        let d = vec![9u8; 6];
        assert!(tx.offer(7, &d, t0).unwrap());
        assert!(!tx.offer(7, &[1u8; 6], t0 + Duration::from_millis(10)).unwrap(), "44 Hz limit");
        let mut t = t0;
        for _ in 0..3 {
            t += MIN_INTERVAL;
            assert!(tx.offer(7, &d, t).unwrap(), "repeat after a change");
        }
        t += MIN_INTERVAL;
        assert!(!tx.offer(7, &d, t).unwrap(), "unchanged: quiet");
        assert!(tx.offer(7, &d, t + KEEP_ALIVE).unwrap(), "keep-alive");
        let seqs: Vec<u8> = (0..5).map(|_| recv(&rx).sequence).collect();
        assert_eq!(seqs, [0, 1, 2, 3, 4]);
        assert_eq!(tx.sent, 5);
    }

    /// The data arrives byte for byte with the universe and the name; terminate sends three terminated packets.
    #[test]
    fn data_arrives_and_terminate_ends_it() {
        let (rx, mut tx) = pair();
        tx.set_priority(150);
        let d: Vec<u8> = (0..512).map(|i| (i * 7) as u8).collect();
        tx.offer(300, &d, Instant::now()).unwrap();
        let p = recv(&rx);
        assert_eq!((p.universe, p.priority, p.source_name.as_str(), p.slots), (300, 150, "WBS TEST", d.clone()));
        tx.terminate(300).unwrap();
        for _ in 0..3 {
            let p = recv(&rx);
            assert_eq!(p.options & OPT_TERMINATED, OPT_TERMINATED);
            assert_eq!(p.slots, d);
        }
        assert!(tx.universes().is_empty());
        assert!(tx.offer(0, &d, Instant::now()).is_err(), "universe 0 is reserved");
    }

    /// The destination text: empty = multicast, an address = unicast, other text an error.
    #[test]
    fn dest_parse() {
        assert_eq!(Dest::parse("").unwrap(), Dest::Multicast);
        assert_eq!(Dest::parse("10.0.0.9").unwrap(), Dest::Unicast("10.0.0.9".parse().unwrap()));
        assert!(Dest::parse("nowhere").is_err());
    }
}
