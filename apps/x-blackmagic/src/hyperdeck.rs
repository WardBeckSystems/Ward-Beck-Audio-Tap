// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The HyperDeck Ethernet Protocol (published by the maker) over TCP (Transmission Control Protocol) port 9993: a
//! command a line; a reply is a code line, and, when the code line ends with a colon, "name: value" lines up to an empty
//! line. Codes 5xx arrive on their own (after `notify: transport: true`).

pub const PORT: u16 = 9993;

/// What the recorder said.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Deck {
    pub model: String,
    /// "preview", "stopped", "play", "forward", "rewind", "jog", "shuttle" or "record"
    pub status: String,
    pub slot: u32,
    pub clip: u32,
    pub timecode: String,
    /// the last refusal (a 1xx code line)
    pub refusal: String,
}

impl Deck {
    /// Takes one reply: the code line and its value lines.
    pub fn take(&mut self, lines: &[String]) {
        let Some((head, rest)) = lines.split_first() else { return };
        let code: u32 = head.split(' ').next().and_then(|code| code.parse().ok()).unwrap_or(0);
        if (100..200).contains(&code) {
            self.refusal = head.clone();
            return;
        }
        // 500 what the recorder is, 208 the transport state (asked), 508 the transport state (on its own)
        if ![500, 208, 508].contains(&code) {
            return;
        }
        self.refusal.clear();
        for (name, value) in rest.iter().filter_map(|line| line.split_once(": ")) {
            match name {
                "model" => self.model = value.to_string(),
                "status" => self.status = value.to_string(),
                "slot id" => self.slot = value.parse().unwrap_or(0),
                "clip id" => self.clip = value.parse().unwrap_or(0),
                "timecode" | "display timecode" => self.timecode = value.to_string(),
                _ => {}
            }
        }
    }
}

/// What is said after connecting: remote control on, changes told, and the state now.
pub const GREETING: &str = "remote: enable: true\nnotify: transport: true\ntransport info\n";
/// Asked again, so that the timecode moves and a silent connection is noticed.
pub const ASK: &str = "transport info\n";

/// The command of a transport key.
pub fn transport(key: &str) -> Option<&'static str> {
    match key {
        "play" => Some("play\n"),
        "stop" => Some("stop\n"),
        "record" => Some("record\n"),
        _ => None,
    }
}

pub fn go_to(clip: u32) -> String {
    format!("goto: clip id: {clip}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_are_taken() {
        let mut deck = Deck::default();
        let lines = |reply: &str| reply.lines().map(str::to_string).collect::<Vec<_>>();
        deck.take(&lines("500 connection info:\nprotocol version: 1.11\nmodel: HyperDeck Studio Mini"));
        deck.take(&lines("508 transport info:\nstatus: record\nslot id: 2\nclip id: 7\ndisplay timecode: 01:02:03:04"));
        assert_eq!(deck, Deck { model: "HyperDeck Studio Mini".into(), status: "record".into(), slot: 2, clip: 7, timecode: "01:02:03:04".into(), refusal: String::new() });
        deck.take(&lines("111 remote control disabled"));
        assert_eq!(deck.refusal, "111 remote control disabled");
        assert_eq!(transport("eject"), None);
    }
}
