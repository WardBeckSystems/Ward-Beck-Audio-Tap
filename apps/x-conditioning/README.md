# x-conditioning — CONDITIONING (MXL VIDEO ▸ CONDITIONING BUCKET)

CONDITIONING (MXL VIDEO ▸ CONDITIONING BUCKET): FRAME SYNC and COLOUR CORRECT on the mxl-color-corrector, FRAME RATE on the mxl-frame-rate-converter (both MIT, their own containers, driven over HTTP); each control an IS-12 parameter.

The crate `wbs-x-conditioning` is a plugin of the Ward-Beck Audio Tap (MXL VIDEO). Its face is in the XTM; its engine, routes and
parameters are here (`src/plugin.rs` declares the parameters).

## APPLY: what waits for a restart

The corrector reads `CC_READ_OFFSET_GRAINS` (DELAY) and `CC_SIMD` at its start; the converter reads its output rate and
delay at its start. The installer owns the two containers (XTM.WBSps.ca#200). `{"apply": true}` (the face's APPLY key,
pressed twice; `conditioning/apply` by a protocol) runs the program named in `WBS_CONDITIONING_APPLY` for each
function that waits: [linux/conditioning/apply.sh](../../linux/conditioning/apply.sh) with
[compose.yml](../../linux/conditioning/compose.yml). `apply_available` is false while no program is named. The Linux
installer does not set this up yet.

## Up, down and cross conversion

