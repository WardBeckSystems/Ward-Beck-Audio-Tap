# x-ptz — PTZ (MXL VIDEO)

PTZ (MXL VIDEO): robotic cameras moved, framed and recalled over VISCA over IP, Pelco-D and FreeD read-back.

The crate `wbs-ptz` is a plugin of the Ward-Beck Audio Tap (MXL VIDEO). Its face is in the XTM; its engine, routes and
parameters are here (`src/plugin.rs` declares the parameters).

## Camera models

VISCA (Video System Control Architecture) fixes the command bytes, not the numbers: how many digits a position has, how
many steps make a degree, which way the focus numbers run, which iris positions exist. Give each VISCA camera its model:
`POST /api/ptz {"add": {"address": "10.0.0.20", "model": "sony-brc-x1000"}}`, or
`POST /api/ptz {"camera": 1, "model": "sony-brc-x400"}`.

| `model` | Positions (pan + tilt nibbles) | Steps a degree | Focus, near … far | Iris |
|---|---|---|---|---|
| `standard` (when none is given) | 4 + 4 | 14.4 | C000 … 1000 | f/1.8 … f/15.8 in 17 even steps |
| `sony-brc-x400` | 4 + 4 | 51.2 | F000 … 1000 | F2.0 … F11 |
| `sony-brc-x1000` (also H800, H780) | 5 + 4 | 235.9 | F000 … 0000 | F2.8 … F11 |
| `sony-ilme-fr7` | 5 + 5 | 235.9 | FFFF … 0000 | no iris position command |

The three named models are taken from the maker's published VISCA command lists. `standard` is not taken from one list:
check it against the head before trusting positions. A head whose position answer does not fit its model is reported
(`CAM n OFFLINE: … set the camera's model`) and is not steered by the read-back.

## Tally in

Beside the TALLY bucket's `POST /api/ptz {"tally": …}`, the engine reads TSL (Television Systems Limited) UMD (Under
Monitor Display) v3.1 and v5.0 over UDP (User Datagram Protocol), for a vision mixer that is not the console's. Nothing
listens until asked: `POST /api/ptz {"tsl": "0.0.0.0:8901"}` (kept over a restart), then give each camera its display
address: `POST /api/ptz {"camera": 3, "tsl_address": 3}`. v3.1 tally 1 (or a red or amber v5.0 tally) is programme,
tally 2 (green) preview.

## Other control protocols

Not driven: ONVIF (Open Network Video Interface Forum) PTZ, NDI (Network Device Interface) PTZ and Panasonic's AW
HTTP commands.

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `ptz/camera` is `GetPtzCamera` and `SetPtzCamera`; by OSC, the address `/ptz/camera`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `ptz`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `ptz/camera` | PTZ · CAMERA | number 1 … 64, step 1 | yes | yes | `GetPtzCamera`, `SetPtzCamera` |
| `ptz/fly` | PTZ PRESETS · FLY | number 0 … 10 s, step 0.1 | yes | yes | `GetPtzFly`, `SetPtzFly` |
| `ptz/path` | PTZ PRESETS · PATH | bool | yes | yes | `GetPtzPath`, `SetPtzPath` |
| `ptz/dmx` | PTZ PED / DOLLY · DMX | bool | yes | yes | `GetPtzDmx`, `SetPtzDmx` |
| `ptz/<n>/pan` | PTZ CAM <n> · PAN | number -170 … 170 °, step 0.1 | yes | yes | `GetPtz1Pan`, `SetPtz1Pan` (first of 8) |
| `ptz/<n>/tilt` | PTZ CAM <n> · TILT | number -60 … 60 °, step 0.1 | yes | yes | `GetPtz1Tilt`, `SetPtz1Tilt` (first of 8) |
| `ptz/<n>/zoom` | PTZ CAM <n> · ZOOM | number 0 … 100 %, step 0.1 | yes | yes | `GetPtz1Zoom`, `SetPtz1Zoom` (first of 8) |
| `ptz/<n>/focus` | PTZ CAM <n> · FOCUS | number 0 … 100 %, step 0.1 | yes | yes | `GetPtz1Focus`, `SetPtz1Focus` (first of 8) |
| `ptz/<n>/iris` | PTZ CAM <n> · IRIS | number 1.8 … 15.8 f, step 0.1 | yes | yes | `GetPtz1Iris`, `SetPtz1Iris` (first of 8) |
| `ptz/<n>/ped` | PTZ CAM <n> · PED | number -1 … 1, step 0.01 | yes | yes | `GetPtz1Ped`, `SetPtz1Ped` (first of 8) |
| `ptz/<n>/dolly` | PTZ CAM <n> · DOLLY | number -1 … 1, step 0.01 | yes | yes | `GetPtz1Dolly`, `SetPtz1Dolly` (first of 8) |
| `ptz/<n>/rate` | PTZ CAM <n> · RATE | number 0.1 … 2 ×, step 0.1 | yes | yes | `GetPtz1Rate`, `SetPtz1Rate` (first of 8) |
| `ptz/<n>/preset` | PTZ CAM <n> · PRESET | number 1 … 6, step 1 | yes | yes | `GetPtz1Preset`, `SetPtz1Preset` (first of 8) |
| `ptz/<n>/autoiris` | PTZ CAM <n> · AUTO IRIS | bool | yes | yes | `GetPtz1Autoiris`, `SetPtz1Autoiris` (first of 8) |
| `ptz/<n>/autofocus` | PTZ CAM <n> · AF | bool | yes | yes | `GetPtz1Autofocus`, `SetPtz1Autofocus` (first of 8) |
<!-- /made:protocols -->
