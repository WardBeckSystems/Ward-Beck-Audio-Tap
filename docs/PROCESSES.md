# One process for each job

The Tap runs as a **supervisor** and **one child process for each job**: each plugin, each COMS turret, panel and
line, each NMOS spec, each control protocol. A crash or an overload stays in its process, and a system monitor shows
which job uses the CPU.

User, 2026-12-13: "i want to make sure the ward beck audio tap is multiple process IDs now" (one process per rack,
the first step). Then, the same day: "Each turret and each panel and each NMOS and each control should be a process
there. The CORE is not all the plugins.... I would like one PID per thread... all names... we can remove the word
audio in the pid name. and tap. Ward-beck=thing-that-is-doing-things", "300 plus go for it", "This is a good thing",
and "if possible, can we start all the processes with 444".

Code: `host/src/racks/` (one job per file, see `mod.rs`). Plan: `host/racks.toml`. Tests: `host/tests/racks.rs`,
`host/tests/thread_names.rs`, the unit tests of `plan.rs` and `supervisor.rs`.

## 1. The modes

| `WBS_PROCESSES` | What runs | Default on |
|---|---|---|
| `racks` | The supervisor on the port, plus one child of the same binary for each process of the plan (`--rack <name>`) | Linux |
| `one` | The whole Tap in one process, as before | Windows, macOS |

`--check`, `--abandon` and `--teardown` always run as `one`.