`src/conversion.rs` gives the steps between two formats (de-interlace, scale, rate convert, interlace). The
mxl-frame-rate-converter does 1920 x 1080 only, with a progressive output: it de-interlaces and converts the rate, and
no scaler is driven yet, so no raster is changed. `conditioning/frc/alignment_milliseconds` is the audio delay that
matches its picture: the delay it reports while it passes one, else 0. Nothing delays the audio from it yet.

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `conditioning/fs1/delay_ms` is `GetConditioningFs1DelayMs` and `SetConditioningFs1DelayMs`; by OSC, the address `/conditioning/fs1/delay_ms`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `conditioning`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `conditioning/fs1/delay_ms` | FRAME SYNC <n> · DELAY | number 0 … 1000 ms, step 1 | yes | yes | `GetConditioningFs1DelayMs`, `SetConditioningFs1DelayMs` |
| `conditioning/fs1/gain` | FRAME SYNC <n> · GAIN | number 50 … 150 %, step 0.5 | yes | yes | `GetConditioningFs1Gain`, `SetConditioningFs1Gain` |
| `conditioning/fs1/black` | FRAME SYNC <n> · BLACK | number -50 … 50 %, step 0.5 | yes | yes | `GetConditioningFs1Black`, `SetConditioningFs1Black` |
| `conditioning/fs1/sat` | FRAME SYNC <n> · SAT | number 0 … 200 %, step 1 | yes | yes | `GetConditioningFs1Sat`, `SetConditioningFs1Sat` |
| `conditioning/fs1/hue` | FRAME SYNC <n> · HUE | number -180 … 180 °, step 1 | yes | yes | `GetConditioningFs1Hue`, `SetConditioningFs1Hue` |
| `conditioning/fs1/bypass` | FRAME SYNC <n> · BYPASS | bool | yes | yes (on air) | `GetConditioningFs1Bypass`, `SetConditioningFs1Bypass` |
| `conditioning/fs1/reference` | FRAME SYNC <n> · REFERENCE | enum: house, input, freerun | yes | yes | `GetConditioningFs1Reference`, `SetConditioningFs1Reference` |
| `conditioning/fs1/cc_channel` | FRAME SYNC <n> · CHANNEL | number 1 … 16, step 1 | yes | yes | `GetConditioningFs1CcChannel`, `SetConditioningFs1CcChannel` |
| `conditioning/fs2/delay_ms` | FRAME SYNC <n> · DELAY | number 0 … 1000 ms, step 1 | yes | yes | `GetConditioningFs2DelayMs`, `SetConditioningFs2DelayMs` |
| `conditioning/fs2/gain` | FRAME SYNC <n> · GAIN | number 50 … 150 %, step 0.5 | yes | yes | `GetConditioningFs2Gain`, `SetConditioningFs2Gain` |
| `conditioning/fs2/black` | FRAME SYNC <n> · BLACK | number -50 … 50 %, step 0.5 | yes | yes | `GetConditioningFs2Black`, `SetConditioningFs2Black` |
| `conditioning/fs2/sat` | FRAME SYNC <n> · SAT | number 0 … 200 %, step 1 | yes | yes | `GetConditioningFs2Sat`, `SetConditioningFs2Sat` |
| `conditioning/fs2/hue` | FRAME SYNC <n> · HUE | number -180 … 180 °, step 1 | yes | yes | `GetConditioningFs2Hue`, `SetConditioningFs2Hue` |
| `conditioning/fs2/bypass` | FRAME SYNC <n> · BYPASS | bool | yes | yes (on air) | `GetConditioningFs2Bypass`, `SetConditioningFs2Bypass` |
| `conditioning/fs2/reference` | FRAME SYNC <n> · REFERENCE | enum: house, input, freerun | yes | yes | `GetConditioningFs2Reference`, `SetConditioningFs2Reference` |
| `conditioning/fs2/cc_channel` | FRAME SYNC <n> · CHANNEL | number 1 … 16, step 1 | yes | yes | `GetConditioningFs2CcChannel`, `SetConditioningFs2CcChannel` |
| `conditioning/cc1/gain` | COLOUR CORRECT <n> · GAIN | number 0 … 200 %, step 0.5 | yes | yes | `GetConditioningCc1Gain`, `SetConditioningCc1Gain` |
| `conditioning/cc1/pedestal` | COLOUR CORRECT <n> · PEDESTAL | number -100 … 100 %, step 0.5 | yes | yes | `GetConditioningCc1Pedestal`, `SetConditioningCc1Pedestal` |
| `conditioning/cc1/saturation` | COLOUR CORRECT <n> · SATURATION | number 0 … 200 %, step 1 | yes | yes | `GetConditioningCc1Saturation`, `SetConditioningCc1Saturation` |
| `conditioning/cc1/bypass` | COLOUR CORRECT <n> · BYPASS | bool | yes | yes (on air) | `GetConditioningCc1Bypass`, `SetConditioningCc1Bypass` |
| `conditioning/cc1/gamut_clip` | COLOUR CORRECT <n> · GAMUT CLIP | bool | yes | yes | `GetConditioningCc1GamutClip`, `SetConditioningCc1GamutClip` |
| `conditioning/cc1/clip` | COLOUR CORRECT <n> · CLIP | enum: legal, extended, off | yes | yes | `GetConditioningCc1Clip`, `SetConditioningCc1Clip` |
| `conditioning/cc1/cc_channel` | COLOUR CORRECT <n> · CHANNEL | number 1 … 16, step 1 | yes | yes | `GetConditioningCc1CcChannel`, `SetConditioningCc1CcChannel` |
| `conditioning/cc2/gain` | COLOUR CORRECT <n> · GAIN | number 0 … 200 %, step 0.5 | yes | yes | `GetConditioningCc2Gain`, `SetConditioningCc2Gain` |
| `conditioning/cc2/pedestal` | COLOUR CORRECT <n> · PEDESTAL | number -100 … 100 %, step 0.5 | yes | yes | `GetConditioningCc2Pedestal`, `SetConditioningCc2Pedestal` |
| `conditioning/cc2/saturation` | COLOUR CORRECT <n> · SATURATION | number 0 … 200 %, step 1 | yes | yes | `GetConditioningCc2Saturation`, `SetConditioningCc2Saturation` |
| `conditioning/cc2/bypass` | COLOUR CORRECT <n> · BYPASS | bool | yes | yes (on air) | `GetConditioningCc2Bypass`, `SetConditioningCc2Bypass` |
| `conditioning/cc2/gamut_clip` | COLOUR CORRECT <n> · GAMUT CLIP | bool | yes | yes | `GetConditioningCc2GamutClip`, `SetConditioningCc2GamutClip` |
| `conditioning/cc2/clip` | COLOUR CORRECT <n> · CLIP | enum: legal, extended, off | yes | yes | `GetConditioningCc2Clip`, `SetConditioningCc2Clip` |
| `conditioning/cc2/cc_channel` | COLOUR CORRECT <n> · CHANNEL | number 1 … 16, step 1 | yes | yes | `GetConditioningCc2CcChannel`, `SetConditioningCc2CcChannel` |
| `conditioning/frc/rate` | FRAME RATE · TARGET RATE | enum: 23.98, 24, 25, 29.97 … (8 values) | yes | yes (on air) | `GetConditioningFrcRate`, `SetConditioningFrcRate` |
| `conditioning/frc/mode` | FRAME RATE · MODE | enum: motion, blend, nearest | yes | yes | `GetConditioningFrcMode`, `SetConditioningFrcMode` |
| `conditioning/frc/delay_ms` | FRAME RATE · DELAY | number 40 … 200 ms, step 1 | yes | yes | `GetConditioningFrcDelayMs`, `SetConditioningFrcDelayMs` |
| `conditioning/frc/alignment_milliseconds` | FRAME RATE · AUDIO DELAY (MILLISECONDS) | number 0 … 1000 ms, step 1 | yes | – | `GetConditioningFrcAlignmentMilliseconds` |
| `conditioning/frc/restart` | FRAME RATE · RESTART NEEDED | bool | yes | – | `GetConditioningFrcRestart` |
| `conditioning/cc_restart` | COLOUR CORRECTOR · RESTART NEEDED | bool | yes | – | `GetConditioningCcRestart` |
| `conditioning/apply` | APPLY · RESTART WHAT WAITS | action | – | yes (on air) | `FireConditioningApply` |
| `conditioning/simd` | COLOUR CORRECT · SIMD | enum: auto, avx512, avx512vl, avx2, scalar | yes | yes | `GetConditioningSimd`, `SetConditioningSimd` |
<!-- /made:protocols -->
