# x-vmix — VISION MIXER (MXL VIDEO ▸ VISION MIXER BUCKET, X730-X737)

VISION MIXER (MXL VIDEO ▸ VISION MIXER BUCKET, X730-X737): PGM/PST buses, M/E transition, keyers, DSKs, aux buses, ME presets / macros / scenes and stills / clips, as keys and levers driving the FlowXer vision mixer over its HTTP API (/api/v1) only; each control an IS-12 parameter, PGM / PVW of each source an IS-07 tally.

The crate `wbs-x-vmix` is a plugin of the Ward-Beck Audio Tap (MXL VIDEO). Its face is in the XTM; its engine, routes and
parameters are here (`src/plugin.rs` declares the parameters).

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `vmix/pgm` is `GetVmixPgm` and `SetVmixPgm`; by OSC, the address `/vmix/pgm`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `vmix`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `vmix/pgm` | VISION MIXER · PGM | number 1 … 28, step 1 | yes | yes (on air) | `GetVmixPgm`, `SetVmixPgm` |
| `vmix/pvw` | VISION MIXER · PST | number 1 … 28, step 1 | yes | yes | `GetVmixPvw`, `SetVmixPvw` |
| `vmix/cut` | M/E · CUT | action | – | yes (on air) | `FireVmixCut` |
| `vmix/auto` | M/E · AUTO | action | – | yes (on air) | `FireVmixAuto` |
| `vmix/lever` | M/E · T-BAR | number 0 … 1, step 0.01 | yes | yes (on air) | `GetVmixLever`, `SetVmixLever` |
| `vmix/trans` | M/E · TRANSITION | enum: mix, wipe, sting | yes | yes | `GetVmixTrans`, `SetVmixTrans` |
| `vmix/rate` | M/E · RATE | number 1 … 999 frames, step 1 | yes | yes | `GetVmixRate`, `SetVmixRate` |
| `vmix/pattern` | M/E · WIPE PATTERN | number 1 … 201 SMPTE, step 1 | yes | yes | `GetVmixPattern`, `SetVmixPattern` |
| `vmix/reverse` | M/E · REVERSE | bool | yes | yes | `GetVmixReverse`, `SetVmixReverse` |
| `vmix/flip_flop` | M/E · FLIP FLOP | bool | yes | yes | `GetVmixFlipFlop`, `SetVmixFlipFlop` |
| `vmix/bkgd` | M/E · NEXT BKGD | bool | yes | yes | `GetVmixBkgd`, `SetVmixBkgd` |
| `vmix/store` | PRESETS · STORE | bool | yes | yes | `GetVmixStore`, `SetVmixStore` |
| `vmix/scene` | SCENE | number 1 … 8, step 1 | yes | yes | `GetVmixScene`, `SetVmixScene` |
| `vmix/scene/recall` | SCENE · RECALL | action | – | yes (on air) | `FireVmixSceneRecall` |
| `vmix/scene/store` | SCENE · STORE | action | – | yes | `FireVmixSceneStore` |
| `vmix/online` | VISION MIXER · FLOWXER ONLINE | bool | yes | – | `GetVmixOnline` |
| `vmix/key/<n>/on` | KEY <n> · ON | bool | yes | yes (on air) | `GetVmixKey1On`, `SetVmixKey1On` (first of 4) |
| `vmix/key/<n>/tie` | KEY <n> · TIE | bool | yes | yes | `GetVmixKey1Tie`, `SetVmixKey1Tie` (first of 4) |
| `vmix/key/<n>/mode` | KEY <n> · MODE | enum: linear, luma, pip | yes | yes | `GetVmixKey1Mode`, `SetVmixKey1Mode` (first of 4) |
| `vmix/key/<n>/fill` | KEY <n> · FILL | number 0 … 28, step 1 | yes | yes | `GetVmixKey1Fill`, `SetVmixKey1Fill` (first of 4) |
| `vmix/key/<n>/clip` | KEY <n> · CLIP | number 0 … 1, step 0.01 | yes | yes | `GetVmixKey1Clip`, `SetVmixKey1Clip` (first of 4) |
| `vmix/key/<n>/gain` | KEY <n> · GAIN | number 0 … 1, step 0.01 | yes | yes | `GetVmixKey1Gain`, `SetVmixKey1Gain` (first of 4) |
| `vmix/dsk/<n>/on` | DSK <n> · ON AIR | bool | yes | – | `GetVmixDsk1On` (first of 2) |
| `vmix/dsk/<n>/cut` | DSK <n> · CUT | action | – | yes (on air) | `FireVmixDsk1Cut` (first of 2) |
| `vmix/dsk/<n>/auto` | DSK <n> · AUTO | action | – | yes (on air) | `FireVmixDsk1Auto` (first of 2) |
| `vmix/dsk/<n>/tie` | DSK <n> · TIE | bool | yes | yes | `GetVmixDsk1Tie`, `SetVmixDsk1Tie` (first of 2) |
| `vmix/dsk/<n>/rate` | DSK <n> · RATE | number 1 … 999 frames, step 1 | yes | yes | `GetVmixDsk1Rate`, `SetVmixDsk1Rate` (first of 2) |
| `vmix/dsk/<n>/fill` | DSK <n> · FILL | number 0 … 28, step 1 | yes | yes | `GetVmixDsk1Fill`, `SetVmixDsk1Fill` (first of 2) |
| `vmix/aux/<n>/source` | AUX <n> · SOURCE | number 0 … 28, step 1 | yes | yes (on air) | `GetVmixAux1Source`, `SetVmixAux1Source` (first of 6) |
| `vmix/preset/<n>` | ME PRESET <n> | action | – | yes (on air) | `FireVmixPreset1` (first of 8) |
| `vmix/macro/<n>/play` | MACRO <n> · PLAY | action | – | yes (on air) | `FireVmixMacro1Play` (first of 8) |
| `vmix/player/<n>/playing` | STILL <n> · PLAYING | bool | yes | – | `GetVmixPlayer1Playing` (first of 4) |
| `vmix/player/<n>/play` | STILL <n> · PLAY | action | – | yes (on air) | `FireVmixPlayer1Play` (first of 4) |
| `vmix/player/<n>/loop` | STILL <n> · LOOP | bool | yes | yes | `GetVmixPlayer1Loop`, `SetVmixPlayer1Loop` (first of 4) |
| `vmix/player/<n>/cue` | STILL <n> · CUE | action | – | yes | `FireVmixPlayer1Cue` (first of 4) |
| `vmix/player/<n>/stop` | STILL <n> · STOP | action | – | yes | `FireVmixPlayer1Stop` (first of 4) |
<!-- /made:protocols -->
