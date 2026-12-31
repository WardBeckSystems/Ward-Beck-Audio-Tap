# x-player — A/V PLAYER (PLAYOUT)

Playlist and cue logic for media files with picture and sound, and a short loop player held in memory, on MXL (Media
eXchange Layer) flows (WardBeckSystems/XTM.WBSps.ca#284). The crate `wbs-x-player` is a plugin of the Ward-Beck Audio Tap;
its face is the XTM's `MXL-Video/AV-PLAYER/` (X793 … X796).

## What it needs

- The GStreamer command line tools (`gst-launch-1.0`, `gst-discoverer-1.0`) with the decoders of your files. Each open
  file is one child program. Nothing is linked to GStreamer.
- The Tap itself reads the sound of a WAVE file above 4 GB (RF64 or BW64, 48 kHz): tracks 1 and 2 as left and right.
- `libmxl` for the picture and sound flows (Linux).
- The media folder: `~/Videos/Playout`, or `WBS_AVPLAYER_DIR`. Two folder levels are listed.
- The playlist is saved in `avplayer.json` beside the Tap log, with the path of each file and, in `assets`, its address
  (`urn:uuid:…`). A WAVE or FLAC file with a UUID (Universally Unique Identifier), or one that IMPORT brought in, is found again after a
  move, also outside the media folder, when the asset catalogue knows it. A film without a UUID keeps only its path. An
  entry whose file is not found says why in `error`, and nothing else is played in its place.

## What it does

- **Cue** decodes the start of a file ahead of time. **Play** starts it on the next frame boundary.
- The sound of frame F is exactly the samples of frame F of the MXL clock, so picture and sound stay on the sample.
- **AUTO** plays the next entry with no gap. **LOOP** starts the file on air again with no gap. **REPEAT** starts the
  playlist again. **NEXT** takes the cued file now.
- **MATCH** brings each file to -23 LUFS (the measure the carts use). A gain upward stops at a true peak of -1 dBTP; there
  is no limiter. A file that is too short or silent plays as it is, and the state says so. No file is written.
- The **loop player** holds one short file in memory (at most 1.5 GB of pictures, `WBS_AVPLAYER_LOOP_BYTES`): about 10 s
  of 1920x1080p25.
- A file is at most one hour. A file that does not decode in time is counted as late pictures; it does not stop the clock.

## Flows

| Output | MXL domain | Video flow | Audio flow | Engine flow (router, meters) |
|---|---|---|---|---|
| A/V PLAYER | `domain-wbs-avplayer` | `57425356-4156-4000-8000-000000000001` | `…-000000000011` | `wbs-avplayer-1` |
| A/V LOOP PLAYER | `domain-wbs-avplayer` | `57425356-4156-4000-8000-000000000002` | `…-000000000012` | `wbs-avplayer-2` |

## HTTP (Hypertext Transfer Protocol) interface

`GET /api/avplayer` gives the state. `POST /api/avplayer` takes one of: `add`, `add_all`, `remove`, `move` (`[entry, ±1]`),
`rescan`, `cue` (entry), `cue_number` (from 1), `play`, `next`, `stop`, `auto` / `loop` / `repeat` / `match`
(`true`, `false` or `"toggle"`), `format`, `loop_load` (a file of the media folder), `loop_play`, `loop_stop`.

## Test with no Tap

    WBS_SHM_BASE=/dev/shm/a-private-folder WBS_AVPLAYER_DIR=media cargo run -p wbs-x-player --example serve -- 8999
    WBS_MXL_SO=…/libmxl.so cargo run --release -p wbs-x-player --example measure -- /dev/shm/a-private-folder 16

`measure` reads the written flows and prints how many samples each click of the sound is from each white picture.

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `avplayer/cue_number` is `GetAvplayerCueNumber` and `SetAvplayerCueNumber`; by OSC, the address `/avplayer/cue_number`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `avplayer`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `avplayer/play` | A/V PLAYER · PLAY | action | – | yes (on air) | `FireAvplayerPlay` |
| `avplayer/next` | A/V PLAYER · NEXT | action | – | yes (on air) | `FireAvplayerNext` |
| `avplayer/stop` | A/V PLAYER · STOP | action | – | yes (on air) | `FireAvplayerStop` |
| `avplayer/cue_number` | A/V PLAYER · CUE (ENTRY) | number 0 … 500, step 1 | yes | yes | `GetAvplayerCueNumber`, `SetAvplayerCueNumber` |
| `avplayer/auto` | A/V PLAYER · AUTO | bool | yes | yes | `GetAvplayerAuto`, `SetAvplayerAuto` |
| `avplayer/loop` | A/V PLAYER · LOOP | bool | yes | yes | `GetAvplayerLoop`, `SetAvplayerLoop` |
| `avplayer/repeat` | A/V PLAYER · REPEAT PLAYLIST | bool | yes | yes | `GetAvplayerRepeat`, `SetAvplayerRepeat` |
| `avplayer/match` | A/V PLAYER · MATCH -23 LUFS | bool | yes | yes | `GetAvplayerMatch`, `SetAvplayerMatch` |
| `avplayer/format` | A/V PLAYER · FORMAT | enum: 1920x1080p25, 1920x1080p29.97, 1920x1080p50, 1920x1080p59.94 … (8 values) | yes | yes | `GetAvplayerFormat`, `SetAvplayerFormat` |
| `avplayer/state` | A/V PLAYER · STATE | text | yes | – | `GetAvplayerState` |
| `avplayer/name` | A/V PLAYER · ON AIR | text | yes | – | `GetAvplayerName` |
| `avplayer/cued` | A/V PLAYER · CUED | text | yes | – | `GetAvplayerCued` |
| `avplayer/remaining` | A/V PLAYER · REMAINING | number 0 … 3600 s, step 0.04 | yes | – | `GetAvplayerRemaining` |
| `avplayer/loop_player/state` | A/V LOOP PLAYER · STATE | text | yes | – | `GetAvplayerLoopPlayerState` |
| `avplayer/loop_player/name` | A/V LOOP PLAYER · ON AIR | text | yes | – | `GetAvplayerLoopPlayerName` |
| `avplayer/loop_player/cued` | A/V LOOP PLAYER · CUED | text | yes | – | `GetAvplayerLoopPlayerCued` |
| `avplayer/loop_player/remaining` | A/V LOOP PLAYER · REMAINING | number 0 … 3600 s, step 0.04 | yes | – | `GetAvplayerLoopPlayerRemaining` |
| `avplayer/loop_player/play` | A/V LOOP PLAYER · PLAY | action | – | yes (on air) | `FireAvplayerLoopPlayerPlay` |
| `avplayer/loop_player/stop` | A/V LOOP PLAYER · STOP | action | – | yes (on air) | `FireAvplayerLoopPlayerStop` |
<!-- /made:protocols -->
