<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# Console 1: keys, inserts and states

The Softube Console 1 channel unit, as a control surface of the Audio Tap (`apps/console1`). CC means MIDI (Musical
Instrument Digital Interface) Control Change. **Not tested on a unit.**

The owner's choice ([XTM issue 258](https://github.com/WardBeckSystems/XTM.WBSps.ca/issues/258)): the EQ key and the
compressor key switch the **inserts of the channel**, in and out. The knobs move the controls of the module that stands
in each insert.

## The signal and the two keys

```mermaid
flowchart LR
    source[Channel flow] --> sensitivity[SENSITIVITY]
    sensitivity --> equaliser{"faders/N/filt"}
    equaliser -- in --> equaliserModule["Equaliser module<br/>M462B, M462A or M462<br/>own switch eq_in"]
    equaliser -- out --> compressor
    equaliserModule --> compressor{"faders/N/comp"}
    compressor -- in --> compressorModule["M466 compressor<br/>own switch comp"]
    compressor -- out --> insert[INSERT point, then fader]
    compressorModule --> insert

    keyEqualiser(["EQ key, CC 80"]) ==> equaliser
    keyCompressor(["Compressor key, CC 46"]) ==> compressor
    knobsEqualiser(["EQ knobs, CC 82 to 93, 65, 15"]) -.-> equaliserModule
    knobsCompressor(["Threshold 47, release 48, ratio 49, attack 51"]) -.-> compressorModule
```

## What happens at a key

```mermaid
flowchart TD
    press["Key 80 or 46 sends 127 (in) or 0 (out)"] --> selected{"A channel is selected?"}
    selected -- no --> nothing[Nothing is written. The key stays dark.]
    selected -- yes --> write["Write faders/N/filt (key 80) or faders/N/comp (key 46)"]
    write --> flow{"Does the channel have a flow?"}
    flow -- no --> kept["The switch is kept. No send, no module, no return."]
    flow -- yes --> direction{"Switched"}
    direction -- in --> wire["The FADERS bucket makes the send and points the module at it"]
    direction -- out --> unwire["The module's source is cleared and the send is closed"]
```

A change from anywhere else (the XTM, another protocol) moves the lamp: the lamp always shows the insert.

## The states of one insert

```mermaid
stateDiagram-v2
    direction LR
    state "Out: lamp dark" as out
    state "Waiting: lamp lit, no flow" as waiting
    state "In: lamp lit, module wired" as wired
    [*] --> out: compressor at the first start
    [*] --> waiting: equaliser at the first start, no flow
    out --> waiting: key in, no flow
    out --> wired: key in, flow assigned
    waiting --> wired: a flow is assigned
    wired --> waiting: the flow is removed
    waiting --> out: key out
    wired --> out: key out
```

| State | EQ / compressor key | Knobs | Audio |
|---|---|---|---|
| No channel selected | dark | dark, write nothing | unchanged |
| Out | dark | move the module's settings, if the module exists | passes the insert by |
| Waiting (in, no flow) | lit | move the module's settings, if the module exists | the channel has none |
| In (wired) | lit | move the module | through the module |
| In, module's own `eq_in` / `comp` switched off in the XTM | lit | move the module's settings | through the module, unprocessed by that part |

The keys do not write the modules' own switches `eq_in` and `comp`. Both start on. Switch them in the XTM.

## Meters

Input: the channel's peaks. Output: after the last insert that is in (the compressor, else the equaliser); with both
out, the output meter is dark. Gain reduction: the M466's while the compressor insert is in.

The code: `apps/console1/src/map.rs` (the numbers and targets), `lib.rs` (selection and feedback),
`modules/Faders.WBSps.ca/rust/src/inserts.rs` (the wiring of an insert).
