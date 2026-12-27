// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The connection to one device: a thread that connects, keeps what the device says and sends the commands.
//!
//! Why a separate file: the sockets. The protocols themselves (atem.rs, videohub.rs, hyperdeck.rs) need none.

use crate::{atem, hyperdeck, videohub};
use std::io::{Read as _, Write as _};
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// What a device said.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    Nothing,
    Switcher(atem::Switcher),
    Router(videohub::Router),
    Deck(hyperdeck::Deck),
}

/// A command for a device, already in its protocol.
pub enum Order {
    /// ATEM command blocks
    Blocks(Vec<u8>),
    /// Videohub or HyperDeck text
    Text(String),
}

/// The wait for a read. Why: a command goes out within this time.
const READ_WAIT: Duration = Duration::from_millis(20);
/// A device that says nothing for this long is gone.
const SILENCE: Duration = Duration::from_secs(5);

/// Tells the owner what the device says now (and that it is connected).
pub type Tell<'a> = dyn Fn(&Said) + 'a;

fn address_of(host: &str, port: u16) -> Result<std::net::SocketAddr, String> {
    (host, port).to_socket_addrs().map_err(|error| error.to_string())?.next().ok_or_else(|| "no address".into())
}

/// The next command, None when there is none, an error when the link must end.
fn next_order(orders: &Receiver<Order>) -> Result<Option<Order>, ()> {
    match orders.try_recv() {
        Ok(order) => Ok(Some(order)),
        Err(TryRecvError::Empty) => Ok(None),
        Err(TryRecvError::Disconnected) => Err(()),
    }
}

/// Talks to an ATEM switcher until the orders' sender is dropped (Ok) or the connection fails.
pub fn switcher(host: &str, port: u16, orders: &Receiver<Order>, tell: &Tell) -> Result<(), String> {
    let socket = UdpSocket::bind("0.0.0.0:0").map_err(|error| error.to_string())?;
    socket.connect(address_of(host, port)?).map_err(|error| error.to_string())?;
    socket.set_read_timeout(Some(READ_WAIT)).map_err(|error| error.to_string())?;
    let mut session = 0x1000 | (std::process::id() as u16 & 0x0fff);
    socket.send(&atem::write(atem::HELLO, session, 0, 0, &[1, 0, 0, 0, 0, 0, 0, 0])).map_err(|error| error.to_string())?;
    let (mut heard, mut number, mut greeted) = (Instant::now(), 0u16, false);
    let mut state = atem::Switcher::default();
    let mut buffer = [0u8; 2048];
    loop {
        if let Ok(length) = socket.recv(&mut buffer) {
            if let Some(packet) = atem::read(&buffer[..length]) {
                heard = Instant::now();
                if packet.flags & atem::HELLO != 0 {
                    if packet.payload.first() != Some(&2) {
                        return Err("the switcher refused the connection".into());
                    }
                    greeted = true;
                    socket.send(&atem::write(atem::ACKNOWLEDGE, session, 0, 0, &[])).map_err(|error| error.to_string())?;
                } else if greeted {
                    session = packet.session;
                    if packet.flags & atem::RELIABLE != 0 {
                        socket.send(&atem::write(atem::ACKNOWLEDGE, session, packet.number, 0, &[])).map_err(|error| error.to_string())?;
                    }
                    let before = state.clone();
                    state.take(packet.payload);
                    if state != before && state.complete {
                        tell(&Said::Switcher(state.clone()));
                    }
                }
            }
        }
        while let Some(order) = match next_order(orders) { Ok(order) => order, Err(()) => return Ok(()) } {
            if let Order::Blocks(blocks) = order {
                if state.complete {
                    number = number.wrapping_add(1) & 0x7fff;
                    socket.send(&atem::write(atem::RELIABLE, session, 0, number, &blocks)).map_err(|error| error.to_string())?;
                }
            }
        }
        if heard.elapsed() > SILENCE {
            return Err("no answer from the switcher".into());
        }
    }
}

/// The lines of a TCP (Transmission Control Protocol) stream, gathered into blocks: a block ends at an empty line; a line that does not end with a
/// colon and starts a block of a reply code is a block on its own (HyperDeck `200 ok`).
#[derive(Default)]
struct Blocks {
    bytes: Vec<u8>,
    lines: Vec<String>,
}

impl Blocks {
    fn push(&mut self, received: &[u8]) -> Result<Vec<Vec<String>>, String> {
        self.bytes.extend_from_slice(received);
        let mut blocks = Vec::new();
        while let Some(end) = self.bytes.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.bytes.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_string();
            if line.is_empty() {
                if !self.lines.is_empty() {
                    blocks.push(std::mem::take(&mut self.lines));
                }
                continue;
            }
            let single = self.lines.is_empty() && !line.ends_with(':') && (line.starts_with(|character: char| character.is_ascii_digit()) || line == "ACK" || line == "NAK");
            self.lines.push(line);
            if single {
                blocks.push(std::mem::take(&mut self.lines));
            }
        }
        if self.bytes.len() > 4096 || self.lines.len() > 1024 {
            return Err("the device sends too much in one block".into());
        }
        Ok(blocks)
    }
}

/// Talks to a Videohub router or a HyperDeck recorder.
fn text_device(host: &str, port: u16, orders: &Receiver<Order>, greeting: &str, ask: &str, ask_every: Duration, mut take: impl FnMut(&[String])) -> Result<(), String> {
    let mut stream = TcpStream::connect_timeout(&address_of(host, port)?, Duration::from_secs(3)).map_err(|error| error.to_string())?;
    let _ = stream.set_read_timeout(Some(READ_WAIT));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    stream.write_all(greeting.as_bytes()).map_err(|error| error.to_string())?;
    let (mut blocks, mut buffer) = (Blocks::default(), [0u8; 4096]);
    let (mut heard, mut asked) = (Instant::now(), Instant::now());
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => return Err("the device closed the connection".into()),
            Ok(length) => {
                heard = Instant::now();
                for block in blocks.push(&buffer[..length])? {
                    take(&block);
                }
            }
            Err(error) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(error) => return Err(error.to_string()),
        }
        while let Some(order) = match next_order(orders) { Ok(order) => order, Err(()) => return Ok(()) } {
            if let Order::Text(text) = order {
                stream.write_all(text.as_bytes()).map_err(|error| error.to_string())?;
            }
        }
        if asked.elapsed() >= ask_every {
            stream.write_all(ask.as_bytes()).map_err(|error| error.to_string())?;
            asked = Instant::now();
        }
        if heard.elapsed() > SILENCE + ask_every {
            return Err("no answer from the device".into());
        }
    }
}

pub fn router(host: &str, port: u16, orders: &Receiver<Order>, tell: &Tell) -> Result<(), String> {
    let mut state = videohub::Router::default();
    text_device(host, port, orders, "", videohub::PING, Duration::from_secs(2), |block| {
        let before = state.clone();
        state.take(block);
        if state != before {
            tell(&Said::Router(state.clone()));
        }
    })
}

pub fn deck(host: &str, port: u16, orders: &Receiver<Order>, tell: &Tell) -> Result<(), String> {
    let mut state = hyperdeck::Deck::default();
    text_device(host, port, orders, hyperdeck::GREETING, hyperdeck::ASK, Duration::from_millis(500), |block| {
        let before = state.clone();
        state.take(block);
        if state != before {
            tell(&Said::Deck(state.clone()));
        }
    })
}
