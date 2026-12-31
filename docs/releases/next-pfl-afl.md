# PFL, AFL and the SOLO mode (not yet released)

## Read this before you update

- **SOLO does something else than before.** It now feeds only the monitor, and MASTER and SUB do not change. This is so for every console, also for one that was saved before: its file does not name a mode. For SOLO to mute the other channels again, open the circuit board of the Cue/HP monitor module and pick **SOLO IN PLACE**.

## New

- **PFL** (pre-fader listen) and **AFL** (after-fader listen) keys beside SOLO, on two new busses that the monitor plays in place of its source. PFL takes each channel at one of four places (INPUT, PRE EQ, POST EQ, PRE FADER), one choice for the console; PRE FADER at the start. PRE EQ and INPUT are the same signal until a channel has a PRE EQ insert.
- **SOLO SAFE** on each channel: solo in place does not mute it.
- **The listen keys are of the moment.** A lit SOLO, PFL or AFL key is not saved, is in no snapshot and is not in the change log: an undo never presses one again. A change of the SOLO mode puts every SOLO key out first.
- **Two new parameters:** `faders/solo_in_place` (marked on air) and `faders/pfl_point`. Neither is in a snapshot.
- **Monitor outputs:** one monitor module for each physical sound output only. A new output is left as the computer has it until you act. Virtual, loopback and network outputs have none.
- **Stream Deck:** a third page with PFL, AFL and SOLO of channels 1 to 8.
