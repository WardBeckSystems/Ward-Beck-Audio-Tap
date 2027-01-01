# Test: Ward-Beck Audio Tap

This file covers the shell of the Tap: the host (`host/`), the plugin contract (`plugin/`) and the shell libraries
(`utils/`). Each module repository in `modules/<repo>/` has its own `TEST.md`.

## Automated test

Run these commands in this repository:

```sh
cargo test -p ward-beck-audio-tap
cargo test -p ward-beck-audio-tap --bins -- --ignored the_confirm_page_in_a_browser   # needs Node and Chrome; starts no Tap
python3 -I host/tests/site-signing.py                      # the signing step of the release; needs openssl
cargo test -p wbs-plugin -p wbs-common -p wbs-values -p wbs-log -p wbs-sys -p wbs-net -p wbs-plugin-build
cargo test -p wbs-transport-stream -- --include-ignored   # --include-ignored needs ffmpeg
cargo test -p wbs-scte35
cargo test -p wbs-mxl-sdk -p wbs-mxl-app -- --include-ignored   # needs libmxl: linux/build-mxl-sdk.sh
cargo test --manifest-path utils/telephone/Cargo.toml      # a workspace of its own
bash utils/telephone/test-exchange/run.sh                  # the same against Asterisk; needs docker
python3 reaper/test/run.py                                  # the REAPER scripts, with a stand-in for REAPER; needs curl and Lua 5.4
target/release/ward-beck-audio-tap --check
```

`cargo test` (no `-p`) runs the unit tests of each crate in the workspace.

