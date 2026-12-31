// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The audio of one connected call: every 20 milliseconds one packet out, and one frame from the jitter buffer in.

use crate::codec::{Decoder, Encoder};
use crate::packet::{self, JitterBuffer};
use crate::protection::{MasterKey, Receiver, Sender};
use crate::session::Remote;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UdpSocket;

/// The two ends of a line's audio, in linear mono samples at the rate of the call's codec (8, 16 or 48 kilohertz), 20
/// milliseconds at a time. This is where the console flows attach.
pub trait Audio: Send {
    /// Fills the next 20 milliseconds to send to the caller.
    fn send(&mut self, frame: &mut [i16]);
    /// Takes the next 20 milliseconds heard from the caller (silence for a lost packet).
    fn receive(&mut self, frame: &[i16]);
}

/// The two ends of an encrypted stream: what goes out with our key, what comes in with the far side's.
struct Secured {
    sender: Sender,
    receiver: Receiver,
}

/// The sender source of an encrypted stream: a new random one for each run. Why: the key of a call stays when the far
/// side moves the call and the packet numbers start again; the source is part of what a packet is encrypted with, so a
/// new one keeps every packet's encryption its own.
fn fresh_source(plain: u32) -> u32 {
    let mut bytes = [0u8; 4];
    match getrandom::fill(&mut bytes) {
        Ok(()) => u32::from_be_bytes(bytes),
        // no random bytes: the time, which also differs from run to run
        Err(_) => plain ^ std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.subsec_nanos()),
    }
}

/// Runs the audio until the task is dropped. Only packets from the address of the far description are played. With
/// `key` (ours; the far side's is in `remote`) every packet goes out encrypted and only authentic packets are played:
/// a plain packet is not.
pub async fn run(socket: Arc<UdpSocket>, remote: Remote, mut audio: Box<dyn Audio>, key: Option<MasterKey>) {
    let mut secured = match (key, remote.protection) {
        (Some(ours), Some(theirs)) => Some(Secured { sender: Sender::new(&ours), receiver: Receiver::new(&theirs.key) }),
        // one key without the other never happens (line.rs); if it did, nothing would be sent or played
        (None, None) => None,
        _ => return,
    };
    let plain_source = std::process::id() ^ (u32::from(remote.address.port()) << 16);
    let source = if secured.is_some() { fresh_source(plain_source) } else { plain_source };
    let (mut sequence, mut timestamp) = (0u16, 0u32);
    let mut buffer = JitterBuffer::default();
    let (mut encoder, mut decoder) = (Encoder::new(remote.codec), Decoder::new(remote.codec));
    let samples = remote.codec.frame_samples();
    let mut clock = tokio::time::interval(Duration::from_millis(20));
    let mut data = [0u8; 2048];
    loop {
        tokio::select! {
            _ = clock.tick() => {
                let mut frame = vec![0i16; samples];
                audio.send(&mut frame);
                let payload = encoder.encode(&frame);
                let plain = packet::build(remote.codec.payload_type(), sequence, timestamp, source, &payload);
                let packet = match &mut secured {
                    Some(secured) => secured.sender.protect(&plain),
                    None => Some(plain),
                };
                // a lost packet is not an error of the call: the next one goes in 20 milliseconds
                if let Some(packet) = packet {
                    let _ = socket.send_to(&packet, remote.address).await;
                }
                sequence = sequence.wrapping_add(1);
                timestamp = timestamp.wrapping_add(remote.codec.time_step());
                let mut heard = vec![0i16; samples];
                let decoded = match buffer.pull() {
                    Some(payload) => decoder.decode(&payload),
                    None => decoder.conceal(),
                };
                for (sample, decoded) in heard.iter_mut().zip(decoded) {
                    *sample = decoded;
                }
                audio.receive(&heard);
            }
            received = socket.recv_from(&mut data) => {
                let Ok((length, from)) = received else { continue };
                if from.ip() != remote.address.ip() {
                    continue;
                }
                let plain = match &mut secured {
                    Some(secured) => match secured.receiver.unprotect(&data[..length]) {
                        Some(plain) => plain,
                        None => continue,
                    },
                    None => data[..length].to_vec(),
                };
                if let Some(packet) = packet::parse(&plain) {
                    if packet.payload_type == remote.codec.payload_type() && packet.payload.len() <= remote.codec.largest_payload() {
                        buffer.push(packet.source, packet.sequence, packet.payload);
                    }
                }
            }
        }
    }
}
