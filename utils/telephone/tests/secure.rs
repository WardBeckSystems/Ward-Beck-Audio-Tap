// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A secure line seen from its exchange (XTM.WBSps.ca#266). A socket on this computer, with a certificate made for the
//! test, stands for the exchange over TLS (Transport Layer Security), so these run with no docker. What a real
//! exchange cannot be made to do is here: it answers a secure dial with a plain stream, and the line must end the call.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio_rustls::server::TlsStream;
use wbs_telephone::protection::{MasterKey, Receiver, Sender, SUITE};
use wbs_telephone::{packet, Account, Audio, Command, Event, Line, Security, NO_ENCRYPTED_ANSWER};

const NAME: &str = "exchange.test";

struct Silence;

impl Audio for Silence {
    fn send(&mut self, _frame: &mut [i16]) {}
    fn receive(&mut self, _frame: &[i16]) {}
}

/// Keeps the loudest sample of all that the line heard.
struct Loudest(Arc<std::sync::Mutex<(usize, i16)>>);

impl Audio for Loudest {
    fn send(&mut self, _frame: &mut [i16]) {}
    fn receive(&mut self, frame: &[i16]) {
        let mut heard = self.0.lock().unwrap();
        *heard = (heard.0 + 1, frame.iter().map(|sample| sample.saturating_abs()).fold(heard.1, i16::max));
    }
}

/// The exchange's end of the encrypted connection, and what was read past the last message.
struct Exchange {
    stream: TlsStream<TcpStream>,
    read: Vec<u8>,
    address: SocketAddr,
}

impl Exchange {
    /// The next whole message of the line: the header, and the body of the length it states.
    async fn message(&mut self) -> String {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let text = String::from_utf8_lossy(&self.read).into_owned();
                // the line sends two line ends by themselves to keep the connection: not a message
                let skipped = text.len() - text.trim_start().len();
                if let Some(header_end) = text[skipped..].find("\r\n\r\n").map(|place| skipped + place + 4) {
                    let stated = text[skipped..header_end].lines().find_map(|line| line.to_lowercase().strip_prefix("content-length:").and_then(|length| length.trim().parse::<usize>().ok()));
                    let end = header_end + stated.unwrap_or(0);
                    if self.read.len() >= end {
                        let message = String::from_utf8_lossy(&self.read[skipped..end]).into_owned();
                        self.read.drain(..end);
                        return message;
                    }
                }
                let mut data = [0u8; 4096];
                let length = self.stream.read(&mut data).await.expect("the connection reads");
                assert!(length > 0, "the line closed the connection");
                self.read.extend_from_slice(&data[..length]);
            }
        })
        .await
        .expect("no message from the line")
    }

    /// The next message that starts with `start`; the others pass.
    async fn next(&mut self, start: &str) -> String {
        loop {
            let message = self.message().await;
            if message.starts_with(start) {
                return message;
            }
        }
    }

    async fn send(&mut self, message: String) {
        self.stream.write_all(message.as_bytes()).await.unwrap();
        self.stream.flush().await.unwrap();
    }

    /// Answers `request` with `status`, and with the description `body` when there is one.
    async fn reply(&mut self, request: &str, status: &str, body: &str) {
        let copied: Vec<&str> = request.lines().filter(|line| ["Via:", "From:", "Call-ID:", "CSeq:", "Contact:"].iter().any(|name| line.starts_with(name))).collect();
        let to = request.lines().find(|line| line.starts_with("To:")).expect("a To header");
        let kind = if body.is_empty() { "" } else { "Content-Type: application/sdp\r\n" };
        self.send(format!("SIP/2.0 {status}\r\n{}\r\n{to};tag=exchange\r\nExpires: 120\r\n{kind}Content-Length: {}\r\n\r\n{body}", copied.join("\r\n"), body.len())).await;
    }

    /// The INVITE of a caller to the line whose own address in its messages is `contact`.
    async fn invite(&mut self, caller: u32, contact: &str, body: &str) {
        let own = self.address;
        self.send(format!(
            "INVITE {contact} SIP/2.0\r\nVia: SIP/2.0/TLS {own};branch=z9hG4bKsecure{caller}\r\nMax-Forwards: 70\r\nFrom: <sip:{caller}@{own}>;tag=far{caller}\r\nTo: <{contact}>\r\nCall-ID: secure{caller}@test\r\nCSeq: 1 INVITE\r\nContact: <sip:{caller}@{own};transport=tls>\r\nContent-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ))
        .await;
    }
}

/// A certificate for the name of the exchange, signed by itself, and the listener that shows it.
fn listener_settings() -> (Arc<rustls::ServerConfig>, Vec<u8>) {
    let certified = rcgen::generate_simple_self_signed(vec![NAME.to_string()]).unwrap();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(certified.signing_key.serialize_der().into());
    let settings = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certified.cert.der().clone()], key)
        .unwrap();
    (Arc::new(settings), certified.cert.pem().into_bytes())
}

