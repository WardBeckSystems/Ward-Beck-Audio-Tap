# x-gateways — GATEWAYS (MXL VIDEO ▸ GATEWAYS BUCKET)

GATEWAYS (MXL VIDEO ▸ GATEWAYS BUCKET): video in and out of the MXL domain. X760 ST 2110 IN/OUT (mxl-st2110-gateway), X761 SRT IN/OUT (mxl-srt-gateway), X762 SDI IN/OUT (mxl-decklink), X763 INTERCOM BRIDGE (mxl-talktome-bridge): MIT, their own containers, HTTP + NMOS IS-05; each control an IS-12 parameter.

The crate `wbs-x-gateways` is a plugin of the Ward-Beck Audio Tap (MXL VIDEO). Its face is in the XTM; its engine, routes and
parameters are here (`src/plugin.rs` declares the parameters).

TALLY OUT gives the talker a TSL (Television Systems Limited tally protocol) index in the bridge's tally mappings
(`src/tally.rs`). It takes an index no other mapping has, keeps it for that talker's login name (gateways.json
`tally_indexes`) and shows it (`tally_index`). A mapping made by hand in the bridge's page is left as it is; when one
takes an index the Tap gave out, the next poll moves the Tap's mapping to a free index.

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `gateways/st2110/1/source` is `GetGatewaysSt21101Source` and `SetGatewaysSt21101Source`; by OSC, the address `/gateways/st2110/1/source`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `gateways`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `gateways/st2110/<n>/source` | X760 ST <n> <n> · SOURCE | text | yes | yes (on air) | `GetGatewaysSt21101Source`, `SetGatewaysSt21101Source` (first of 2) |
| `gateways/st2110/<n>/enable` | X760 ST <n> <n> · ENABLE | bool | yes | yes (on air) | `GetGatewaysSt21101Enable`, `SetGatewaysSt21101Enable` (first of 2) |
| `gateways/st2110/<n>/red` | X760 ST <n> <n> · 2022-7 RED | bool | yes | yes | `GetGatewaysSt21101Red`, `SetGatewaysSt21101Red` (first of 2) |
| `gateways/st2110/<n>/loss_p` | X760 ST <n> <n> · LOSS P | bool | yes | – | `GetGatewaysSt21101LossP` (first of 2) |
| `gateways/st2110/<n>/loss_r` | X760 ST <n> <n> · LOSS R | bool | yes | – | `GetGatewaysSt21101LossR` (first of 2) |
| `gateways/srt/<n>/direction` | X761 SRT <n> · IN/OUT | enum: ingest, egress | yes | yes (on air) | `GetGatewaysSrt1Direction`, `SetGatewaysSrt1Direction` (first of 2) |
| `gateways/srt/<n>/mode` | X761 SRT <n> · CALLER/LISTENER | enum: caller, listener | yes | yes (on air) | `GetGatewaysSrt1Mode`, `SetGatewaysSrt1Mode` (first of 2) |
| `gateways/srt/<n>/port` | X761 SRT <n> · PORT | number 1 … 65535, step 1 | yes | yes (on air) | `GetGatewaysSrt1Port`, `SetGatewaysSrt1Port` (first of 2) |
| `gateways/srt/<n>/host` | X761 SRT <n> · HOST | text | yes | yes (on air) | `GetGatewaysSrt1Host`, `SetGatewaysSrt1Host` (first of 2) |
| `gateways/srt/<n>/latency_ms` | X761 SRT <n> · LATENCY | number 20 … 8000 ms, step 1 | yes | yes (on air) | `GetGatewaysSrt1LatencyMs`, `SetGatewaysSrt1LatencyMs` (first of 2) |
| `gateways/srt/<n>/enable` | X761 SRT <n> · ENABLE | bool | yes | yes (on air) | `GetGatewaysSrt1Enable`, `SetGatewaysSrt1Enable` (first of 2) |
| `gateways/srt/<n>/source` | X761 SRT <n> · SOURCE | text | yes | yes (on air) | `GetGatewaysSrt1Source`, `SetGatewaysSrt1Source` (first of 2) |
| `gateways/srt/<n>/connected` | X761 SRT <n> · CONNECTED | bool | yes | – | `GetGatewaysSrt1Connected` (first of 2) |
| `gateways/srt/<n>/bitrate` | X761 SRT <n> · BITRATE | number 0 … 100000 Mb/s, step 0.01 | yes | – | `GetGatewaysSrt1Bitrate` (first of 2) |
| `gateways/sdi/<n>/direction` | X762 SDI <n> · IN/OUT | enum: input, output | yes | yes (on air) | `GetGatewaysSdi1Direction`, `SetGatewaysSdi1Direction` (first of 2) |
| `gateways/sdi/<n>/format` | X762 SDI <n> · FORMAT | enum: auto, PAL, NTSC, HD720p50 … (23 values) | yes | yes (on air) | `GetGatewaysSdi1Format`, `SetGatewaysSdi1Format` (first of 2) |
| `gateways/sdi/<n>/enable` | X762 SDI <n> · ENABLE | bool | yes | yes (on air) | `GetGatewaysSdi1Enable`, `SetGatewaysSdi1Enable` (first of 2) |
| `gateways/sdi/<n>/source` | X762 SDI <n> · SOURCE | text | yes | yes (on air) | `GetGatewaysSdi1Source`, `SetGatewaysSdi1Source` (first of 2) |
| `gateways/sdi/<n>/signal` | X762 SDI <n> · SIGNAL | bool | yes | – | `GetGatewaysSdi1Signal` (first of 2) |
| `gateways/intercom/talker` | X763 INTERCOM BRIDGE · TALKER | text | yes | yes | `GetGatewaysIntercomTalker`, `SetGatewaysIntercomTalker` |
| `gateways/intercom/talk` | X763 INTERCOM BRIDGE · TALK | bool | yes | yes (on air) | `GetGatewaysIntercomTalk`, `SetGatewaysIntercomTalk` |
| `gateways/intercom/listen` | X763 INTERCOM BRIDGE · LISTEN | bool | yes | – | `GetGatewaysIntercomListen` |
| `gateways/intercom/tally` | X763 INTERCOM BRIDGE · TALLY OUT | bool | yes | yes | `GetGatewaysIntercomTally`, `SetGatewaysIntercomTally` |
| `gateways/intercom/tally_index` | X763 INTERCOM BRIDGE · TALLY INDEX | number 0 … 65534, step 1 | yes | – | `GetGatewaysIntercomTallyIndex` |
<!-- /made:protocols -->
