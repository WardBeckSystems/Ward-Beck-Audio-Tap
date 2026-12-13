// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! LOGIC's MIDI: LOGIC listens to each input port of the computer (only while a program is on). It can send to each
//! output port.
//!
//! Why a separate file: the MIDI ports are one job, apart from the programs. midir gives the ALSA sequencer on Linux,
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

/// Gives the MIDI state. Why: the MIDI callbacks and the API share one state.
fn midi() -> &'static Mutex<Midi> {
    static M: OnceLock<Mutex<Midi>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(Midi { inputs: BTreeMap::new(), outputs: BTreeMap::new(), error: None }))
}
/// Locks the MIDI state. A poisoned lock still gives the state. Why: a panic in a callback must not stop MIDI.
fn lock() -> std::sync::MutexGuard<'static, Midi> {
    midi().lock().unwrap_or_else(|e| e.into_inner())
}

/// Tells if a port is one of our own ports. Why: LOGIC must not listen to what it sends.
fn ours(name: &str) -> bool {
    name.contains(CLIENT)
}

/// Gives the input ports and the output ports that there are now (not ours).
///
/// Why: `listen`, `send` and the face's port lists need the ports of this time.
pub fn ports() -> (Vec<String>, Vec<String>) {
    let ins = MidiInput::new(CLIENT).map(|m| m.ports().iter().filter_map(|p| m.port_name(p).ok()).filter(|n| !ours(n)).collect()).unwrap_or_default();
    let outs = MidiOutput::new(CLIENT).map(|m| m.ports().iter().filter_map(|p| m.port_name(p).ok()).filter(|n| !ours(n)).collect()).unwrap_or_default();
    (ins, outs)
}

/// Listens to each input port, new ports too, and closes the ports that went away. `on` gets (port, bytes) for each
/// message.
///
/// Why: the "when MIDI" hats and MIDI LEARN must hear each surface.
pub fn listen(on: fn(&str, &[u8])) {
    let (ins, _) = ports();
    let mut m = lock();
    m.inputs.retain(|name, _| ins.contains(name));
    for name in ins {
        if m.inputs.contains_key(&name) {
            continue;
        }
        let Ok(mut inp) = MidiInput::new(CLIENT) else { continue };
        inp.ignore(midir::Ignore::All);
        let Some(port) = inp.ports().into_iter().find(|p| inp.port_name(p).ok().as_deref() == Some(name.as_str())) else { continue };
        let label = name.clone();
        match inp.connect(&port, "LOGIC in", move |_, bytes, _| on(&label, bytes), ()) {
            Ok(c) => {
                wbs_log::info("logic", &format!("MIDI in: listening to {name}"));
                m.inputs.insert(name, c);
            }
            Err(e) => m.error = Some(format!("MIDI in {name}: {e}")),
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
    let (_, outs) = ports();
    let want: Vec<String> = outs.into_iter().filter(|n| port == "*" || n == port).collect();
    if want.is_empty() {
        return Err(format!("no MIDI output {port}"));
    }
    let mut m = lock();
    for name in want {
        if !m.outputs.contains_key(&name) {
            let out = MidiOutput::new(CLIENT).map_err(|e| e.to_string())?;
            let p = out.ports().into_iter().find(|p| out.port_name(p).ok().as_deref() == Some(name.as_str())).ok_or(format!("MIDI output {name} went"))?;
            let c = out.connect(&p, "LOGIC out").map_err(|e| format!("MIDI out {name}: {e}"))?;
            m.outputs.insert(name.clone(), c);
        }
        if let Some(c) = m.outputs.get_mut(&name) {
            if let Err(e) = c.send(bytes) {
                m.outputs.remove(&name);
                return Err(format!("MIDI out {name}: {e}"));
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
    let m = lock();
    (m.inputs.keys().cloned().collect(), m.outputs.keys().cloned().collect())
}

/// Gives what the face shows: the ports, the ports that LOGIC listens to and the last error.
///
/// Why: GET /api/logic gives it as `midi`.
pub fn status() -> serde_json::Value {
    let (ins, outs) = ports();
    let m = lock();
    serde_json::json!({"in": ins, "out": outs, "listening": m.inputs.keys().collect::<Vec<_>>(), "error": m.error})
}

/// Reads a message as (kind, number, value, channel 1 … 16): a control change or a note (a note off has value 0).
///
/// Why: the "when MIDI" hats and MIDI LEARN compare these four values. Other messages give None.
pub fn parse(b: &[u8]) -> Option<(&'static str, u8, u8, u8)> {
    if b.len() < 3 {
        return None;
    }
    let ch = (b[0] & 15) + 1;
    match b[0] & 0xf0 {
        0xb0 => Some(("cc", b[1], b[2], ch)),
        0x90 => Some(("note", b[1], b[2], ch)),
        0x80 => Some(("note", b[1], 0, ch)),
        _ => None,
    }
}

/// Gives the bytes of a control change or a note (value 0: a note off).
///
/// Why: the "MIDI send" block makes its message with it.
pub fn message(kind: &str, num: u8, value: u8, ch: u8) -> [u8; 3] {
    let c = (ch.clamp(1, 16) - 1) & 15;
    let status = match kind {
        "note" if value > 0 => 0x90,
        "note" => 0x80,
        _ => 0xb0,
    };
    [status | c, num & 127, value & 127]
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
