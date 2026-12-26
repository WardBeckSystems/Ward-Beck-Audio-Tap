# Elastic DSP: the console and the intercom grow with the show, never a dropout

Report, 2026-12-12. Issue: [Tap #17](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/17).
Paths relative to `Ward-Beck-Audio-Tap/`.

## 1. What was asked

- "the intercom is a part of the same audio mix engine", "its presets are a part of the console json"
- "the core and cross points can grow as the user attends the venues. If the user visits the venue it 'ask for a chunk of dsp'"
- "I worry about audio cutting in and out as it grows so it should always grow by 1.X every additional program and show"
- "Ditto the audio console"
- "it should grow ONLY if there is something assigned"

Three rules follow from these:

1. **Nothing assigned costs nothing.** A venue, channel, crosspoint or bus that has nothing assigned has config only: no thread, no ring, no buffer, no per-block work.
2. **Grow ahead, by a factor.** When something is assigned, the engine must already have room for it. Capacity grows by a factor of 1.x (proposed 1.5) of what is in use, prepared off the audio thread before it is needed. Each new program or show takes a slot that already exists.
3. **Never grow inside a block.** The audio threads never allocate, never create a flow, never wait on a lock that an HTTP request holds. Growing happens beside the audio, then is switched in at a block boundary.

## 2. Where the engine is today

Measured from the code on 2026-12-12 (file:line references are in the survey on Tap #17).

| Engine | Threads | Clock | Capacity | Costs when unassigned |
|---|---|---|---|---|
| Router `apps/router` | 1 (`router`), 1 ms tick | TAI sample index, 0 latency | 12 outs + 48 INS CH + 8 INS SG = 68 | Returns: none (flow made only when routed). Outs: their flows |
| Faders `modules/Faders.WBSps.ca` | 1 (`faders`) | an input in real time, else wall clock (`wbs_rackio::lead`) | 48 strips, 8 sub-groups, 8 subs, 4 aux | **Since 2026-12-12: none.** Inserts wired, sends made and DSP run only while a strip has a flow |
| COMS `modules/COMS.WBSps.ca` | 1 (`coms`) + 1 per sound-card input | free-running `Instant` | fixed 8 lines / 8 panels / 8 IFB / 8 stations, 57 dests | All flows made at start |
| MICROCOM `modules/COMS.WBSps.ca/Microcom-Simulator` | none (routing state only) | — | 150 productions × 64 ports | No audio yet |
| Venues `PLACE.STAGE` | 1 per venue (15), always started | lead input, else wall clock | 16 positions | A thread each, used or not |
| Buckets (EQ/COMP modules) | 1 per module instance | source head | ids .2 … .99 | Only when given a source |
| Receivers + inserts | 1 per receiver | TAI cursor | — | — |

**What causes dropouts today when things grow.** These are the risks found:

| # | Risk | Where | Effect |
|---|---|---|---|
| R1 | A new output flow is made **on the router thread** (`ensure_out`): `/dev/shm` files, `posix_fallocate` of ~1.9 MB per channel, 4 mmaps | router `:230-245` | All 68 destinations stall for that pass |
| R2 | The faders bucket lock is held across the whole mix and also taken by every POST; sends are written inside it, and a write can park up to 2 s in `demand::may_write` | faders `:1198-1336`, `utils/common/src/demand.rs:159` | A fader move can hold the mix up, and a park can hold the mix for seconds |
| R3 | COMS holds its state lock through the mix and may spawn `parec`/run `pactl` inside it | coms `:773-820`, `:553-569` | An input change stalls every intercom destination |
| R4 | Allocations every block in every loop: new `Vec`s per read, `HashMap`s per router pass, `format!` keys per COMS pass, a `String` per meter bin (`python_round` = `format!` + `parse`) in every ring write | `utils/mxl/src/lib.rs:113-161`, router `:268-327`, coms `:830-897` | Allocator jitter grows with channel count |
| R5 | No real-time priority, CPU affinity or `mlockall`; all loops sleep 2–5 ms and catch up | all | Scheduler-dependent: fine at idle, fragile under load |
| R6 | Silent recovery only: a reader more than 100 ms behind jumps to the live edge; `overrun_count`/`underrun_count` exist but nothing increments them | rackio, mxl `:477` | A dropout happens and nothing records it |
| R7 | Venue threads always run (15), whether assigned or not | venues `:963` | Base cost that does not follow use |

## 3. The design: grow ahead by 1.x, only for what is assigned

### 3.1 Slots, pools and the factor

Every engine gets a **pool** of prepared slots. A slot is everything one unit needs before the first sample: its buffers, its flow (ring in `/dev/shm`), its gains and its place in the mix tables.

| Engine | One unit = | Pool grows in |
|---|---|---|
| Console (Faders) | one channel strip (send/return flows, EQ + COMP module, coefficient buffers) | strips |
| Intercom (MICROCOM in the mix engine) | one production = a venue's 64 ports + mix-minus + IFB buses | productions |
| Router | one destination flow | destinations |
| Venues | one venue's 16 positions | venues |

The rule:

```
in_use   = units with something assigned
prepared = slots ready (in_use + spare)
target   = max(floor, ceil(in_use × F))      F = 1.5, floor = 2 spare
grow     when prepared < target              (off the audio thread)
shrink   when prepared > ceil(in_use × F²)   and idle for 60 s (hysteresis)
```

With F = 1.5: 1 show running → 2 prepared, 4 → 6, 10 → 15. The next program assigned **always takes a slot that is already built**. The build for the slot after it starts at once in the background. The growth is geometric, so 1 → 150 productions takes about 10 grow steps, not 150.

**Why a factor and not +1.** The cost of a grow step is mostly fixed (fallocate, mmap, a table swap). Growing by one each time adds this cost on every new show, and two shows started together can overtake a +1 pool. A factor keeps the number of grow steps logarithmic and always leaves room for a burst (a whole MCR picking venues at the top of the hour).

### 3.2 Switching in without a click

1. **Build** on a background thread (`dsp-grow`): allocate buffers, create and fallocate flows, precompute tables. Nothing the audio threads touch is shared yet.
2. **Publish** the new mix table by an atomic pointer swap (arc-swap style, or a triple buffer): the audio thread picks it up at the top of its next block. No lock.
3. **Ramp** the new unit's gains from 0 to target over the existing `RAMP_S`, as strips do today, so a unit appearing never clicks.
4. **Retire** an old table only after every audio thread has moved past it (epoch / hazard pointer), freed on the `dsp-grow` thread, never on the audio thread.

### 3.3 Admission control (the "chunk of DSP")

A venue or channel being assigned **asks** for a slot:

- **Granted** when a prepared slot is free. It is immediate.
- **Waiting** when the pool is growing. It is granted when the build lands (typically < 50 ms). The UI shows the key amber (assigned, not yet live).
- **Refused** when the budget is spent: CM444 COMPUTER's measure of the mix threads exceeds the budget (proposed 70 % of a core per mix thread, leaving 30 % headroom). It is shown as the dot alarm (yellow, two lines). Never take a slot from a live venue. An idle one (no key held, no audio for 5 min) may be released first.

The claim is made **when a venue is picked or a panel connects**, not on the first key press, so talkback never waits.

### 3.4 One engine for the console and the intercom

The intercom becomes **another set of strips and buses in the same mix engine**. The MICROCOM crosspoints are gains in the same tables; a production is a pool unit like a console channel. Consequences:

- One clock (TAI sample index) for console, router and intercom. No AES67 hop between them, so IFB mix-minus and program feeds are sample-aligned.
- One budget, one CM444 measure, one admission policy.
- One file: the console JSON (`.WBS`) carries the intercom's patch (`tap.files["microcom.json"]`, base + patch) and **the pool's in-use list**. A reload asks for the same chunks before the first block (Tap #18).

## 4. Work list (in order)

| Step | What | Fixes | Size |
|---|---|---|---|
| 0 | **Done 2026-12-12:** Faders strips 25-48; a strip costs nothing until assigned; router INS CH 1-48, returns made only when routed | rule 1 for the console | — |
| 1 | **Done 2026-12-13 (Tap #17), but the CM444 view:** writers count clock slips (50 ms – 1 s) as `underrun_count` / `overrun_count` in the shared ring header (GET /api/mxl, every process); `wbs_rackio::dropouts` counts late passes and live-edge jumps per thread (router, coms, microcom-mix) and logs one line per thread at most each 10 s, with each input of the intercom that jumped and how far its writer was (Tap #62). Left: the other module loops (buckets, A566, PreMix, CLD, NDI) and a CM444 view of the counts | R6. Needed to prove the rest | 1 day |
| 2 | **Done 2026-12-13 for the ring path, the router, COMS and the intercom mix:** `python_round` on the stack, `write_seg` straight into the map, `read_planar_into` / `Reader::read_into`, kept per-destination buffers. Left: the other module loops and `Ret::take` (COMS chain returns) | R4 | 2 days |
| 3 | Make flows off the audio thread: `ensure_out` / `ensure_send` / `sync_dyn_outs` move to a `dsp-grow` thread; audio threads only read the published table | R1 | 2 days |
| 4 | Config by snapshot, not lock: POST writes a new config and swaps it in; the mix never holds a lock a request can take; `demand::may_write` never parks under a lock | R2, R3 | 3 days |
| 5 | Pools with factor F = 1.5 and hysteresis, for Faders strips, router destinations, venues (start venue threads on demand) | rules 2–3, R7 | 3 days |
| 6 | Admission control on the CM444 budget; amber "waiting" and yellow "refused" on the keys | §3.3 | 2 days |
| 7 | MICROCOM audio: productions as pool units in the same engine; SUB MIC/AUX fed by SWEEP DN, still unrouted by default. **Done 2026-12-13** (Microcom-Simulator `audio.rs`, `kept.rs`): chunks per visited venue, the mix in MXL flows on the TAI clock, one `microcom-mix` thread, plan built off the audio thread and swapped by one `Arc`, active venues kept in the STATEBASE. Admission on the CM444 budget waits for step 6 | Tap #17 | 1–2 weeks |
| 8 | Real-time scheduling where allowed: `SCHED_FIFO` (rtkit) for mix threads, `mlockall` of the pools, optional affinity. **Done 2026-12-13 for the scheduling (Tap #34), Linux:** `wbs_common::rt::promote` (utils/common/src/rt.rs) as the first line of the router, COMS mix and endpoints, MICROCOM mix, faders, STAGE, venue mixes, bucket modules and AES67 TX: SCHED_FIFO 30 (an `rtprio` limit), else rtkit SCHED_RR, else SCHED_OTHER with one log line and the CM444 bottleneck `tap-rt`; `RLIMIT_RTTIME` 200 / 500 ms, a runaway drops to SCHED_OTHER at the soft limit. `WBS_RT=off` / `fifo`. Left: `mlockall`, affinity, Windows (MMCSS) and macOS (time-constraint) | R5 | 1 day + per-OS work |
| 9 | Soak test: script venues joining 1 → 150 while a tone runs through console + intercom; zero dropouts counted (step 1), CPU follows in-use × cost | proof | 1 day |

## 5. Acceptance

- A channel, venue or crosspoint with nothing assigned: **0** threads, **0** flows, **0** per-block work.
- Assigning the next program: live in **≤ 1 block** (slot already prepared), no counted dropout on any other output.
- Growing from 1 to 150 productions with tone running: **0** overruns, underruns or live-edge jumps counted.
- CPU in use within ±10 % of `in_use × unit cost` + the base engine.
- Prepared slots stay between `in_use × 1.5` and `in_use × 2.25`, plus the floor.

## 6. Market note

Hardware matrices sell a fixed port count up front. This engine is all defined at no cost and **grows by 1.x with the shows actually run**, so it starts small, scales like cloud capacity and can report the DSP used per event. The same pool covers the console channels and the intercom productions, so one budget and one file describe the whole facility.
