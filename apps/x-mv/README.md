# x-mv — MULTIVIEWER (MXL VIDEO ▸ MULTIVIEWER BUCKET)

MULTIVIEWER (MXL VIDEO ▸ MULTIVIEWER BUCKET): X745 MV LAYOUT, X746 MV TILES (IS-05 routes to the multiviewer's inputs, UMD labels, audio bars) and X747 MV TALLY IN (TSL), driving mxl-multiviewer (Apache-2.0, its own container) over its HTTP API; each control an IS-12 parameter.

The crate `wbs-x-mv` is a plugin of the Ward-Beck Audio Tap (MXL VIDEO). Its face is in the XTM; its engine, routes and
parameters are here (`src/plugin.rs` declares the parameters).

## Tried against mxl-multiviewer 1.4.7

The published container (CPU backend) took the layouts, STORE / RECALL, UMD (Under-Monitor Display) text, audio bars,
TSL (Television Systems Limited tally protocol) settings (they need its restart) and an IS-05 route. Its IS-05 receivers
answer on `v1.2` only, and the two identifiers of a route must be real UUIDs (Universally Unique Identifiers).

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `mv/head` is `GetMvHead` and `SetMvHead`; by OSC, the address `/mv/head`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `mv`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `mv/head` | X745 · HEAD | number 1 … 4, step 1 | yes | yes | `GetMvHead`, `SetMvHead` |
| `mv/layout` | X745 · LAYOUT | text | yes | yes | `GetMvLayout`, `SetMvLayout` |
| `mv/tile` | X746 · TILE | number 1 … 32, step 1 | yes | yes | `GetMvTile`, `SetMvTile` |
| `mv/tsl` | X747 · TSL ON | bool | yes | yes | `GetMvTsl`, `SetMvTsl` |
| `mv/tsl_port` | X747 · TSL PORT | number 1024 … 65534, step 1 | yes | yes | `GetMvTslPort`, `SetMvTslPort` |
| `mv/url` | X745 · MULTIVIEWER | text | yes | yes | `GetMvUrl`, `SetMvUrl` |
| `mv/memory/<n>/stored` | X745 · MEMORY <n> · STORED | bool | yes | – | `GetMvMemory1Stored` (first of 8) |
| `mv/memory/<n>/store` | X745 · MEMORY <n> · STORE | action | – | yes | `FireMvMemory1Store` (first of 8) |
| `mv/memory/<n>/recall` | X745 · MEMORY <n> · RECALL | action | – | yes | `FireMvMemory1Recall` (first of 8) |
<!-- /made:protocols -->
