# GPU compute for the Tap's DSP (experimental)

Report, 2026-12-13. Paths relative to `Ward-Beck-Audio-Tap/`.

User, 2026-12-13: "If there are audio components that are able to run better in the audio and MXL world like the DSP
processing, lets explore that." And: "yes there should be a tap no tap core no core accelerated vs non accelerated".

## 1. The answer

- The Tap's DSP does not overload the CPU. The live Tap used about 217 % CPU. HTTP and NMOS discovery used about 130 %
  of it. All DSP together used about 75 %.
- The intercom dropouts come from a starved thread, not from too much work. The `coms` thread used 17 % CPU and had
  35 964 dropouts in 73 min. All 12 cores were at 100 %, 7.5 GB was in swap, and PipeWire was not real-time.
- The GPU is faster only for batched FFT work and for meters of more than about 1000 channels, in blocks of 5–20 ms.
- The GPU is slower for the real mixes (they are sparse) and for all IIR inserts.
- No GPU path meets a 1 ms deadline at p99 on this machine.
- The cheapest gain is on the CPU: rustfft in place of the radix-2 FFT of M466S and M705E (its id: AEC-1) uses about 5× less CPU.
- The spectrolith (§5.6, Tap #36) is the first GPU path in the Tap: the BS.1770 meters of 1,000 stereo flows cost
  7.1 % of one core on the GPU path, against 27.4 % on the CPU path.

Why this document: the decision needs numbers from a real machine. The crate `utils/gpu` gives the numbers again on
any machine.

## 2. What costs CPU now (live Tap, `/proc` thread times, 20 s)

| Rank | Thread group (rack) | CPU % of one core | DSP |
|---|---|---|---|
| 1 | `http` (core) | 64.5 | no |
| 2 | NMOS discovery: `disc-nmos-reg`, `discovery-nmos`, `nmos-disc` (core) | 64.3 | no |
| 3 | `rack-*`, 69 modules (processing) | about 23 | yes, IIR inserts |
| 4 | `venue-*`, 15 venues (placement) | about 17 | yes, STAGE mix |
| 5 | `coms` (intercom) | 16.9 | yes, sparse mix |
| 6 | `pod-POD16*` (autofader) | 4.6 | yes |
| 7 | `aes67-tx` (core) | 3.8 | packets |
| 8 | `router` (core) | 3.6 | yes, sparse sum |

Each insert alone (wbs-inserts, 2 channels, 48 kHz, 1 ms blocks), in % of one core: M705E 3.47, M466S 1.28,
M466C 0.28, M466 / M466L / M466D / M467 0.19–0.20, reverbs 0.17–0.20, M462B / M462A / M402B 0.09–0.10, the others
0.01–0.08. A `rack-*` thread costs about two times its DSP: the other half is the ring I/O and the wake-up.

`perf` is not available (`perf_event_paranoid` = 4). The numbers come from `/proc` and from the bench.

## 3. Which part fits the GPU

| Part | Code | GPU | Why |
|---|---|---|---|
| Router sum | `apps/router/src/mix.rs:26` | no | Sparse, 1 ms, 0 latency. The CPU needs 1–3 % of one core for 256 outputs |
| COMS mix | `modules/COMS.WBSps.ca/rust/src/engine.rs:359` | no | 32 × 57 sparse matrix. One GPU round trip is longer than the work |
| MICROCOM mix | `modules/COMS.WBSps.ca/Microcom-Simulator/rust/src/mix.rs:61` | no | 8 crosspoints for each output: 1024 outputs need 5 % of one core |
| IIR inserts, compressors | `Ward-Beck-Plugin-Core/inserts/src/lib.rs:48` | no | Serial by sample, 1–3 µs of work against 50–150 µs of transfer and dispatch |
| M466S spectral NR | `Ward-Beck-Plugin-Core/inserts/src/m466s.rs:55`, `:188`, `:265` | yes, batched | Independent frames. Use rustfft first |
| M705E | `Ward-Beck-Plugin-Core/inserts/src/aec.rs:155`–`:266` | many rooms only | Batched FFTs. Use rustfft first |
| Analyzers, visualizers | SCANALYZERS, CM-8…13 | yes | Many flows, 20–100 ms grain, a late frame is not heard |
| BS.1770 meters | `modules/MXL-Explorer.WBSps.ca/rust/src/loudness.rs:137` | yes from about 1000 channels | 1024 ch, 5 ms: CPU 19.6 % against GPU 2.9 % |

MXL: the flows are planar float rings in `/dev/shm/mxl`. A GPU worker can read many flows for each grain, upload
one batch, and give the meters or the spectra back as data. A discrete GPU needs a copy: 256 ch × 20 ms is 1 MB,
about 0.1 ms on PCIe 3 x16.

## 4. The prototype: `utils/gpu` (crate `wbs-gpu`)

- It is not in the Tap's workspace (`exclude` in `Cargo.toml`). It has its own `Cargo.lock`. Why: wgpu is about
  110 crates, and the Tap's build has no graphics library (`host/tests/modular.rs` `no_graphics_library_in_the_build`).
- Feature `gpu` (off by default) adds wgpu 31 (Vulkan, Metal, DX12). Without it, the crate is the CPU kernels only.
- No plugin links it. The spectrolith's worker (§5.6), a process of its own, does.

| File | Job |
|---|---|
| `src/lib.rs` | Frame constants, K-weighting coefficients |
| `src/cpu.rs` | CPU kernels and the fallback: `mix`, `fft` (the M466S form), `stft_mag`, `Meter` |
| `src/gpu.rs` | `Gpu::new()` (None without a GPU), `MixPlan`, `StftPlan`, `MeterPlan`: `run` (transfer included), `run_resident` |
| `src/mix.wgsl` | 16 × 16 tiled matrix product |
| `src/stft.wgsl` | 1024-point radix-2 FFT in workgroup memory, one workgroup for each frame, magnitude |
| `src/meter.wgsl` | K-weighting, Σy² and peak, one invocation for each channel, filter state on the GPU |
| `src/grain.wgsl` | The meter of one grain: a slot of 1024 samples for each channel with its own count of new samples |
| `src/gpu.rs` `GrainPlan`, `src/cpu.rs` `Grain` | One grain of many flows: one upload (written straight into mapped staging memory through `GrainSink`), the grain meter and a 1024-point spectrum of each window, one read-back |
| `tests/kernels.rs` | Known answers on the CPU; GPU = CPU (passes over without a GPU) |
| `examples/bench.rs` | The Tap's own DSP against the GPU, transfer included |

Run:

```sh
cd utils/gpu
cargo test                                   # CPU kernels: 4 tests
cargo test --features gpu                    # + GPU = CPU: 8 tests
nice -n 19 cargo run --release --features gpu --example bench -- all   # or inserts | mix | stft | meter, --quick
```

## 5. Measured (GTX 1060 6 GB, driver 580, Vulkan; 12 cores at load 74–100; nice 19)

"CPU %" is the CPU time of one call over the block length: the share of one core that the job needs in real time.
For the GPU path it is the submit, the copy and the wait, with the driver threads.

### 5.1 Accelerated against not accelerated (no dry-run Tap)

| Kernel | Size | CPU path: p50 / p99 ms, CPU % | GPU, transfer included: p50 / p99 ms, CPU % |
|---|---|---|---|
| Mix, sparse (real) | 256², 1 ms | Microcom loop: 0.012 / 0.145, 1.3 % | dense: 0.141 / 2.124, 5.6 % |
| Mix, sparse (real) | 1024², 1 ms | Microcom loop: 0.050 / 0.640, 5.1 % | dense: 0.827 / 18.10, 14.2 % |
| Mix, dense | 1024², 1 ms | 20.49 / 124.8, 492 % | 0.827 / 18.10, 14.2 % |
| STFT | 256 ch, 20 ms | radix-2: 19.66 / 89.99, 68 %; rustfft: 5.34 / 111.1, 14 % | 1.610 / 13.88, 2.6 % |
| STFT | 1024 ch, 20 ms | radix-2: 90.87 / 226.4, 268 %; rustfft: 16.45 / 63.1, 55 % | 7.256 / 110.5, 9.5 % |
| M466S NR (whole insert) | 256 ch, 20 ms | 45.64 / 95.19, 160 % | (not ported) |
| Meter | 256 ch, 1 ms | f64: 0.046 / 1.718, 4.8 % | 0.075 / 1.491, 4.3 % |
| Meter | 1024 ch, 5 ms | f64: 1.077 / 7.74, 19.6 % | 0.233 / 4.49, 2.9 % |
| Meter | 4096 ch, 20 ms | f64: 26.53 / 72.75, 87.5 % | 8.039 / 246.8, 9.8 % |

GPU power: 31 W at the desktop, 33–36 W during the bench (+3 W), 6–18 % utilisation.

### 5.2 Core against no core (dry-run Tap, same load)

Dry-run Taps: a copy of the release binary, scratch folders, a copy of the live state, spare ports, `WBS_DRY_RUN=1`,
`WBS_AES67_TTL=0`, nice 19. Warm-up 40–60 s, then 60 s with five APIs of five racks polled every 250 ms.
Dropouts: the `[dropouts]` lines of its own log (`utils/rackio/src/dropouts.rs`).

| `WBS_PROCESSES` | Processes | Threads | CPU % | PSS MB | Dropouts / min (late passes) | Polls / min |
|---|---|---|---|---|---|---|
| `one` | 4 | 241 | 79.7 | 771 | 3332 (102) | 615 |
| `racks` | 79 | 1054 | 84.2 | 1120 | 425 (163) | 11 |
| `one` + bench | 4 | 238 | 90.1 | 818 | 3364 (33) | 810 |
| `racks` + bench | 79 | 1011 | 79.7 | 1167 | 2100 (1043) | 580 |

- `racks` uses about 45 % more memory and 4× the threads for the same CPU.
- In the first `racks` minute the supervisor answered only 11 polls. That row had less load.
- With the same load (`+ bench`), `racks` had fewer coms dropouts (1572 against 3316), but 11× the router dropouts.
- All counts are at nice 19 on a loaded machine. Compare them only with each other.

### 5.3 Tap against no Tap (256 channels; p50 / p99 ms, CPU %)

The GPU rows inside a Tap are the bench beside a dry-run Tap. The prototype is not in the Tap.

| Kernel | Path | No Tap | Tap `one` | Tap `racks` |
|---|---|---|---|---|
| Mix 256², 1 ms | CPU sparse | 0.012 / 0.089, 1.3 % | 0.012 / 0.050, 1.2 % | 0.012 / 0.067, 1.3 % |
| Mix 256², 1 ms | GPU dense | 0.187 / 13.06, 7.8 % | 0.150 / 6.76, 6.6 % | 0.218 / 15.17, 9.0 % |
| STFT, 20 ms | CPU rustfft | 3.690 / 36.61, 13.9 % | 4.259 / 25.90, 14.1 % | 3.532 / 15.45, 13.7 % |
| STFT, 20 ms | GPU | 1.643 / 18.16, 2.8 % | 1.115 / 5.41, 2.5 % | 1.883 / 57.49, 3.0 % |
| M466S NR, 20 ms | CPU | 56.15 / 118.8, 156 % | 59.32 / 105.5, 160 % | 60.16 / 188.5, 158 % |
| Meter, 20 ms | CPU f64 | 1.037 / 7.82, 4.8 % | 9.655 / 42.39, 5.9 % | 1.004 / 14.13, 4.8 % |
| Meter, 20 ms | GPU | 0.527 / 28.60, 1.1 % | 0.420 / 6.39, 0.9 % | 0.362 / 9.71, 0.9 % |
| Tap dropouts in that minute | | — | 3364 | 2100 |

The machine is at load ~80 before the dry-run Tap. The p50 values agree within about 20 %. The p99 values change
2–10× from run to run.

### 5.4 The audio runner: `utils/gpu/matrix/matrix.py` (Tap #33, audio half)

The audio half of the matrix: §5.2 and §5.3 in one command, three times, with every cell a median and a range. For
each repeat it runs no Tap, a dry-run Tap `one` and a dry-run Tap `racks`, in an order that rotates each repeat (no
mode always runs first). A dry-run Tap is a copy of the binary in a scratch folder, a copy of the live state, a
spare port (18571 `one`, 18572 `racks`; it refuses 8467), `WBS_DRY_RUN=1`, `WBS_AES67_TTL=0`, `nice -n 19`. After
it answers, a warm-up of 40 s (`one`) or 60 s (`racks`), then 60 s measured: the five APIs polled every 250 ms,
`bench all --quick` inside the minute, the /proc ticks and PSS of every process of the Tap, and the `[dropouts]`
lines of its own log. Then it stops that Tap (its pids only) and removes the folder. It writes `run-<rep>-<mode>.json`,
the bench output and the Tap's log for each run, and `matrix.md`: the Tap in each mode, the kernels (no Tap / `one`
/ `racks` × every CPU and GPU path of the bench), and `one` against `racks` in each repeat with the verdict of the
rule in `docs/PROCESSES.md` §1. About 17 minutes.

