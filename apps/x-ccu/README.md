# x-ccu — CCU (MXL VIDEO ▸ CCU BUCKET)

CCU (MXL VIDEO ▸ CCU BUCKET): camera shading for eight cameras, painted at the camera over VISCA where it has the control, else on its MXL flow by the mxl-color-corrector over HTTP (MIT, its own container); each control an IS-12 parameter.

The crate `wbs-x-ccu` is a plugin of the Ward-Beck Audio Tap (MXL VIDEO). Its face is in the XTM; its engine, routes and
parameters are here (`src/plugin.rs` declares the parameters).

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `ccu/1/iris` is `GetCcu1Iris` and `SetCcu1Iris`; by OSC, the address `/ccu/1/iris`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `ccu`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `ccu/<n>/iris` | CCU CAM <n> · IRIS | number 0 … 100 %, step 1 | yes | yes | `GetCcu1Iris`, `SetCcu1Iris` (first of 8) |
| `ccu/<n>/m_black` | CCU CAM <n> · M.BLACK | number -100 … 100 %, step 0.5 | yes | yes | `GetCcu1MBlack`, `SetCcu1MBlack` (first of 8) |
| `ccu/<n>/m_gain` | CCU CAM <n> · M.GAIN | number -100 … 100 %, step 0.5 | yes | yes | `GetCcu1MGain`, `SetCcu1MGain` (first of 8) |
| `ccu/<n>/gamma` | CCU CAM <n> · GAMMA | number -100 … 100, step 1 | yes | yes | `GetCcu1Gamma`, `SetCcu1Gamma` (first of 8) |
| `ccu/<n>/shutter_hz` | CCU CAM <n> · SHUTTER | number 50 … 1000 Hz, step 1 | yes | yes | `GetCcu1ShutterHz`, `SetCcu1ShutterHz` (first of 8) |
| `ccu/<n>/r_gain` | CCU CAM <n> · R GAIN | number -100 … 100 %, step 0.5 | yes | yes | `GetCcu1RGain`, `SetCcu1RGain` (first of 8) |
| `ccu/<n>/g_gain` | CCU CAM <n> · G GAIN | number -100 … 100 %, step 0.5 | yes | yes | `GetCcu1GGain`, `SetCcu1GGain` (first of 8) |
| `ccu/<n>/b_gain` | CCU CAM <n> · B GAIN | number -100 … 100 %, step 0.5 | yes | yes | `GetCcu1BGain`, `SetCcu1BGain` (first of 8) |
| `ccu/<n>/r_black` | CCU CAM <n> · R BLACK | number -100 … 100 %, step 0.5 | yes | yes | `GetCcu1RBlack`, `SetCcu1RBlack` (first of 8) |
| `ccu/<n>/g_black` | CCU CAM <n> · G BLACK | number -100 … 100 %, step 0.5 | yes | yes | `GetCcu1GBlack`, `SetCcu1GBlack` (first of 8) |
| `ccu/<n>/b_black` | CCU CAM <n> · B BLACK | number -100 … 100 %, step 0.5 | yes | yes | `GetCcu1BBlack`, `SetCcu1BBlack` (first of 8) |
| `ccu/<n>/saturation` | CCU CAM <n> · SATURATION | number 0 … 200 %, step 1 | yes | yes | `GetCcu1Saturation`, `SetCcu1Saturation` (first of 8) |
| `ccu/<n>/bars` | CCU CAM <n> · BARS | bool | yes | yes | `GetCcu1Bars`, `SetCcu1Bars` (first of 8) |
| `ccu/<n>/gamut_clip` | CCU CAM <n> · GAMUT CLIP | bool | yes | yes | `GetCcu1GamutClip`, `SetCcu1GamutClip` (first of 8) |
| `ccu/<n>/auto_wb` | CCU CAM <n> · AUTO WB | action | – | yes | `FireCcu1AutoWb` (first of 8) |
| `ccu/<n>/scene/<n>/recall` | CCU CAM <n> · SCENE <n> | action | – | yes | `FireCcu1Scene1Recall` (first of 32) |
| `ccu/<n>/scene/<n>/store` | CCU CAM <n> · SCENE <n> STORE | action | – | yes | `FireCcu1Scene1Store` (first of 32) |
| `ccu/<n>/name` | CCU CAM <n> · NAME | text | yes | yes | `GetCcu1Name`, `SetCcu1Name` (first of 8) |
| `ccu/rcp/a/cam` | CCU RCP A · CAM | number 1 … 8, step 1 | yes | yes | `GetCcuRcpACam`, `SetCcuRcpACam` |
| `ccu/rcp/b/cam` | CCU RCP B · CAM | number 1 … 8, step 1 | yes | yes | `GetCcuRcpBCam`, `SetCcuRcpBCam` |
<!-- /made:protocols -->