fn account(exchange: SocketAddr, server_name: &str, authorities: Vec<u8>) -> Account {
    Account {
        exchange,
        user: "101".into(),
        password: "not-checked".into(),
        registration_seconds: 120,
        answer_by_itself: true,
        longest_call: Duration::from_secs(60),
        security: Some(Security { server_name: server_name.into(), authorities }),
    }
}

/// A secure line that is registered, its exchange, and the line's own address as its registration gave it.
async fn registered() -> (Line, Exchange, String) {
    registered_with(Box::new(|_| -> Box<dyn Audio> { Box::new(Silence) })).await
}

/// The same, with the audio of its calls.
async fn registered_with(audio: wbs_telephone::AudioSource) -> (Line, Exchange, String) {
    let (settings, certificate) = listener_settings();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let mut line = Line::start(account(address, NAME, certificate), audio).await.unwrap();
    let (socket, _) = tokio::time::timeout(Duration::from_secs(20), listener.accept()).await.expect("the line connects").unwrap();
    let stream = tokio_rustls::TlsAcceptor::from(settings).accept(socket).await.expect("the line trusts the certificate");
    let mut exchange = Exchange { stream, read: Vec::new(), address };
    let registration = exchange.next("REGISTER ").await;
    assert!(registration.contains("SIP/2.0/TLS "), "the line says how its message came: {registration}");
    let contact = registration.lines().find_map(|line| line.strip_prefix("Contact:")).and_then(|line| Some(line.split_once('<')?.1.split_once('>')?.0.to_string())).expect("a Contact header");
    assert!(contact.to_lowercase().ends_with(";transport=tls"), "the exchange is told to come back encrypted: {contact}");
    exchange.reply(&registration, "200 OK", "").await;
    assert_eq!(tokio::time::timeout(Duration::from_secs(20), line.events.recv()).await.unwrap(), Some(Event::Registered));
    (line, exchange, contact)
}

async fn ended(line: &mut Line) -> String {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(Event::Ended(reason)) = line.events.recv().await {
                return reason;
            }
        }
    })
    .await
    .expect("the call did not end")
}

/// The key of the audio that the line sends, from its description.
fn key_of(description: &str) -> MasterKey {
    let line = description.lines().find_map(|line| line.strip_prefix("a=crypto:")).expect("a key line");
    let mut words = line.split(' ');
    assert_eq!((words.next(), words.next()), (Some("1"), Some(SUITE)), "{line}");
    MasterKey::from_inline(words.next().unwrap()).expect("a key")
}

#[tokio::test]
async fn a_secure_dial_offers_only_an_encrypted_stream_and_ends_when_the_answer_is_plain() {
    let (mut line, mut exchange, _) = registered().await;
    line.commands.send(Command::Dial("102".into())).unwrap();
    let invite = exchange.next("INVITE ").await;
    assert!(invite.starts_with("INVITE sip:102@") && invite.lines().next().unwrap().to_lowercase().contains(";transport=tls"), "{invite}");
    assert!(invite.contains("m=audio ") && invite.contains(" RTP/SAVP 111 9 8 0\r\n") && !invite.contains("RTP/AVP"), "{invite}");
    key_of(&invite);
    // the exchange answers with a plain stream, as one that does not know the encrypted kind might
    exchange.reply(&invite, "200 OK", "v=0\r\nc=IN IP4 127.0.0.1\r\nm=audio 5000 RTP/AVP 0\r\n").await;
    assert_eq!(ended(&mut line).await, NO_ENCRYPTED_ANSWER);
    exchange.next("BYE ").await;
    while let Ok(event) = line.events.try_recv() {
        assert!(!matches!(event, Event::Connected { .. }), "the call was never connected");
    }
}