```sh
cd Ward-Beck-Audio-Tap
python3 -I utils/gpu/matrix/matrix.py                      # 3 repeats; --modes one,racks; --repeat N; --dry-run
python3 -I utils/gpu/matrix/matrix.py --table <dir>        # the table again from the JSON of a pass
python3 -I utils/gpu/matrix/matrix.py --dir <dir>          # finish a broken pass: the runs it holds are kept
```

First run, 2026-12-13 (2026|59), the installed binary of Tap 3857d6f (before #34's real-time priority), load 28–46
on 12 threads, 15:55–16:07 UTC. Median (min–max) of 3:

| Measure | Tap `one` | Tap `racks` |
|---|---|---|
| Processes / threads | 5 / 234 | 80 / 1356 |
| CPU % (all processes) | 89.6 (84.0–94.1) | 121.8 (120.7–123.5) |
| PSS MB | 720 (718–726) | 1640 (1594–1682) |
| Dropouts / min, total | 268 (17–1496) | 813 (651–1219) |
| Dropouts / min, coms | 208 (17–1436) | 718 (568–1183) |
| Dropouts / min, router | 60 (0–60) | 84 (36–96) |
| Late passes / min | 6 (0–14) | 225 (173–331) |
| Polls answered / min | 1170 (1075–1170) | 1079 (1058–1129) |

| Kernel (256 ch) | Path | No Tap: p50 ms, CPU % | Tap `one` | Tap `racks` |
|---|---|---|---|---|
| Mix 256², 1 ms | CPU sparse (Microcom) | 0.011 (0.008–0.012), 1.1 % | 0.011 (0.010–0.012), 1.2 % | 0.011 (0.010–0.011), 1.1 % |
| Mix 256², 1 ms | GPU dense + transfer | 0.131 (0.101–0.156), 5.5 % | 0.130 (0.100–0.243), 5.6 % | 0.151 (0.115–0.152), 5.4 % |
| Mix 256², 20 ms | CPU sparse | 0.161 (0.148–0.180), 0.8 % | 0.173 (0.148–0.187), 0.9 % | 0.180 (0.178–0.185), 0.9 % |
| Mix 256², 20 ms | GPU dense + transfer | 1.871 (1.135–1.928), 1.3 % | 1.170 (0.898–1.344), 1.2 % | 1.421 (1.016–1.631), 1.5 % |
| STFT, 1 ms | CPU rustfft | 0.096 (0.093–0.136), 9.8 % | 0.111 (0.107–0.131), 10.9 % | 0.116 (0.096–0.123), 11.1 % |
| STFT, 1 ms | GPU + transfer | 0.083 (0.075–0.107), 3.7 % | 0.076 (0.061–0.111), 3.8 % | 0.103 (0.065–0.107), 3.8 % |
| STFT, 20 ms | CPU radix-2 (M466S) | 12.99 (11.45–17.32), 60.5 % | 11.56 (10.68–12.35), 57.6 % | 13.65 (13.54–14.57), 61.7 % |
| STFT, 20 ms | CPU rustfft | 2.450 (2.040–2.874), 11.7 % | 2.152 (1.998–2.271), 10.8 % | 3.037 (2.555–3.452), 13.2 % |
| STFT, 20 ms | GPU + transfer | 1.109 (1.034–1.304), 2.2 % | 1.016 (0.869–1.174), 1.8 % | 1.566 (1.174–1.803), 2.5 % |
| M466S NR, 20 ms | CPU (Tap insert) | 8.22 (6.57–22.90), 39.1 % | 8.44 (6.74–9.42), 41.8 % | 10.49 (8.94–12.63), 43.3 % |
| Meter, 1 ms | CPU f64 | 0.043 (0.031–0.045), 4.3 % | 0.043 (0.031–0.044), 4.2 % | 0.042 (0.041–0.044), 4.3 % |
| Meter, 1 ms | GPU + transfer | 0.113 (0.056–0.151), 6.1 % | 0.074 (0.056–0.121), 4.5 % | 0.090 (0.079–0.093), 4.6 % |
| Meter, 20 ms | CPU f64 | 0.802 (0.768–1.507), 3.9 % | 0.823 (0.746–0.912), 4.0 % | 0.890 (0.851–1.805), 4.3 % |
| Meter, 20 ms | GPU + transfer | 0.499 (0.333–0.637), 0.9 % | 0.372 (0.362–0.515), 0.8 % | 0.434 (0.399–0.547), 0.8 % |

(The full table has 40 kernel rows: every size and path of `bench --quick`, the kernel-only GPU rows included.)

- A running Tap moves the kernels' p50 by about 0–30 %, inside the ranges; `racks` is the slowest of the three in
  most rows. The order of the paths does not change: CPU sparse for the mix, the GPU for STFT and the 20 ms meter.
- `racks` costs 2.3× the PSS and about 1.4× the CPU of `one`, with 37× the late passes. The COMS dropouts swing the
  most (17 to 1,436 a minute in `one`). The `one` against `racks` verdict is in `docs/PROCESSES.md` §1.

### 5.5 The page runner: XTM `tools/perf-launch.mjs --matrix` (Tap #33, page half)

The page half of the matrix (the audio half is the runner in `utils/gpu/matrix/`). One command runs every cell, GPU
(ANGLE GL on the GTX 1060, `--gpu`) / software (`--disable-gpu`, SwiftShader) × Tap read only (`--live-read`: GETs
and streams, every POST failed) / blocked × the page's DSP core (`wbs-web-dsp.wasm` + `meter-dsp.wasm`) on (muted
autoplay) / off (failed), each in its own Chrome, `--repeat 3` rounds in rotation, and writes one Markdown table:
each number the median of the runs with min–max. `--before DIR` runs a second build back to back with `--dir` in
every cell (before / after, interleaved). The numbers come from a `--draw` window (default 8 s) after the launch:
frames a second, frame gap p95, main-thread task time a frame, long tasks, and the CPU of Chrome's renderer and GPU
process from `/proc`.

