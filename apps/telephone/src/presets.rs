// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The presets of a line (XTM.WBSps.ca#266): four keys, A to D. A preset holds the line's name, its send sources and
//! both its chains. It holds no account and no call state, so a recall never drops a call and never touches a password.

use serde_json::{json, Value};
use wbs_insert_dsp::InsertChains;

/// The preset keys of one line.
pub const KEYS: [&str; 4] = ["A", "B", "C", "D"];

/// What one preset key holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preset {
    pub label: String,
    pub send: Vec<String>,
    /// the caller chain, as the inserts save it
    pub caller_chain: Value,
    /// the send chain, as the inserts save it
    pub send_chain: Value,
}

/// The place of a key, by its letter.
pub fn place(key: &Value) -> Result<usize, String> {
    key.as_str().and_then(|word| KEYS.iter().position(|&name| name == word)).ok_or("a preset is A, B, C or D".into())
}

/// One slot's chain as saved; an empty chain is an empty list.
fn chain_of(chains: &InsertChains, slot: &str) -> Value {
    chains.save().get(slot).cloned().unwrap_or_else(|| json!([]))
}

impl Preset {
    pub fn take(label: &str, send: &[String], chains: &InsertChains, index: usize) -> Preset {
        Preset { label: label.to_string(), send: send.to_vec(), caller_chain: chain_of(chains, &crate::caller_slot(index)), send_chain: chain_of(chains, &crate::send_slot(index)) }
    }

    /// Puts the preset's two chains on line `index`.
    pub fn put_chains(&self, chains: &mut InsertChains, index: usize) {
        let mut saved = serde_json::Map::new();
        saved.insert(crate::caller_slot(index), self.caller_chain.clone());
        saved.insert(crate::send_slot(index), self.send_chain.clone());
        chains.load(&Value::Object(saved));
    }

    pub fn save(&self) -> Value {
        json!({"label": self.label, "send": self.send, "caller_chain": self.caller_chain, "send_chain": self.send_chain})
    }

    /// A preset as `save` wrote it; None for an empty key.
    pub fn load(saved: &Value) -> Option<Preset> {
        let send = saved.get("send")?.as_array()?.iter().filter_map(|entry| entry.as_str().map(str::to_string)).take(crate::SOURCES).collect();
        Some(Preset { label: saved["label"].as_str().unwrap_or_default().to_string(), send, caller_chain: saved["caller_chain"].clone(), send_chain: saved["send_chain"].clone() })
    }
}
