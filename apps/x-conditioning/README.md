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
installer sets this up with the line `conditioning` of its list ([linux/README.md](../../linux/README.md)).

## Up, down and cross conversion

`src/conversion.rs` gives the steps between two formats (de-interlace, scale, rate convert, interlace). The
mxl-frame-rate-converter does 1920 x 1080 only, with a progressive output: it de-interlaces and converts the rate.
`conditioning/frc/alignment_milliseconds` is the audio delay that matches its picture: the delay it reports while it
passes one, else 0. Nothing delays the audio from it yet.

SCALER 1-2 changes the raster of a progressive picture (RASTER ring: HD 720, HD 1080, Ultra HD and three upright or
square sizes) and its frame rate (RATE ring, `videorate`: whole pictures repeated or dropped, no motion made up), in one
program. Its SCAN ring picks progressive or interlaced output (1080i50 and 1080i59.94: the rate is then in fields, 50 or
59.94), and an interlaced input is taken too: the Tap's own scan converter makes fields into whole pictures (the missing
lines half way between their neighbours) before the pipeline, and whole pictures into fields after it. Its latency is the `alignment_milliseconds` of `GET /api/conditioning/scaler`: with a changed rate the latency of each
picture swings by up to a picture, so the figure is an average, held until it is a whole picture away.

Every raster pair and frame rate on real programs, with a private folder of flows:
`WBS_MXL_SO=<folder>/libmxl.so cargo test -p wbs-x-conditioning -- --ignored every_raster_pair --nocapture`.

## FRAME RATE MOTION needs a GPU (Graphics Processing Unit)

MODE `motion` makes real in-between pictures only when the converter's container has an NVIDIA GPU. Without one it
blends: the status says `mode_effective: blend` and `reason: no_gpu`, and the GPU lamp of the face is dark.

- The installer gives the GPU only when asked: the line `motion` of its list, or `--with motion`
  ([linux/README.md](../../linux/README.md), "FRAME RATE MOTION on a GPU").
- It needs a GPU of compute capability 7.5 (Turing: RTX 20 series, GTX 16 series, T4) or newer, and the NVIDIA Container
  Toolkit. On an older GPU (GTX 10 series) the converter stops at its first picture, so the installer does not offer it.