```sh
cd XTM.WBSps.ca
npx vite build --outDir /tmp/after                      # and /tmp/base from the tree before the change
nice -n 19 node tools/perf-launch.mjs --matrix --dir /tmp/after --before /tmp/base --hash '#data' --out /tmp/matrix.md
```

First run, 2026-12-13 (2026|59), one build (26.12.13-7), `#data`, 1600 × 1000, draw 6 s after 12 s, load 25–52 on 12
threads (24 runs, about 13 minutes):

| Chrome | Tap | core | runs | fps | frame gap p95 ms | main ms a frame | long tasks ms | renderer % | GPU process % | CPU ms a frame |
|---|---|---|---|---|---|---|---|---|---|---|
| GPU | live, read only | on | 3/3 | 48 (30.2–59.6) | 33.4 (16.8–100) | 11.1 (6.3–18.7) | 124 (0–482) | 46 (33–48) | 61 (38–64) | 22.9 (18.3–23.5) |
| GPU | live, read only | off | 3/3 | 24.5 (4.5–58.4) | 133.3 (16.7–766.6) | 24.2 (4.9–153.3) | 778 (0–2769) | 24 (14–39) | 27 (11–42) | 20.8 (13.9–55.8) |
| GPU | blocked | on | 3/3 | 38.5 (32.6–56.7) | 66.7 (16.8–66.7) | 14.7 (0.2–18) | 290 (0–365) | 34 (3–44) | 49 (2–57) | 25.4 (0.9–26.2) |
| GPU | blocked | off | 3/3 | 59 (49.5–59.8) | 16.8 (16.7–33.4) | 4.9 (3.1–10.4) | 0 (0–66) | 28 (27–29) | 37 (34–40) | 11.7 (10.2–13.1) |
| software | live, read only | on | 3/3 | 54.4 (21.2–55.5) | 33.3 (33.3–116.8) | 15 (14.8–45) | 50 (0–2666) | 85 (47–90) | 25 (11–25) | 20.7 (20.2–27.3) |
| software | live, read only | off | 3/3 | 56.3 (17–59.4) | 16.8 (16.7–149.9) | 14.5 (9.8–49.8) | 0 (0–2480) | 68 (39–73) | 26 (9–29) | 18.1 (15.8–28.3) |
| software | blocked | on | 3/3 | 56.9 (32.4–59.7) | 16.8 (16.7–83.3) | 11.6 (0.4–30) | 0 (0–1561) | 67 (3–80) | 18 (1–25) | 17.6 (0.7–26.2) |
| software | blocked | off | 3/3 | 53.3 (23.3–59.6) | 33.3 (16.7–83.3) | 13 (10.2–41.8) | 259 (0–2678) | 64 (39–67) | 26 (12–27) | 16.9 (15.8–21.9) |

