// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The link to the outside chroma keyer: AMCP (Advanced Media Control Protocol) over TCP (Transmission Control
//! Protocol) to a CasparCG server (XTM.WBSps.ca#271).
//!
//! Why a separate file: chroma.rs says what each keyer is to be; this file makes it so. Every poll it reads each set-up
//! keyer back, sends what differs and reads it again, so a keyer is "confirmed" only when CasparCG itself says so, also
//! after CasparCG restarts or someone else changes the layer.

use crate::chroma::{answered_numbers, Chroma, Keyer};
use crate::engine::KEYERS;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

/// How long one connection, question or answer may take.
const PATIENCE: Duration = Duration::from_secs(1);
/// The longest answer line that is read.
const LINE_MAXIMUM: u64 = 512;

/// What the keyer last said. Why: the lamps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Readback {
    /// the server answered the last poll
    pub online: bool,
    /// the last error ("" none)
    pub error: String,
    /// for each keyer, the settings the server last answered back in full
    pub confirmed: [Option<Keyer>; KEYERS],
}

impl Readback {
    /// True when the server holds what this keyer is to be.
    pub fn confirms(&self, chroma: &Chroma, index: usize) -> bool {
        chroma.enabled && self.online && self.confirmed[index].as_ref() == Some(&chroma.keyers[index])
    }

    /// The video delay the audio is to follow: the set latency while any confirmed keyer is on, else 0.
    pub fn alignment_milliseconds(&self, chroma: &Chroma) -> f64 {
        let working = (0..KEYERS).any(|index| chroma.keyers[index].on && self.confirms(chroma, index));
        if working { chroma.latency_milliseconds } else { 0.0 }
    }
}

/// One connection to the server.
struct Link {
    reader: BufReader<TcpStream>,
}

impl Link {
    fn connect(address: &str) -> Result<Link, String> {
        let target = address.to_socket_addrs().map_err(|error| format!("{address}: {error}"))?.next().ok_or_else(|| format!("{address}: no such host"))?;
        let stream = TcpStream::connect_timeout(&target, PATIENCE).map_err(|error| format!("{address}: {error}"))?;
        stream.set_read_timeout(Some(PATIENCE)).and_then(|_| stream.set_write_timeout(Some(PATIENCE))).map_err(|error| error.to_string())?;
        Ok(Link { reader: BufReader::new(stream) })
    }

    fn line(&mut self) -> Result<String, String> {
        let mut line = String::new();
        let count = (&mut self.reader).take(LINE_MAXIMUM).read_line(&mut line).map_err(|error| error.to_string())?;
        if count == 0 || !line.ends_with('\n') {
            return Err("the keyer's answer was cut off".into());
        }
        Ok(line.trim_end().to_string())
    }

    fn send(&mut self, command: &str) -> Result<String, String> {
        self.reader.get_mut().write_all(format!("{command}\r\n").as_bytes()).map_err(|error| error.to_string())?;
        self.line()
    }

    /// A command that changes something: `202 MIXER OK`.
    fn order(&mut self, command: &str) -> Result<(), String> {
        let status = self.send(command)?;
        if status.starts_with("202 ") { Ok(()) } else { Err(format!("{command}: {status}")) }
    }

    /// A question: `201 MIXER OK` and a line of numbers.
    fn ask(&mut self, command: &str) -> Result<Vec<f64>, String> {
        let status = self.send(command)?;
        if !status.starts_with("201 ") {
            return Err(format!("{command}: {status}"));
        }
        let values = self.line()?;
        answered_numbers(&status, &values)
    }

    /// Makes one layer what the keyer says, and reads it back. Gives whether the server now holds it.
    fn settle(&mut self, keyer: &Keyer) -> Result<bool, String> {
        let chroma_question = format!("MIXER {} CHROMA", keyer.place());
        let crop_question = format!("MIXER {} CROP", keyer.place());
        let mut confirmed = true;
        if !keyer.chroma_matches(&self.ask(&chroma_question)?) {
            self.order(&keyer.chroma_line())?;
            confirmed &= keyer.chroma_matches(&self.ask(&chroma_question)?);
        }
        if !keyer.crop_matches(&self.ask(&crop_question)?) {
            self.order(&keyer.crop_line())?;
            confirmed &= keyer.crop_matches(&self.ask(&crop_question)?);
        }
        Ok(confirmed)
    }
}

/// Keeps the connection between polls.
#[derive(Default)]
pub struct Poller {
    link: Option<(String, Link)>,
}

impl Poller {
    /// One poll: every set-up keyer read back and set right. Called without the lock. Why: a new connection is made
    /// only after an error or a new address.
    pub fn poll(&mut self, chroma: &Chroma) -> Readback {
        let mut readback = Readback::default();
        if !chroma.enabled {
            self.link = None;
            return readback;
        }
        if let Err(error) = self.settle_all(chroma, &mut readback) {
            self.link = None;
            readback.error = error;
        } else {
            readback.online = true;
        }
        readback
    }

