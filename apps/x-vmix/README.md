# x-vmix — VISION MIXER (MXL VIDEO ▸ VISION MIXER BUCKET, X730-X737, X743, X744, X759)

VISION MIXER (MXL VIDEO ▸ VISION MIXER BUCKET, X730-X737, X743, X744, X759): PGM/PST buses, M/E transition, keyers, DSKs, aux buses, ME presets / macros / scenes and stills / clips, as keys and levers driving the FlowXer vision mixer over its HTTP API (/api/v1) only; each control an IS-12 parameter, PGM / PVW of each source an IS-07 tally.

The crate `wbs-x-vmix` is a plugin of the Ward-Beck Audio Tap (MXL VIDEO). Its face is in the XTM; its engine, routes and
parameters are here (`src/plugin.rs` declares the parameters).

## FlowXer: what the keys send

- **Inputs**: FlowXer names its live inputs `cam-<n>` and its clip players `clip-<n>`. Sources 1-24 start as `cam-1` …
  `cam-24`, STILL 1-2 as `clip-1`, `clip-2` and CLIP 1-2 as `clip-3`, `clip-4` (FlowXer has no still input: a still is a
  library item that a clip player holds), so start FlowXer with `FLOWXER_CLIP_PLAYERS=4`. FlowXer takes at most 23 live
  inputs and clip players together; a key for an input it does not have shows its refusal. Each source's identifier can
  be changed (`{"source": n, "id": …}`).
- **T-bar**: each move names the end it began at (`from`), and AUTO turns the lever to the other end, as FlowXer does.
- **DSK TIE**: FlowXer ties upstream keyers only. A tied DSK is run by the Tap: cut with CUT, faded over RATE with
  AUTO, cut when the T-bar arrives.
- **Test against a running FlowXer**: `FLOWXER_TEST_URL=http://host:port/api/v1 cargo test -p wbs-x-vmix --test
  flowxer_live` presses the keys and reads each result back (never against a mixer that is on air).
  `tests/flowxer_live.rs` says how to run FlowXer's control plane without a GPU (Graphics Processing Unit).

## Four mix effects, 64 inputs, boxes (XTM.WBSps.ca#270)

- **M/E 1-4** are FlowXer's panels `me-1` … `me-4` (`FLOWXER_PANELS=4`, `FLOWXER_KEYERS_PER_ME=4`: 16 key layers).
  `{"delegate": n}` moves the panel to M/E n; `{"me": n, …}` works on M/E n and leaves the panel where it is. Each M/E
  has its own buses, transition, keyers, DSKs and ME presets (FlowXer snapshots 1-8, 31-38, 41-48, 51-58).
- **Inputs**: 1-28 as above, 29-64 are `cam-25` … `cam-60`. **65-67** are the programmes of M/E 2-4 (re-entry,
  `me-2` … `me-4`); an M/E takes only a higher one. The surface addresses 64 inputs, but FlowXer takes 23 live inputs
  and clip players together: the others are refused.
- **Boxes** (DVE (Digital Video Effects), upstream keyers only): `{"key": k, "box": {"on", "x", "y", "size"}}`
  (centre as a fraction of the picture, size 1 = full), `{"key": k, "fly": true}`, `{"key": k, "box_preset":
  "corner-tl" | "corner-tr" | "corner-bl" | "corner-br" | "split" | "quad" | "full"}`.
- **Outputs**: 64 aux buses, each an IS-05 route.
- AUDIO FOLLOW cuts on M/E 1. The tallies are what M/E 1 shows, re-entry walked through.

Not tested against a running FlowXer with a GPU, and not load tested at this size.

## AUDIO FOLLOW (X737): the announcers cut their own cameras

XTM.WBSps.ca#225 and #226. Each of the eight M7886 Announcer Turrets of COMS has an audio detector that drives a
GPI (General Purpose Interface) input of the VISION MIXER (GPI n = turret n by default); each GPI names the camera in
front of its announcer in SET A (camera n by default) and a second one in SET B (camera n + 8).

