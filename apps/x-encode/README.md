# x-encode — MXL VIDEO ▸ ENCODE

MXL VIDEO ▸ ENCODE: X755 ENCODER (mxl-srt-gateway egress), X756 MONITOR OUT (mxl-webrtc-monitor channel routing by IS-05), X757 RECORD DESTINATION (OBS over obs-websocket). HTTP / WebSocket control only.

The crate `wbs-x-encode` is a plugin of the Ward-Beck Audio Tap (MXL VIDEO). Its face is in the XTM; its engine, routes and
parameters are here (`src/encoder.rs`, `src/monitor.rs` and `src/record.rs` each declare their plugin's parameters).

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `x-encoder/dest` is `GetXEncoderDest` and `SetXEncoderDest`; by OSC, the address `/x-encoder/dest`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `x-encoder`, `x-monitor-out`, `x-record`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `x-encoder/online` | X755 ENCODER · LINK | bool | yes | – | `GetXEncoderOnline` |
| `x-encoder/dest` | X755 ENCODER · DESTINATION | number 0 … 99, step 1 | yes | yes | `GetXEncoderDest`, `SetXEncoderDest` |
| `x-encoder/leg` | X755 ENCODER · PRIMARY / SECONDARY | enum: primary, secondary | yes | yes (on air) | `GetXEncoderLeg`, `SetXEncoderLeg` |
| `x-encoder/auto` | X755 ENCODER · AUTO FAILOVER | bool | yes | yes | `GetXEncoderAuto`, `SetXEncoderAuto` |
| `x-encoder/failover` | X755 ENCODER · FAILOVER | number 1 … 30 s, step 1 | yes | yes | `GetXEncoderFailover`, `SetXEncoderFailover` |
| `x-encoder/drm` | X755 ENCODER · DRM | bool | yes | yes (on air) | `GetXEncoderDrm`, `SetXEncoderDrm` |
| `x-encoder/on_air` | X755 ENCODER · ON AIR | bool | yes | yes (on air) | `GetXEncoderOnAir`, `SetXEncoderOnAir` |
| `x-encoder/connected` | X755 ENCODER · CONNECTED | bool | yes | – | `GetXEncoderConnected` |
| `x-encoder/egress` | X755 ENCODER · EGRESS | number -1 … 10000 Mbps, step 0.1 | yes | – | `GetXEncoderEgress` |
| `x-monitor-out/online` | X756 MONITOR OUT · LINK | bool | yes | – | `GetXMonitorOutOnline` |
| `x-monitor-out/channel` | X756 MONITOR OUT · CHANNEL | number 1 … 4, step 1 | yes | yes | `GetXMonitorOutChannel`, `SetXMonitorOutChannel` |
| `x-monitor-out/<n>/video` | X756 MONITOR OUT · CH <n> VIDEO | text | yes | yes | `GetXMonitorOut1Video`, `SetXMonitorOut1Video` (first of 4) |
| `x-monitor-out/<n>/video_live` | X756 MONITOR OUT · CH <n> VIDEO LIVE | bool | yes | – | `GetXMonitorOut1VideoLive` (first of 4) |
| `x-monitor-out/<n>/audio` | X756 MONITOR OUT · CH <n> AUDIO | text | yes | yes | `GetXMonitorOut1Audio`, `SetXMonitorOut1Audio` (first of 4) |
| `x-monitor-out/<n>/audio_live` | X756 MONITOR OUT · CH <n> AUDIO LIVE | bool | yes | – | `GetXMonitorOut1AudioLive` (first of 4) |
| `x-record/online` | X757 RECORD · LINK | bool | yes | – | `GetXRecordOnline` |
| `x-record/recording` | X757 RECORD · REC | bool | yes | – | `GetXRecordRecording` |
| `x-record/paused` | X757 RECORD · PAUSED | bool | yes | – | `GetXRecordPaused` |
| `x-record/fault` | X757 RECORD · FAULT | text | yes | – | `GetXRecordFault` |
| `x-record/rec` | X757 RECORD · REC | action | – | yes | `FireXRecordRec` |
| `x-record/stop` | X757 RECORD · STOP | action | – | yes | `FireXRecordStop` |
| `x-record/pause` | X757 RECORD · PAUSE | action | – | yes | `FireXRecordPause` |
| `x-record/scene` | X757 RECORD · SCENE | number 0 … 199, step 1 | yes | yes (on air) | `GetXRecordScene`, `SetXRecordScene` |
<!-- /made:protocols -->

## Test

`cargo test -p wbs-x-encode` runs against stand-ins on free ports. Four tests are ignored: they need a real far end.

The two for the X757 need a throwaway OBS (Open Broadcaster Software) Studio; never the OBS of a show, because they
record. `tests/throwaway-obs.sh <folder> [port] [password]` starts one on a private display with its own home folder,
settings and obs-websocket port (it needs `obs` and `xvfb-run`). Then, with `WBS_REAL_OBS=ws://127.0.0.1:<port>` and
`WBS_REAL_OBS_PASSWORD=<password>` set:

- `cargo test -p wbs-x-encode -- --ignored --exact tests::real_obs`: REC, PAUSE, STOP, the SCENE ring.
- `cargo test -p ward-beck-audio-tap --test av_record_real -- --ignored --exact the_key_records_sound_and_picture_together --nocapture`
  (a test of the host, `host/tests/av_record_real.rs`, because it needs two plugins):
  the A/V record key of SPROCKETS (XTM.WBSps.ca#283), with the real SPROCKETS machine and the real X757 plugin in one
  process. It reads the video file with `ffprobe` while it grows, and after the stop it compares the Broadcast WAVE
  (its bext TimeReference and its length) with the video (its pictures, and the place of a white picture the test
  switched on at a known time). It needs `ffprobe` and `ffmpeg`, and it must run alone.
