# x-vmeasure — VIDEO MEASURE (MXL VIDEO ▸ VIDEO MEASURE BUCKET)

VIDEO MEASURE (MXL VIDEO ▸ VIDEO MEASURE BUCKET): X775 VIDEO INPUT METER (avg luma, edits, edit tempo from the mxl-scopes Prometheus metrics) and X776 SCOPE SETUP (mode and source of an mxl-scopes, MIT, its own container, over HTTP and NMOS IS-05); numbers, not pictures; each control an IS-12 parameter.

The crate `wbs-x-vmeasure` is a plugin of the Ward-Beck Audio Tap (MXL VIDEO). Its face is in the XTM; its engine, routes and
parameters are here (`src/plugin.rs` declares the parameters).

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `vmeasure/meter/source` is `GetVmeasureMeterSource` and `SetVmeasureMeterSource`; by OSC, the address `/vmeasure/meter/source`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `vmeasure`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `vmeasure/meter/source` | X775 VIDEO INPUT METER · SOURCE | text | yes | yes | `GetVmeasureMeterSource`, `SetVmeasureMeterSource` |
| `vmeasure/meter/avg_luma` | X775 VIDEO INPUT METER · AVG LUMA | number 0 … 110 %, step 0.1 | yes | – | `GetVmeasureMeterAvgLuma` |
| `vmeasure/meter/edits` | X775 VIDEO INPUT METER · EDITS | number 0 … 1000000000, step 0.1 | yes | – | `GetVmeasureMeterEdits` |
| `vmeasure/meter/edit_tempo` | X775 VIDEO INPUT METER · EDIT TEMPO | number 0 … 600 /min, step 0.1 | yes | – | `GetVmeasureMeterEditTempo` |
| `vmeasure/meter/below_pct` | X775 VIDEO INPUT METER · BELOW LEGAL | number 0 … 100 %, step 0.1 | yes | – | `GetVmeasureMeterBelowPct` |
| `vmeasure/meter/above_pct` | X775 VIDEO INPUT METER · ABOVE LEGAL | number 0 … 100 %, step 0.1 | yes | – | `GetVmeasureMeterAbovePct` |
| `vmeasure/meter/sens` | X775 VIDEO INPUT METER · SENS | number 2 … 50 %, step 1 | yes | yes | `GetVmeasureMeterSens`, `SetVmeasureMeterSens` |
| `vmeasure/meter/reset` | X775 VIDEO INPUT METER · RESET | action | – | yes | `FireVmeasureMeterReset` |
| `vmeasure/scope/mode` | X776 SCOPE SETUP · MODE | enum: luma, ycbcr-parade, rgb-parade, yrgb-parade … (7 values) | yes | yes | `GetVmeasureScopeMode`, `SetVmeasureScopeMode` |
| `vmeasure/scope/layout` | X776 SCOPE SETUP · SPLIT | enum: single, split | yes | yes | `GetVmeasureScopeLayout`, `SetVmeasureScopeLayout` |
| `vmeasure/scope/source` | X776 SCOPE SETUP · SOURCE | text | yes | yes | `GetVmeasureScopeSource`, `SetVmeasureScopeSource` |
<!-- /made:protocols -->
