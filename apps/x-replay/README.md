# x-replay — MXL VIDEO ▸ REPLAY / ISO

MXL VIDEO ▸ REPLAY / ISO: X750 REPLAY CONTROL, X751 ISO RECORD, X752 CLIPS / PLAYLIST. Drives mxl-replay (GPL-3.0) over its HTTP API only, as a separate process.

The crate `wbs-x-replay` is a plugin of the Ward-Beck Audio Tap (MXL VIDEO). Its face is in the XTM; its engine, routes and
parameters are here (`src/clips.rs`, `src/iso.rs` and `src/replay.rs` each declare their plugin's parameters).

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `x-replay/channel` is `GetXReplayChannel` and `SetXReplayChannel`; by OSC, the address `/x-replay/channel`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `x-replay`, `x-iso`, `x-clips`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `x-replay/online` | X750 REPLAY · LINK | bool | yes | – | `GetXReplayOnline` |
| `x-replay/channel` | X750 REPLAY · CHANNEL | enum: A, B, C, D | yes | yes | `GetXReplayChannel`, `SetXReplayChannel` |
| `x-replay/angle` | X750 REPLAY · ANGLE | number 1 … 8, step 1 | yes | yes | `GetXReplayAngle`, `SetXReplayAngle` |
| `x-replay/speed` | X750 REPLAY · SPEED | enum: 25, 50, 75, 100 | yes | yes | `GetXReplaySpeed`, `SetXReplaySpeed` |
| `x-replay/position` | X750 REPLAY · POSITION | number 0 … 100 %, step 0.1 | yes | yes | `GetXReplayPosition`, `SetXReplayPosition` |
| `x-replay/window` | X750 REPLAY · WINDOW | number 5 … 600 s, step 1 | yes | yes | `GetXReplayWindow`, `SetXReplayWindow` |
| `x-replay/play` | X750 REPLAY · PLAY | bool | yes | yes (on air) | `GetXReplayPlay`, `SetXReplayPlay` |
| `x-replay/live` | X750 REPLAY · LIVE | bool | yes | – | `GetXReplayLive` |
| `x-replay/mark_in` | X750 REPLAY · MARK IN | action | – | yes | `FireXReplayMarkIn` |
| `x-replay/mark_out` | X750 REPLAY · MARK OUT | action | – | yes | `FireXReplayMarkOut` |
| `x-replay/go_live` | X750 REPLAY · BACK TO LIVE | action | – | yes | `FireXReplayGoLive` |
| `x-replay/to_air` | X750 REPLAY · TO AIR | action | – | yes (on air) | `FireXReplayToAir` |
| `x-iso/cam/<n>/record` | X751 ISO · CAM <n> REC | bool | yes | yes | `GetXIsoCam1Record`, `SetXIsoCam1Record` (first of 8) |
| `x-iso/stop` | X751 ISO · STOP ALL | action | – | yes | `FireXIsoStop` |
| `x-iso/all` | X751 ISO · REC ALL | action | – | yes | `FireXIsoAll` |
| `x-iso/disk_left` | X751 ISO · DISK LEFT | number -1 … 10000000 min, step 0.1 | yes | – | `GetXIsoDiskLeft` |
| `x-clips/clip` | X752 CLIPS · CLIP | number 0 … 9999, step 1 | yes | yes | `GetXClipsClip`, `SetXClipsClip` |
| `x-clips/playlist` | X752 CLIPS · PLAYLIST | number 0 … 999, step 1 | yes | yes | `GetXClipsPlaylist`, `SetXClipsPlaylist` |
| `x-clips/playing` | X752 CLIPS · PLAYING | bool | yes | – | `GetXClipsPlaying` |
| `x-clips/make` | X752 CLIPS · MAKE CLIP | action | – | yes | `FireXClipsMake` |
| `x-clips/shot` | X752 CLIPS · SHOT | action | – | yes (on air) | `FireXClipsShot` |
| `x-clips/add` | X752 CLIPS · ADD TO LIST | action | – | yes | `FireXClipsAdd` |
| `x-clips/cue` | X752 CLIPS · CUE | action | – | yes | `FireXClipsCue` |
| `x-clips/play` | X752 CLIPS · PLAY | action | – | yes (on air) | `FireXClipsPlay` |
| `x-clips/next` | X752 CLIPS · NEXT | action | – | yes (on air) | `FireXClipsNext` |
<!-- /made:protocols -->
