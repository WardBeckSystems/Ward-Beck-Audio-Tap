<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# MIDI support of the Audio Tap

MIDI means Musical Instrument Digital Interface.

## MIDI 2.0: draft

- The Tap has one MIDI 2.0 device for each module (`modules/MIDI.WBSps.ca`, `rust/src/midi2*.rs`): `/api/midi2` and
  `/api/midi2/log`. It speaks MIDI-CI (Capability Inquiry) as System Exclusive over an ALSA (Advanced Linux Sound
  Architecture) sequencer port, on Linux only. With `WBS_MIDI2_UMP=1` the port is a UMP (Universal MIDI Packet) one:
  it starts in the MIDI 1.0 Protocol, takes the MIDI 2.0 Protocol when a peer asks for it, and then takes and sends
  the control changes of the WBS CC map with 32 bits. Its first run on a live sequencer was on 2026-12-31, against a
  second implementation in C (the module's `test/ump`), not with a whole Tap behind it.
- The values of a module are the resource `X-State` (`State` is still answered for one release); `X-ParameterList`
  gives the tree in pages: the inputs first, then the named parameters, then bare numbered controls.
- **Not tested against another MIDI 2.0 device.** It uses the development manufacturer identifier 7D. Nothing is
  registered with the MIDI Association.
- Each XTM (Ward-Beck XTM console) module repository can have `midi/profile.json` and `midi/README.md`. A tool makes
  them (`tools/midi2_profiles.py` in the WBSps.ca-Site-building-tools repository). They are drafts.

## MIDI 1.0: available

| Part | Route | What it does |
|---|---|---|
| MIDI layer (`modules/MIDI.WBSps.ca`) | `/api/midi` | Moves the console from a controller and sends console changes back. Maps: WBS CC (control change) and Mackie HUI (Human User Interface). |
| MIDI analyzer (same module) | `/api/midi/analyzer` | Shows each message of each port. |
| Console 1 (`apps/console1`) | `/api/console1` | Softube Console 1 and Console 1 Fader, Mark I and II. **Not tested on a unit.** |

### MIDI layer

`POST /api/midi` takes `{"on": true}`, `{"map": "cc" | "hui"}`, `{"bank": 1}`, `{"in": "*" | "" | "<name>"}` or
`{"out": "" | "<name>"}`. The Tap makes its own ports `WBS XTM MIDI` on Linux and macOS while the layer is on. The
[module README](https://github.com/WardBeckSystems/M5202-MIDI.WBSps.ca) gives the map.

### Console 1

1. Read the port names: `GET /api/console1`.
2. Pick the ports: `POST /api/console1 {"unit": "strip", "in": "<name>", "out": "<name>"}`. Use `"fader"` for the
   Console 1 Fader.

The Tap opens only a port with the exact name that you picked. It picks no port at first. The file is
`console1.json` beside the log (`WBS_CONSOLE1_FILE` changes it). The MIDI layer leaves a picked port to Console 1
(`GET /api/console1/claimed`), so that one knob moves one target.

[CONSOLE1.md](CONSOLE1.md) draws what the keys switch: the EQ and compressor keys switch the channel's inserts.

### Logic

LOGIC blocks can also use MIDI (`apps/logic/src/midi.rs`).
