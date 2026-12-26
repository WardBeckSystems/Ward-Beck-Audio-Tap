// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The audio of one connected call: every 20 milliseconds one packet out, and one frame from the jitter buffer in.

use crate::packet::{self, JitterBuffer, FRAME_SAMPLES};
use crate::session::Remote;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UdpSocket;

/// The two ends of a line's audio, in linear samples at 8 kilohertz mono. This is where the console flows attach.
pub trait Audio: Send {
    /// Fills the next 20 milliseconds to send to the caller.
    fn send(&mut self, frame: &mut [i16; FRAME_SAMPLES]);
    /// Takes the next 20 milliseconds heard from the caller (silence for a lost packet).
    fn receive(&mut self, frame: &[i16; FRAME_SAMPLES]);
}

/// Runs the audio until the task is dropped. Only packets from the address of the far description are played.
pub async fn run(socket: Arc<UdpSocket>, remote: Remote, mut audio: Box<dyn Audio>) {
    let source = std::process::id() ^ (u32::from(remote.address.port()) << 16);
    let (mut sequence, mut timestamp) = (0u16, 0u32);
    let mut buffer = JitterBuffer::default();
    let mut clock = tokio::time::interval(Duration::from_millis(20));
    let mut data = [0u8; 2048];
    loop {
        tokio::select! {
            _ = clock.tick() => {
                let mut frame = [0i16; FRAME_SAMPLES];
                audio.send(&mut frame);
                let payload: Vec<u8> = frame.iter().map(|sample| remote.law.encode(*sample)).collect();
                // a lost packet is not an error of the call: the next one goes in 20 milliseconds
                let _ = socket.send_to(&packet::build(remote.law.payload_type(), sequence, timestamp, source, &payload), remote.address).await;
                sequence = sequence.wrapping_add(1);
                timestamp = timestamp.wrapping_add(FRAME_SAMPLES as u32);
                let mut heard = [0i16; FRAME_SAMPLES];
                if let Some(payload) = buffer.pull() {
                    for (sample, byte) in heard.iter_mut().zip(payload) {
                        *sample = remote.law.decode(byte);
                    }
                }
                audio.receive(&heard);
            }
            received = socket.recv_from(&mut data) => {
                let Ok((length, from)) = received else { continue };
                if from.ip() != remote.address.ip() {
                    continue;
                }
                if let Some(packet) = packet::parse(&data[..length]) {
                    if packet.payload_type == remote.law.payload_type() && packet.payload.len() <= FRAME_SAMPLES {
                        buffer.push(packet.source, packet.sequence, packet.payload);
                    }
                }
            }
        }
    }
}
