# x-lighting — LIGHTING (the MXL VIDEO set)

LIGHTING (the MXL VIDEO set): LIGHT SCENES (scene ring, CUE GO / BACK, master) and LIGHT CHANNELS (key, fill, back, set per floor), sent as sACN (ANSI E1.31).

The crate `wbs-x-lighting` is a plugin of the Ward-Beck Audio Tap (MXL VIDEO). Its face is in the XTM; its engine, routes and
parameters are here (`src/plugin.rs` declares the parameters).

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `lighting/enabled` is `GetLightingEnabled` and `SetLightingEnabled`; by OSC, the address `/lighting/enabled`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Each floor's KEY, FILL, BACK and SET has 24 fixtures: fixture n (0 … 23) of zone k (KEY 0 … SET 3) starts at `address + (k × 24 + n) × slots`. Its intensity is zone × fixture × master. `POST /api/lighting {floor, ch, fixture, level}` moves one; `{floor, ch, fixture?, bump}` holds it (or the zone) at full for 1.5 s, renewed while the key is held.

Module (device name): `lighting`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `lighting/enabled` | LIGHTING SACN · ON | bool | yes | yes | `GetLightingEnabled`, `SetLightingEnabled` |
| `lighting/universe` | LIGHTING SACN · UNIVERSE | number 1 … 63999, step 1 | yes | yes | `GetLightingUniverse`, `SetLightingUniverse` |
| `lighting/priority` | LIGHTING SACN · PRIORITY | number 0 … 200, step 1 | yes | yes | `GetLightingPriority`, `SetLightingPriority` |
| `lighting/dest` | LIGHTING SACN · DESTINATION | text | yes | yes | `GetLightingDest`, `SetLightingDest` |
| `lighting/armed` | LIGHT SCENES · SCENE | enum: NEWS, INTERVIEW, WIDE, DRAMATIC, PROMO, BLACKOUT | yes | yes | `GetLightingArmed`, `SetLightingArmed` |
| `lighting/go` | LIGHT SCENES · CUE GO | action | – | yes | `FireLightingGo` |
| `lighting/back` | LIGHT SCENES · CUE BACK | action | – | yes | `FireLightingBack` |
| `lighting/fade` | LIGHT SCENES · FADE | number 0 … 60 s, step 0.1 | yes | yes | `GetLightingFade`, `SetLightingFade` |
| `lighting/master` | LIGHT SCENES · MASTER | number 0 … 1, step 0.001 | yes | yes | `GetLightingMaster`, `SetLightingMaster` |
| `lighting/floor/<n>/key` | LIGHT CHANNELS · STUDIO A · KEY | number 0 … 1, step 0.001 | yes | yes | `GetLightingFloor1Key`, `SetLightingFloor1Key` (first of 2) |
| `lighting/floor/<n>/fill` | LIGHT CHANNELS · STUDIO A · FILL | number 0 … 1, step 0.001 | yes | yes | `GetLightingFloor1Fill`, `SetLightingFloor1Fill` (first of 2) |
| `lighting/floor/<n>/back` | LIGHT CHANNELS · STUDIO A · BACK | number 0 … 1, step 0.001 | yes | yes | `GetLightingFloor1Back`, `SetLightingFloor1Back` (first of 2) |
| `lighting/floor/<n>/set` | LIGHT CHANNELS · STUDIO A · SET | number 0 … 1, step 0.001 | yes | yes | `GetLightingFloor1Set`, `SetLightingFloor1Set` (first of 2) |
<!-- /made:protocols -->
