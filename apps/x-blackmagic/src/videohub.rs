// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Videohub Ethernet Protocol (published by the maker) over TCP (Transmission Control Protocol) port 9990: blocks
//! of text lines, each block ended by an empty line. The router tells everything when a client connects, then each
//! change. Inputs and outputs count from 0 on the wire.

use std::collections::BTreeMap;

pub const PORT: u16 = 9990;
/// The most inputs or outputs kept. Why: the largest router is 288 × 288.
pub const PLACES: usize = 288;

/// What the router said.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Router {
    pub model: String,
    pub input_count: usize,
    pub output_count: usize,
    pub input_labels: BTreeMap<usize, String>,
    pub output_labels: BTreeMap<usize, String>,
    /// output → input
    pub routes: BTreeMap<usize, usize>,
    /// output → locked ("O": by us, "L": by another, "U": free)
    pub locks: BTreeMap<usize, String>,
}

impl Router {
    /// Takes one block (its lines, without the empty line).
    pub fn take(&mut self, lines: &[String]) {
        let Some((head, rest)) = lines.split_first() else { return };
        let numbered = |line: &String| {
            let (number, value) = line.split_once(' ')?;
            Some((number.parse::<usize>().ok().filter(|number| *number < PLACES)?, value.to_string()))
        };
        match head.as_str() {
            "VIDEOHUB DEVICE:" => {
                for (name, value) in rest.iter().filter_map(|line| line.split_once(": ")) {
                    match name {
                        "Model name" => self.model = value.to_string(),
                        "Video inputs" => self.input_count = value.parse().unwrap_or(0).min(PLACES),
                        "Video outputs" => self.output_count = value.parse().unwrap_or(0).min(PLACES),
                        _ => {}
                    }
                }
            }
            "INPUT LABELS:" => self.input_labels.extend(rest.iter().filter_map(numbered)),
            "OUTPUT LABELS:" => self.output_labels.extend(rest.iter().filter_map(numbered)),
            "VIDEO OUTPUT LOCKS:" => self.locks.extend(rest.iter().filter_map(numbered)),
            "VIDEO OUTPUT ROUTING:" => self.routes.extend(rest.iter().filter_map(numbered).filter_map(|(output, input)| Some((output, input.parse().ok()?)))),
            _ => {}
        }
    }
}

/// The request that routes `input` to `output` (both from 0).
pub fn route(output: usize, input: usize) -> String {
    format!("VIDEO OUTPUT ROUTING:\n{output} {input}\n\n")
}

pub const PING: &str = "PING:\n\n";

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(block: &str) -> Vec<String> {
        block.lines().map(str::to_string).collect()
    }

    #[test]
    fn blocks_are_taken() {
        let mut router = Router::default();
        router.take(&lines("VIDEOHUB DEVICE:\nDevice present: true\nModel name: Smart Videohub 12x12\nVideo inputs: 12\nVideo outputs: 12"));
        router.take(&lines("INPUT LABELS:\n0 Camera 1\n1 VTR"));
        router.take(&lines("VIDEO OUTPUT ROUTING:\n0 1\n11 0\n999 0"));
        router.take(&lines("VIDEO OUTPUT ROUTING:\n0 0"));
        assert_eq!((router.model.as_str(), router.input_count, router.input_labels[&0].as_str()), ("Smart Videohub 12x12", 12, "Camera 1"));
        assert_eq!(router.routes, BTreeMap::from([(0, 0), (11, 0)]));
        assert_eq!(route(3, 4), "VIDEO OUTPUT ROUTING:\n3 4\n\n");
    }
}
