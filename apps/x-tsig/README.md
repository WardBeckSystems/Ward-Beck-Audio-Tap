# x-tsig — TEST SIGNALS (MXL VIDEO ▸ TEST SIGNALS BUCKET)

TEST SIGNALS (MXL VIDEO ▸ TEST SIGNALS BUCKET): the X765 TSG and X766 TEST PLAYER drive mxl-test-player, the X767 AV SYNC GENERATOR and X768 AV SYNC ANALYZER drive mxl-avsync (MIT, their own containers, HTTP + NMOS IS-05); each control an IS-12 parameter.

The crate `wbs-x-tsig` is a plugin of the Ward-Beck Audio Tap (MXL VIDEO). Its face is in the XTM; its engine, routes and
parameters are here (`src/plugin.rs` declares the parameters).

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `tsig/tsg/pattern` is `GetTsigTsgPattern` and `SetTsigTsgPattern`; by OSC, the address `/tsig/tsg/pattern`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `tsig`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `tsig/tsg/pattern` | X765 TSG · PATTERN | enum: testcard, ebubars, alignment, greyramp … (18 values) | yes | yes (on air) | `GetTsigTsgPattern`, `SetTsigTsgPattern` |
| `tsig/tsg/ident` | X765 TSG · IDENT | text | yes | yes (on air) | `GetTsigTsgIdent`, `SetTsigTsgIdent` |
| `tsig/tsg/on_air` | X765 TSG · ON AIR | bool | yes | yes (on air) | `GetTsigTsgOnAir`, `SetTsigTsgOnAir` |
| `tsig/tsg/output` | X765 TSG · OUTPUT | enum: 1, 2 | yes | yes | `GetTsigTsgOutput`, `SetTsigTsgOutput` |
| `tsig/player/output` | X766 TEST PLAYER · OUTPUT | enum: 1, 2 | yes | yes | `GetTsigPlayerOutput`, `SetTsigPlayerOutput` |
| `tsig/player/format` | X766 TEST PLAYER · FORMAT | enum: 720p50, 720p59.94, 720p60, 1080i25 … (17 values) | yes | yes (on air) | `GetTsigPlayerFormat`, `SetTsigPlayerFormat` |
| `tsig/player/audio_channels` | X766 TEST PLAYER · AUDIO CH | enum: 2, 4, 8, 16, 32, 64 | yes | yes (on air) | `GetTsigPlayerAudioChannels`, `SetTsigPlayerAudioChannels` |
| `tsig/player/clip` | X766 TEST PLAYER · CLIP | text | yes | yes (on air) | `GetTsigPlayerClip`, `SetTsigPlayerClip` |
| `tsig/player/play` | X766 TEST PLAYER · PLAY | bool | yes | yes (on air) | `GetTsigPlayerPlay`, `SetTsigPlayerPlay` |
| `tsig/player/loop` | X766 TEST PLAYER · LOOP | bool | yes | yes | `GetTsigPlayerLoop`, `SetTsigPlayerLoop` |
| `tsig/avgen/generate` | X767 AV SYNC GEN · GENERATE | bool | yes | yes (on air) | `GetTsigAvgenGenerate`, `SetTsigAvgenGenerate` |
| `tsig/avgen/offset_ms` | X767 AV SYNC GEN · OFFSET | number -500 … 500 ms, step 1 | yes | yes (on air) | `GetTsigAvgenOffsetMs`, `SetTsigAvgenOffsetMs` |
| `tsig/avgen/muted` | X767 AV SYNC GEN · MUTE | bool | yes | yes (on air) | `GetTsigAvgenMuted`, `SetTsigAvgenMuted` |
| `tsig/avgen/format` | X767 AV SYNC GEN · FORMAT | enum: 1080p50, 1080p25, 1080p59.94, 1080i25 … (8 values) | yes | yes (on air) | `GetTsigAvgenFormat`, `SetTsigAvgenFormat` |
| `tsig/avana/source` | X768 AV SYNC ANALYZER · ANALYZE | text | yes | yes | `GetTsigAvanaSource`, `SetTsigAvanaSource` |
| `tsig/avana/offset_ms` | X768 AV SYNC ANALYZER · OFFSET | number -1000 … 1000 ms, step 0.1 | yes | – | `GetTsigAvanaOffsetMs` |
| `tsig/avana/latency_ms` | X768 AV SYNC ANALYZER · LATENCY | number -1000 … 10000 ms, step 0.1 | yes | – | `GetTsigAvanaLatencyMs` |
| `tsig/avana/grade` | X768 AV SYNC ANALYZER · GRADE | enum: pass, warn, fail, invalid, off | yes | – | `GetTsigAvanaGrade` |
| `tsig/avana/pass` | X768 AV SYNC ANALYZER · PASS | bool | yes | – | `GetTsigAvanaPass` |
<!-- /made:protocols -->