| Check | What it checks |
|---|---|
| `host/tests/modular.rs` | No crate depends on a plugin (no exception: Ember+ and SNMP read the IS-12 model and the IS-07 tallies from the libraries `utils/nmos-model` and `utils/tally`). The host source names no plugin. No build script reads a different crate. |
| `utils/common/src/guard.rs` | The hosts that serve the XTM and pages of this machine are allowed; the installers name the same hosts. Other origins are refused (unlisted subdomains, suffix tricks, `http://` for an `https` domain, user info). `WBS_ALLOW_ORIGINS` and `WBS_ALLOW_HOSTS`. The Host check stops DNS rebinding. The CORS headers echo the origin, never `*`. |
| `host/src/server.rs` | The parse of Content-Length, chunked and keep-alive requests. The response has a Content-Length. A connection that waited too long in the queue gets 503. The stream slots have a limit. |
| `host/src/http.rs` | `/tap` serves the Tap page. Only loopback can POST `/api/profile`. The split of a request target. |
| `host/src/http/callers_tests.rs` | Who may read `/api/ports` and `/api/aoip/clock`. A held route is held for a listed page and refused to an application of the Tap. |
| `host/tests/confirm-page.mjs` | `/tap/confirm` in headless Chrome, with real clicks: what it shows, Confirm, Refuse, a route that fails, a console file, and the count on the Tap page. |
| `apps/siteupdate/src/status/download_tests.rs` | A signed site goes from a release to the disk and back; an unsigned or wrongly signed one stays out. |
| `host/src/site.rs` | The site is served offline: index.html for `/` and app routes, locale paths, the cache headers, 404 for a missing file and for `..`. |
| `host/src/stream.rs` | A want needs an open flow. A late, older list is ignored. The pace of each target is kept between 100 ms and 10 s. The raw flow event is the head, then the body. |
| `wbs-plugin` | The parameter registry (body, coerce, revisions). The signal path walk (straight, branches, loops, limits). The query helpers. The Bit Spitter batch groups (real multicast, unique, no MAC alias, one packet in one frame). |
| `wbs-common` | The demand gate (asleep until wanted, holds, park). The site lookup order and `off`. The profile table, the source order, the overrides, `tap.json`, the announce rule, the UPSTREAM lamp, the restart rule. |
| `wbs-values` | Switch, text and number readers of a JSON value; rounding to decimal places. |
| `wbs-log` | The timestamp format. The tail, and the limit of repeated lines. |
| `wbs-net` | The RFC 7273 reference clock line. |
| `wbs-transport-stream` | The programme tables of two programmes (a table over two packets, a wrong checksum), splice cues (in one packet and over several, damaged, cut by a loss, on a packet identifier that appears and moves in a new table version, sent and read back), audio units and their presentation times from pieces of any size, the chosen packet identifiers, the error counters, the packet boundary after noise, damaged bytes. With ffmpeg (`tests/ffmpeg.rs`): five audio codings (MPEG audio, AAC, AC-3, E-AC-3, 302M) come out byte for byte as ffmpeg takes them out. The multiplexer (`src/multiplex_tests.rs`): its stream read back with every unit and time, clock references and tables at their intervals, late units counted, wrong setups refused. With ffmpeg as receiver (`tests/output.rs`, loopback only): MPEG audio, AAC, AC-3 and 302M decoded from unicast UDP and from multicast RTP opened by its SDP. Not checked with a TR 101 290 analyser. |
| `wbs-scte35` | SCTE 35 splice cues: the 21 valid test vectors of Comcast/scte35-go read and written again byte for byte, the 4 invalid ones refused, every vector cut at every length (also with its length and checksum made right again), changed bytes without a panic, every command and descriptor there and back, the wrap of times at 33 bits, encrypted sections, the HLS (HTTP Live Streaming) cue tags in both of their forms, and SCTE 104 requests made into SCTE 35: splices, time signals, segmentation with sub-segments, inserted, DTMF, avail and time descriptors, the tier (requests from two captures of wireshark-scte and by hand; expected values worked out by hand). Not checked with a real splicer. |
| `wbs-virtual-clips` | The record of a virtual clip: the first version read and written the same, newer versions refused, unknown fields kept, hostile text. The checks: a missing, changed or short source, another sample rate, loops, limits. The sound: edges to the sample, fades, crossfades that sum to one, nested clips, a clip of centuries, the same samples for each block size, no memory taken while rendering, and the same bytes as an export of SPROCKETS. |
| `wbs-cue-markers` | The record of the cue markers: the first version read and written the same, newer versions refused, unknown fields and markers kept, hostile text. Each marker alone, the order of those that belong together, proposals and what a person accepted, the end of the recording to the sample, and other sample rates. The markers as values of `parts` of the asset catalogue, there and back, without the name of a person. |
| `wbs-as-run-log` | The writer of the as-run log and its chain; a day past midnight beside its planned log; the hand-over of the airings. `tests/plan.rs`, on a real catalogue: a made-up day log of 300 lines of which 298 find their asset by the house number and 2 are named; the plan in `planning`, once, and reconciled with what was played; the cue markers kept and read; the short log of the cart rack. No real export of a scheduler was tried. |
| `wbs-broadcast-log` | The record of a broadcast day: the first version read and written the same, newer versions refused, unknown fields kept, hostile and very long text, the most lines. A day across midnight written in both ways, across the end of a month, a year and February, and the hour that comes twice. The as-run results. The reader of fixed columns: each column of the two documented layouts, a made-up day of 300 lines with two damaged, a line cut at each character, wrong encodings, moved columns, noise, and the longest text. No real export file was tried. |
| `wbs-audio-groups` | The map of the audio groups: every word read and written, channels that overlap or are missing, 1 to 16 channels, the number of channels of each layout, the language, the uses that SMPTE ST 377-41 allows, `channel-order`, the purpose in a transport stream, the first version read and written the same, newer versions refused, unknown fields kept, hostile text. `tests/outputs.rs`: each group to an output of its own with its tracks, a group that is too wide or silent on purpose, the outputs that end, and only the groups that are wanted. With the map: `cargo test -p wbs-changeover groups` (a dead main programme is found while the description still sounds; a silent description takes nothing; SECONDARY is taken by the worker when PRIMARY does not have the main programme; a warm pass with a map takes no memory), `cargo test -p wbs-recording-player groups` (each group of a recording of six tracks is heard at its own player, to the sample) and `cargo test -p wbs-recording-player-app` (a load of groups that is refused with its reason; the loudness warning). No real package with several groups was tried. |
| `wbs-telephone` | The SIP (Session Initiation Protocol) telephone line: G.711 both laws over every sample, G.722 and G.711 keeping the level of a tone and G.722 carrying what is above the telephone band, the audio packets and the jitter buffer (order, wrap, loss, late, bounded), the call's description, the numbers that may be dialled; against a plain socket as the exchange, the codecs a dial offers and a call is answered with. With the test exchange (`utils/telephone/test-exchange/run.sh`): registration, calls both ways with each side's tone heard by the other and not by itself on the line, hang-up from either side, busy, decline, cancel, the longest call time, a wrong password, and registration again after the exchange restarts. Secure lines: the key derivation and key stream of RFC 3711 and a packet of libsrtp, replayed, changed and late packets, the key in the call's description; against a stand-in exchange over TLS (Transport Layer Security): a dial that offers only an encrypted stream and ends when the answer is plain, a plain caller refused, plain packets not played, a certificate for another name or from an unknown authority; with the test exchange: encrypted calls both ways over its TLS port, no plain call made or taken, and registration again after a restart. |
| `wbs-room-response` | The decay times of a synthetic room (four resonances, made in the time domain) come back within 5 % from the slices, and by backward integration within 3 % from the impulse response; the same recording gives the same bytes, another run the same decay times within 1 %. No level passes -12 dBFS. A whole run through real flows with a pretend room (`tests/room.rs`, no sound device): nothing sounds before the start, and a stop, a lost input, a clipping input or no input leaves silence. |
| `wbs-shows` | The shows and their on-air state (XTM #399, XTM #450): two shows with different states, the strictest state as the console state, a third show ON AIR refused, the blocks of banks, the slots, the restart, a loaded console file, damaged files, the state of each venue with two shows in one venue and with two venues, and the parameters. |
| `--check` | The Tap page and its CORS guard, then the `check` of each plugin. |

## Room response, in a room (not yet done)

It needs a loudspeaker, a measurement microphone and a room. Start with the loudspeaker turned down.

- [ ] In DISCOVERY or `/api/aes67`, find the transmitter ROOM SWEEP. Its SDP says "logarithmic sine sweep", the level and
      the length. It is off until you switch it on. (A loudspeaker on a sound card: send `wbs-room-sweep` to that output
      in the patch bay.)
- [ ] Open `/api/room-response`. Make sure that `input` is empty after a restart of the Tap, and that nothing sounds.
- [ ] On CM-6 push MIC and pick the microphone's flow. Make sure that `input_path` names the microphone's sound card input
      or stream, and that nothing sounds.
- [ ] Push SWEEP. Measure the peak on the way to the loudspeaker: it is -30 dBFS. Make sure that the sweep sounds from
      that loudspeaker only.
- [ ] Push SWEEP again in the middle of a sweep. Make sure that the sound stops at once.
- [ ] Pull the microphone in the middle of a sweep. A flow that stops ends the sweep within a second; a flow that goes on
      with silence ends as NOT HEARD.
- [ ] Turn the microphone gain up until it clips. Make sure that the sweep stops and the screen says CLIPS.
- [ ] Make a measurement. Compare the long ridges in BASS with the resonances that the size of the room gives (half the
      speed of sound divided by each dimension) or with another measurement program.
- [ ] Measure again without moving anything. Make sure that the two pictures look the same.
- [ ] Close the page in the middle of a sweep. Make sure that the measurement still ends as `done`.
- [ ] Do one measurement in a Tap of one process for each rack (as installed), with the network transmitter as the output.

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

`cargo test -p wbs-aoip node_clock` covers the lock rules and the node list. `cargo test -p wbs-aoip ptp_announced`
covers the timescale: a grandmaster that sets ptpTimescale in its Announce only (as IEEE 1588 says) gives `locked`, and
one that announces an arbitrary timescale does not. With a grandmaster on the network:

1. `curl http://127.0.0.1:8467/api/aoip/clock` lists this node and each NMOS node, with offset and lock state.
2. Make sure that this node is `locked` and that GET /x-nmos/node/v1.3/self gives a `ptp` clock with `"locked": true`.
3. Disconnect the grandmaster. In 15 s or less, make sure that the state is `lost` and that the BCP-008 CLOCK monitor
   is red.

With linuxptp in place of a grandmaster appliance. `ptp4l` with software time stamps sends the system time, which is
UTC, and announces an arbitrary timescale. The node then stays `unlocked` and says "the grandmaster announces an
arbitrary timescale". Step 2 makes it announce the PTP timescale; the offset of TAI from UTC is told as 0 because its
time stamps are UTC. `ptp4l` does not send to its own computer, so it runs on a second computer (or on the other end
of a veth pair). The clocks of the two computers must agree within 1 ms.

1. On the second computer: `sudo ptp4l -m -S -i <interface> --serverOnly 1`. Wait for "assuming the grand master role".
2. There too: `sudo pmc -u -b 0 "SET GRANDMASTER_SETTINGS_NP clockClass 248 clockAccuracy 0xfe
   offsetScaledLogVariance 0xffff currentUtcOffset 0 leap61 0 leap59 0 currentUtcOffsetValid 1 ptpTimescale 1
   timeTraceable 0 frequencyTraceable 0 timeSource 0xa0"`.
3. On the Tap: `curl http://127.0.0.1:8467/api/aoip/clock`. Make sure that this node is `locked` in 10 s or less.
4. Stop `ptp4l`. In 15 s or less, make sure that the state is `lost` and the `alarm` of this node is true.

The same with no Tap running, for the sniffer and the judge alone:
`WBS_PTP_LIVE_EXPECT_LOST=1 WBS_PTP_LIVE_SECONDS=50 cargo test -p wbs-aoip -- --ignored --nocapture live_grandmaster_locks_this_node`
prints each change of the state. Stop `ptp4l` after about 25 s. It needs the right to bind ports 319 and 320.

Last test by hand: 2026-12-31, that ignored test against linuxptp 4.0, both as root in one Docker container with no
network, on a veth pair (software time stamps). As `ptp4l` starts: `unlocked`, "arbitrary timescale". After step 2:
`locked` at 8 s, offset 124 microseconds; `lost` 11 s after `ptp4l` stopped. A whole Tap, a grandmaster appliance and
hardware time stamps were not tried.