    fn settle_all(&mut self, chroma: &Chroma, readback: &mut Readback) -> Result<(), String> {
        if self.link.as_ref().is_none_or(|(address, _)| *address != chroma.address) {
            self.link = Some((chroma.address.clone(), Link::connect(&chroma.address)?));
        }
        let Some((_, link)) = self.link.as_mut() else { return Err("no link".into()) };
        // one question with no layer in it, so that a server that is gone shows also with no keyer set up
        if !link.send("VERSION")?.starts_with("201 ") {
            return Err("not a CasparCG server".into());
        }
        link.line()?;
        for (keyer, confirmed) in chroma.keyers.iter().zip(readback.confirmed.iter_mut()) {
            if keyer.configured && link.settle(keyer)? {
                *confirmed = Some(keyer.clone());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// A stand-in for CasparCG's `MIXER CHROMA`, `MIXER CROP` and `VERSION`, answering in the form of version 2.5.1.
    fn stand_in() -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let orders = Arc::new(Mutex::new(Vec::new()));
        let heard = orders.clone();
        std::thread::spawn(move || {
            let mut layers: HashMap<String, String> = HashMap::new();
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                for line in BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok) {
                    let words: Vec<&str> = line.split_whitespace().collect();
                    let answer = if line == "VERSION" {
                        "201 VERSION OK\r\n2.5.1 stand-in\r\n".to_string()
                    } else if words.len() == 3 {
                        let fresh = if words[2] == "CHROMA" { "0 0 0 0 0 0 0 1 0" } else { "0 0 1 1" };
                        format!("201 MIXER OK\r\n{}\r\n", layers.get(&format!("{} {}", words[1], words[2])).map_or(fresh, String::as_str))
                    } else {
                        heard.lock().unwrap().push(line.clone());
                        let values = if words[2..] == ["CHROMA", "0"] { "0 0 0 0 0 0 0 1 0".to_string() } else { words[3..].join(" ") };
                        layers.insert(format!("{} {}", words[1], words[2]), values);
                        "202 MIXER OK\r\n".to_string()
                    };
                    stream.write_all(answer.as_bytes()).unwrap();
                }
            }
        });
        (address, orders)
    }

    /// A set-up keyer is sent once, read back and confirmed; the audio then has the latency to follow. A keyer that
    /// nobody set up is never written.
    #[test]
    fn sets_and_confirms() {
        let (address, orders) = stand_in();
        let mut chroma = Chroma::default();
        chroma.apply(json!({"link": {"enabled": true, "address": address}, "latency_milliseconds": 80}).as_object().unwrap()).unwrap();
        chroma.apply(json!({"key": 1, "on": true}).as_object().unwrap()).unwrap();
        let mut poller = Poller::default();
        let readback = poller.poll(&chroma);
        assert!(readback.online && readback.confirms(&chroma, 0) && !readback.confirms(&chroma, 1), "{readback:?}");
        assert_eq!(readback.alignment_milliseconds(&chroma), 80.0);
        assert_eq!(*orders.lock().unwrap(), ["MIXER 1-10 CHROMA 1 120.000000 0.200000 0.200000 0.150000 0.100000 40.000000 0.500000 0"]);
        assert!(poller.poll(&chroma).confirms(&chroma, 0));
        assert_eq!(orders.lock().unwrap().len(), 1, "nothing is sent again while the read back agrees");
        // a new setting is not confirmed until the next poll has read it back
        chroma.apply(json!({"key": 1, "on": false}).as_object().unwrap()).unwrap();
        assert!(!readback.confirms(&chroma, 0));
        let readback = poller.poll(&chroma);
        assert!(readback.confirms(&chroma, 0));
        assert_eq!(readback.alignment_milliseconds(&chroma), 0.0);
    }

    /// No server: not online, an error, nothing confirmed; the link off asks nothing.
    #[test]
    fn server_away() {
        let mut chroma = Chroma::default();
        assert_eq!(Poller::default().poll(&chroma), Readback::default());
        let address = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
        chroma.apply(json!({"link": {"enabled": true, "address": address}, "key": 1, "on": true}).as_object().unwrap()).unwrap();
        let readback = Poller::default().poll(&chroma);
        assert!(!readback.online && !readback.error.is_empty() && !readback.confirms(&chroma, 0));
    }

    /// Against a real CasparCG server: `CASPARCG_TEST_ADDRESS=host:5250 cargo test -p wbs-x-vmix real_caspar`
    /// (never against a server that is on air). With no address it does nothing.
    #[test]
    fn real_caspar() {
        let Ok(address) = std::env::var("CASPARCG_TEST_ADDRESS") else { return };
        let mut chroma = Chroma::default();
        chroma.apply(json!({"link": {"enabled": true, "address": address}}).as_object().unwrap()).unwrap();
        let mut poller = Poller::default();
        for body in [
            json!({"key": 1, "on": true, "pick": "#20c040", "range": 0.15, "softness": 0.2, "spill": 30, "matte_left": 0.1, "matte_right": 0.2}),
            json!({"key": 1, "show_mask": true}),
            json!({"key": 1, "on": false}),
        ] {
            chroma.apply(body.as_object().unwrap()).unwrap();
            let readback = poller.poll(&chroma);
            assert!(readback.confirms(&chroma, 0), "{body}: {readback:?}");
            println!("confirmed: {} | {}", chroma.keyers[0].chroma_line(), chroma.keyers[0].crop_line());
        }
    }
}