The ranges are wide at this load (one software run drew almost nothing for 6 s: 0.7 ms CPU a frame); compare medians
of the same run only.

### 5.6 The spectrolith: the meters of every flow on the GPU (GPU audit R.1, Tap #36)

Built 2026-12-13 (2026|59). One analysis plugin behind an install option; its work runs in a child process on the GPU.

| Part | File | Job |
|---|---|---|
| Plugin | `apps/spectrolith/src/lib.rs`, `plugin.rs` | The install option (`"spectrolith": true` in `tap.json`, `WBS_SPECTROLITH=1`, the Linux installer's `--spectrolith`); starts the worker and starts it again 5 s after it stops; `GET /api/spectrolith` (every flow's M, S, I, peak; `?flow=<id>` with its spectrum in dB; `?flows=0`), `GET /api/spectrolith/ring` (the newest slot as bytes, its layout in `X-Spectrolith-*` headers, for a page that draws it on WebGL) |
| The ring | `apps/spectrolith/src/format.rs` | `spectrolith.ring` + `flows.json` in `/dev/shm/wbs-spectrolith`: a header (counts, drops, work times, the path), 4 slots of every flow's record (8 floats) and the spectra (513 bins); the worker includes the same file |
| Worker | `apps/spectrolith/worker/` (`ward-beck-spectrolith`) | Outside the workspace, own `Cargo.lock`, links wgpu. The Tap's build still has no graphics library (`no_graphics_library_in_the_build` passes) |
| Rings | `worker/src/rings.rs` | Every 48 kHz MXL ring under the shm folder, mapped read only; each flow's new samples (up to 1024 a channel) copied once, from the ring straight into the GPU's mapped staging buffer |
| Grain | `utils/gpu` `GrainPlan` / `cpu::Grain` | One upload, one submission: K-weighting, Σy² and peak of every channel (`grain.wgsl`, filter state on the GPU), one 1024-point spectrum of each of the first 16 flows (`stft.wgsl`), one read-back. The CPU path when `Gpu::new()` gives None or `WBS_SPECTROLITH_CPU=1` |
| Loudness | `worker/src/loud.rs` | Channel weights, 100 ms blocks, momentary (400 ms), short-term (3 s), integrated (gates at −70 LUFS and −10 LU; the gating blocks in a histogram of 0.1 LU, so a flow keeps a fixed size) |
| Late grains | `worker/src/tick.rs` | A tick every 20 ms. Ticks that pass while a grain runs are dropped and counted; the newest runs at once. Nothing is queued. A flow more than three slots behind jumps to its head (counted as skipped samples) |

