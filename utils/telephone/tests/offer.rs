// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The codecs a line offers and answers with, seen in its own SIP (Session Initiation Protocol) messages. A plain
//! socket on this computer stands for the exchange, so these run with no docker, unlike exchange.rs.

use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::UdpSocket;
use wbs_telephone::{Account, Audio, Command, Line};

struct Silence;

impl Audio for Silence {
    fn send(&mut self, _frame: &mut [i16]) {}
    fn receive(&mut self, _frame: &[i16]) {}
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
    let exchange = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let account = Account {
        exchange: exchange.local_addr().unwrap(),
        user: "101".into(),
        password: "not-checked".into(),
        registration_seconds: 120,
        answer_by_itself: true,
        longest_call: Duration::from_secs(60),
    };
    let line = Line::start(account, Box::new(|_| -> Box<dyn Audio> { Box::new(Silence) })).await.unwrap();
    let (_, address) = next(&exchange, "REGISTER ").await;
    (line, exchange, address)
}

fn media(message: &str) -> &str {
    message.lines().find(|text| text.starts_with("m=audio ")).and_then(|text| text.split_once("RTP/AVP ")).map_or("", |(_, types)| types)
}

#[tokio::test]
async fn a_dial_offers_the_wideband_first() {
    let (line, exchange, _) = line().await;
    line.commands.send(Command::Dial("102".into())).unwrap();
    let (invite, _) = next(&exchange, "INVITE ").await;
    assert_eq!(media(&invite), "9 8 0");
}

#[tokio::test]
async fn a_call_is_answered_with_the_wideband_else_the_first_law_listed() {
    for (offered, answered) in [("0 8 9", "9"), ("0 8", "0"), ("8 0", "8")] {
        let (_line, exchange, address) = line().await;
        let body = format!("v=0\r\nc=IN IP4 127.0.0.1\r\nm=audio 5000 RTP/AVP {offered}\r\n");
        let own = exchange.local_addr().unwrap();
        let invite = format!(
            "INVITE sip:101@{address} SIP/2.0\r\nVia: SIP/2.0/UDP {own};branch=z9hG4bKoffer\r\nMax-Forwards: 70\r\nFrom: <sip:102@{own}>;tag=far\r\nTo: <sip:101@{address}>\r\nCall-ID: offer@test\r\nCSeq: 1 INVITE\r\nContact: <sip:102@{own}>\r\nContent-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        exchange.send_to(invite.as_bytes(), address).await.unwrap();
        let (accepted, _) = next(&exchange, "SIP/2.0 200").await;
        assert_eq!(media(&accepted), answered, "offered {offered}");
    }
}