Why `racks` is the Linux default: it met the rule below in 3 matched runs (Tap #35, 2026-12-13). Why `one` stays:

- Windows and macOS are not tested in `racks` mode yet. The code compiles there, and nothing in it is Linux-only
  except `PR_SET_PDEATHSIG`, `/proc`, the hard-link names and the PID aim (see §8).
- It is the fallback when the split causes a problem in the field: set `WBS_PROCESSES=one` and restart.
- The unit tests and `--check` need all plugins in one process.

**The rule before `racks` becomes the Linux default** (Tap #35, GPU audit 3.7): run the audio matrix
(`python3 -I utils/gpu/matrix/matrix.py`, docs/GPU.md §5.4) 3 times, matched: the same poller, the same bench, the
same load window, `one` and `racks` interleaved. Switch the default in `host/src/racks/mod.rs` only when, in those
3 runs, the median total dropouts a minute of `racks` ≤ that of `one`, **and** the median router dropouts a minute
of `racks` ≤ 2 × that of `one`. The installed service may run `racks` by its own drop-in meanwhile; the default is
what a fresh install and the other OSes get.

**The three results that met it**, 2026-12-13 (2026|59), 20:55–21:06 UTC: a release build of the working tree with
COMS 65ddcf4 (the fix below), dry-run Taps at nice 19, real-time priority allowed (`ulimit -r` 95), load 9–19 on 12
threads, 60 s measured each with `bench all --quick` inside the minute (folder `utils/gpu/target/matrix/fix35d-*`):

| Repeat | Load `one` / `racks` | `one`: dropouts / min (router, late passes) | `racks`: dropouts / min (router, late passes) | racks ÷ one, total | racks ÷ one, router |
|---|---|---|---|---|---|
| 1 | 14.6 / 10.1 | 4 (0, 0) | 2 (0, 1) | 0.50 | — (both 0) |
| 2 | 11.1 / 8.7 | 0 (0, 0) | 0 (0, 0) | — | — (both 0) |
| 3 | 12.7 / 19.0 | 5 (0, 0) | 7 (0, 2) | 1.40 | — (both 0) |
| **Median** | | **4 (0, 0)** | **2 (0, 1)** | | |

Verdict: total 2 ≤ 4 is met; router 0 ≤ 2 × 0 is met. **`racks` is the Linux default** (`host/src/racks/mod.rs`
`init`). Every dropout left is COMS. What `racks` still costs more: CPU 168–173 % against 97–102 %, PSS 2,194–2,428
against 749–863 MB (the 84 processes); the rule does not weigh them.

**What was wrong** (the runs before the fix: 15:55 UTC, the binary of 3857d6f: median 813 against 268 a minute;
19:30 UTC, with real-time priority: 255 / 222 / 419 against 40 / 8 / 174; every dropout was COMS, the router had
none). The COMS mix reads each source on its own 5 ms clock (`In::take_into`, COMS inputs.rs):

1. **The endpoints did their HTTP in the audio loop.** A turret, panel or line process asked its receiver (GET
   `/api/coms/endpoint`) and sent its report (POST) through the supervisor from its audio thread; under load one call
   took 4–7 s. The endpoint's ring stopped, and its writer then started again on the clock (wbs_mxl `clock_head`), far
   ahead. Now a link thread (`coms-<slot>-link`) does the HTTP, and the audio loop only swaps values.
2. **A jump landed on the jump line.** A reader more than `MAX_BLOCK` (100 ms) behind went to exactly `MAX_BLOCK`
   behind the head, so each write that came a little early jumped again: 196 jumps in 10 s in one process. Now it
   lands 20 ms behind (`LAND`), and it jumps only past its block + 100 ms (`KEEP`: the capture bridge writes the
   master flow in 40 ms bursts, and a 50 ms limit jumped on them).
3. **The page's GET held the mix.** GET `/api/coms` (the poller asks it each 250 ms) read the tally of the 8 turret
   mics under the state lock that the real-time mix takes each pass. In `racks` the tally store is in the `is07`
   process, so that is 8 HTTP calls: the mix waited 165 ms, and every ring jumped. Now the tally and the sound card
   list are read before the lock (`Outside`, COMS lib.rs).
4. **A wake counted as dropouts.** While the Tap sleeps (#36) the writers stop; awake, each writer starts again on the
   clock, as far ahead as the Tap slept, and each of the ~30 rings jumped once, at the start of the measured minute.
   Now a reader that starts from the head (an open, a wake) has 1 s in which a jump is a resync, not a dropout
   (`SETTLE`, like `dropouts::rest`).

Run the matrix again after a change to the COMS or router workers, or to the ring writers.

## 2. The processes

`host/racks.toml` gives each plugin crate to a process, one line each. `build.rs` reads the file. `plug_all()` plugs
only the plugins of the process. A crate that no line names goes into the first process (`engine`). A line
`turret = { crate = "wbs-coms", worker = "stn", count = 8 }` makes the worker processes `turret-1` … `turret-8`: each
runs one worker of the crate and no routes.

`lazy = ["turret", "panel", "line", "cc-turret", "cc-panel", "cc-line"]` makes those worker processes start on their first want, not at boot
(Ward-Beck-Audio-Tap#38): the plugin that owns them calls `wbs_plugin::process::wake_worker(crate, kind, n)`, the
child asks the supervisor (`GET /__rack/wake?rack=turret-3`), and the supervisor's monitor starts it within 200 ms.
COMS wants an endpoint once it has a receiver or a WebRTC backup leg (endpoint.rs `wake_split`). From then on it runs
and restarts as any other process, until its plugin no longer wants it: COMS puts an endpoint to sleep 10 s after its
receiver and its backup leg went (`sleep_worker` → `GET /__rack/sleep?rack=`), and its next want starts it again.
`/api/processes` marks one that nobody wants `asleep: true` (no pid). A roll
leaves an asleep process out (it starts from the new binary on its want). `WBS_LAZY_RACKS=0` starts them all at boot.
Only worker processes can be lazy: the supervisor routes the pages by the catalogue that a running process gives.
Why: 24 endpoint processes ran with nothing routed to them.

Why a file beside `Cargo.toml`: a module goes in or out in one place, and the host source still names no plugin
(`host/tests/modular.rs` also checks `host/src/racks/*.rs`).

| Process (`ward-beck-…`) | What it does |
|---|---|
| supervisor | The port (8467), the guard, the site, the forward, the restarts, `/api/processes` |
| engine | MXL engine + MXL SDK reader + receivers + inserts + GStreamer pipes (IPMX / MXL / ST 2110) + AES67 transmitters (shared, see below); also each plugin that no line of racks.toml names (now WEB RTC and CODEC LINK) |
| patchbay, router, hardware, headphones | The patchbay and meters, the ROUTER, the sound cards, the headphone monitor |
| aoip, ntp, nmos, cbc, pipeline, discovery, listen, setup | SAP/PTP listener, NTP, the NMOS registry client, the CBC test set client, the pipeline inspector, DISCOVERY, LISTEN, the setup / profile |
| watermark, bpm | NIELSEN watermark, BPM (they read flows from the rings) |
| room-response | The measured decay of a room (`/api/room-response`): the sweep, and the recording of the microphone |
| filters, premix, cld | FILTERS + DYNAMICS + EFFECTS: the insert racks, PREMIX, CLD |
| p160, faders, a566 | AUTOFADER (P160), the fader strips, the A566 automixer |
| stage, venues, paging | PLACEMENT |
| coms, microcom | INTERCOM: the COMS matrix, the MICROCOM III |
| telephone | INTERCOM: the M447 TELEPHONE, four SIP (Session Initiation Protocol) telephone lines (`/api/telephone`) |
| turret-1 … turret-8, panel-1 … panel-8, line-1 … line-8 | One COMS endpoint each: its receiver, A/B failover, turret mic chain (§4) |
| ltc, timer, sprockets | TIMING |
| proxies | the peak files, pictures and listening proxies of recordings (no bucket yet) |
| carts | TONES ▸ CARTS (PL400 players, the cart library) |
| browser, bluetooth, ndi | The page's audio in and out, Bluetooth, NDI |
| dist, anc | DISTRIBUTION, ANC |
| captions | the M5040C closed captioner of the ANC rack (speech to text, low priority) |
| programme | ANALYZERS ▸ LOUDNESS: the M437 PROGRAMME loudness of ATSC A/85 (`/api/programme`): the flow the XTM meters, dialogue-gated by its own Whisper, only while a page asks |
| c303, cc-turret-1 … 8, cc-panel-1 … 8, cc-line-1 … 8 | INTERCOM: the C303 Captioning Modules. `c303` has `/api/c303`; each other one is one C303 with its own Whisper, started when its talker first talks |
| transport-in, transport-out | MOIP: an MPEG transport stream in, its audio to MXL flows (M448); console flows out as a transport stream (M449) |
| statebase (master) | STATEBASE + the parameter registry, its change log (REWINDLE), `/api/plugins` |
| logic, streamdeck, touchpanel, midi, rpc, osc | CONTROL: LOGIC, STREAM DECK, TOUCH PANEL BUILDER, MIDI, RPC, OSC |
| is04, is05, is07 (tally), is12, bcp008, st2138, snmp, ember | One for each NMOS spec and each protocol; `is07` holds the tally store |
| computer, diagnostics, explorer, siteupdate | CM444 COMPUTER, diagnostics + `/api/log`, the MXL explorer, the site update |
| presence | ANALYZERS ▸ PRESENCE: the M458S dead-air detectors |
| matrix, changeover, cinema | The M826 matrix mixer, the M445 A/V changeover, the M419 cinema processor |
| loops | TONES ▸ CARTS: the PL800 multi-track loop players |
| clocks | The M752C clocks and the M752R readers that send LTC and ANC |
| mos | CONTROL ▸ MOS: the Media Object Server protocol, both ways |
| aes70 | CONTROL ▸ AES70 (Open Control Architecture): every parameter an object on TCP :9018 |
| daw | The check-ins of the Ward-Beck plug-ins of the digital audio workstations on this computer |
| meter-sacn, lighting | Lighting over sACN: the meters' lamps, and the LIGHTING bucket of video |
| ptz, ccu, vmix, vrouter, mv, vmeasure | MXL VIDEO, control only: cameras, paint, the vision mixer, the video router, the multiviewer, video measurement |
| x-replay, gateways, conditioning, tsig, gfx, xtally, x-encode | MXL VIDEO, control only: replay, gateways, conditioning, test signals, graphics, tally, encode |
| x-vlc, x-companions | The VLC media player remote; the runner of imported Companion plugins |
| x-player | A/V PLAYER (PLAYOUT): media files with picture and sound on MXL flows, and the loop player; its decoders are its GStreamer children |
| catalogue | The asset catalogue (`/api/catalogue`): the metadata of the recordings and the review notes in its SQLite database, and the write-back into export files. When somebody asks, one thread at the lowest priority listens to recordings for their tempo and key |
| import | IMPORT (`/api/import`): audio files from a card, a folder or an upload into a store, one at a time and at the lowest priority |
| ledger | The asset ledger (`/api/ledger`): the record of what happened to each recording, and the scrubber that reads them again at the lowest priority. Also the background loudness (`/api/audio-profiles`): one thread at the lowest priority measures each finished recording |
| as-run | The as-run log (`/api/as-run`): what the players really played on a day, the comparison with a planned log, and the hand-over to the asset catalogue. The writer is not here: it is a thread in each process that has a player |
| delivery | Delivery packages (`/api/delivery`): files rendered to a delivery profile, checked, in one folder with a manifest, one job at a time at the lowest priority |
| recording-player | The players of finished recordings and virtual clips (`/api/recording-player`), each to a flow of its own; they read ahead of the audio thread |
| x-blackmagic | BLACKMAGIC: ATEM switchers, Videohub routers and HyperDeck recorders over their network protocols, control only |
| x-camera-follow | CAMERA FOLLOW: the automatic camera director; it reads the A566 speech gates and the faders and gives orders to `x-blackmagic` or `x-vmix` |
| spectrolith | The spectrolith (an install option): `/api/spectrolith`; when installed, its worker `ward-beck-spectrolith` (the meters and spectra of every flow on the GPU, [GPU.md](GPU.md) §5.6) is this process's child |

Beside the supervisor, the plan has <!-- processes:count -->146 processes, 48 of them only while something is routed to them<!-- /processes:count --> (one more with the spectrolith's worker): the intercom endpoints and their C303s. The plan order gives each its PID slot (§3).

**What still shares a process, and why:** only `engine`. Its six plugins hand audio to each other by pointer, many
times each second: the receivers run each insert in place on their audio (`Inserts::process`), a GStreamer pipe is a
live object (`Ipmxl::tx` / `rx`), an AES67 loop-out reads a receiver's private ring (`Receivers::pcm`), and the MXL
engine reads the SDK reader's audio (`MxlSdk::read_planar`). A split there would copy each block through IPC. Ordinary
helper threads (HTTP pool, timers, readers) stay threads in their process.

**Not split yet** (each is one process with its instances as threads): the DAs of DISTRIBUTION, the PL400 players,
the P160 pods, the COMS IFBs, the MICROCOM venues. The way is the COMS one (§4): a worker line in racks.toml, the
instance's audio on its own ring, its state over the plugin's API.

## 3. Names and PIDs

- **Names.** Each child runs from a hard link `<bin>/ward-beck.processes/ward-beck-<name>` of the binary, with
  argv[0] the same name, and sets its comm (the 15-byte name of `top` and `ps -o comm`): `ward-beck-<name>` when it
  fits, else `wb-<name>` (`wb-turret-3`, `wb-supervisor`). The supervisor re-execs itself from the link
  `ward-beck-supervisor` at start (the same PID; `WBS_TAP_BINARY` keeps the installed binary's path). The installed
  binary keeps its name `ward-beck-audio-tap`. Why: a system monitor shows the exe name, and the user asked for
  "ward-beck=thing-that-is-doing-things", without "audio" and "tap". A hard link is the same inode, so the binary's
  capabilities (setcap) hold for every name. The uninstaller removes the folder (and the old `.racks` folder).
- **PIDs 444nnn.** Before each spawn the supervisor writes `444000 + slot - 1` to `/proc/sys/kernel/ns_last_pid`, so
  the kernel gives the child PID `444000 + slot` (slot = the line of racks.toml, from 1). A restarted process takes
  its slot again when it is free. Spawns go one at a time under one lock. Needs CAP_CHECKPOINT_RESTORE: `install.sh`
  gives `cap_net_raw,cap_net_bind_service,cap_checkpoint_restore+ep` (the old set when the kernel does not know it),
  and the runtime setcap prompts name it. Without it, or when another process takes the PID first, the child keeps
  the PID it got, the log says so one time, and the start never fails. `/api/processes` gives `pid_slot`.
  **Only the Tap on the house port 8467 aims** (`WBS_PID_AIM=1`/`0` says it outright): a second Tap on its own
  `WBS_PORT` (the Self-Test, a racks test) gets the kernel's PIDs and `pid_slot` null. Why: the slots are one set for
  the machine; a test Tap that aimed took the live Tap's slots, and its processes read as the live Tap's (Tap #65).
  **The supervisor's PID cannot be chosen:** systemd starts it (its slot is 444000 in the list, for the order only).
  Why: user, 2026-12-13: "if possible, can we start all the processes with 444" (CM444 COMPUTER).

## 4. The couplings in memory, and how each one is solved

| Coupling | Where | Solution | Why |
|---|---|---|---|
| Services with audio by pointer (`MxlSdk::read_planar`, `Inserts::process`, `Ipmxl` pipes, `Receivers::pcm`) | services.rs | The provider and its users are in one process (`engine`). | An audio copy through IPC would add latency and CPU. |
| `Mxl::flow_pcm` from another process (BPM, WATERMARK) | services.rs | The stand-in `Mxl` reads the flow's ring in /dev/shm (its own birth or `ExtFlow`) into planar f32, with the cursor of the engine. | The audio is already in shared memory. |
| JSON services used from other processes (`Aes67`, `Ntp`, `Router`, `Discovery`, `Aoip`, `Patchbay`, `Receivers` without PCM, `Hardware`, `Headphones`, `Nmos`, `Pipeline`, `Cbc`) | patchbay, LTC, SPROCKETS, DAs, ANC, BCP-008, diagnostics | `racks/proxy.rs`: a stand-in fills each slot that no plugin of the process fills. It calls `POST /__rack/svc {svc, m, a}` → the supervisor → the provider's process → `{r}`. Values that a loop asks for often are cached for 0.1–2 s (the NMOS node list and the pipeline report 1 s: they are megabytes). A process's catalogue names only the services of its own plugins, never a stand-in. | The plugins do not change. A stand-in named as a provider would call the supervisor again, a loop until the timeout. |
| `Mxl` reads from other racks (IS-07 SIG, BCP-008, `wbs_rackio::Reader`) | services.rs, utils/mxl `Locate` | `racks/shm.rs`: a finder (`wbs_mxl::Locate`) and the stand-in `Mxl` read the ring of each flow in `/dev/shm/mxl` directly. The `ExtFlow` layout: the `data` head index and the planar `channels` ring. | The audio is already in shared memory, so there is no copy and no extra hop. |
| `route_get` / `route_post` to a plugin of another rack | LOGIC, COMS, faders, MIDI, Ember+, IS-12, ST 2138, IS-05, BCP-008, undo | `wbs_plugin::process::provide_remote`: when no plugin of the process answers, the registry asks the hook. The hook calls `POST /__rack/route` → the supervisor resolves the owner (§6) → `/__rack/call` in that rack. The answer comes back as `Ok(Reply)`, `Err(text)` (X-WBS-Error) or `None` (UNROUTED). | Same semantics as the registry walk in one process. |
| `plugins()` enumerations (IS-12, Ember+, ST 2138, SNMP, BCP-008, `/api/plugins`, `params::read`) | control rack | `racks/remote.rs` `master_sync`: the master registers a **stand-in plugin** for each plugin of another rack. It has the plugin's name and endpoints. Its `get`/`post` go to that plugin, and its `devices()` are read live. | The protocol plugins see every plugin, as before. |
| Parameter registry (`params::declare` in each module's `plug()`) | plugin/params.rs | The registry and its reader thread run only in the master (`statebase`; `drop_builtins` elsewhere). The master reads each process's declarations: `GET /__rack/params?from=n`, using `Param::from_json`. The other processes read and set through `racks/params.rs` (`wbs_plugin::params::provide_remote`): a mirror of `GET /api/params` (pages of 500, then `?since=rev` at most each 250 ms), and `set` as `POST /api/params`. | One registry, one revision counter, and one change log for the whole Tap. The control plugins (LOGIC, MIDI, RPC, IS-12, ST 2138, Ember+, SNMP) each run alone and still see every parameter. |
| Change log (REWINDLE) attribution | params.rs `touched`, rewindle | After a page POST, or a POST that a plugin sends to another rack, the supervisor sends `POST /__rack/touched {path, client}` to the master. | Ctrl+Z undoes only this client's changes. Without this message, a change made in another rack would be logged as made by "tap". |
| Command journal (`wbs_plugin::command`, XTM #347) | host/src/journal.rs | The supervisor writes it. It hears each page POST itself. The process whose plugin makes a command sends it: `POST /__rack/commands`. A call between processes carries `X-WBS-Within`, the command that it is a part of, so that the process that carries it out does not send it again. | One change is one line, in one file. |
| Statebase + `record_state` | Statebase | The master process is `statebase`, with the change log. | `record_state` writes the change log in memory. |
| Tally store (`utils/tally`) | IS-07, SNMP, LOGIC, NDI | The store is in the `is07` process (`tally` in racks.toml). The others use `racks/tally.rs` (`wbs_tally::provide_remote`): `set`, `value` (kept 200 ms) and `all` go to service `tally`. | The store is a static in one process. |
| Signal path (`path::hop`, `chain`, `upstream`) | AES67 SDP, signal map, COMS, NDI | `provide_remote_hop`: the hook asks `/__rack/hop`. The supervisor asks the other racks' `path::local_hop`. Remembered for 2 s. Uses `Hop::json` / `Hop::from_json`. | The SDP path walks across all racks. |
| Registered flows (`wbs_mxl::register_flow`) | modules (PL400 players, fader and COMS outputs, LTC timers …) | Each process registers its own flows. The engine lists the Ward-Beck rings of the home domain folder that other racks write (`flow_ids`), and reads them as `wbs_mxl::ExtFlow::native` (ring.header + ring.data, by `external_flow`, the levels and shm.rs). | The registry is a static in one process. The ring is shared, so the AES67 transmitter of a PL400 player reads it with no copy. |
| Rings on want across processes (XTM.WBSps.ca#62) | wbs_mxl birth.rs, racks/shm.rs, apps/mxl scan.rs | The supervisor sets `WBS_RINGS_LISTED=1`: an unborn flow writes only its flow_def.json with `"unborn": true` (no ring). A reader in another process lists it from that file (`ExtFlow::unborn`: its channels and rate, silence until born) and sends a want (`wbs_mxl::want_remote`, at most each 2 s for each flow) → `GET /__rack/birth?flow=` at the supervisor → it asks the process that answered last time, else all processes at once → the writer's `birth_local` makes the ring (one search for each flow each 2 s, however many processes ask; the asks are counted in `GET /api/processes` `births` and one log line a minute, Tap #82). The next look reads the ring. `WBS_RINGS_EAGER=1` is no longer the default. | A flow is born at its first want, and the want is in the reader's process. Eager rings cost about two times the memory and CPU (§9). |
| Expose headers of a plugin (`/pcm`: X-Cursor, X-Frames) | apps/mxl | The supervisor keeps the rack's `Access-Control-Expose-Headers` and adds its own CORS. | The page reads these headers; without them the XTM meters get no audio. |
| Demand gate (`wbs_common::demand`) | all | The pulse: each 1 s the supervisor sends `want` to each rack when a page asked in the last 1.5 s or when any rack holds the Tap awake. It sends `checkin` when a page checked in. Each rack answers `{held}` (`demand::held_by`). | In one process, a transmitter that is on kept the whole Tap awake. Now it keeps every process awake, for example the PL400 player that it sends. |
| Profile / TEST MODE (`wbs_common::profile`) | setup | After `POST /api/profile`, the supervisor sends the body to every rack: `/__rack/profile` → `set_unsaved` / `set_test_mode_unsaved`. | The profile is one state for the whole Tap. |
| Log tail (`/api/log`, `recent_problems`) | diagnostics | Every process appends to the one `tap.log`. In a child, `wbs_log::follow_file` fills the tail from the file, and rotation follows the shared file size. | `/api/log` shows the lines of all racks, in the order of the file. |
| Meter stream (`/api/stream/meters`) | host stream.rs | A byte tunnel to the rack that provides `patchbay`. | The stream is built from the patchbay and the MXL master. |
| Flow stream (`/api/stream/flow`, `want`, `stats`) | host stream.rs | Stays in the supervisor. Each wanted GET is forwarded. | One stream for each page. It merges the answers of all racks. |
| Ingest / egress WebSockets | browser | A byte tunnel to the owner. | The audio of the page goes byte for byte, without a parse in the supervisor. |
| `wbs_common::state_lock` | all | One lock for each process. | The lock protects in-process state only. |

| COMS endpoints (LINE 1-8, PANEL 1-8, TURRET 1-8) | COMS engine.rs, endpoint.rs | Each endpoint runs in its own worker process (`turret-3` …): its receiver, A/B failover and turret mic chain, written to the ring `wbs-coms-<slot>rx`. The matrix reads the 24 rings. State goes both ways on `GET`/`POST /api/coms/endpoint` (label in, errors and A/B out). In one process each endpoint is a thread. | The user wants each turret and panel as a process. The mix of the matrix needs every source, so the matrix stays one process. |

What is not crossed: `MxlSdk`, `Ipmxl`, `Inserts` and `Receivers::pcm`. Their users are all in `engine`. In another
process their slot keeps the inert default.

## 5. Startup cost, memory, the audio path

- **Audio:** no extra copy. Audio between processes goes through the MXL rings in shared memory, as before. The
  real-time threads (mix, generators, transmitters, rack modules) run in their own process. The supervisor never
  touches audio, except the byte tunnels of the page's own audio sockets.
- **Startup:** the supervisor binds the port first, then starts the children one after the other (the PID lock),
  each in about 20 ms. Each child plugs in only its own plugins. A child prints `WBS-RACK-READY <port>`, and the
  supervisor reads its catalogue.
- **Memory and CPU:** see the measurements in §9. The binary's code pages are shared between the processes.
- **Cost of a forwarded request:** one loopback HTTP exchange on a kept-alive connection. Each address keeps up to
  16 idle connections for 4 s.

### The audio loops

Each audio thread of the Tap does one pass after the other: follow the settings (`rewire`), then mix and write the
block that is due (`mix_block`). The loop around the two steps is shared: `wbs_rackio::block_loop`
(`SUB MODULE - core/utils/rackio/src/block_loop.rs`, XTM.WBSps.ca#301). A test drives the same two steps one pass at a
time with no thread, records the blocks (`recording_tests.rs`, compared byte for byte with a file) and proves with a
counting allocator that a warm pass allocates nothing, frees nothing and opens no file (`allocation_tests.rs`,
WardBeckSystems/WBSps.ca-Site-building-tools#64).

`run` gives the thread real-time priority; `run_at_ordinary_priority` leaves the priority that the thread has. Which
worker has which is as it was before the shared loop: no worker got real-time priority from the move.

| Worker (thread) | Code | Loop | Proof that a warm pass allocates nothing |
|---|---|---|---|
| ROUTER | `apps/router/src/worker.rs` | shared, real-time | `apps/router/src/allocation_tests.rs` |
| Rack modules (FILTERS, DYNAMICS, EFFECTS) | `apps/racks/src/worker.rs` | shared, real-time | `apps/racks/src/allocation_tests.rs` (not the M423 and CM-14 processing) |
| Recording player | `apps/recording-player/src/output.rs` | shared, real-time | `utils/recording-player/src/tests/allocation.rs` |
| FADERS | Faders `rust/src/worker.rs` | shared, real-time | `allocation_tests.rs` |
| STAGE, venues | ENGINE.PLACE `rust/stage/src/mix.rs`, `rust/venues/src/mix.rs` | shared, real-time | `allocation_tests.rs` of each |
| Paging Router | Paging-Router `rust/src/engine.rs` | shared, real-time | `allocation_tests.rs` |
| COMS matrix, COMS endpoints | COMS `rust/src/engine.rs`, `endpoint.rs` | shared, real-time | `matrix_tests.rs`, `endpoint_tests.rs` |
| Changeover | `apps/changeover/src/worker.rs` | shared, ordinary | `apps/changeover/src/allocation_tests.rs` |
| ROOM RESPONSE | `apps/room-response/src/worker.rs` | shared, ordinary | `apps/room-response/src/allocation_tests.rs` (not the start and the end of a take) |
| A566, CINEMA, CLD, Matrix Mixer, P160 | each `rust/src/worker.rs` | shared, ordinary | `allocation_tests.rs` of each |
| PreMix, PreMix radio | PreMix `rust/src/worker.rs`, `radio_worker.rs` | shared, ordinary | `allocation_tests.rs`, `radio_tests.rs` |
| SPROCKETS recorder | Sprockets `rust/src/engine.rs` | shared, ordinary | `engine_capture_tests.rs` (not the file work at a cut) |
| NDI transmitters, NDI receivers | NDI `rust/src/transmitters.rs`, `receivers.rs` | shared, ordinary | `transmitter_recording_tests.rs`, `receiver_tests.rs` (not the pass that makes a sender) |
| TELEPHONE | `apps/telephone/src/worker.rs` | shared, ordinary | **none**: see below |
| Transport stream receiver | `apps/transport-stream-receiver/src/worker.rs` | shared, ordinary | **none**: see below |
| AES67 transmitter (one thread each) | `apps/aes67/src/sender.rs` | **its own**, real-time | none |
| MICROCOM simulator mix | COMS `SUB MODULE - Microcom-Simulator/rust/src/audio.rs` | **its own**, real-time | none |

**The two loops that stay their own** (decided 2026-12-31, XTM.WBSps.ca#301):

- **The AES67 transmitter** is not a block mixer. It sends one packet each packet time (1 millisecond, 125 µs,
  1.088 milliseconds) on the media clock, from a queue with a pre-roll and a frame slip, as paced silence while its
  source gives none, and through GStreamer for its twin. The shared loop waits for the time that a pass asks for and
  knows nothing of a packet clock. To move it would be to build the sender again, with no gain for the listener.
- **The MICROCOM simulator** lives in its own repository (Microcom-Simulator, inside COMS). Its thread ends by itself
  when no venue has an output and starts with the next one; the shared loop runs until the Tap stops. It has no
  recorded blocks to compare a move with.

**The two workers on the shared loop that have no proof.** Both run at ordinary priority, and neither feeds a mix:

- **TELEPHONE** joins the 48 kilohertz flows to the 20 millisecond packets of a call through two queues of 40 to 120
  milliseconds. Its pass makes new buffers, reads its send sources with `Reader::read` and opens a missing source
  itself (once a second), and its insert chains run under the state lock.
- **The transport stream receiver** takes datagrams from the network and decodes them: each datagram and each decoded
  unit is new memory.

**What a warm pass may still do, by design:** allocate at a rare event that a person causes (an NDI sender or a
changeover source is made, a take of ROOM RESPONSE starts or ends), note the name of an input at a live-edge jump
(`wbs_rackio::dropouts`), and wait a short time for a lock that a request holds for a copy only. The log line of a
late pass or a jump is written by the thread `dropout-log`, not by the loop.

## 6. The supervisor

- It **owns the port** (`WBS_PORT`, default 8467), the guard, the CORS headers, the site files, the panel ports
  and the flow stream.
- It **starts** each process: `ward-beck-<name> <its args> --rack <name> --no-browser` (the hard link, §3), one at a time
  under one lock, with its PID aimed (§3), and with these variables:
  - `WBS_RACK_TOKEN`: the shared secret, 128 bits.
  - `WBS_RACK_SUPERVISOR`: its address.
  - `WBS_RACK_PARENT`: its pid.
  - `WBS_RINGS_LISTED=1` (§4) and `WBS_HTTP_WORKERS`: 2 for a worker process, 16 for the master, 8 for the others.
    The supervisor's own pool has at least 2 for each process and 32 more. Why: each call between processes holds a
    supervisor worker while it waits; a pool of 48 filled at the start and pages got 503.

  Stdin is a pipe (the life line). Stdout comes back line by line, marked `[rack]`.
- It **restarts** a process that stopped, after 0.5 s, 1 s, 2 s … up to 30 s. The wait resets after a run of 60 s.
  Each stop is logged, for example `rack mixers: stopped (signal 9) after 26.1 s; start again in 0.5 s`.
- It **forwards** each request:
  1. First the owner that it learned for the path.
  2. Then the racks whose catalogue claims the path (`wbs_plugin::endpoints!()`), ranked: an exact path, then the
     longest prefix, then a plugin whose name is in the path, then the plan order.
  3. Then the other racks.

  A rack answers `X-WBS-Unrouted` when none of its plugins owns the path. The supervisor then asks the next rack.

  Why: the catalogues come from the source code. They miss routes (`/api/mxl/flow/<id>/levels`) and claim routes
  that are not theirs (the browser's catalogue names `/api/router`). While the first owner starts for the first time,
  the request waits for it up to 20 s (75 processes start at once). If it is down after a stop, the answer is 503.
- It **shows** `GET /api/processes`. For each process: name, exe (`ward-beck-<name>`), comm, pid, `pid_slot`, port,
  uptime, restarts, last exit, plugins, worker, CPU %, RSS and threads; the supervisor the same; `births`: the ring
  asks since the start (asks, flows, the most for one flow in 2 s, the ten most asked). In `one` mode it
  shows the one process. CM444 COMPUTER lists them (Computer.WBSps.ca: the SPREAD becomes PROCESSES).
- It **stops** everything on SIGTERM / SIGINT / `POST /api/abandon`:
  1. SIGTERM to each child. The `patchbay` child removes its sinks.
  2. The children's stdin closes.
  3. After 5 s, any child that still runs is killed.

  A child also stops alone:
  - Linux sends it SIGTERM when the supervisor dies (`PR_SET_PDEATHSIG`).
  - On every OS, its stdin ends.
  - A child that has lost its parent sends stdout to /dev/null first. Why: a print to the dead pipe would panic and
    leave the child running.
- A child listens **only on 127.0.0.1, on a random port**, and refuses any request without the secret (403). The
  guard stays at the supervisor.

### The internal API

`/__rack/…` exists only with the `X-WBS-Rack-Token` secret. Without it, the supervisor answers 404 and a rack
answers 403. The full lists are in `forward.rs::internal` (supervisor) and `child.rs::internal` (rack).

## 7. The rolling upgrade

User, 2026-12-13: "when the installation of the new tap happens, each process should be replaced one at a time".
Code: `host/src/racks/roll.rs`. Test: `host/tests/racks.rs` `rolling_upgrade_one_at_a_time`.

- **Start.** `install.sh` puts the new binary in as `ward-beck-audio-tap.new`, gives it its capabilities, and renames
  it over the old one (a new file, so every running process keeps its own). When a split Tap answers on the port, the
  installer does not stop the service: it sends `POST /api/processes/upgrade` (loopback only) and follows the roll;
  if the roll fails, it restarts the service. SIGHUP to the supervisor also starts a roll (a child ignores SIGHUP). The
  supervisor also watches the binary: a new file that has not changed for 5 s starts a roll (`WBS_ROLL_WATCH=0` turns
  the watch off). Why: the installer, a person and a copy by hand all lead to the same upgrade.
- **Order.** The plan backwards: the lines, panels and turrets first, the plugins, then the engine (the audio core)
  last of the children, then the supervisor. Why: the leaves go first, so a broken binary shows on a small part.
- **A step, overlap.** The new process of the slot starts (a new hard link to the new file), and becomes ready beside
  the old one. Then it takes the routes in the table, and 1 s later the old one stops (SIGTERM, a kill after 5 s;
  this is not counted as a restart). Why: the requests never wait.
- **A step, stop first** (racks.toml `stop_first`: engine, patchbay, hardware, discovery, bluetooth, streamdeck, midi,
  rpc, osc, is07, is12, st2138, snmp, ember, mos, meter-sacn, lighting). The old process stops, then the new one starts. Requests to it wait for it
  (up to 20 s, forward.rs `starting`). Why: each holds what only one process can hold at a time: a fixed port, the
  MXL rings and AES67 transmitters, the PipeWire sinks, a USB device, the Bluetooth adapter or an sACN (streaming
  Architecture for Control Networks) stream, which the old process ends before the new one starts it (Tap #120).
- **The flows.** For that moment two processes write the same flows. A flow belongs to one Tap (its flow_def.json
  names the writer and the supervisor), so the new process takes them from the old one; another Tap is refused
  (utils/mxl/src/claim.rs). A process that crashed holds nothing.
- **Failure.** When the new process stops, or is not ready in 60 s, it stops; the old one keeps running (a stop-first
  process stays under the restarts), and the roll stops there. The log says why, and `/api/processes` `roll.state`
  is `failed at <name>: …`. The watch does not try that file again. Why: a broken binary must not take the Tap down.
- **The supervisor last, in place.** Its accept thread stops taking connections (they wait in the socket's queue),
  the answers in flight end (max. 3 s), and it runs the new binary with exec: the same PID (systemd keeps tracking it),
  the same listening socket (`WBS_LISTEN_FD`), and each child handed over with its pid, port, life line and stdout
  (`WBS_ADOPT`), the shared secret, the PID generation and the roll's log. The children go on. Why: the port 8467 never
  closes; the test asks two APIs every 100 ms through the whole roll and every answer must come.
- **PIDs.** Each roll is the next generation: the new process of slot n aims at 444000 + 200 × gen + n (444201 … in
  the first roll, back to 444001 after five). Why: the old process still holds its PID while its new one starts.
- **What shows.** `GET /api/processes`: `version` and `binary` (the file's inode) of each process and of the
  supervisor, `rolling` while a stop-first process is replaced, and `roll`: `state`, `why`, `gen`, `current` (name,
  old and new pid), `left`, and `steps` (each with its mode, pids, start, end, ok, note). The log has one `roll` line
  for each step.
- **Not covered.** A change in the service file (its environment) needs `systemctl --user restart`. One-process mode
  (`one`) restarts as before. Windows and macOS: not yet (no exec hand-over).

## 8. Windows and macOS

- The code compiles there. `libc` is used only under `cfg(unix)`, `prctl` only under `cfg(target_os = "linux")`,
  and `/proc` only on Linux (`procstat.rs` gives null values elsewhere).
- `racks` is not proven on that OS. Set `WBS_PROCESSES=racks` to try it.
- Windows has no SIGTERM to a child. A child stops when its stdin ends (the life line), or when it is killed after
  5 s.
- Shared memory: the MXL root is `<temp>/mxl` there (`wbs_common::shm_base`). The shared-memory finder walks it in
  the same way.

## 9. Measured (Linux, release build, scratch config, 2026-12-13)

The script (scratch copy, kept in the session notes) started each mode on a scratch port, waited until every
process was up plus 30 s, read /proc for 20 s at idle (PSS from smaps_rollup, CPU from the ticks of every process of
the group), then polled five APIs of five processes (faders, router, carts, coms, timer) every 250 ms for 20 s. The
machine was shared and loaded (load 40-110 on 12 cores), so the CPU numbers are rough.

| Mode | Processes | Threads | RSS sum | PSS sum | CPU idle | CPU while polled |
|---|---|---|---|---|---|---|
| `one` | 1 (+3 helpers) | 239 | 987 MB | 647 MB | 9 % | 63 % |
| `racks`, 12 racks (the first split, rings made at start) | 13 (+3) | 447 | 1585 MB | 1320 MB | 15 % | 116 % |
| `racks`, 75 processes (this split, rings on want) | 76 (+3) | 1362 | 1919 MB | 1247 MB | 9 % | 111 % |

PSS is the fair number: the binary's code is shared, and PSS splits it between the processes. The fine split costs
about 1.9 × the PSS of `one` (the target was about 1.2 ×; the user, 2026-12-13: "300 plus go for it", "I dont
care"). Each process has its own heap, HTTP pool and plugin state: about 8 MB PSS and 17 threads each. It costs less
than the 12-rack split, because rings are born on want again. The CPU at idle is the same as `one`; a polled request
costs about 2 × because it crosses the supervisor.

**One reading for each release** (#38). `python3 linux/tap-idle-reading.py` reads the running Tap from /proc and sends
it nothing. Record it on a quiet installed machine, nothing routed and no page open.

**What rests with nothing routed** (#38). A place runs with a position source, TALK, or a reader of its flows in the
last 10 seconds: each reader of a Ward-Beck ring touches `read.stamp` beside it (`wbs_mxl` readers.rs), and a look
inside `facts_only` (monitors, lists) leaves none. A rack module whose source is not there has no thread; one watcher
looks each second. An NDI receiver is made only with a source or a configured NDI Discovery Server.

## 10. What is left

- **Instance splits** of the DAs, PL400 players, P160 pods, IFBs and MICROCOM venues (§2).
- **The client summary** (`wbs_log::clients_json`) of a child sees only the supervisor. The supervisor has the true
  client list.
- **`racks` mode on Windows and macOS:** test it (no hard-link names or PID aim there), then change the default.

## A second start

One Tap runs for each user and port (`host/src/instance.rs`, Linux; on Windows and macOS a second start fails at its
bind). A second start on the same port **never runs a second copy of a module** and, unless a person confirms, **never
stops or restarts one that runs**.

| The Tap that runs | What the new start does |
|---|---|
| The same version (the same build) | Joins it: stays running as a follower (`wb-joined` in a process list), starts nothing, binds nothing, opens the browser when asked |
| Another version | Joins it and waits. Lists the processes that stay on the old version and why. Takes over when that Tap goes away |
| Another version, and the new start has `--take-over` | A split Tap that starts from the same program path hands its processes over one at a time, port open; else the old Tap stops and the new one starts |
| A dry run against a live one, same version | Joins, adds nothing |
| A dry run against a live one, another version | Exits 1, stops nothing |
| Not a Ward-Beck Tap of this user | Exits 1, stops nothing |

**The follower.** Stopping it stops only it. When the joined Tap goes away, it starts itself again as the Tap, with its
own settings, but never with a wider guard than the Tap it joined (a dry run stays dry, a loopback bind stays loopback,
a stricter profile stays). After an ABANDON from the page it ends too (exit 75). The systemd service can be the
follower: no restart loop. A version before this rule does not record an ABANDON, so a follower takes over after one.

**Merging the same version.** Each setting of the follower that differs is printed and logged.

| Setting | Rule |
|---|---|
| Modules that the follower names (`WBS_MODULES`, `"modules"` of its `tap.json`) | Added: their processes start beside the others, nothing restarts. They stay until the Tap restarts, also when the follower goes |
| No modules named (the default, everything) | Adds nothing |
| `all` named | Not added; name the modules |
| Modules, the running Tap is one process | Not added (it would restart all of it) |
| Profile, bind address, site, process mode, configuration file, shared memory folder | The running value stays |
| Dry run | The running value stays; nothing is added either |
| Ports and listeners | The running ones; an added module opens its own under the running profile and bind |

An added module's page views appear in the XTM after the next restart or rolling upgrade, and protocol processes that
already listed all plugins list the new one after their own restart.

**What is not interruption-free.** Nothing can yet prove that a module is idle, so every running one counts as live.
A confirmed hand-over starts each new process before the old one stops, except the processes of `stop_first`
(`host/racks.toml`: the engine, the sinks, the devices, the fixed ports): their sound or service drops while they
change. A hand-over that cannot go process by process restarts everything. An install (`linux/install.sh`, or a new
file at the running program's path) still rolls a running Tap by itself: that is the install, not a second start.

A process is stopped only when its user, command name and command line say that it is a Ward-Beck Tap (or a program
that this Tap started). A test Tap has its own port, so it never sees the live Tap. The lock file
`$XDG_RUNTIME_DIR/ward-beck-audio-tap/instance-<port>.lock` names the Tap, the secret that a join gives and the
processes; the next start stops a process that outlived its Tap. A version before this rule has no lock file and no
`GET /api/instance`: it is found by `GET /api/processes` and counts as another version.