- **Detector**: a GPI is on while its announcer talks: the turret's mic flow `wbs-coms-mic<n>` (gated by the turret's
  MIC keys in COMS, read through the Tap's MXL reader) peaks over the THRESHOLD for the ATTACK; it goes off after the
  RELEASE. A GPI may follow an M458S SIGNAL PRESENCE detector ("present") or an A566 input's DIALOG lamp instead, or OFF.
- **AUTO-FOLLOW** on: a GPI coming on puts its camera on preset (and recalls its PTZ preset, when one is picked); once
  it has stayed on for its HOLD-OFF, and the last take is HOLD-OFF old, the camera goes to air by CUT or AUTO. The last
  announcer to start talking wins. All quiet for WIDE AFTER: the WIDE camera (0 = stay on the last). Off: the lamps
  only. The other set stands in when the picked camera is OFF or a PTZ that is still moving.
- **Tally**: the cut goes through the mixer's own keys, so the IS-07 tallies `vmix/src/<n>/program` and the TALLY
  bucket's `tally.cams` map light the PTZ keys. Each GPI also has `vmix/gpi/<n>/on` and `vmix/gpi/<n>/program`, and
  each turret `vmix/program/wbs-coms-mic<n>`: COMS lights the M755 beside it red while its announcer's camera is on air.
- **Kept**: in vmix.json (the whole-console .WBS) and in the STATEBASE under `vmix.follow`.
- **Tests**: `src/follow.rs` (fake detector states: attack, release, HOLD-OFF, SET A / B, WIDE), `src/follow_thread.rs`
  (a fake MXL reader), `tests/audio_follow.rs` (a mock FlowXer and the `ptz-sim` VISCA simulator).

## VIDEO FOLLOW: the sound follows the picture

XTM.WBSps.ca#270. The other direction of AUDIO FOLLOW: a crosspoint table from mixer source to FADERS channel.
`POST /api/vmix` with `{"video_follow": …}`:

- `{"enabled": true}` (off by default);
- `{"source": 1…64, "channel": 0…128, "on_db", "off_db", "attack_ms", "release_ms", "delay_ms", "over_run_ms",
  "lock_out"}`;
- `{"key": 1…4, "follow": false}` or `{"dsk": 1…2, "follow": false}` to leave a key's fill out (with `"me": n`, on
  that M/E only);
- `{"me": 1…4, "follow": true}`: that M/E's picture is programme (M/E 1 alone at the start). An M/E that a followed
  one shows is followed through it.

The T-bar crossfades with equal power; AUTO fades at least as long as the video transition. DELAY delays the fader
move, not the audio itself. The table has one row for each of the 64 inputs. The face is X744. Tests:
`src/video_follow.rs`, `src/mix_effect_tests.rs`.

## CHROMA KEYER: an outside keyer (X743)

XTM.WBSps.ca#271. The outside keyer is a **CasparCG server** ([CasparCG/server](https://github.com/CasparCG/server),
GPL-3.0), run as its own program; this crate holds no CasparCG code and only speaks AMCP (Advanced Media Control
Protocol) to it, port 5250. Each of the four keyers works on one CasparCG layer (keyer n: channel 1, layer 10 × n; both
can be set).

`POST /api/vmix` with `{"chroma": …}`:

- `{"link": {"enabled": true, "address": "host:5250"}}` (off by default);
- `{"key": 1…4, "on", "hue", "range", "saturation", "brightness", "softness", "spill", "spill_saturation",
  "matte_left", "matte_top", "matte_right", "matte_bottom", "show_mask", "channel", "layer", "pick": "#rrggbb"}`;
- `{"latency_milliseconds": n}`: the video delay the keyer adds. CasparCG does not report it, so measure it and set it.

The Tap writes `MIXER CHROMA` and `MIXER CROP` (the garbage matte) only to a keyer someone has set, reads both back every
250 milliseconds and sends again what differs. `confirmed` is true only while the server answers back the settings.
`alignment_milliseconds` (also the IS-07 value `vmix/chroma/alignment_milliseconds`) is the set latency while a confirmed
key is on, else 0; the audio delay that follows it is XTM.WBSps.ca#274 and is not built. The settings are kept in
`vmix.json` and in the ME presets.

