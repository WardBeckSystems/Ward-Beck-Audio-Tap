// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! LOGIC's MIDI (Musical Instrument Digital Interface): LOGIC listens to each input port of the computer (only while a program is on). It can send to each
//! output port.
//!
//! Why a separate file: the MIDI ports are one job, apart from the programs. midir gives the ALSA (Advanced Linux Sound Architecture) sequencer on Linux,
//! CoreMIDI on macOS and WinMM on Windows. LOGIC looks at the ports again each 5 s, so that it hears a surface that
//! the user connects later. lib.rs, blocks.rs and events.rs use this file.

use midir::{MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

/// The MIDI client name. Why: the ports of this client are ours, and LOGIC must not listen to them.
const CLIENT: &str = "Ward-Beck LOGIC";

/// The open input and output connections, and the last error.
///
/// Why: a connection stays open between messages. When the connection is dropped, the port closes.
struct Midi {
    inputs: BTreeMap<String, MidiInputConnection<()>>,
    outputs: BTreeMap<String, MidiOutputConnection>,
    error: Option<String>,
}

/// Gives the MIDI state. Why: the MIDI callbacks and the API (Application Programming Interface) share one state.
fn midi() -> &'static Mutex<Midi> {
    static MIDI_STATE: OnceLock<Mutex<Midi>> = OnceLock::new();
    MIDI_STATE.get_or_init(|| Mutex::new(Midi { inputs: BTreeMap::new(), outputs: BTreeMap::new(), error: None }))
}
/// Locks the MIDI state. A poisoned lock still gives the state. Why: a panic in a callback must not stop MIDI.
fn lock() -> std::sync::MutexGuard<'static, Midi> {
    midi().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Tells if a port is one of our own ports. Why: LOGIC must not listen to what it sends.
fn ours(name: &str) -> bool {
    // bucket MIDI's clients are "WBS <hexadecimal identifier>" (MIDI.WBSps.ca): parameter numbers, not a surface
    let bucket = name.strip_prefix("WBS ").or_else(|| name.strip_prefix("WBS2 ")).and_then(|rest| rest.split_once(':')).is_some_and(|(identifier, _)| !identifier.is_empty() && identifier.bytes().all(|byte| byte.is_ascii_hexdigit()));
    name.contains(CLIENT) || bucket
}

/// Gives the input ports and the output ports that there are now (not ours).
///
/// Why: `listen`, `send` and the face's port lists need the ports of this time.
pub fn ports() -> (Vec<String>, Vec<String>) {
    let inputs = MidiInput::new(CLIENT).map(|midi_port| midi_port.ports().iter().filter_map(|port| midi_port.port_name(port).ok()).filter(|name| !ours(name)).collect()).unwrap_or_default();
    let outputs = MidiOutput::new(CLIENT).map(|midi_port| midi_port.ports().iter().filter_map(|port| midi_port.port_name(port).ok()).filter(|name| !ours(name)).collect()).unwrap_or_default();
    (inputs, outputs)
}

/// Listens to each input port, new ports too, and closes the ports that went away. `on` gets (port, bytes) for each
/// message.
///
/// Why: the "when MIDI" hats and MIDI LEARN must hear each surface.
pub fn listen(on: fn(&str, &[u8])) {
    let (inputs, _) = ports();
    let mut midi_state = lock();
    midi_state.inputs.retain(|name, _| inputs.contains(name));
    for name in inputs {
        if midi_state.inputs.contains_key(&name) {
            continue;
        }
        let Ok(mut midi_input) = MidiInput::new(CLIENT) else { continue };
        midi_input.ignore(midir::Ignore::All);
        let Some(port) = midi_input.ports().into_iter().find(|candidate| midi_input.port_name(candidate).ok().as_deref() == Some(name.as_str())) else { continue };
        let label = name.clone();
        match midi_input.connect(&port, "LOGIC in", move |_, bytes, _| on(&label, bytes), ()) {
            Ok(connection) => {
                wbs_log::information("logic", &format!("MIDI in: listening to {name}"));
                midi_state.inputs.insert(name, connection);
            }
            Err(error) => midi_state.error = Some(format!("MIDI in {name}: {error}")),
        }
    }
}

