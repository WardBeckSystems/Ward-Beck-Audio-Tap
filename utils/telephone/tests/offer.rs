// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The codecs a line offers and answers with, seen in its own SIP (Session Initiation Protocol) messages. A plain
//! socket on this computer stands for the exchange, so these run with no docker, unlike exchange.rs.

use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::UdpSocket;
use wbs_telephone::{Account, Audio, AudioSource, Command, Event, Line, QUEUE};

struct Silence;

impl Audio for Silence {
    fn send(&mut self, _frame: &mut [i16]) {}
    fn receive(&mut self, _frame: &[i16]) {}
}

/// The INVITE of one caller, as the exchange sends it to the line at `address`.
fn invite(caller: u32, own: SocketAddr, address: SocketAddr, types: &str) -> String {
    let body = format!("v=0\r\nc=IN IP4 127.0.0.1\r\nm=audio 5000 RTP/AVP {types}\r\na=rtpmap:96 opus/48000/2\r\n");
    format!(
        "INVITE sip:101@{address} SIP/2.0\r\nVia: SIP/2.0/UDP {own};branch=z9hG4bKoffer{caller}\r\nMax-Forwards: 70\r\nFrom: <sip:{caller}@{own}>;tag=far{caller}\r\nTo: <sip:101@{address}>\r\nCall-ID: offer{caller}@test\r\nCSeq: 1 INVITE\r\nContact: <sip:{caller}@{own}>\r\nContent-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

/// The next message of the line that starts with `start`; the others pass.
async fn next(exchange: &UdpSocket, start: &str) -> (String, SocketAddr) {
    tokio::time::timeout(Duration::from_secs(20), async {
        let mut data = [0u8; 4096];
        loop {
            let (length, source) = exchange.recv_from(&mut data).await.unwrap();
            let text = String::from_utf8_lossy(&data[..length]).into_owned();
            if text.starts_with(start) {
                return (text, source);
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {start}"))
}

/// A line that answers by itself, the socket that is its exchange, and the address its SIP comes from.
async fn line() -> (Line, UdpSocket, SocketAddr) {
    line_with(Box::new(|_| -> Box<dyn Audio> { Box::new(Silence) })).await
}

/// The same, with the audio of its calls.
async fn line_with(audio: AudioSource) -> (Line, UdpSocket, SocketAddr) {
    let exchange = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let account = Account {
        exchange: exchange.local_addr().unwrap(),
        user: "101".into(),
        password: "not-checked".into(),
        registration_seconds: 120,
        answer_by_itself: true,
        longest_call: Duration::from_secs(60),
        security: None,
    };
    let line = Line::start(account, audio).await.unwrap();
    let (_, address) = next(&exchange, "REGISTER ").await;
    (line, exchange, address)
}

fn media(message: &str) -> &str {
    message.lines().find(|text| text.starts_with("m=audio ")).and_then(|text| text.split_once("RTP/AVP ")).map_or("", |(_, types)| types)
}

#[tokio::test]
async fn a_dial_offers_opus_then_the_wideband() {
    let (line, exchange, _) = line().await;
    line.commands.send(Command::Dial("102".into())).unwrap();
    let (invite, _) = next(&exchange, "INVITE ").await;
    assert_eq!(media(&invite), "111 9 8 0");
}

#[tokio::test]
async fn a_call_is_answered_with_opus_else_the_wideband_else_the_first_law_listed() {
    for (offered, answered) in [("0 9 96", "96"), ("0 8 9", "9"), ("0 8", "0"), ("8 0", "8")] {
        let (_line, exchange, address) = line().await;
        let message = invite(102, exchange.local_addr().unwrap(), address, offered);
        exchange.send_to(message.as_bytes(), address).await.unwrap();
        let (accepted, _) = next(&exchange, "SIP/2.0 200").await;
        assert_eq!(media(&accepted), answered, "offered {offered}");
    }
}

/// One call is answered, three callers ring behind it, and the next one gets busy.
#[tokio::test]
async fn callers_wait_behind_the_call_until_the_queue_is_full() {
    let (mut line, exchange, address) = line().await;
    let own = exchange.local_addr().unwrap();
    exchange.send_to(invite(200, own, address, "0").as_bytes(), address).await.unwrap();
    next(&exchange, "SIP/2.0 200").await;
    for caller in 201..201 + QUEUE as u32 {
        exchange.send_to(invite(caller, own, address, "0").as_bytes(), address).await.unwrap();
        next(&exchange, "SIP/2.0 180").await;
    }
    exchange.send_to(invite(300, own, address, "0").as_bytes(), address).await.unwrap();
    next(&exchange, "SIP/2.0 486").await;
    let waiting = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(Event::Waiting { callers }) = line.events.recv().await {
                if callers.len() == QUEUE {
                    return callers;
                }
            }
        }
    })
    .await
    .expect("the queue was not told");
    assert!(waiting[0].contains("sip:201@") && waiting[2].contains("sip:203@"), "{waiting:?}");
    // the call ends: the first who waited is answered (this line answers by itself)
    line.commands.send(Command::HangUp).unwrap();
    let (accepted, _) = next(&exchange, "SIP/2.0 200").await;
    assert!(accepted.contains("Call-ID: offer201@test"), "{accepted}");
}

/// A request inside the call that `accepted` (the 200 of the line) began: number `sequence`, with the description `body`.
fn inside(method: &str, sequence: u32, accepted: &str, own: SocketAddr, address: SocketAddr, body: &str) -> String {
    let to = accepted.lines().find(|line| line.starts_with("To:")).expect("a To header");
    let kind = if body.is_empty() { "" } else { "Content-Type: application/sdp\r\n" };
    format!(
        "{method} sip:101@{address} SIP/2.0\r\nVia: SIP/2.0/UDP {own};branch=z9hG4bKinside{method}{sequence}\r\nMax-Forwards: 70\r\nFrom: <sip:400@{own}>;tag=far400\r\n{to}\r\nCall-ID: offer400@test\r\nCSeq: {sequence} {method}\r\nContact: <sip:400@{own}>\r\n{kind}Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

/// The payload type of the next audio packet at `socket`; packets that wait are read first.
async fn payload_type(socket: &UdpSocket) -> u8 {
    let mut data = [0u8; 2048];
    while socket.try_recv_from(&mut data).is_ok() {}
    let (length, _) = tokio::time::timeout(Duration::from_secs(10), socket.recv_from(&mut data)).await.expect("audio comes").unwrap();
    assert!(length > 12);
    data[1] & 0x7F
}

/// The far side changes a call: its address and codec, then something we cannot carry, then hold.
#[tokio::test]
async fn a_call_follows_the_far_side_to_another_address_and_codec() {
    let (mut line, exchange, address) = line().await;
    let own = exchange.local_addr().unwrap();
    exchange.send_to(invite(400, own, address, "0").as_bytes(), address).await.unwrap();
    let (accepted, _) = next(&exchange, "SIP/2.0 200").await;
    let version = |answer: &str| answer.lines().find_map(|text| text.strip_prefix("o=wbs ")).and_then(|text| text.split(' ').nth(1)?.parse::<u32>().ok()).expect("a version");
    exchange.send_to(inside("ACK", 1, &accepted, own, address, "").as_bytes(), address).await.unwrap();
    let mut codecs = Vec::new();
    while codecs.is_empty() {
        if let Some(Event::Connected { codec }) = line.events.recv().await {
            codecs.push(codec.payload_type());
        }
    }

    let telephone = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = telephone.local_addr().unwrap().port();
    let offer = |types: &str, direction: &str| format!("v=0\r\nc=IN IP4 127.0.0.1\r\nm=audio {port} RTP/AVP {types}\r\na={direction}\r\n");
    let mut sequence = 1;
    // (offered, direction, answer, codec answered, direction answered, codec heard at the telephone afterwards)
    for (types, direction, answer, answered, direction_answered, heard) in [
        ("0 9", "sendrecv", "SIP/2.0 200", "0", "recv", 0),
        ("9", "sendrecv", "SIP/2.0 200", "9", "a=sendrecv", 9),
        ("18", "sendrecv", "SIP/2.0 488", "", "", 9),
        ("9", "sendonly", "SIP/2.0 200", "9", "a=recvonly", 9),
    ] {
        sequence += 1;
        exchange.send_to(inside("INVITE", sequence, &accepted, own, address, &offer(types, direction)).as_bytes(), address).await.unwrap();
        let (reply, _) = next(&exchange, answer).await;
        exchange.send_to(inside("ACK", sequence, &accepted, own, address, "").as_bytes(), address).await.unwrap();
        assert_eq!(media(&reply), answered, "offered {types}");
        assert!(reply.contains(direction_answered), "offered {direction}: {reply}");
        if !answered.is_empty() {
            assert!(version(&reply) > version(&accepted), "a new description has a new number");
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(payload_type(&telephone).await, heard, "after {types}");
    }
    while let Ok(event) = line.events.try_recv() {
        match event {
            Event::Connected { codec } => codecs.push(codec.payload_type()),
            Event::Ended(reason) => panic!("the call ended: {reason}"),
            _ => {}
        }
    }
    assert_eq!(codecs, [0, 9], "the owner hears of the new codec one time");
}

/// Keeps the peak of each 20 milliseconds heard.
struct Peaks(std::sync::Arc<std::sync::Mutex<Vec<i16>>>);

impl Audio for Peaks {
    fn send(&mut self, _frame: &mut [i16]) {}
    fn receive(&mut self, frame: &[i16]) {
        self.0.lock().unwrap().push(frame.iter().map(|sample| sample.saturating_abs()).max().unwrap_or(0));
    }
}

/// G.722 with lost, swapped, repeated, cut and wrong packets: the call goes on and the tone is there again after them.
#[tokio::test]
async fn a_wideband_call_outlives_lost_swapped_and_cut_packets() {
    use wbs_telephone::{codec::Encoder, packet, Codec};
    let peaks: std::sync::Arc<std::sync::Mutex<Vec<i16>>> = Default::default();
    let kept = peaks.clone();
    let (_line, exchange, address) = line_with(Box::new(move |_| -> Box<dyn Audio> { Box::new(Peaks(kept.clone())) })).await;
    let own = exchange.local_addr().unwrap();
    exchange.send_to(invite(400, own, address, "9").as_bytes(), address).await.unwrap();
    let (accepted, _) = next(&exchange, "SIP/2.0 200").await;
    exchange.send_to(inside("ACK", 1, &accepted, own, address, "").as_bytes(), address).await.unwrap();
    let port: u16 = accepted.lines().find_map(|text| text.strip_prefix("m=audio ")).and_then(|text| text.split(' ').next()?.parse().ok()).unwrap();
    let far = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut encoder = Encoder::new(Codec::G722);
    let mut clock = tokio::time::interval(Duration::from_millis(20));
    let mut held: Option<Vec<u8>> = None;
    for number in 0..100u16 {
        clock.tick().await;
        let from = u32::from(number) * 320;
        let frame: Vec<i16> = (from..from + 320).map(|position| (8000.0 * (std::f64::consts::TAU * 1000.0 * f64::from(position) / 16_000.0).sin()) as i16).collect();
        let mut packet = packet::build(9, number, u32::from(number) * 160, 77, &encoder.encode(&frame));
        let mut sent = Vec::new();
        if number < 50 {
            match number % 10 {
                1 => {}                                                      // lost
                3 => held = Some(packet),                                    // sent after the next one
                5 => sent.extend([packet.clone(), packet]),                  // twice
                6 => sent.push(packet[..12 + 7].to_vec()),                   // cut to 7 bytes
                7 => sent.push(packet[..12].to_vec()),                       // nothing in it
                8 => {
                    packet.extend([0x55; 200]);                              // longer than a packet of 20 milliseconds
                    sent.push(packet);
                }
                9 => sent.extend([packet[..9].to_vec(), packet]),            // not even a header, then the packet
                _ => sent.push(packet),
            }
            if number % 10 == 4 {
                sent.extend(held.take());
            }
        } else {
            sent.push(packet);
        }
        for data in sent {
            far.send_to(&data, ("127.0.0.1", port)).await.unwrap();
        }
    }
    let heard = peaks.lock().unwrap().clone();
    let last = &heard[heard.len() - 15..];
    assert!(last.iter().filter(|peak| (7000..9000).contains(&i32::from(**peak))).count() >= 12, "{heard:?}");
}