Verified against CasparCG 2.5.1 with a software OpenGL renderer (no video hardware): `CASPARCG_TEST_ADDRESS=host:5250
cargo test -p wbs-x-vmix real_caspar`. CasparCG takes no MXL (Media eXchange Layer) or ST 2110 input, so the
camera must reach it another way; that bridge is not built.

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `vmix/me` is `GetVmixMe` and `SetVmixMe`; by OSC, the address `/vmix/me`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `vmix`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `vmix/me` | M/E · PANEL ON | number 1 … 4, step 1 | yes | yes | `GetVmixMe`, `SetVmixMe` |
| `vmix/pgm` | VISION MIXER · PGM | number 1 … 67, step 1 | yes | yes (on air) | `GetVmixPgm`, `SetVmixPgm` |
| `vmix/pvw` | VISION MIXER · PST | number 1 … 67, step 1 | yes | yes | `GetVmixPvw`, `SetVmixPvw` |
| `vmix/cut` | M/E · CUT | action | – | yes (on air) | `FireVmixCut` |
| `vmix/auto` | M/E · AUTO | action | – | yes (on air) | `FireVmixAuto` |
| `vmix/lever` | M/E · T-BAR | number 0 … 1, step 0.01 | yes | yes (on air) | `GetVmixLever`, `SetVmixLever` |
| `vmix/trans` | M/E · TRANSITION | enum: mix, wipe, sting | yes | yes | `GetVmixTrans`, `SetVmixTrans` |
| `vmix/rate` | M/E · RATE | number 1 … 999 frames, step 1 | yes | yes | `GetVmixRate`, `SetVmixRate` |
| `vmix/pattern` | M/E · WIPE PATTERN | number 1 … 204 SMPTE, step 1 | yes | yes | `GetVmixPattern`, `SetVmixPattern` |
| `vmix/reverse` | M/E · REVERSE | bool | yes | yes | `GetVmixReverse`, `SetVmixReverse` |
| `vmix/flip_flop` | M/E · FLIP FLOP | bool | yes | yes | `GetVmixFlipFlop`, `SetVmixFlipFlop` |
| `vmix/bkgd` | M/E · NEXT BKGD | bool | yes | yes | `GetVmixBkgd`, `SetVmixBkgd` |
| `vmix/store` | PRESETS · STORE | bool | yes | yes | `GetVmixStore`, `SetVmixStore` |
| `vmix/scene` | SCENE | number 1 … 8, step 1 | yes | yes | `GetVmixScene`, `SetVmixScene` |
| `vmix/scene/recall` | SCENE · RECALL | action | – | yes (on air) | `FireVmixSceneRecall` |
| `vmix/scene/store` | SCENE · STORE | action | – | yes | `FireVmixSceneStore` |
| `vmix/video_follow/enabled` | VIDEO FOLLOW · ON | bool | yes | yes (on air) | `GetVmixVideoFollowEnabled`, `SetVmixVideoFollowEnabled` |
| `vmix/online` | VISION MIXER · FLOWXER ONLINE | bool | yes | – | `GetVmixOnline` |
| `vmix/key/<n>/on` | KEY <n> · ON | bool | yes | yes (on air) | `GetVmixKey1On`, `SetVmixKey1On` (first of 4) |
| `vmix/key/<n>/tie` | KEY <n> · TIE | bool | yes | yes | `GetVmixKey1Tie`, `SetVmixKey1Tie` (first of 4) |
| `vmix/key/<n>/mode` | KEY <n> · MODE | enum: linear, luma, pip | yes | yes | `GetVmixKey1Mode`, `SetVmixKey1Mode` (first of 4) |
| `vmix/key/<n>/fill` | KEY <n> · FILL | number 0 … 67, step 1 | yes | yes | `GetVmixKey1Fill`, `SetVmixKey1Fill` (first of 4) |
| `vmix/key/<n>/clip` | KEY <n> · CLIP | number 0 … 1, step 0.01 | yes | yes | `GetVmixKey1Clip`, `SetVmixKey1Clip` (first of 4) |
| `vmix/key/<n>/gain` | KEY <n> · GAIN | number 0 … 1, step 0.01 | yes | yes | `GetVmixKey1Gain`, `SetVmixKey1Gain` (first of 4) |
| `vmix/key/<n>/box/on` | KEY <n> · BOX ON | bool | yes | yes (on air) | `GetVmixKey1BoxOn`, `SetVmixKey1BoxOn` (first of 4) |
| `vmix/key/<n>/box/x` | KEY <n> · BOX X | number -1 … 2, step 0.01 | yes | yes (on air) | `GetVmixKey1BoxX`, `SetVmixKey1BoxX` (first of 4) |
| `vmix/key/<n>/box/y` | KEY <n> · BOX Y | number -1 … 2, step 0.01 | yes | yes (on air) | `GetVmixKey1BoxY`, `SetVmixKey1BoxY` (first of 4) |
| `vmix/key/<n>/box/size` | KEY <n> · BOX SIZE | number 0 … 2, step 0.01 | yes | yes (on air) | `GetVmixKey1BoxSize`, `SetVmixKey1BoxSize` (first of 4) |
| `vmix/key/<n>/fly` | KEY <n> · FLY | bool | yes | yes | `GetVmixKey1Fly`, `SetVmixKey1Fly` (first of 4) |
| `vmix/key/<n>/box/corner_tl` | KEY <n> · BOX CORNER-TL | action | – | yes (on air) | `FireVmixKey1BoxCornerTl` (first of 4) |
| `vmix/key/<n>/box/corner_tr` | KEY <n> · BOX CORNER-TR | action | – | yes (on air) | `FireVmixKey1BoxCornerTr` (first of 4) |
| `vmix/key/<n>/box/corner_bl` | KEY <n> · BOX CORNER-BL | action | – | yes (on air) | `FireVmixKey1BoxCornerBl` (first of 4) |
| `vmix/key/<n>/box/corner_br` | KEY <n> · BOX CORNER-BR | action | – | yes (on air) | `FireVmixKey1BoxCornerBr` (first of 4) |
| `vmix/key/<n>/box/split` | KEY <n> · BOX SPLIT | action | – | yes (on air) | `FireVmixKey1BoxSplit` (first of 4) |
| `vmix/key/<n>/box/quad` | KEY <n> · BOX QUAD | action | – | yes (on air) | `FireVmixKey1BoxQuad` (first of 4) |
| `vmix/key/<n>/box/full` | KEY <n> · BOX FULL | action | – | yes (on air) | `FireVmixKey1BoxFull` (first of 4) |
| `vmix/dsk/<n>/on` | DSK <n> · ON AIR | bool | yes | – | `GetVmixDsk1On` (first of 2) |
| `vmix/dsk/<n>/cut` | DSK <n> · CUT | action | – | yes (on air) | `FireVmixDsk1Cut` (first of 2) |
| `vmix/dsk/<n>/auto` | DSK <n> · AUTO | action | – | yes (on air) | `FireVmixDsk1Auto` (first of 2) |
| `vmix/dsk/<n>/tie` | DSK <n> · TIE | bool | yes | yes | `GetVmixDsk1Tie`, `SetVmixDsk1Tie` (first of 2) |
| `vmix/dsk/<n>/rate` | DSK <n> · RATE | number 1 … 999 frames, step 1 | yes | yes | `GetVmixDsk1Rate`, `SetVmixDsk1Rate` (first of 2) |
| `vmix/dsk/<n>/fill` | DSK <n> · FILL | number 0 … 67, step 1 | yes | yes | `GetVmixDsk1Fill`, `SetVmixDsk1Fill` (first of 2) |
| `vmix/aux/<n>/source` | AUX <n> · SOURCE | number 0 … 67, step 1 | yes | yes (on air) | `GetVmixAux1Source`, `SetVmixAux1Source` (first of 64) |
| `vmix/preset/<n>` | ME PRESET <n> | action | – | yes (on air) | `FireVmixPreset1` (first of 8) |
| `vmix/macro/<n>/play` | MACRO <n> · PLAY | action | – | yes (on air) | `FireVmixMacro1Play` (first of 8) |
| `vmix/player/<n>/playing` | STILL <n> · PLAYING | bool | yes | – | `GetVmixPlayer1Playing` (first of 4) |
| `vmix/player/<n>/play` | STILL <n> · PLAY | action | – | yes (on air) | `FireVmixPlayer1Play` (first of 4) |
| `vmix/player/<n>/loop` | STILL <n> · LOOP | bool | yes | yes | `GetVmixPlayer1Loop`, `SetVmixPlayer1Loop` (first of 4) |
| `vmix/player/<n>/cue` | STILL <n> · CUE | action | – | yes | `FireVmixPlayer1Cue` (first of 4) |
| `vmix/player/<n>/stop` | STILL <n> · STOP | action | – | yes | `FireVmixPlayer1Stop` (first of 4) |
| `vmix/follow/auto` | AUDIO FOLLOW · AUTO-FOLLOW | bool | yes | yes (on air) | `GetVmixFollowAuto`, `SetVmixFollowAuto` |
| `vmix/follow/set` | AUDIO FOLLOW · CAMERA SET | enum: A, B | yes | yes | `GetVmixFollowSet`, `SetVmixFollowSet` |
| `vmix/follow/take` | AUDIO FOLLOW · TAKE | enum: cut, auto | yes | yes | `GetVmixFollowTake`, `SetVmixFollowTake` |
| `vmix/follow/wide` | AUDIO FOLLOW · WIDE | number 0 … 64, step 1 | yes | yes | `GetVmixFollowWide`, `SetVmixFollowWide` |
| `vmix/follow/wide_after` | AUDIO FOLLOW · WIDE AFTER | number 0.5 … 60 s, step 0.5 | yes | yes | `GetVmixFollowWideAfter`, `SetVmixFollowWideAfter` |
| `vmix/follow/followed` | AUDIO FOLLOW · FOLLOWED GPI | number 0 … 8, step 1 | yes | – | `GetVmixFollowFollowed` |
| `vmix/gpi/<n>/on` | GPI <n> · ON | bool | yes | – | `GetVmixGpi1On` (first of 8) |
| `vmix/gpi/<n>/source` | GPI <n> · SOURCE | enum: off, turret-1, turret-2, turret-3 … (25 values) | yes | yes | `GetVmixGpi1Source`, `SetVmixGpi1Source` (first of 8) |
| `vmix/gpi/<n>/threshold` | GPI <n> · THRESHOLD | number -70 … 0 dB, step 1 | yes | yes | `GetVmixGpi1Threshold`, `SetVmixGpi1Threshold` (first of 8) |
| `vmix/gpi/<n>/attack` | GPI <n> · ATTACK | number 0 … 2000 ms, step 10 | yes | yes | `GetVmixGpi1Attack`, `SetVmixGpi1Attack` (first of 8) |
| `vmix/gpi/<n>/release` | GPI <n> · RELEASE | number 0 … 5000 ms, step 10 | yes | yes | `GetVmixGpi1Release`, `SetVmixGpi1Release` (first of 8) |
| `vmix/gpi/<n>/hold_off` | GPI <n> · HOLD-OFF | number 0 … 10 s, step 0.1 | yes | yes | `GetVmixGpi1HoldOff`, `SetVmixGpi1HoldOff` (first of 8) |
| `vmix/gpi/<n>/camera_a` | GPI <n> · CAMERA SET A | number 0 … 64, step 1 | yes | yes | `GetVmixGpi1CameraA`, `SetVmixGpi1CameraA` (first of 8) |
| `vmix/gpi/<n>/camera_b` | GPI <n> · CAMERA SET B | number 0 … 64, step 1 | yes | yes | `GetVmixGpi1CameraB`, `SetVmixGpi1CameraB` (first of 8) |
| `vmix/gpi/<n>/preset` | GPI <n> · PTZ PRESET | number 0 … 6, step 1 | yes | yes | `GetVmixGpi1Preset`, `SetVmixGpi1Preset` (first of 8) |
| `vmix/chroma/enabled` | CHROMA KEYER · LINK | bool | yes | yes (on air) | `GetVmixChromaEnabled`, `SetVmixChromaEnabled` |
| `vmix/chroma/online` | CHROMA KEYER · ONLINE | bool | yes | – | `GetVmixChromaOnline` |
| `vmix/chroma/latency` | CHROMA KEYER · VIDEO LATENCY | number 0 … 2000 ms, step 1 | yes | yes | `GetVmixChromaLatency`, `SetVmixChromaLatency` |
| `vmix/chroma/<n>/on` | CHROMA KEY <n> · ON | bool | yes | yes (on air) | `GetVmixChroma1On`, `SetVmixChroma1On` (first of 4) |
| `vmix/chroma/<n>/confirmed` | CHROMA KEY <n> · CONFIRMED | bool | yes | – | `GetVmixChroma1Confirmed` (first of 4) |
| `vmix/chroma/<n>/show_mask` | CHROMA KEY <n> · SHOW MASK | bool | yes | yes (on air) | `GetVmixChroma1ShowMask`, `SetVmixChroma1ShowMask` (first of 4) |
| `vmix/chroma/<n>/hue` | CHROMA KEY <n> · HUE | number 0 … 360, step 1 | yes | yes | `GetVmixChroma1Hue`, `SetVmixChroma1Hue` (first of 4) |
| `vmix/chroma/<n>/range` | CHROMA KEY <n> · RANGE | number 0 … 1, step 0.01 | yes | yes | `GetVmixChroma1Range`, `SetVmixChroma1Range` (first of 4) |
| `vmix/chroma/<n>/saturation` | CHROMA KEY <n> · SATURATION | number 0 … 1, step 0.01 | yes | yes | `GetVmixChroma1Saturation`, `SetVmixChroma1Saturation` (first of 4) |
| `vmix/chroma/<n>/brightness` | CHROMA KEY <n> · BRIGHTNESS | number 0 … 1, step 0.01 | yes | yes | `GetVmixChroma1Brightness`, `SetVmixChroma1Brightness` (first of 4) |
| `vmix/chroma/<n>/softness` | CHROMA KEY <n> · SOFTNESS | number 0.01 … 1, step 0.01 | yes | yes | `GetVmixChroma1Softness`, `SetVmixChroma1Softness` (first of 4) |
| `vmix/chroma/<n>/spill` | CHROMA KEY <n> · SPILL | number 0 … 180, step 1 | yes | yes | `GetVmixChroma1Spill`, `SetVmixChroma1Spill` (first of 4) |
| `vmix/chroma/<n>/spill_saturation` | CHROMA KEY <n> · SPILL SATURATION | number 0 … 1, step 0.01 | yes | yes | `GetVmixChroma1SpillSaturation`, `SetVmixChroma1SpillSaturation` (first of 4) |
| `vmix/chroma/<n>/matte_left` | CHROMA KEY <n> · MATTE LEFT | number 0 … 1, step 0.01 | yes | yes | `GetVmixChroma1MatteLeft`, `SetVmixChroma1MatteLeft` (first of 4) |
| `vmix/chroma/<n>/matte_top` | CHROMA KEY <n> · MATTE TOP | number 0 … 1, step 0.01 | yes | yes | `GetVmixChroma1MatteTop`, `SetVmixChroma1MatteTop` (first of 4) |
| `vmix/chroma/<n>/matte_right` | CHROMA KEY <n> · MATTE RIGHT | number 0 … 1, step 0.01 | yes | yes | `GetVmixChroma1MatteRight`, `SetVmixChroma1MatteRight` (first of 4) |
| `vmix/chroma/<n>/matte_bottom` | CHROMA KEY <n> · MATTE BOTTOM | number 0 … 1, step 0.01 | yes | yes | `GetVmixChroma1MatteBottom`, `SetVmixChroma1MatteBottom` (first of 4) |
<!-- /made:protocols -->
