# x-tally — TALLY (MXL VIDEO ▸ TALLY BUCKET, X738-X739)

TALLY (MXL VIDEO ▸ TALLY BUCKET, X738-X739): TALLY MASTER (LIVE / REH, source-to-lamp map, TEST ALL) from the VISION MIXER's PGM / PVW tallies, and TSL UMD v3.1 / v5.0 out over UDP or TCP to the multiviewer, replay and cameras; each lamp an IS-07 tally, each control an IS-12 parameter.

The crate `wbs-x-tally` is a plugin of the Ward-Beck Audio Tap (MXL VIDEO). Its face is in the XTM; its engine, routes and
parameters are here (`src/plugin.rs` declares the parameters).

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `tally/mode` is `GetTallyMode` and `SetTallyMode`; by OSC, the address `/tally/mode`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `xtally`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `tally/mode` | TALLY · MODE | enum: live, reh | yes | yes (on air) | `GetTallyMode`, `SetTallyMode` |
| `tally/test` | TALLY · TEST ALL | bool | yes | yes (on air) | `GetTallyTest`, `SetTallyTest` |
| `tally/lamp/<n>/test` | TALLY · LAMP <n> · TEST | bool | yes | yes (on air) | `GetTallyLamp1Test`, `SetTallyLamp1Test` (first of 16) |
| `tally/lamp/<n>/source` | TALLY · LAMP <n> · SOURCE | number 0 … 28, step 1 | yes | yes | `GetTallyLamp1Source`, `SetTallyLamp1Source` (first of 16) |
| `tally/lamp/<n>/camera` | TALLY · LAMP <n> · PTZ CAMERA | number 0 … 64, step 1 | yes | yes | `GetTallyLamp1Camera`, `SetTallyLamp1Camera` (first of 16) |
| `tally/lamp/<n>/show` | TALLY · LAMP <n> · SHOW | number 0 … 24, step 1 | yes | yes | `GetTallyLamp1Show`, `SetTallyLamp1Show` (first of 16) |
| `tally/tsl/<n>/on` | TSL OUT <n> · ON | bool | yes | yes | `GetTallyTsl1On`, `SetTallyTsl1On` (first of 8) |
| `tally/tsl/<n>/version` | TSL OUT <n> · VERSION | enum: 3.1, 5 | yes | yes | `GetTallyTsl1Version`, `SetTallyTsl1Version` (first of 8) |
| `tally/tsl/<n>/proto` | TSL OUT <n> · PROTOCOL | enum: udp, tcp | yes | yes | `GetTallyTsl1Proto`, `SetTallyTsl1Proto` (first of 8) |
| `tally/tsl/<n>/address` | TSL OUT <n> · ADDRESS | number 0 … 65534, step 1 | yes | yes | `GetTallyTsl1Address`, `SetTallyTsl1Address` (first of 8) |
| `tally/tsl/<n>/port` | TSL OUT <n> · PORT | number 1 … 65535, step 1 | yes | yes | `GetTallyTsl1Port`, `SetTallyTsl1Port` (first of 8) |
| `tally/tsl/<n>/host` | TSL OUT <n> · HOST | text | yes | yes | `GetTallyTsl1Host`, `SetTallyTsl1Host` (first of 8) |
| `tally/tsl/<n>/name` | TSL OUT <n> · NAME | text | yes | yes | `GetTallyTsl1Name`, `SetTallyTsl1Name` (first of 8) |
| `tally/tsl/<n>/ok` | TSL OUT <n> · SENDING | bool | yes | – | `GetTallyTsl1Ok` (first of 8) |
| `tally/device/<n>/test` | TALLY LAMP <n> · TEST | bool | yes | yes (on air) | `GetTallyDevice1Test`, `SetTallyDevice1Test` (first of 32) |
<!-- /made:protocols -->

## What is kept

The settings are in `tally.json` beside the Tap log, and the whole-console `.WBS` carries that file. The picks and names
are also in STATEBASE: `tally.map` (lamp → source), `tally.cams` (lamp → PTZ camera) and `tally.names` (the TSL
destinations). At the start, what STATEBASE holds wins.
