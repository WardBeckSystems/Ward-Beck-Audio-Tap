# One process per rack

The Tap runs as a **supervisor** and **one child process for each rack**. A crash or an overload stays in its rack.

User, 2026-12-13: "i want to make sure the ward beck audio tap is multiple process IDs now". The user chose
"One process per rack".

Code: `host/src/racks/` (one job per file, see `mod.rs`). Plan: `host/racks.toml`. Test: `host/tests/racks.rs`.

## 1. The modes

| `WBS_PROCESSES` | What runs | Default on |
|---|---|---|
| `racks` | The supervisor on the port, plus one child of the same binary for each rack (`--rack <name>`) | — (set it to try) |
| `one` | The whole Tap in one process, as before | every OS |

`--check`, `--abandon` and `--teardown` always run as `one`.

Why `one` is the default (user, 2026-12-13: "One process now"): `racks` creates every ring at start
(`WBS_RINGS_EAGER`) and so costs about twice the memory and CPU of `one` (§6). Make `racks` the Linux default when
rings on demand across racks (a reader asks the writer's rack to create the ring) brings it back to the cost of `one`.

Why `one` is still there:

- Windows and macOS are not tested in `racks` mode yet. The code compiles there, and nothing in it is Linux-only
  except `PR_SET_PDEATHSIG` and `/proc` (see §7).
- It is the fallback when the split causes a problem in the field: set `WBS_PROCESSES=one` and restart.
- The unit tests and `--check` need all plugins in one process.

## 2. The racks

`host/racks.toml` gives each plugin crate to a rack. `build.rs` reads the file. `plug_all()` plugs only the plugins of
the process's rack. A crate that no rack names goes into the first rack (`core`).

Why a file beside `Cargo.toml`: a module goes in or out in one place, and the host source still names no plugin
(`host/tests/modular.rs` also checks `host/src/racks/*.rs`).

| Rack | Plugins | Why together |
|---|---|---|
| core | mxl, mxl-sdk, patchbay, receivers, inserts, router, hardware, headphones, aoip, ipmxl, aes67, ntp, nmos, cbc, pipeline, discovery, listen, setup, watermark, bpm | These plugins call each other's services with audio: `read_planar`, `flow_pcm`, inserts processed in place, GStreamer pipes. They make these calls many times each second. |
| processing | racks (FILTERS / COMPRESSOR), premix, cld | PROCESSING + EFFECTS |
| autofader | pods (P160) | AUTOFADER |
| mixers | faders, a566 | MIXERS |
| placement | stage, venues | PLACEMENT |
| intercom | coms, microcom | INTERCOM |
| timing | ltc, timer, sprockets | TIMING |
| carts | carts | TONES ▸ CARTS |
| io | browser, bluetooth, ndi | the page's audio in and out, the room's |
| streams | dist, anc | DISTRIBUTION + ANC |
| control (master) | statebase, logic, streamdeck, midi, rpc, is04, is05, is07, is12, bcp008, st2138, snmp, ember + the parameter registry, its change log, `/api/plugins` | All of them read the parameter registry and the tally store (`utils/tally`) in memory. |
| system | computer, diagnostics (+ `/api/log`), mxl-explorer, siteupdate | non-audio |

That is 12 racks and 13 processes, including the supervisor.

## 3. The couplings in memory, and how each one is solved

| Coupling | Where | Solution | Why |
|---|---|---|---|
| Services with audio or pipes (`Mxl::read_planar`, `flow_pcm`, `Inserts::process`, `Ipmxl` pipes, `Receivers::pcm`) | services.rs | The provider and its users are in the same rack (`core`). | An audio copy through IPC would add latency and CPU. |
| JSON services used from other racks (`Aes67`, `Ntp`, `Router`, `Discovery`, `Aoip`, `Patchbay`, `Receivers` without PCM) | LTC, SPROCKETS, DAs, ANC, BCP-008, diagnostics | `racks/proxy.rs`: a stand-in fills each slot that no plugin of the rack fills. It calls `POST /__rack/svc {svc, m, a}` → the supervisor → the provider's rack → `{r}`. Values that a loop asks for often are cached for 0.1–2 s. | The plugins do not change. The calls are few and small. |
| `Mxl` reads from other racks (IS-07 SIG, BCP-008, `wbs_rackio::Reader`) | services.rs, utils/mxl `Locate` | `racks/shm.rs`: a finder (`wbs_mxl::Locate`) and the stand-in `Mxl` read the ring of each flow in `/dev/shm/mxl` directly. The `ExtFlow` layout: the `data` head index and the planar `channels` ring. | The audio is already in shared memory, so there is no copy and no extra hop. |
| `route_get` / `route_post` to a plugin of another rack | LOGIC, COMS, faders, MIDI, Ember+, IS-12, ST 2138, IS-05, BCP-008, undo | `wbs_plugin::process::provide_remote`: when no plugin of the process answers, the registry asks the hook. The hook calls `POST /__rack/route` → the supervisor resolves the owner (§5) → `/__rack/call` in that rack. The answer comes back as `Ok(Reply)`, `Err(text)` (X-WBS-Error) or `None` (UNROUTED). | Same semantics as the registry walk in one process. |
| `plugins()` enumerations (IS-12, Ember+, ST 2138, SNMP, BCP-008, `/api/plugins`, `params::read`) | control rack | `racks/remote.rs` `master_sync`: the master registers a **stand-in plugin** for each plugin of another rack. It has the plugin's name and endpoints. Its `get`/`post` go to that plugin, and its `devices()` are read live. | The protocol plugins see every plugin, as before. |
| Parameter registry (`params::declare` in each module's `plug()`) | plugin/params.rs | The registry and its reader thread run only in the master (`drop_builtins` elsewhere). The master reads each rack's declarations: `GET /__rack/params?from=n`, using `Param::from_json`. The list only grows. The reader reads values through the stand-ins. | One registry, one revision counter, and one change log for the whole Tap. |
| Change log (REWINDLE) attribution | params.rs `touched`, rewindle | After a page POST, or a POST that a plugin sends to another rack, the supervisor sends `POST /__rack/touched {path, client}` to the master. | Ctrl+Z undoes only this client's changes. Without this message, a change made in another rack would be logged as made by "tap". |
| Statebase + `record_state` | Statebase | Statebase is in the master rack, with the change log. | `record_state` writes the change log in memory. |
| Tally store (`utils/tally`) | IS-07, SNMP | Both are in the master rack. | The store is a static in one process. |
| Signal path (`path::hop`, `chain`, `upstream`) | AES67 SDP, signal map, COMS, NDI | `provide_remote_hop`: the hook asks `/__rack/hop`. The supervisor asks the other racks' `path::local_hop`. Remembered for 2 s. Uses `Hop::json` / `Hop::from_json`. | The SDP path walks across all racks. |
| Registered flows (`wbs_mxl::register_flow`) | rack modules (PL400 players, fader and COMS outputs, LTC timers …) | Each rack registers its own flows. The engine lists the Ward-Beck rings of the home domain folder that other racks write (`flow_ids`), and reads them as `wbs_mxl::ExtFlow::native` (ring.header + ring.data, by `external_flow`, the levels and shm.rs). | The registry is a static in one process. The ring is shared, so the AES67 transmitter of a PL400 player reads it with no copy. |
| Rings on want (XTM.WBSps.ca#62) | wbs_mxl birth.rs | In `racks` mode the supervisor sets `WBS_RINGS_EAGER=1` for its racks (unless it is set): each flow has its files from the start. | A flow is born at its first want, and the want is in the reader's process. A reader in another rack would wait for files that never come. |
| Expose headers of a plugin (`/pcm`: X-Cursor, X-Frames) | apps/mxl | The supervisor keeps the rack's `Access-Control-Expose-Headers` and adds its own CORS. | The page reads these headers; without them the XTM meters get no audio. |
| Demand gate (`wbs_common::demand`) | all | The pulse: each 1 s the supervisor sends `want` to each rack when a page asked in the last 1.5 s or when any rack holds the Tap awake. It sends `checkin` when a page checked in. Each rack answers `{held}` (`demand::held_by`). | In one process, a transmitter that is on kept the whole Tap awake. Now it keeps every rack awake, for example the PL400 player that it sends. |
| Profile / TEST MODE (`wbs_common::profile`) | setup | After `POST /api/profile`, the supervisor sends the body to every rack: `/__rack/profile` → `set_unsaved` / `set_test_mode_unsaved`. | The profile is one state for the whole Tap. |
| Log tail (`/api/log`, `recent_problems`) | diagnostics | Every process appends to the one `tap.log`. In a rack, `wbs_log::follow_file` fills the tail from the file, and rotation follows the shared file size. | `/api/log` shows the lines of all racks, in the order of the file. |
| Meter stream (`/api/stream/meters`) | host stream.rs | A byte tunnel to the rack that provides `patchbay`. | The stream is built from the patchbay and the MXL master. |
| Flow stream (`/api/stream/flow`, `want`, `stats`) | host stream.rs | Stays in the supervisor. Each wanted GET is forwarded. | One stream for each page. It merges the answers of all racks. |
| Ingest / egress WebSockets | browser | A byte tunnel to the owner. | The audio of the page goes byte for byte, without a parse in the supervisor. |
| `wbs_common::state_lock` | all | One lock for each process. | The lock protects in-process state only. |

What is not crossed: `services::Cbc` (an HTTP helper), `Hardware`, `Headphones`, `Nmos`, `Pipeline`, `MxlSdk`,
`Ipmxl`, `Inserts`. Their users are all in `core`. In another rack their slot keeps the inert default.

## 4. Startup cost, memory, the audio path

- **Audio:** no extra copy. Audio between racks goes through the MXL rings in shared memory, as before. The
  real-time threads (mix, generators, transmitters, rack modules) run in their own rack. The supervisor never
  touches audio, except the byte tunnels of the page's own audio sockets.
- **Startup:** the supervisor binds the port first, then starts the 12 children in parallel. Each child plugs in
  only its own plugins. A child prints `WBS-RACK-READY <port>`, and the supervisor reads its catalogue. Until then,
  its routes answer 503 with `Retry-After: 2`.
- **Memory and CPU:** see the measurements in §8. The binary's code pages are shared between the processes. Each
  rack has its own heap and its own HTTP pool (12 workers, `WBS_HTTP_WORKERS`).
- **Cost of a forwarded request:** one loopback HTTP exchange on a kept-alive connection. Each address keeps up to
  16 idle connections for 4 s.

## 5. The supervisor

- It **owns the port** (`WBS_PORT`, default 8467), the guard, the CORS headers, the site files, the panel ports
  and the flow stream.
- It **starts** each rack: `ward-beck-audio-tap <its args> --rack <name> --no-browser`, with these variables:
  - `WBS_RACK_TOKEN`: the shared secret, 128 bits.
  - `WBS_RACK_SUPERVISOR`: its address.
  - `WBS_RACK_PARENT`: its pid.

  Stdin is a pipe (the life line). Stdout comes back line by line, marked `[rack]`.
- It **restarts** a rack that stopped, after 0.5 s, 1 s, 2 s … up to 30 s. The wait resets after a run of 60 s.
  Each stop is logged, for example `rack mixers: stopped (signal 9) after 26.1 s; start again in 0.5 s`.
- It **forwards** each request:
  1. First the owner that it learned for the path.
  2. Then the racks whose catalogue claims the path (`wbs_plugin::endpoints!()`), ranked: an exact path, then the
     longest prefix, then a plugin whose name is in the path, then the plan order.
  3. Then the other racks.

  A rack answers `X-WBS-Unrouted` when none of its plugins owns the path. The supervisor then asks the next rack.

  Why: the catalogues come from the source code. They miss routes (`/api/mxl/flow/<id>/levels`) and claim routes
  that are not theirs (the browser's catalogue names `/api/router`). If the first owner is down, the answer is 503.
- It **shows** `GET /api/processes`. For each rack: pid, port, uptime, restarts, last exit, plugins, CPU %, RSS and
  threads. In `one` mode it shows the one process. This is the data for CM444 COMPUTER.
- It **stops** everything on SIGTERM / SIGINT / `POST /api/abandon`:
  1. SIGTERM to each child. The `core` child removes its sinks.
  2. The children's stdin closes.
  3. After 5 s, any child that still runs is killed.

  A child also stops alone:
  - Linux sends it SIGTERM when the supervisor dies (`PR_SET_PDEATHSIG`).
  - On every OS, its stdin ends.
  - A child that has lost its parent sends stdout to /dev/null first. Why: a print to the dead pipe would panic and
    leave the child running.
- A child listens **only on 127.0.0.1, on a random port**, and refuses any request without the secret (403). The
  guard stays at the supervisor.

## 6. The internal API

`/__rack/…` exists only with the `X-WBS-Rack-Token` secret. Without it, the supervisor answers 404 and a rack
answers 403. The full lists are in `forward.rs::internal` (supervisor) and `child.rs::internal` (rack).

## 7. Windows and macOS

- The code compiles there. `libc` is used only under `cfg(unix)`, `prctl` only under `cfg(target_os = "linux")`,
  and `/proc` only on Linux (`procstat.rs` gives null values elsewhere).
- `racks` is not proven on that OS. Set `WBS_PROCESSES=racks` to try it.
- Windows has no SIGTERM to a child. A child stops when its stdin ends (the life line), or when it is killed after
  5 s.
- Shared memory: the MXL root is `<temp>/mxl` there (`wbs_common::shm_base`). The shared-memory finder walks it in
  the same way.

## 8. Measured (Linux, release build, scratch config, 2026-12-13)

The script started each mode on a scratch port, waited 20 s, read /proc for 20 s at idle, then polled five APIs of
five racks every 250 ms for 20 s.

| Mode | Processes | Threads | RSS sum | PSS sum | CPU idle | CPU while polled |
|---|---|---|---|---|---|---|
| `one` | 1 | 213 | 991 MB | 715 MB | 13 % | 113 % |
| `racks`, rings on want (before `WBS_RINGS_EAGER=1`) | 13 | 429 | 523 MB | 448 MB | 7 % | 63 % |
| `racks`, every ring at start (as committed) | 13 | 433 | 1693 MB | 1454 MB | 25 % | 175 % |

The split itself costs little: about 20 MB and 18 threads for each rack. Most of the extra cost comes from the rings
that are made at start. Each flow of each rack has its ring in /dev/shm, and its writer writes it. See §9.

## 9. What is left

- **CM444 COMPUTER face:** show `GET /api/processes` (CPU / RSS of each rack). The Computer module reads only its own
  process now (`/proc/self`). This change is in the Computer.WBSps.ca repo.
- **The client summary** (`wbs_log::clients_json`) of a rack sees only the supervisor. The supervisor has the true
  client list.
- **`racks` mode on Windows and macOS:** test it, then change the default.
- **Rings on want across racks:** `racks` mode makes every ring at start (`WBS_RINGS_EAGER=1`), so it uses about two
  times the memory and CPU of `one` mode (§8). The fix: each rack writes the flow_def.json of an unborn flow (so the
  others can list it), and a reader sends a want to the writer's rack (`/__rack/birth`). Then the rings are born on
  want again.
- **Cross-rack services without a stand-in** (`Cbc`, `Hardware`, `Headphones`, `Nmos`, `Pipeline`): add a stand-in
  when a plugin outside `core` needs one.
