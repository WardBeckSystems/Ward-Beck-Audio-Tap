<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# MIDI support of the Audio Tap

MIDI means Musical Instrument Digital Interface.

## MIDI 2.0: draft, not in this source

- **This source does not have MIDI 2.0 in the Tap.** It has no `/api/midi2` route. Its ports use MIDI 1.0 messages.
- MIDI 2.0 work exists in two places. The M5202 MIDI repository has a draft profile and a face. A Tap engine for it is
  not committed, and this document does not describe it.
- Each XTM (Ward-Beck XTM console) module repository can have `midi/profile.json` and `midi/README.md`. A tool makes
  them (`tools/midi2_profiles.py` in WBSps.ca). They are drafts. They use the development manufacturer identifier 7D.
  Nothing is registered with the MIDI Association. A profile file does not show that the Tap answers it.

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
`console1.json` beside the log (`WBS_CONSOLE1_FILE` changes it).

### Logic

LOGIC blocks can also use MIDI (`apps/logic/src/midi.rs`).
