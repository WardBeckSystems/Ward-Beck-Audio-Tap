// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The network output of a multiplexer: seven packets in each UDP (User Datagram Protocol) datagram, at the constant
//! rate of the stream, to one address (unicast) or a group (multicast), bare or in RTP (Real-time Transport
//! Protocol, RFC (Request For Comments) 3550, payload type 33: RFC 2250).

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, Socket, Type};
use wbs_net::GatedSocket;

use crate::{Multiplexer, Protector, PACKET_SIZE};

/// Seven packets fill a datagram that no common network cuts in two.
const PACKETS_IN_DATAGRAM: usize = 7;
/// The RTP payload type of a transport stream.
const PAYLOAD_TYPE: u8 = 33;
/// A send that is later than this moves the time line on. Why: after a stop of the machine, sending all the missed
/// datagrams at once would overrun the receiver.
const LARGEST_LAG: Duration = Duration::from_millis(200);

/// Where the stream goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Destination {
    pub address: SocketAddrV4,
    /// True: each datagram has an RTP header.
    pub real_time_protocol: bool,
    /// The number of routers a datagram may pass.
    pub time_to_live: u8,
    /// The own address of the network interface for multicast. `None`: the system picks.
    pub interface: Option<Ipv4Addr>,
}

impl Destination {
    /// The SDP (Session Description Protocol, RFC 8866) text with which a receiver opens this stream. Only an RTP
    /// stream has a standard one.
    pub fn session_description(&self, name: &str) -> Option<String> {
        if !self.real_time_protocol {
            return None;
        }
        let name: String = name.chars().filter(|letter| !letter.is_control()).collect();
        let address = self.address.ip();
        let connection = if address.is_multicast() { format!("{address}/{}", self.time_to_live) } else { address.to_string() };
        let origin = self.interface.unwrap_or(Ipv4Addr::LOCALHOST);
        Some(format!(
            "v=0\r\no=- 0 0 IN IP4 {origin}\r\ns={name}\r\nc=IN IP4 {connection}\r\nt=0 0\r\nm=video {} RTP/AVP {PAYLOAD_TYPE}\r\na=rtpmap:{PAYLOAD_TYPE} MP2T/90000\r\n",
            self.address.port()
        ))
    }
}

/// Sends the stream of one multiplexer.
pub struct Sender {
    socket: GatedSocket,
    destination: Destination,
    /// The real time of the stream clock 0. `None` before the first datagram.
    start: Option<Instant>,
    sequence_number: u16,
    source_identifier: u32,
    protector: Option<Protector>,
}

impl Sender {
    pub fn new(destination: Destination) -> std::io::Result<Self> {
        let mut socket = GatedSocket::new(Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?).for_module("transport-stream", wbs_net::Traffic::Media);
        if destination.address.ip().is_multicast() {
            socket.socket().set_multicast_ttl_v4(destination.time_to_live.into())?;
            if let Some(interface) = destination.interface {
                socket.set_interface(Some(interface))?;
            }
        } else {
            socket.socket().set_ttl(destination.time_to_live.into())?;
        }
        socket.socket().bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)).into())?;
        // A value that differs from one start to the next, so that a receiver tells the two apart.
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        Ok(Self {
            socket,
            destination,
            start: None,
            sequence_number: 0,
            source_identifier: time.subsec_nanos() ^ std::process::id().rotate_left(16),
            protector: None,
        })
    }

    /// Adds FEC (Forward Error Correction) of SMPTE (Society of Motion Picture and Television Engineers) ST 2022-1:
    /// columns to the port 2 above the stream, rows to the port 4 above. Only an RTP stream can have it.
    pub fn protect(&mut self, protector: Protector) -> Result<(), String> {
        if !self.destination.real_time_protocol {
            return Err("forward error correction needs RTP".into());
        }
        if self.destination.address.port() > u16::MAX - 4 {
            return Err("forward error correction needs the 4 ports above the stream".into());
        }
        self.protector = Some(protector);
        Ok(())
    }

    /// Waits until the time of the next datagram of the multiplexer, then sends it. Call it again and again, and push
    /// the new units into the multiplexer between the calls.
    pub fn send(&mut self, multiplexer: &mut Multiplexer) -> std::io::Result<()> {
        let stream_time = multiplexer.clock();
        let elapsed = Duration::from_nanos((stream_time as u128 * 100_000 / 9) as u64);
        let now = Instant::now();
        let start = *self.start.get_or_insert_with(|| now.checked_sub(elapsed).unwrap_or(now));
        match (start + elapsed).checked_duration_since(now) {
            Some(wait) => std::thread::sleep(wait),
            None if now.duration_since(start + elapsed) > LARGEST_LAG => self.start = now.checked_sub(elapsed),
            None => {}
        }
        self.send_now(multiplexer)
    }

    /// Sends the next datagram of the multiplexer at once. Why: a caller that has its own clock (the media clock of a
    /// console) says when each datagram is due: when [`Multiplexer::clock`] is not ahead of that clock.
    pub fn send_now(&mut self, multiplexer: &mut Multiplexer) -> std::io::Result<()> {
        let stream_time = multiplexer.clock();
        let mut datagram = Vec::with_capacity(12 + PACKETS_IN_DATAGRAM * PACKET_SIZE);
        if self.destination.real_time_protocol {
            datagram.extend([0x80, PAYLOAD_TYPE]);
            datagram.extend(self.sequence_number.to_be_bytes());
            datagram.extend((stream_time as u32).to_be_bytes());
            datagram.extend(self.source_identifier.to_be_bytes());
            self.sequence_number = self.sequence_number.wrapping_add(1);
        }
        for _ in 0..PACKETS_IN_DATAGRAM {
            datagram.extend(multiplexer.packet());
        }
        self.socket.send_to(&datagram, self.destination.address)?;
        if let Some(protector) = &mut self.protector {
            let number = self.sequence_number.wrapping_sub(1);
            for (above, repair) in protector.add(number, stream_time as u32, &datagram[12..]) {
                let mut address = self.destination.address;
                address.set_port(address.port() + above);
                self.socket.send_to(&repair, address)?;
            }
        }
        Ok(())
    }
}