Checked against BS.1770 (`cargo test` in `apps/spectrolith/worker`, 5 tests): a reference in f64 with the standard's
own 48 kHz coefficients (not the analogue fit of the kernels). A stereo 997 Hz sine at −20 dBFS reads −20.0 LKFS. A 25 s
programme with level steps and 5 s below the absolute gate: reference M −22.162, I −22.701; CPU path M −22.162, I
−22.695; GPU path the same as the CPU path within 0.01 LU. `GrainPlan` = `cpu::Grain` within 1e-3 (203 channels of
uneven lengths, 4 grains).

Measured 2026-12-13 (2026|59), 19:16–19:35 UTC, the discrete GPU of §5 (6 GB, Vulkan), load 4–12 on 12 threads, nice 19,
one measurement at a time. 1,000 synthetic stereo rings (48 kHz, 9,600 samples, a sine of its own in each; the heads
move on in real time) = 2,000 channels and 16 spectra each grain. CPU % = the worker process's `/proc` ticks (all its
threads, the GPU driver's included) over 60 s:

| Path | Where | Worker, % of one core | Grains / dropped / late in 60 s | Work a grain, mean | Lag max |
|---|---|---|---|---|---|
| GPU | worker alone | **7.1** | 3000 / 0 / 0 | 1.96 ms | 9.8 ms |
| GPU | dry-run Tap `one` (port 18581), the worker its child | **7.1** | 3000 / 0 / 0 | 1.97 ms | 12.0 ms |
| CPU | worker alone | 27.4 | 3000 / 0 / 1 | 5.54 ms | 14.2 ms |
| CPU | dry-run Tap `one`, the worker its child | 27.4 | 3000 / 0 / 2 | 5.56 ms | 17.6 ms |

