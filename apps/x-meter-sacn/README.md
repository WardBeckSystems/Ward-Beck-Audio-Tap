# x-meter-sacn — METERS AS sACN

METERS AS sACN: every lamp of every bar meter (POD-22, micro POD-22, needle VU as a bar) a DMX fixture in its colour, from the Tap's meter levels, sent as ANSI E1.31.

The crate `wbs-x-meter-sacn` is a plugin of the Ward-Beck Audio Tap (MXL VIDEO). Its face is in the XTM; its engine, routes and
parameters are here (`src/plugin.rs` declares the parameters).

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `meter-sacn/enabled` is `GetMeterSacnEnabled` and `SetMeterSacnEnabled`; by OSC, the address `/meter-sacn/enabled`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `meter-sacn`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `meter-sacn/enabled` | METERS SACN · ON | bool | yes | yes | `GetMeterSacnEnabled`, `SetMeterSacnEnabled` |
| `meter-sacn/universe` | METERS SACN · UNIVERSE | number 1 … 63999, step 1 | yes | yes | `GetMeterSacnUniverse`, `SetMeterSacnUniverse` |
| `meter-sacn/address` | METERS SACN · ADDRESS | number 1 … 512, step 1 | yes | yes | `GetMeterSacnAddress`, `SetMeterSacnAddress` |
| `meter-sacn/mode` | METERS SACN · FIXTURE | enum: RGB, RGBW, DIMMER | yes | yes | `GetMeterSacnMode`, `SetMeterSacnMode` |
| `meter-sacn/unlit` | METERS SACN · UNLIT | number 0 … 100 %, step 1 | yes | yes | `GetMeterSacnUnlit`, `SetMeterSacnUnlit` |
| `meter-sacn/priority` | METERS SACN · PRIORITY | number 0 … 200, step 1 | yes | yes | `GetMeterSacnPriority`, `SetMeterSacnPriority` |
| `meter-sacn/dest` | METERS SACN · DESTINATION | text | yes | yes | `GetMeterSacnDest`, `SetMeterSacnDest` |
| `meter-sacn/scale` | METERS SACN · SCALE | enum: STD, EXT, WIDE | yes | yes | `GetMeterSacnScale`, `SetMeterSacnScale` |
| `meter-sacn/law` | METERS SACN · LAW | enum: POD-22, VU, PPM | yes | yes | `GetMeterSacnLaw`, `SetMeterSacnLaw` |
| `meter-sacn/colours` | METERS SACN · COLOURS | enum: CLASSIC, MXL | yes | yes | `GetMeterSacnColours`, `SetMeterSacnColours` |
| `meter-sacn/level` | METERS SACN · LEVEL | number 0 … 100 %, step 1 | yes | yes | `GetMeterSacnLevel`, `SetMeterSacnLevel` |
| `meter-sacn/interface` | METERS SACN · INTERFACE | text | yes | yes | `GetMeterSacnInterface`, `SetMeterSacnInterface` |
| `meter-sacn/every_flow` | METERS SACN · EVERY FLOW | bool | yes | yes | `GetMeterSacnEveryFlow`, `SetMeterSacnEveryFlow` |
| `meter-sacn/max_universes` | METERS SACN · UNIVERSE LIMIT | number 1 … 1024, step 1 | yes | yes | `GetMeterSacnMaxUniverses`, `SetMeterSacnMaxUniverses` |
| `meter-sacn/readdress` | METERS SACN · RE-ADDRESS | action | – | yes | `FireMeterSacnReaddress` |
<!-- /made:protocols -->
