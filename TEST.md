# Test: Ward-Beck Audio Tap

This file covers the shell of the Tap: the host (`host/`), the plugin contract (`plugin/`) and the shell libraries
(`utils/`). Each module repository in `modules/<repo>/` has its own `TEST.md`.

## Automated test

Run these commands in this repository:

```sh
cargo test -p ward-beck-audio-tap
cargo test -p wbs-plugin -p wbs-common -p wbs-values -p wbs-log -p wbs-sys -p wbs-net -p wbs-plugin-build
cargo test -p wbs-transport-stream -- --include-ignored   # --include-ignored needs ffmpeg
cargo test --manifest-path utils/telephone/Cargo.toml      # a workspace of its own
bash utils/telephone/test-exchange/run.sh                  # the same against Asterisk; needs docker
target/release/ward-beck-audio-tap --check
```

`cargo test` (no `-p`) runs the unit tests of each crate in the workspace.

| Check | What it checks |
|---|---|
| `host/tests/modular.rs` | No crate depends on a plugin (no exception: Ember+ and SNMP read the IS-12 model and the IS-07 tallies from the libraries `utils/nmos-model` and `utils/tally`). The host source names no plugin. No build script reads a different crate. |
| `utils/common/src/guard.rs` | The hosts that serve the XTM and pages of this machine are allowed; the installers name the same hosts. Other origins are refused (unlisted subdomains, suffix tricks, `http://` for an `https` domain, user info). `WBS_ALLOW_ORIGINS` and `WBS_ALLOW_HOSTS`. The Host check stops DNS rebinding. The CORS headers echo the origin, never `*`. |
| `host/src/server.rs` | The parse of Content-Length, chunked and keep-alive requests. The response has a Content-Length. A connection that waited too long in the queue gets 503. The stream slots have a limit. |
| `host/src/http.rs` | `/tap` serves the Tap page. Only loopback can POST `/api/profile`. The split of a request target. |
| `host/src/site.rs` | The site is served offline: index.html for `/` and app routes, locale paths, the cache headers, 404 for a missing file and for `..`. |
| `host/src/stream.rs` | A want needs an open flow. A late, older list is ignored. The pace of each target is kept between 100 ms and 10 s. The raw flow event is the head, then the body. |
| `wbs-plugin` | The parameter registry (body, coerce, revisions). The signal path walk (straight, branches, loops, limits). The query helpers. The Bit Spitter batch groups (real multicast, unique, no MAC alias, one packet in one frame). |
| `wbs-common` | The demand gate (asleep until wanted, holds, park). The site lookup order and `off`. The profile table, the source order, the overrides, `tap.json`, the announce rule, the UPSTREAM lamp, the restart rule. |
| `wbs-values` | Switch, text and number readers of a JSON value; rounding to decimal places. |
| `wbs-log` | The timestamp format. The tail, and the limit of repeated lines. |
| `wbs-net` | The RFC 7273 reference clock line. |
| `wbs-transport-stream` | The programme tables of two programmes (a table over two packets, a wrong checksum), audio units and their presentation times from pieces of any size, the chosen packet identifiers, the error counters, the packet boundary after noise, damaged bytes. With ffmpeg (`tests/ffmpeg.rs`): five audio codings (MPEG audio, AAC, AC-3, E-AC-3, 302M) come out byte for byte as ffmpeg takes them out. The multiplexer (`src/multiplex_tests.rs`): its stream read back with every unit and time, clock references and tables at their intervals, late units counted, wrong setups refused. With ffmpeg as receiver (`tests/output.rs`, loopback only): MPEG audio, AAC, AC-3 and 302M decoded from unicast UDP and from multicast RTP opened by its SDP. Not checked with a TR 101 290 analyser. |
| `wbs-cue-markers` | The record of the cue markers: the first version read and written the same, newer versions refused, unknown fields and markers kept, hostile text. Each marker alone, the order of those that belong together, proposals and what a person accepted, the end of the recording to the sample, and other sample rates. |
| `wbs-broadcast-log` | The record of a broadcast day: the first version read and written the same, newer versions refused, unknown fields kept, hostile and very long text, the most lines. A day across midnight written in both ways, across the end of a month, a year and February, and the hour that comes twice. The as-run results. The reader of fixed columns: each column of the two documented layouts, a made-up day of 300 lines with two damaged, a line cut at each character, wrong encodings, moved columns, noise, and the longest text. No real export file was tried. |
| `wbs-audio-groups` | The map of the audio groups: every word read and written, channels that overlap or are missing, 1 to 16 channels, the number of channels of each layout, the language, the uses that SMPTE ST 377-41 allows, `channel-order`, the purpose in a transport stream, the first version read and written the same, newer versions refused, unknown fields kept, hostile text. |
| `wbs-telephone` | The SIP (Session Initiation Protocol) telephone line: G.711 both laws over every sample, G.722 and G.711 keeping the level of a tone and G.722 carrying what is above the telephone band, the audio packets and the jitter buffer (order, wrap, loss, late, bounded), the call's description, the numbers that may be dialled; against a plain socket as the exchange, the codecs a dial offers and a call is answered with. With the test exchange (`utils/telephone/test-exchange/run.sh`): registration, calls both ways with each side's tone heard by the other and not by itself on the line, hang-up from either side, busy, decline, cancel, the longest call time, a wrong password, and registration again after the exchange restarts. |
| `--check` | The Tap page and its CORS guard, then the `check` of each plugin. |

## Test by hand

Run a second Tap beside the live Tap. It must not change the audio graph or the network:

```sh
SP=$(mktemp -d)
WBS_PORT=18467 WBS_DRY_RUN=1 WBS_PROFILE=local WBS_SITE=off WBS_PANEL_PORTS=0 \
WBS_SHM_BASE=$SP/mxl WBS_LOG_FILE=$SP/tap.log WBS_CONFIG=$SP/tap.json \
target/release/ward-beck-audio-tap --no-browser
```

1. Open `http://127.0.0.1:18467/tap`. Make sure that the Tap page shows.
2. `curl http://127.0.0.1:18467/api/plugins`. Make sure that the list starts with `params` and has each plugin.
3. `curl -X POST -H 'Origin: https://evil.example' http://127.0.0.1:18467/api/params`. Make sure that the answer is 403.
4. `curl -D - -H 'Origin: https://xtm.wbsps.ca' http://127.0.0.1:18467/api/params`. Make sure that
   `Access-Control-Allow-Origin: https://xtm.wbsps.ca` is in the headers.
5. `curl -H 'Host: evil.example:18467' http://127.0.0.1:18467/api/params`. Make sure that the answer is 403.
6. `curl -N http://127.0.0.1:18467/api/stream/meters`. Make sure that `data:` lines come approx. 60 times each second.
7. `curl http://127.0.0.1:18467/api/profile`. Make sure that the profile is `local` from `env`, and all network gates
   are off.

Last test by hand: 2026-12-12, the debug build with the command above. `--check` passed. Steps 1 … 7 gave the
expected answers (200, the plugin list, 403, the echoed origin, 403, meter lines, profile `local`).

## Node clocks and loss of lock (XTM.WBSps.ca#280)

`cargo test -p wbs-aoip node_clock` covers the lock rules and the node list. With a grandmaster on the network:

1. `curl http://127.0.0.1:8467/api/aoip/clock` lists this node and each NMOS node, with offset and lock state.
2. Make sure that this node is `locked` and that GET /x-nmos/node/v1.3/self gives a `ptp` clock with `"locked": true`.
3. Disconnect the grandmaster. In 15 s or less, make sure that the state is `lost` and that the BCP-008 CLOCK monitor
   is red.