- The Tap's own `spectrolith` thread (it waits on the worker) used 0.0 %. The API read the ring in the Tap: flow 0 (100
  Hz at −10 / −13 dBFS) M = S = I = −13.1 LUFS, peak −10.0 dBFS (−13.12 from the K-filter's response at 100 Hz); its
  spectrum peaks in bin 2 (93.75 Hz, bins of 46.875 Hz); flow 39 (2,315 Hz at −49 / −52 dBFS) −47.5 LUFS.
  `/api/spectrolith/ring` gave 64,896 bytes (one slot).
- **A late grain is dropped, not queued.** GPU path with `--stall 50:70` (70 ms of sleep inside every 50th grain), 30
  s: 1,442 grains + 58 dropped = 1,500 ticks = 30 s × 50. Each of the 29 stalls dropped 2 ticks; the grain after it
  started 15.4 ms or less after its own tick (less than one grain: no backlog).
- Done when "1,000 stereo flows' BS.1770 meters cost ≤ 10 % of one core in the Tap": met on the GPU path (7.1 %). The
  CPU path (27.4 %) is the fallback, not the target.

Left: the release workflow does not build the worker yet (the Linux installer builds it from the source; the Windows
and macOS installers have no option yet); no page draws the ring yet (the bytes are at `/api/spectrolith/ring`); only
48 kHz flows; a new list of flows starts the GPU filter state again (a few ms of settling).

```sh
cd apps/spectrolith/worker
cargo test                                   # BS.1770 against the reference, the drop rule; GPU = CPU with a GPU
cargo build --release                        # ward-beck-spectrolith (--no-default-features: the CPU path only)
python3 -I measure.py worker gpu 60          # | worker cpu 60 | tap gpu 60 | tap cpu 60 | late 30
```

## 6. Where the GPU may go

This table is the rule in the module contract: [XTM `docs/MODULE-CONTRACT.md`, "Where a job runs"](https://github.com/WardBeckSystems/XTM.WBSps.ca/blob/main/docs/MODULE-CONTRACT.md#where-a-job-runs),
which lists every module with its deadline and "CPU" or "GPU allowed".

| Use | Deadline | Decision |
|---|---|---|
| Router, COMS, MICROCOM, faders, STAGE, inserts | 1 ms, each block | CPU only. GPU p99 is 1–20 ms |
| M466S, M705E | 5.3 ms hop (5–21 ms late by design) | CPU with rustfft. GPU only for ≥ 64 channels in a 20 ms batch, with a CPU fallback |
| Analyzers, visualizers, BPM, watermark detection | 20–100 ms; a late frame is dropped | GPU when many flows are analysed |
| Loudness and peak meters | 100 ms block, 200 ms bars | GPU from about 1000 channels, else CPU |
| Offline (Self-Test, file analysis) | none | GPU: 5–20× the FFT throughput of the CPU |

## 7. Risks

- The GPU path needs a Vulkan driver (Linux, Windows), Metal (macOS) or DX12 (Windows). Servers often have none.
- Without a GPU, `Gpu::new()` gives None. The host must then use `cpu::*`. The crate does not use a CPU adapter
  (llvmpipe): it is slower than the CPU kernels.
- The desktop, the browser (WebGL) and video share the GPU. A stall stops a result for 10–1000 ms. No real-time path
  may wait on the GPU.
- A laptop GPU can need 100–300 ms to wake up.
- WGSL has no f64. The f32 meter agrees with the f64 meter within 1e-3. That is good for meters only.
- The CUDA toolkit (nvcc, cuFFT) is not installed here. CUDA works on NVIDIA only. It is not necessary at these sizes.

## 8. Next steps, in order

1. Give the audio threads real-time priority, stop the swap, and fix the HTTP and NMOS loops (130 % in `core`).
2. Put rustfft (or realfft) in `Ward-Beck-Plugin-Core/inserts/src/m466s.rs:55` (`fft`, used by M466S and M705E).
3. Run all modules of one rack in one thread (69 `rack-*` threads now).
4. For the analysis of many flows: a GPU worker (`StftPlan`, `MeterPlan`) in the analysis plugins only, behind an
   install option, with the CPU fallback. Done for the meters and the spectra of every flow: the spectrolith (§5.6).

## 9. Sources

- wgpu: https://github.com/gfx-rs/wgpu, https://docs.rs/wgpu/31.0.1/wgpu/
- WGSL: https://www.w3.org/TR/WGSL/
- Vulkan: https://registry.khronos.org/vulkan/specs/latest/html/vkspec.html
- NVIDIA cuFFT: https://docs.nvidia.com/cuda/cufft/
- NVIDIA Maxine Audio Effects: https://docs.nvidia.com/maxine/afx/latest/, https://github.com/NVIDIA/MAXINE-AFX-SDK
- AMD TrueAudio Next: https://gpuopen.com/true-audio-next/, https://gpuopen.com/download/TAN_whitepaper_2016.pdf
- GPU Audio Inc: https://www.kvraudio.com/interviews/unlocking-potential-an-interview-with-sasha-talashov-of-gpu-audio-56289
- rustfft: https://docs.rs/rustfft/6.4.1/rustfft/
- MXL: https://github.com/dmf-mxl/mxl
- ITU-R BS.1770: https://www.itu.int/rec/R-REC-BS.1770