#[tokio::test]
async fn a_secure_line_refuses_a_plain_caller_and_carries_an_encrypted_one() {
    let heard: Arc<std::sync::Mutex<(usize, i16)>> = Default::default();
    let kept = heard.clone();
    let (line, mut exchange, contact) = registered_with(Box::new(move |_| -> Box<dyn Audio> { Box::new(Loudest(kept.clone())) })).await;
    exchange.invite(200, &contact, "v=0\r\nc=IN IP4 127.0.0.1\r\nm=audio 5000 RTP/AVP 0\r\n").await;
    exchange.next("SIP/2.0 488").await;

    // an encrypted caller: the far key has the number 7 in its description, and the answer repeats that number
    let far = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let far_key = MasterKey::from_bytes(&[9; 30]).unwrap();
    let offer = format!("v=0\r\nc=IN IP4 127.0.0.1\r\nm=audio {} RTP/SAVP 0\r\na=crypto:7 {SUITE} {}\r\n", far.local_addr().unwrap().port(), far_key.inline());
    exchange.invite(201, &contact, &offer).await;
    let accepted = exchange.next("SIP/2.0 200").await;
    assert!(accepted.contains(" RTP/SAVP 0\r\n") && accepted.contains(&format!("a=crypto:7 {SUITE} inline:")), "{accepted}");
    let line_key = MasterKey::from_inline(accepted.lines().find_map(|text| text.strip_prefix(&format!("a=crypto:7 {SUITE} "))).unwrap()).unwrap();
    assert_ne!(line_key, far_key, "each direction has its own key");

    // what the line sends is readable with the key of its answer only
    let mut data = [0u8; 2048];
    let (length, from) = tokio::time::timeout(Duration::from_secs(10), far.recv_from(&mut data)).await.expect("audio comes").unwrap();
    let plain = Receiver::new(&line_key).unprotect(&data[..length]).expect("the packet is authentic with the line's key");
    assert_eq!(packet::parse(&plain).map(|packet| (packet.payload_type, packet.payload.len())), Some((0, 160)));
    assert_eq!(length, 12 + 160 + 10, "the header, the payload and the tag");
    assert_ne!(&data[12..172], packet::parse(&plain).unwrap().payload, "the payload is encrypted");
    assert!(Receiver::new(&far_key).unprotect(&data[..length]).is_none());

    // What the far side sends. Its encrypted packets are silence (0xFF in the mu-law); between them come plain
    // packets and packets with another key, all of the loudest sample (0x00): none of those may be played.
    let (mut sender, mut stranger) = (Sender::new(&far_key), Sender::new(&line_key));
    for sequence in 0..25u16 {
        let silence = packet::build(0, sequence, u32::from(sequence) * 160, 77, &[0xFF; 160]);
        let loud = packet::build(0, sequence, u32::from(sequence) * 160, 77, &[0x00; 160]);
        // the loud ones last: a packet that is taken goes in the place of the one before it with its number
        far.send_to(&sender.protect(&silence).unwrap(), from).await.unwrap();
        far.send_to(&stranger.protect(&loud).unwrap(), from).await.unwrap();
        far.send_to(&loud, from).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let (frames, loudest) = *heard.lock().unwrap();
    assert!(frames > 20 && loudest < 16, "only the far side's own encrypted silence is played: {frames} frames, loudest sample {loudest}");
    line.commands.send(Command::HangUp).unwrap();
    exchange.next("BYE ").await;
}

/// The certificate is checked before anything is sent: no REGISTER, and so no password, reaches an exchange whose
/// certificate is for another name or from an authority that is not trusted.
#[tokio::test]
async fn an_exchange_that_fails_the_check_is_sent_nothing() {
    for (server_name, trusted) in [("another.test", true), (NAME, false)] {
        let (settings, certificate) = listener_settings();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let authorities = if trusted { certificate } else { Vec::new() };
        let mut line = Line::start(account(listener.local_addr().unwrap(), server_name, authorities), Box::new(|_| -> Box<dyn Audio> { Box::new(Silence) })).await.unwrap();
        let (socket, _) = tokio::time::timeout(Duration::from_secs(20), listener.accept()).await.expect("the line connects").unwrap();
        let refused = tokio_rustls::TlsAcceptor::from(settings).accept(socket).await;
        assert!(refused.is_err(), "the line ends the handshake: {server_name}");
        let event = tokio::time::timeout(Duration::from_secs(20), line.events.recv()).await.unwrap();
        assert!(matches!(&event, Some(Event::RegistrationFailed(reason)) if reason.contains("certificate")), "{event:?}");
    }
    // text that is no certificate is told at the start, not passed over
    let wrong = account("127.0.0.1:5061".parse().unwrap(), NAME, b"-----BEGIN CERTIFICATE-----\nnot one\n-----END CERTIFICATE-----\n".to_vec());
    assert!(Line::start(wrong, Box::new(|_| -> Box<dyn Audio> { Box::new(Silence) })).await.is_err());
}