- Not proven yet on a real Turing or newer GPU (XTM.WBSps.ca#388): only the installer's choices are tested, with
  stand-ins (`host/tests/install-list.sh`).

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
| `conditioning/sc1/engaged` | SCALER <n> · ENGAGE | bool | yes | yes (on air) | `GetConditioningSc1Engaged`, `SetConditioningSc1Engaged` |
| `conditioning/sc1/ratio` | SCALER <n> · RATIO | enum: 16:9, 9:16, 4:5, 1:1, free | yes | yes (on air) | `GetConditioningSc1Ratio`, `SetConditioningSc1Ratio` |
| `conditioning/sc1/raster` | SCALER <n> · RASTER | enum: source, 1920x1080, 1280x720, 3840x2160 … (7 values) | yes | yes (on air) | `GetConditioningSc1Raster`, `SetConditioningSc1Raster` |
| `conditioning/sc1/rate` | SCALER <n> · RATE | enum: source, 24000/1001, 24/1, 25/1 … (9 values) | yes | yes (on air) | `GetConditioningSc1Rate`, `SetConditioningSc1Rate` |
| `conditioning/sc1/scan` | SCALER <n> · SCAN | enum: source, progressive, interlaced | yes | yes (on air) | `GetConditioningSc1Scan`, `SetConditioningSc1Scan` |
| `conditioning/sc1/left` | SCALER <n> · X | number 0 … 8192, step 2 | yes | yes (on air) | `GetConditioningSc1Left`, `SetConditioningSc1Left` |
| `conditioning/sc1/top` | SCALER <n> · Y | number 0 … 8192, step 2 | yes | yes (on air) | `GetConditioningSc1Top`, `SetConditioningSc1Top` |
| `conditioning/sc1/width` | SCALER <n> · WIDTH | number 0 … 8192, step 2 | yes | yes (on air) | `GetConditioningSc1Width`, `SetConditioningSc1Width` |
| `conditioning/sc1/height` | SCALER <n> · HEIGHT | number 0 … 8192, step 2 | yes | yes (on air) | `GetConditioningSc1Height`, `SetConditioningSc1Height` |
| `conditioning/sc1/recall_1` | SCALER <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningSc1Recall1` |
| `conditioning/sc1/recall_2` | SCALER <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningSc1Recall2` |
| `conditioning/sc1/recall_3` | SCALER <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningSc1Recall3` |
| `conditioning/sc1/recall_4` | SCALER <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningSc1Recall4` |
| `conditioning/sc1/recall_5` | SCALER <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningSc1Recall5` |
| `conditioning/sc1/recall_6` | SCALER <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningSc1Recall6` |
| `conditioning/sc2/engaged` | SCALER <n> · ENGAGE | bool | yes | yes (on air) | `GetConditioningSc2Engaged`, `SetConditioningSc2Engaged` |
| `conditioning/sc2/ratio` | SCALER <n> · RATIO | enum: 16:9, 9:16, 4:5, 1:1, free | yes | yes (on air) | `GetConditioningSc2Ratio`, `SetConditioningSc2Ratio` |
| `conditioning/sc2/raster` | SCALER <n> · RASTER | enum: source, 1920x1080, 1280x720, 3840x2160 … (7 values) | yes | yes (on air) | `GetConditioningSc2Raster`, `SetConditioningSc2Raster` |
| `conditioning/sc2/rate` | SCALER <n> · RATE | enum: source, 24000/1001, 24/1, 25/1 … (9 values) | yes | yes (on air) | `GetConditioningSc2Rate`, `SetConditioningSc2Rate` |
| `conditioning/sc2/scan` | SCALER <n> · SCAN | enum: source, progressive, interlaced | yes | yes (on air) | `GetConditioningSc2Scan`, `SetConditioningSc2Scan` |
| `conditioning/sc2/left` | SCALER <n> · X | number 0 … 8192, step 2 | yes | yes (on air) | `GetConditioningSc2Left`, `SetConditioningSc2Left` |
| `conditioning/sc2/top` | SCALER <n> · Y | number 0 … 8192, step 2 | yes | yes (on air) | `GetConditioningSc2Top`, `SetConditioningSc2Top` |
| `conditioning/sc2/width` | SCALER <n> · WIDTH | number 0 … 8192, step 2 | yes | yes (on air) | `GetConditioningSc2Width`, `SetConditioningSc2Width` |
| `conditioning/sc2/height` | SCALER <n> · HEIGHT | number 0 … 8192, step 2 | yes | yes (on air) | `GetConditioningSc2Height`, `SetConditioningSc2Height` |
| `conditioning/sc2/recall_1` | SCALER <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningSc2Recall1` |
| `conditioning/sc2/recall_2` | SCALER <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningSc2Recall2` |
| `conditioning/sc2/recall_3` | SCALER <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningSc2Recall3` |
| `conditioning/sc2/recall_4` | SCALER <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningSc2Recall4` |
| `conditioning/sc2/recall_5` | SCALER <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningSc2Recall5` |
| `conditioning/sc2/recall_6` | SCALER <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningSc2Recall6` |
| `conditioning/dr1/engaged` | DYNAMIC RANGE <n> · ENGAGE | bool | yes | yes (on air) | `GetConditioningDr1Engaged`, `SetConditioningDr1Engaged` |
| `conditioning/dr1/direction` | DYNAMIC RANGE <n> · DIRECTION | enum: HDR>SDR, SDR>PQ, SDR>HLG | yes | yes (on air) | `GetConditioningDr1Direction`, `SetConditioningDr1Direction` |
| `conditioning/dr1/table` | DYNAMIC RANGE <n> · TABLE | enum: BT.2390, BT.2408 | yes | yes (on air) | `GetConditioningDr1Table`, `SetConditioningDr1Table` |
| `conditioning/dr1/gain` | DYNAMIC RANGE <n> · GAIN | number -12 … 12 dB, step 0.5 | yes | yes (on air) | `GetConditioningDr1Gain`, `SetConditioningDr1Gain` |
| `conditioning/dr1/knee` | DYNAMIC RANGE <n> · KNEE | number 0.5 … 2, step 0.05 | yes | yes (on air) | `GetConditioningDr1Knee`, `SetConditioningDr1Knee` |
| `conditioning/dr1/peak` | DYNAMIC RANGE <n> · SOURCE PEAK | number 400 … 4000 cd/m², step 100 | yes | yes (on air) | `GetConditioningDr1Peak`, `SetConditioningDr1Peak` |
| `conditioning/dr1/recall_1` | DYNAMIC RANGE <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningDr1Recall1` |
| `conditioning/dr1/recall_2` | DYNAMIC RANGE <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningDr1Recall2` |
| `conditioning/dr1/recall_3` | DYNAMIC RANGE <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningDr1Recall3` |
| `conditioning/dr1/recall_4` | DYNAMIC RANGE <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningDr1Recall4` |
| `conditioning/dr1/recall_5` | DYNAMIC RANGE <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningDr1Recall5` |
| `conditioning/dr1/recall_6` | DYNAMIC RANGE <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningDr1Recall6` |
| `conditioning/dr2/engaged` | DYNAMIC RANGE <n> · ENGAGE | bool | yes | yes (on air) | `GetConditioningDr2Engaged`, `SetConditioningDr2Engaged` |
| `conditioning/dr2/direction` | DYNAMIC RANGE <n> · DIRECTION | enum: HDR>SDR, SDR>PQ, SDR>HLG | yes | yes (on air) | `GetConditioningDr2Direction`, `SetConditioningDr2Direction` |
| `conditioning/dr2/table` | DYNAMIC RANGE <n> · TABLE | enum: BT.2390, BT.2408 | yes | yes (on air) | `GetConditioningDr2Table`, `SetConditioningDr2Table` |
| `conditioning/dr2/gain` | DYNAMIC RANGE <n> · GAIN | number -12 … 12 dB, step 0.5 | yes | yes (on air) | `GetConditioningDr2Gain`, `SetConditioningDr2Gain` |
| `conditioning/dr2/knee` | DYNAMIC RANGE <n> · KNEE | number 0.5 … 2, step 0.05 | yes | yes (on air) | `GetConditioningDr2Knee`, `SetConditioningDr2Knee` |
| `conditioning/dr2/peak` | DYNAMIC RANGE <n> · SOURCE PEAK | number 400 … 4000 cd/m², step 100 | yes | yes (on air) | `GetConditioningDr2Peak`, `SetConditioningDr2Peak` |
| `conditioning/dr2/recall_1` | DYNAMIC RANGE <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningDr2Recall1` |
| `conditioning/dr2/recall_2` | DYNAMIC RANGE <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningDr2Recall2` |
| `conditioning/dr2/recall_3` | DYNAMIC RANGE <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningDr2Recall3` |
| `conditioning/dr2/recall_4` | DYNAMIC RANGE <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningDr2Recall4` |
| `conditioning/dr2/recall_5` | DYNAMIC RANGE <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningDr2Recall5` |
| `conditioning/dr2/recall_6` | DYNAMIC RANGE <n> · RECALL <n> | action | – | yes (on air) | `FireConditioningDr2Recall6` |
<!-- /made:protocols -->
