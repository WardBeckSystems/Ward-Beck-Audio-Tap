# x-vrouter — VIDEO ROUTER (MXL VIDEO ▸ VIDEO ROUTER BUCKET)

VIDEO ROUTER (MXL VIDEO ▸ VIDEO ROUTER BUCKET): X740 VIDEO X/Y (NMOS IS-05 with the MXL transport, video + audio follow), X741 SALVOS (IS-05 scheduled activations on TAI) and X742 FABRIC MIRRORS (mxl-fabrics-agent peers, lag and mirror mode); each control an IS-12 parameter.

The crate `wbs-x-vrouter` is a plugin of the Ward-Beck Audio Tap (MXL VIDEO). Its face is in the XTM; its engine, routes and
parameters are here (`src/plugin.rs` declares the parameters).

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `vrouter/follow` is `GetVrouterFollow` and `SetVrouterFollow`; by OSC, the address `/vrouter/follow`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `vrouter`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `vrouter/follow` | X740 · FOLLOW | bool | yes | yes | `GetVrouterFollow`, `SetVrouterFollow` |
| `vrouter/schedule_s` | X741 · SCHEDULE | number 0 … 60 s, step 1 | yes | yes | `GetVrouterScheduleS`, `SetVrouterScheduleS` |
| `vrouter/dest` | X740 · DESTINATION | text | yes | yes | `GetVrouterDest`, `SetVrouterDest` |
| `vrouter/source` | X740 · SOURCE | text | yes | yes | `GetVrouterSource`, `SetVrouterSource` |
| `vrouter/take` | X740 · TAKE | action | – | yes (on air) | `FireVrouterTake` |
| `vrouter/fabric/agent` | X742 · AGENT | text | yes | yes | `GetVrouterFabricAgent`, `SetVrouterFabricAgent` |
| `vrouter/salvo/<n>/stored` | X741 · SALVO <n> · STORED | bool | yes | – | `GetVrouterSalvo1Stored` (first of 8) |
| `vrouter/salvo/<n>/store` | X741 · SALVO <n> · STORE | action | – | yes | `FireVrouterSalvo1Store` (first of 8) |
| `vrouter/salvo/<n>/fire` | X741 · SALVO <n> · FIRE | action | – | yes (on air) | `FireVrouterSalvo1Fire` (first of 8) |
<!-- /made:protocols -->
