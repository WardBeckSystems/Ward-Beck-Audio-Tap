<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# x-camera-follow — CAMERA FOLLOW (X754)

An automatic camera director. With AUTO on, the switcher follows the person who talks. The idea is that of
[InsanityRadio/automix](https://github.com/InsanityRadio/automix) (GPL-3.0); no code of it is used.

It reads the speech gates (DIALOG) of the A566 automatic mixer and the console's faders. It sends preview, waits until
the switcher confirms it, then cuts.

## The switcher

| `mixer` | The switcher | Its connection |
|---|---|---|
| `atem` (default) | An ATEM switcher: `device` 1 to 8 and `mix_effect` | That of `apps/x-blackmagic` |
| `vision-mixer` | The MXL (Media eXchange Layer) VISION MIXER: `mix_effect` | That of `apps/x-vmix` (its FlowXer link must be on and answer) |

The same rules hold for both. The VISION MIXER has a follow of its own, X737 AUDIO FOLLOW (`apps/x-vmix/src/follow.rs`),
with other rules: each announcer turret is a GPI (General Purpose Interface) with two camera sets and a PTZ
(Pan-Tilt-Zoom) preset, the last person to start wins, a manual cut does not end it, and it keeps no log. The two are
kept apart: while the AUTO-FOLLOW of X737 is on, CAMERA FOLLOW does not see the VISION MIXER, so its AUTO goes off or
stays off, with the reason on the face.

## The rules

| What happens | What the director does |
|---|---|
| One person talks for 0.3 s | Their input |
| Two or more talk together for 1 s | The wide shot (TWO WIDE on), else the shot stays |
| Nobody talks | The shot stays for the hold time. Then the wide shot, or the slate when no microphone is open |
| A fader starts and nobody talks | The input of that microphone, for the hold time |
| A close shot is as old as WIDE EVERY | The wide shot for one minimum shot time |
| The shot is younger than the minimum shot time | No cut |
| A cut or a transition that is not the director's | **AUTO off**, the shot stays |
| The switcher, the microphones or the page that switched AUTO on is lost | **AUTO off**, the shot stays |
| The Tap starts | AUTO is off |

Defaults: minimum shot 3 s, hold 2 s, WIDE EVERY off, TWO WIDE on.

## The log

`camera-follow-log.jsonl`, beside the Tap's log: each shot (by the director or the operator), talker, fader start and
AUTO change, with the house timecode (UTC, 100 frames a second) and `unix_seconds`.

## Limits

- Not tested with a real ATEM switcher or a real FlowXer. Both were tried against stand-ins on this computer.
- A manual cut to an input and back between two looks (40 ms) is not seen.
- When AUTO is switched on by a control protocol and not by a page, there is no page to lose: AUTO stays on.

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `camera-follow/auto` is `GetCameraFollowAuto` and `SetCameraFollowAuto`; by OSC, the address `/camera-follow/auto`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `x-camera-follow`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `camera-follow/microphone/<n>/signal_connected` | CAMERA FOLLOW · MICROPHONE <n> · SIGNAL CONNECTION | bool | yes | – | `GetCameraFollowMicrophone1SignalConnected` (first of 8) |
| `camera-follow/microphone/<n>/signal_on` | CAMERA FOLLOW · MICROPHONE <n> · SIGNAL ON | bool | yes | – | `GetCameraFollowMicrophone1SignalOn` (first of 8) |
| `camera-follow/microphone/<n>/level` | CAMERA FOLLOW · MICROPHONE <n> · LEVEL | number -120 … 0 dBFS, step 0.1 | yes | – | `GetCameraFollowMicrophone1Level` (first of 8) |
| `camera-follow/microphone/<n>/talking` | CAMERA FOLLOW · MICROPHONE <n> · TALKING | bool | yes | – | `GetCameraFollowMicrophone1Talking` (first of 8) |
| `camera-follow/microphone/<n>/open` | CAMERA FOLLOW · MICROPHONE <n> · OPEN | bool | yes | – | `GetCameraFollowMicrophone1Open` (first of 8) |
| `camera-follow/connected` | CAMERA FOLLOW · SWITCHER CONNECTED | bool | yes | – | `GetCameraFollowConnected` |
| `camera-follow/program` | CAMERA FOLLOW · PROGRAMME | number 0 … 65535, step 1 | yes | – | `GetCameraFollowProgram` |
| `camera-follow/preview` | CAMERA FOLLOW · PREVIEW | number 0 … 65535, step 1 | yes | – | `GetCameraFollowPreview` |
| `camera-follow/auto` | CAMERA FOLLOW · AUTO | bool | yes | yes (on air) | `GetCameraFollowAuto`, `SetCameraFollowAuto` |
| `camera-follow/minimum_shot_seconds` | CAMERA FOLLOW · MINIMUM SHOT | number 0.5 … 60 s, step 0.5 | yes | yes | `GetCameraFollowMinimumShotSeconds`, `SetCameraFollowMinimumShotSeconds` |
| `camera-follow/hold_seconds` | CAMERA FOLLOW · HOLD AFTER SPEECH | number 0 … 60 s, step 0.5 | yes | yes | `GetCameraFollowHoldSeconds`, `SetCameraFollowHoldSeconds` |
| `camera-follow/wide_every_seconds` | CAMERA FOLLOW · WIDE EVERY | number 0 … 600 s, step 1 | yes | yes | `GetCameraFollowWideEverySeconds`, `SetCameraFollowWideEverySeconds` |
| `camera-follow/two_talkers_wide` | CAMERA FOLLOW · TWO TALKERS WIDE | bool | yes | yes | `GetCameraFollowTwoTalkersWide`, `SetCameraFollowTwoTalkersWide` |
| `camera-follow/wide` | CAMERA FOLLOW · WIDE SHOT | number 0 … 65535, step 1 | yes | yes | `GetCameraFollowWide`, `SetCameraFollowWide` |
| `camera-follow/slate` | CAMERA FOLLOW · SLATE | number 0 … 65535, step 1 | yes | yes | `GetCameraFollowSlate`, `SetCameraFollowSlate` |
| `camera-follow/mixer` | CAMERA FOLLOW · MIXER | enum: atem, vision-mixer | yes | yes | `GetCameraFollowMixer`, `SetCameraFollowMixer` |
| `camera-follow/device` | CAMERA FOLLOW · SWITCHER | number 0 … 8, step 1 | yes | yes | `GetCameraFollowDevice`, `SetCameraFollowDevice` |
| `camera-follow/mix_effect` | CAMERA FOLLOW · MIX EFFECT | number 1 … 4, step 1 | yes | yes | `GetCameraFollowMixEffect`, `SetCameraFollowMixEffect` |
| `camera-follow/microphone/<n>/input` | CAMERA FOLLOW · MICROPHONE <n> · INPUT | number 0 … 65535, step 1 | yes | yes | `GetCameraFollowMicrophone1Input`, `SetCameraFollowMicrophone1Input` (first of 8) |
| `camera-follow/microphone/<n>/fader` | CAMERA FOLLOW · MICROPHONE <n> · FADER | number 0 … 128, step 1 | yes | yes | `GetCameraFollowMicrophone1Fader`, `SetCameraFollowMicrophone1Fader` (first of 8) |
<!-- /made:protocols -->

## Tests

```sh
cargo test -p wbs-x-camera-follow
cargo test -p wbs-x-control-protocols --test camera_follow                # an ATEM stand-in on 127.0.0.1
cargo test -p wbs-x-control-protocols --test camera_follow_vision_mixer   # the VISION MIXER with a FlowXer stand-in
```