/// Stops listening to all input ports. Why: with no program on, LOGIC keeps no MIDI port open.
pub fn quiet() {
    lock().inputs.clear();
}

/// Sends one message to `port` ("*": each output port). It opens the port the first time.
///
/// Why: the "MIDI send" block writes with it. A failed send closes the connection, so that the next send opens it again.
pub fn send(port: &str, bytes: &[u8]) -> Result<(), String> {
    let (_, outputs) = ports();
    let want: Vec<String> = outputs.into_iter().filter(|name| port == "*" || name == port).collect();
    if want.is_empty() {
        return Err(format!("no MIDI output {port}"));
    }
    let mut midi_state = lock();
    for name in want {
        if !midi_state.outputs.contains_key(&name) {
            let midi_output = MidiOutput::new(CLIENT).map_err(|error| error.to_string())?;
            let port = midi_output.ports().into_iter().find(|port| midi_output.port_name(port).ok().as_deref() == Some(name.as_str())).ok_or(format!("MIDI output {name} went"))?;
            let connection = midi_output.connect(&port, "LOGIC out").map_err(|error| format!("MIDI out {name}: {error}"))?;
            midi_state.outputs.insert(name.clone(), connection);
        }
        if let Some(connection) = midi_state.outputs.get_mut(&name) {
            if let Err(error) = connection.send(bytes) {
                midi_state.outputs.remove(&name);
                return Err(format!("MIDI out {name}: {error}"));
            }
        }
    }
    Ok(())
}

/// Gives the ports that are open now (the inputs that LOGIC listens to, the outputs that it sent to), with no port
/// scan.
///
/// Why: GET /api/plugins must be fast.
pub fn open() -> (Vec<String>, Vec<String>) {
    let midi_state = lock();
    (midi_state.inputs.keys().cloned().collect(), midi_state.outputs.keys().cloned().collect())
}

/// Gives what the face shows: the ports, the ports that LOGIC listens to and the last error.
///
/// Why: GET /api/logic gives it as `midi`.
pub fn status() -> serde_json::Value {
    let (inputs, outputs) = ports();
    let midi_state = lock();
    serde_json::json!({"in": inputs, "out": outputs, "listening": midi_state.inputs.keys().collect::<Vec<_>>(), "error": midi_state.error})
}

/// Reads a message as (kind, number, value, channel 1 … 16): a control change or a note (a note off has value 0).
///
/// Why: the "when MIDI" hats and MIDI LEARN compare these four values. Other messages give None.
pub fn parse(bytes: &[u8]) -> Option<(&'static str, u8, u8, u8)> {
    if bytes.len() < 3 {
        return None;
    }
    let channel = (bytes[0] & 15) + 1;
    match bytes[0] & 0xf0 {
        0xb0 => Some(("cc", bytes[1], bytes[2], channel)),
        0x90 => Some(("note", bytes[1], bytes[2], channel)),
        0x80 => Some(("note", bytes[1], 0, channel)),
        _ => None,
    }
}

/// Gives the bytes of a control change or a note (value 0: a note off).
///
/// Why: the "MIDI send" block makes its message with it.
pub fn message(kind: &str, note_number: u8, value: u8, channel: u8) -> [u8; 3] {
    let channel_bits = (channel.clamp(1, 16) - 1) & 15;
    let status = match kind {
        "note" if value > 0 => 0x90,
        "note" => 0x80,
        _ => 0xb0,
    };
    [status | channel_bits, note_number & 127, value & 127]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip() {
        assert_eq!(parse(&message("cc", 7, 100, 3)), Some(("cc", 7, 100, 3)));
        assert_eq!(parse(&message("note", 60, 127, 1)), Some(("note", 60, 127, 1)));
        assert_eq!(parse(&message("note", 60, 0, 16)), Some(("note", 60, 0, 16)));
        assert_eq!(parse(&[0xe0, 0, 64]), None);
    }
}
