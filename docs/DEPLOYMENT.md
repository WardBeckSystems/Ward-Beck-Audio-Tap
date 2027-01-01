<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# Deploying the Ward-Beck Audio Tap

The Tap (`ward-beck-audio-tap`, HTTP on `127.0.0.1:8467`) drives the host's audio server, so where
it runs decides what it can do. Start here, then read the document for your platform.

| Platform | Status | How | Document |
|---|---|---|---|
| Linux, Docker | **Ready** | `docker compose up -d` (image `ghcr.io/wardbecksystems/ward-beck-audio-tap`) | [deploy/linux-docker.md](deploy/linux-docker.md) |
| Linux, native | Works today, packaging planned | `install.sh` + systemd user service; `.deb`/`.rpm`/static binaries proposed | [deploy/linux-native.md](deploy/linux-native.md) |
| Windows, WSL2 / Docker | Possible, untested on hardware | Linux build in WSL2 with mirrored networking, audio through WSLg | [deploy/windows-deploy.md](deploy/windows-deploy.md) |
| Windows, native | Preview (system audio written, not yet tested) | DOS release: one `.bat`, no installation ([dos/README.md](../dos/README.md)) | [deploy/windows-native.md](deploy/windows-native.md) |
| macOS, native | Preview (system audio written, not yet tested) | `install.sh` + a LaunchAgent ([macos/README.md](../macos/README.md)) | [macos/README.md](../macos/README.md) |

## Linux

- **Docker (ready).** The image builds (130 MB, non-root, amd64 + arm64 via CI) and passed a
  dry-run smoke test. It needs host networking, the user's PipeWire/Pulse sockets, `/dev/shm/mxl`,
  the system D-Bus and `/dev/snd`. `.github/workflows/docker.yml` publishes to GHCR on `main` and
  `v*` tags; make the package public after the first push so `docker compose pull` works.
- **Native.** Ship static musl binaries (x86_64, aarch64) as a tarball, `.deb`, `.rpm` and AUR.
  Flatpak, Snap and AppImage are rejected (sandboxes block module loading, `/dev/shm` and PTP).
  Keep the systemd **user** service, opt-in per user. About two weeks of work.
- **Fix before a wide release** (from the native audit):
  1. Bind the port *before* rewiring audio, so a second instance cannot re-route the first.
  2. Harden HTTP: origin allow-list, JSON content-type and Host checks (any web page can POST today).
  3. Reset All treats children of `systemd --user` as orphans and kills other apps' audio helpers.
  4. The unit file: add `--no-browser` and an `ExecStopPost` that runs `--abandon` so a crash never leaves the desktop silent.

## Windows

- **Today: WSL2.** Run the Linux build in WSL2 (Windows 11, `networkingMode=mirrored` for multicast)
  or Docker Engine inside the WSL distro. WSLg's PulseAudio (`PULSE_SERVER=unix:/mnt/wslg/PulseServer`)
  reaches the Windows speakers. Windows apps' audio is **not** visible to it on its own: making a
  VB-CABLE the Windows default playback and recording device brings desktop audio back in as the
  WSLg microphone. Docker Desktop's host networking does not pass multicast, so AoIP discovery is lost
  there. Windows containers have no audio and are not an option.
- **Native: the DOS release (preview).** The Tap is built and tested for Windows x64 by
  `.github/workflows/release.yml` (the test results there do not stop a build yet). One `.bat`, no
  installation ([dos/README.md](../dos/README.md)). Metering the computer's own sound (WASAPI
  loopback, no driver) is written but not yet tested on a computer with sound. Virtual buses are not
  built: they need a driver (VB-CABLE / VAC, or our own signed SYSVAD-based driver).
- **Research and port plan** (written before the port):
  [deploy/windows-native.md](deploy/windows-native.md).
- **Packaging:** not a Windows service (session 0 has no user audio). The download is not yet
  code-signed; EV certificates no longer bypass SmartScreen.

## Browser access (both OSes)

Chrome 142+ and Edge ask the user once before `https://xtm.wbsps.ca` may reach the Tap on the
loopback address. The Tap's CORS headers already allow it. XTM should make its first request from a
button click and use `http://127.0.0.1:8467` (in WSL2 only IPv4 loopback reaches Windows). IT can
pre-approve the site with the `LoopbackNetworkAllowedForUrls` policy.

## Install profiles, the site and TEST MODE

Three settings decide what a Tap does beyond the audio of its own computer. Each is set by the installer, kept in
`tap.json`, and can be changed while the Tap runs. The full reference (every gate, every port) is
[INSTALL-PROFILES.md](INSTALL-PROFILES.md); the pages below link to it and do not copy it.

- **Profile** ([INSTALL-PROFILES.md §2](INSTALL-PROFILES.md#2-install-profiles)): what the Tap may do on the network.

  | Profile | Receives | Transmits | Announces | Binds | Firewall (Linux) |
  |---|---|---|---|---|---|
  | `listen` | yes | no | no | `WBS_BIND` | <!-- ports:listen -->UDP 319, 320, 5353, 9875 and RTP multicast 5004-65535<!-- /ports:listen --> |
  | `local` | no (joins no multicast group) | no | no | `127.0.0.1` (forced) | nothing |
  | `full` | yes | yes | yes | `WBS_BIND` | <!-- ports:full -->Listen + TCP 9000, 9010, 9011, 9012, 9013, 9014, 9015, 9016, 9017, 9018, 10540-10543; UDP 9017; UDP 161 with SNMP<!-- /ports:full --> |
  | `lab` (Linux) | yes | yes | yes | `WBS_BIND` | <!-- ports:lab -->Full + TCP 3000, 5000, 8010, 8011<!-- /ports:lab --> |

  The installer asks on each new install (no default); an upgrade keeps the file. `GET /api/profile` gives the
  profile, its gates and where it came from; `POST /api/profile {"profile": "listen"}` (from this computer only)
  switches it at once and saves it. A transmitter the profile refuses answers 409 `{"refused": …}`. Only the bind
  address and the firewall need the installer again.
- **The site ("Tap with benefits")** ([INSTALL-PROFILES.md §1](INSTALL-PROFILES.md#1-tap-with-benefits-one-binary-two-installs)):
  each OS ships twice, `ward-beck-audio-tap-<os>` (the Tap alone) and `ward-beck-audio-tap-<os>-site` (the Tap and the
  XTM in `site/`). With a site, `http://localhost:8467/` is the XTM, served from disk with no network, and the Tap's
  own page moves to `/tap`. Without one, `/` is the Tap page and `/tap` too. The Docker image has the same pair:
  `:latest` and `:site`. The site does not update itself yet (Ward-Beck-Audio-Tap#16).
- **TEST MODE** ([INSTALL-PROFILES.md §2 item 11](INSTALL-PROFILES.md#2-install-profiles)): one switch, in any profile,
  over the test transmitters (the AES67 transmitters of the ref tones, the Bit Spitter set, the batch, the arpeggio, the Shepard tones,
  the OT157 oscillator, the two 8-channel generators, the DISTRIBUTION outputs and Discovery's wrapped streams). Off (the default): none of them goes on the wire, at the
  start or later; their settings stay, and a key that would start one shows the yellow dot alarm "TEST MODE" (the
  API answers 409 `{"refused": "TEST MODE off"}`). On: they come back as they were left. The switch is the TEST MODE
  key in the XTM's SETTINGS (lit = on), or `POST /api/profile {"test_mode": true}`. The REF tones keep playing on this
  computer in both; only their transmitters are held. TEST MODE does not stop timecode and clock senders. The streams that
  the clocks, the scoreboard and the ANC (ancillary data) senders give to Discovery count as wrapped: their packets still
  go out, but Discovery does not announce them while it is off.
- **sACN** (the meters' lamps and LIGHTING, [SACN.md](SACN.md)) is a transmitter: it sends only in `full` and `lab`
  (`refused` in `/api/meter-sacn` and `/api/lighting` otherwise). It sends UDP 5568 **out** to 239.255.hi.lo (one
  group a universe, TTL 1) or one unicast address; it listens on nothing, so no firewall port is opened for it.
  Its settings: `meter-sacn.json` (on / off, universe, address, mode, scale, law, colours, unlit, level, priority,
  destination, interface, the meters, every flow, the universe limit, the CID), `meter-sacn-places.json` (the address of each meter bar) and `lighting.json` (floors, faders, scenes, cue, fade, master), beside the log.

### `tap.json`

| OS | File |
|---|---|
| Linux | `~/.config/ward-beck-audio-tap/tap.json` |
| macOS | `~/Library/Application Support/Ward-Beck Audio Tap/tap.json` |
| Windows | `%APPDATA%\Ward-Beck Audio Tap\tap.json` |

```json
{ "profile": "full", "test_mode": false, "site": null, "snmp": false, "overrides": { "announce": null, "transmit": null }, "adapters": {} }
```

The site self-update (Tap #16) keeps the user's choice in `"site_update": {"never": false, "later_until": 0, "channel": "latest"}`
(`channel`: `latest` or `nightly`).

`WBS_CONFIG` names another file. The uninstallers keep it unless `--purge` / `-Purge`.

### Network adapters and Wi-Fi

A **wireless adapter is local only** (Ward-Beck-Audio-Tap#183): the Tap joins no multicast group and sends no AES67,
SAP (Session Announcement Protocol), Bonjour, ancillary data, transport stream, sACN, Art-Net, tally or camera control on
it, in every profile. Multicast on Wi-Fi goes out at a low rate with no repeat, so one stereo stream can fill the air of a
room. The Tap page, the XTM, the sound cards, the router and MXL work on this computer as before. A wired adapter, a
virtual one (a bridge, a tunnel, a container) and one that the system does not tell (`unknown`) are used as before.

The log has a warning at the start, `GET /api/ports` lists the adapters ([PORT-DISCOVERY.md](PORT-DISCOVERY.md)), and each
sender that is held gives the reason as its error. A person changes it in `tap.json`, by the name of the adapter:

```json
{ "adapters": { "wlp2s0": { "policy": "full" }, "enp3s0": { "medium": "wireless" } } }
```

| Key | Values | Use |
|---|---|---|
| `policy` | `full`, `local_only` | Decides for this adapter, whatever it is. `full` on Wi-Fi: as the Tap was before. |
| `medium` | `wired`, `wireless`, `virtual`, `unknown` | Corrects the system: a Wi-Fi bridge, a travel router or a telephone on USB looks wired. |
| `budget` | `{"packets": 1200, "bytes": 400000}`, `"none"` | The most that one module may send by this adapter each second (the bytes with the IPv4 and UDP headers). `"none"`: no limit. |

- The adapter only narrows the profile: `full` opens nothing that the profile closes.
- **Send budget.** A wireless adapter that `policy: full` opens has a budget of 1,200 packets and 400,000 bytes each
  second for each module: one stereo AES67 stream with packets of 1 millisecond (1,000 packets, 328,000 bytes) and its
  announcements. These numbers are calculated, not measured on an access point. Other adapters have no budget unless
  `budget` gives one. What happens at the budget:
  - An AES67 transmitter that does not fit beside what the module sends already does not start, and its error says why.
  - An announcement or a lighting packet over the budget is dropped and counted.
  - A media stream that passes the budget, and a module that stays over it for five seconds, is stopped on that adapter:
    its senders give the reason as their error, the log and `adapter_warnings` of `GET /api/ports` name the adapter and
    the module, and it stays stopped until the Tap starts again or `budget` changes in `tap.json`.
  - `adapter_sends` of `GET /api/ports` shows the packets and bytes of each module on each adapter.
  - Not counted and not limited: what GStreamer sends (the ipMXL twin of a transmitter, which is asked at its start
    only), ancillary data, Codec Link and what the list below names.
- The senders follow a change of the file within a few seconds (ancillary data: at the next start). The listeners (AoIP,
  SAP, PTP, receivers) join at their start: restart the Tap.
- When the Tap's own address is on the Wi-Fi adapter and the audio network is on another one, set `WBS_MXL_IP` to the
  address of the audio network.
- **Not held:** the ports that a profile opens (they answer on every adapter, Wi-Fi too), NDI, WebRTC, telephone lines,
  Codec Link to one address, OSC, SNMP, ATEM switchers and web requests.

### Order of precedence

| Setting | Order (first wins) |
|---|---|
| Profile | `--profile` > `WBS_PROFILE` > `profile` in `tap.json` > `listen` |
| TEST MODE | `WBS_TEST_MODE` > `test_mode` in `tap.json` > off |
| Site | `--site <dir>` (`--site off`: none) > `WBS_SITE` > `WBS_XTM_DIR` > `site` in `tap.json` > `site/` or `xtm/` beside the binary > `site/` in the data folder |
| A network adapter | `adapters.<name>` in `tap.json` > `local_only` when it is wireless, else `full` |
| SNMP | `WBS_SNMP` > `snmp` in `tap.json` > not installed |
| Spectrolith | `WBS_SPECTROLITH` > `spectrolith` in `tap.json` > not installed |

### Command line

| Flag | Meaning |
|---|---|
| `--profile listen\|local\|full\|lab` | The install profile (see above). |
| `--site <dir>` / `--site off` | The XTM that the port serves, or none. |
| `--no-browser` (`--headless`, `--daemon`) | Opens no browser at the start. The installers' services use it. |
| `--keep` | Runs the Tap as a child and starts it again 3 s after every exit, at most 5 starts in 60 s, but not after an ABANDON (exit 75). For a Windows task or another starter; the DOS release does not use it, and on Linux systemd has the same rule. |
| `--local` (`--local-only`, `--telemetry`) | Opens `http://127.0.0.1:<port>` instead of `WBS_LAUNCH_URL`. Not the `local` profile. |
| `--check` (`--test`, `--self-test`) | Checks the build and the audio system, then stops. |
| `--abandon` (`--teardown`, `--stop`) | Removes every Ward-Beck sink and route, gives the sound back to the speakers, then stops. |

The installers take `--profile`, `--site` / `--no-site` and `--snmp` / `--no-snmp` (the Windows DOS release has no installer);
see each OS's README. They print one list
of everything they will change and ask once; `--yes` accepts it with no question (SNMP and chrony stay off), `--without NAME,NAME` / `--with NAME`
change its lines, and `tap.json` keeps the lines left out (`"left_out"`). The Linux installer also takes `--spectrolith` /
`--no-spectrolith` (the analysis worker on the GPU, [GPU.md](GPU.md) §5.6; off unless asked).

## Environment variables

Every `WBS_*` variable the code reads. `bash host/tests/env-vars-documented.sh` (in CI) fails when the code reads one
that this table does not name. A variable set in the environment wins over `tap.json` for its own item.

**The Tap**

| Variable | Default | Purpose |
|---|---|---|
| `WBS_PORT` | `8467` | The HTTP port. The plugins write it in their URLs. |
| `WBS_BIND` | `127.0.0.1` | Listen address. `0.0.0.0` only in a bridge-network container published as `127.0.0.1:8467:8467` (with `WBS_ALLOW_HOSTS=127.0.0.1,localhost`). The `local` profile forces `127.0.0.1`. A caller from another address must give `WBS_API_TOKEN`. |
| `WBS_API_TOKEN` | none | The secret that a caller from another address gives to the Tap port and the panel ports (`Authorization: Bearer <token>`, or HTTP Basic with the token as the password). Unset: only this computer is answered. Sent in clear text. |
| `WBS_CONTROL_PEERS` | not set | The other computers that can write on the control protocols. RPC, OSC, IS-12, IS-07, IS-05, ST 2138, Ember+, AES70 and MOS take a write only from this computer and from the listed addresses (`192.168.1.20,10.1.0.0/16`), and, on the HTTP protocols (RPC, IS-12, IS-07, IS-05, ST 2138, MOS WebSocket), from a caller with `WBS_API_TOKEN`. Not set: no other computer writes, so list each controller, the newsroom server (MOS closes the connection of a caller that is not allowed), and a Docker container that controls the Tap (`172.16.0.0/12`). `0.0.0.0/0,::/0` lets every address write. Reads are not changed. OSC on UDP trusts the sender address, which can be forged. SNMP refuses each write in all cases. |
| `WBS_PROFILE` | `listen` | The install profile: `listen`, `local`, `full` or `lab` (lab: Linux only, else `full`). |
| `WBS_PROCESSES` | `buckets` on Linux, `one` on Windows and macOS (docs/PROCESSES.md §1) | `buckets`: the split Tap, a supervisor on the port (`ward-beck-supervisor`) and one child process for each plugin, each turret, panel and line (`ward-beck-<name>`, host/racks.toml, docs/PROCESSES.md); `one`: the whole Tap in one process. |
| `WBS_PID_AIM` | on at port 8467 | `1` / `0`: whether the split Tap's children aim at the fixed PIDs 444nnn (docs/PROCESSES.md). Only the Tap on the house port aims, so a second Tap on its own `WBS_PORT` (the Self-Test) never takes the live Tap's PIDs (#65). |
| `WBS_RT` | (both) | Real-time priority of the 1 ms audio threads (`wbs_common::rt`, issue 34): unset = the direct SCHED_FIFO request, else rtkit for router / coms / microcom-mix / faders; `fifo` = the direct request only; `off` = no request. Needs an `rtprio` limit (the `pipewire` group or `@audio rtprio`); without it COMPUTER lists `tap-rt`. |
| `WBS_RACK_TOKEN` | made by the supervisor | Internal: the shared secret between the supervisor and its rack processes. Do not set it. |
| `WBS_RACK_SUPERVISOR` | set by the supervisor | Internal: the address a rack process calls the supervisor on. Do not set it. |
| `WBS_RACK_PARENT` | set by the supervisor | Internal: the supervisor's pid; a rack that sees another parent stops quietly. Do not set it. |
| `WBS_TAP_BINARY` | set by the supervisor | Internal: the installed binary, when the supervisor runs from its named link `ward-beck.processes/ward-beck-supervisor`; the children's links are made beside it. Do not set it. |
| `WBS_ROLL_WATCH` | `1` | `0` turns off the supervisor's watch of its binary: a new file that has not changed for 5 s starts a rolling upgrade of a split Tap (docs/PROCESSES.md §7). `POST /api/processes/upgrade` and SIGHUP still start one. |
| `WBS_LISTEN_FD` | — | Internal: the listening socket that the supervisor hands to its own new image at the end of a rolling upgrade (docs/PROCESSES.md §7). Never set it by hand. |
| `WBS_ADOPT` | — | Internal: the children (rack, pid, port, life line, stdout) that the supervisor's new image takes over after a rolling upgrade. Never set it by hand. |
| `WBS_ROLL_GEN` | — | Internal: the PID generation of the processes after a rolling upgrade (444000 + 100 × gen + slot). Never set it by hand. |
| `WBS_ROLL_LOG` | — | Internal: the log of the rolling upgrade, carried to the supervisor's new image for `/api/processes`. Never set it by hand. |
| `WBS_RINGS_LISTED` | `0` (`1` in each process of `buckets` mode) | `1`: an unborn MXL flow writes its `flow_def.json` (with `"unborn": true`) at once, without its ring, so a reader in another process lists it and asks its writer for the ring (`/__rack/birth`). Rings on want across the processes (docs/PROCESSES.md). |
| `WBS_CONFIG` | per OS (above) | The path of `tap.json`. A `cargo test` has its own (`<temp>/wbs-tests/<pid>/`). |
| `WBS_TEST_MODE` | `tap.json`, else off | `1` / `0`: TEST MODE on or off. |
| `WBS_SITE` | none | The folder of the XTM that the port serves (the site). |
| `WBS_XTM_DIR` | none | The old name of `WBS_SITE`. |
| `WBS_SITE_UPDATE_NOW` | the clock | Unix seconds: fakes the clock of the site self-update, to test "Later" (asks again the next day). |
| `WBS_LAUNCH_URL` | `https://ward-beck.ca` | The page opened at the start when there is no site. The panel ports fetch the XTM from it when no site is on disk (not in `local`). |
| `WBS_NO_BROWSER` | `0` | `1` opens no browser (as `--no-browser`). |
| `WBS_FOLLOWED` | not set | Set by a start that joined a running Tap when it takes over: it replaces nothing and opens no browser. Not for people to set. |
| `WBS_MODULES_ADDED` | not set | The modules that later starts added to the running Tap, carried across a rolling upgrade until the Tap restarts. Not for people to set. |
| `WBS_ALLOW_ORIGINS` | none | More web origins that may call the Tap (its port and the RPC port, `WBS_RPC_PORT`) write through its NMOS and ST 2138 ports, and open its IS-07 and IS-12 WebSockets, comma list (`https://studio.example,https://*.plant.example`). `null`, for a run of the AMWA test suite: a request with `Origin: null` may write through those ports (not the Tap port). |
| `WBS_ALLOW_HOSTS` | none | More `Host` names that the Tap answers (its port and the RPC port), comma list. |
| `WBS_PANEL_PORTS` | on at port 8467 | `0` opens none of the M7880 / M7886 panel ports (7881-7898); `1` opens them on another `WBS_PORT`. |
| `WBS_HTTP_WORKERS` | 4 × cores, 8 to 64 (a `buckets` supervisor: at least 2 for each process + 32; its children: 2 for a worker, 16 for the master, 8 for the others) | HTTP worker threads. In `buckets` mode each call between processes holds a supervisor worker while it waits (docs/PROCESSES.md §6). |
| `WBS_HTTP_STREAMS` | `64` | Open streams (meters, flows) at the same time. |
| `WBS_IDLE_SECS` | `20` | Seconds after the last request before the Tap sleeps; `0` never sleeps. |
| `WBS_HEAP_TRIM_MB` | `64` | Linux (glibc): when malloc holds this many MB of freed memory, the `heap-trim` thread gives it back to the OS (`malloc_trim`, each 10 s); `0` turns it off (Ward-Beck-Audio-Tap#20). |
| `WBS_CLIENT_TIMEOUT` | `12` | Safety stop: the test tone and Bit Spitter stop when no browser has checked in for this many seconds (`0` disables). Scripts keep a tone alive with `POST /api/heartbeat`. |
| `WBS_DRY_RUN` | `0` | `1` changes nothing in the live audio graph and announces nothing, for a second Tap beside a running one. |
| `WBS_MODULES` | `modules` of `tap.json`, else every module | The install choice: modules or buckets of linux/tap-modules.tsv, separated by commas; what is not named is not started (docs/INSTALL-PROFILES.md §2a). |
| `WBS_LAZY_RACKS` | `1` | `0` starts every worker process at the start, not when it is first wanted (docs/PROCESSES.md). |
| `WBS_TAP` | `127.0.0.1:8467` | The OBS Studio plugin: the address of the Tap that it asks for a stream. |
| `WBS_WHISPER` | none | Tests only: the speech model folder for the caption tests that run by hand. |
| `WBS_SPEECH` | none | Tests only: a 16 kHz mono WAV for the same tests. |
| `WBS_THREADS` | `4` | Tests only: the number of threads of the speech model in the timing test `how_fast`. |
| `WBS_LOG_FILE` | per OS | The log file. The saved settings of the modules (`*.json`) are beside it. A `cargo test` has its own. |
| `WBS_SHM_BASE` | `/dev/shm/mxl` (Linux), temp folder `mxl` (others) | The MXL ring root. Used only when private: a real folder of this user (or root) that others cannot write (made with mode 0755). A default folder that another user holds gives `mxl-<user number>` beside it; a `WBS_SHM_BASE` that is not private is refused. A `cargo test` has its own. A second Tap on the same root does not get a flow that a live Tap writes: the log names the owner's PID. |
| `WBS_RINGS_EAGER` | `0` | `1` makes every MXL ring at the start, not when it is first wanted (for external MXL readers that expect all flows on disk). The `buckets` mode does not need it any more: a reader asks the writer's process for the ring (`WBS_RINGS_LISTED`, docs/PROCESSES.md). A module place without a Ward-Beck reader stops after about 10 s, and a reader outside Ward-Beck leaves no `read.stamp` mark: set `1` for such a reader. |
| `WBS_MXL_SWEEP_HOURS` | `24` | A flow's shared memory is removed when no writer has touched it for this many hours and nothing holds it (at start, then hourly). `0` turns the sweep off. |
| `WBS_MXL_SWEEP_EVERY_S` | `3600` | Seconds between two sweeps of idle flows (a test Tap sets a few, to measure the sweep in minutes). |
| `WBS_MXL_IP` | the host's first IPv4 | The address written in the SDPs and used for multicast. |
| `WBS_TAP_REPO` | none | The Tap checkout, where `apps/cbc` finds the lab compose file first. |
| `WBS_CONDITIONING_APPLY` | set by the installer | The program that APPLY (X-conditioning) runs to restart the colour corrector or the frame rate converter (linux/conditioning/apply.sh). |
| `WBS_FFMPEG` | `ffmpeg` | The FFmpeg program of the transport stream sender and receiver. |
| `WBS_FUZZ_ROUNDS` | `300` | Tests only: the rounds of the transport stream monitor's random damage test. |

**Network audio and discovery**

| Variable | Default | Purpose |
|---|---|---|
| `WBS_AES67` | none | Transmitters started at the start: `all` (or `1`), or a comma list of flow ids. Held by the profile and TEST MODE. |
| `WBS_AES67_PORT` | `5004` | RTP port of the AES67 transmitters. |
| `WBS_AES67_TTL` | `16` | Multicast TTL; `0` keeps the packets on this computer. |
| `WBS_AES67_SAP` | on | `0` sends no SAP for the transmitters. |
| `WBS_AES67_NET` | `239.69.<host's last octet>` | The first three octets of the transmitters' multicast groups. The on-demand transmitters past the 88th (by-id 301 … 554) use the same base with its second octet one higher (`239.70.<host's last octet>`). |
| `WBS_AES67_RTSP_PORT` | `9010` | RTSP port of the transmitters' RAVENNA records. |
| `WBS_DISCOVERY_RTSP_PORT` | `9011` | RTSP port of Discovery's wrapped streams. |
| `WBS_DISCOVERY_LIVE` | none | `1` lets Discovery announce whatever the profile or a dry run says. |
| `WBS_DISCOVERY_FILE` | `discovery.json` beside the log | Discovery's saved streams. |
| `WBS_SDP_DIR` | `sdp/` beside the log | One `.sdp` file per heard SAP session; set empty for none. |
| `WBS_DIST_FILE` | `dist.json` beside the log | DISTRIBUTION's saved DAs. |
| `WBS_NMOS_PORT` | `9012` | The Tap's NMOS IS-04/05 node (Discovery). |
| `WBS_GST_LAUNCH` | found on the path | The `gst-launch-1.0` program (ipMXL, MXL Explorer, A/V PLAYER). |
| `WBS_GST_DISCOVERER` | found on the path | The `gst-discoverer-1.0` program (A/V PLAYER: the length of a file). |
| `WBS_VIDEO_DELAY_MEGABYTES` | `4096` | The memory the pictures held by the M423's picture delay may take (about 30 s of 1920 × 1080 at 25 pictures a second); a longer delay raises the picture alarm and the picture is black. |
| `WBS_VIDEO_DELAY_PROGRAM` | the Tap itself | The program run as the picture delay (`--delay-video`); the tests set it. |
| `WBS_MXL_SO` | found | The MXL SDK library (`libmxl`). |
| `WBS_MXL_LIB_DIR` | found | Folder with `libmxl` for GStreamer's `mxlsrc`. |
| `WBS_NDI_LIB` | found | The NDI runtime library. |
| `WBS_WATERMARK_DECODER` | found | The licensed watermark decoder. |

An AES67 transmitter that a request switched on is on again after a restart or an upgrade, announced with the same SDP
(Session Description Protocol) description, where the install profile allows it. TEST MODE off keeps a test transmitter
silent until TEST MODE is on. AES67 is Audio Engineering Society standard 67. The list is `aes67.json` beside
`tap.json`; a stop on request (the transmitter, `{"all": false}`, Reset All, a profile with no transmitters) removes
the transmitter from it.

A receiver (NETWORK, MOIP, RX 1 … 16) that a request switched on is on again in the same way, on what the request gave:
the SDP description, the announced session, the typed address or the MXL (Media eXchange Layer) flow. It waits until
the session is announced or the flow is there. A sound card or PipeWire source is not kept (its number can change).
The list is `receivers.json` beside `tap.json`; a stop on request (`{"stop": true}`, NMOS IS-05, Reset All) removes the
receiver from it.

**Modules**

| Variable | Default | Purpose |
|---|---|---|
| `WBS_IS04_FILE` | `is04.json` beside the log | IS-04 APIs added by hand. |
| `WBS_IS07_PORT` | `9013` | The IS-07 node. |
| `WBS_IS07_MQTT` | heard on Bonjour | The MQTT broker for IS-07 (`host:port`). |
| `WBS_IS07_LIVE` | none | `1` lets the IS-07 node announce whatever the profile or a dry run says. |
| `WBS_IS07_PUBLISH` | `all` | `asked`: the IS-07 node lists only the groups and paths switched on (`POST /api/is07 {"publish": [...], "unpublish": [...]}`, saved in `is07-published.json` beside `tap.json`); before the first change `TALLY`, `SIG`, `NDI` and `VISION MIXER`. |
| `WBS_IS12_PORT` | `9014` | The IS-12 node. |
| `WBS_IS12_FILE` | `is12.json` beside the log | IS-12 settings. |
| `WBS_IS12_LIVE` | none | `1` lets the IS-12 node announce whatever the profile or a dry run says. |
| `WBS_BCP008_FILE` | `bcp008.json` beside the log | BCP-008 settings. |
| `WBS_NV_CONTROLLER_PORT` | `3000` | Lab: the NVIDIA NMOS controller page. |
| `WBS_ST2138_PORT` | `9015` | The ST 2138 provider. |
| `WBS_ST2138_FILE` | `st2138.json` beside the log | ST 2138 settings. |
| `WBS_ST2138_LIVE` | none | `1` lets the ST 2138 provider serve the network whatever the profile or a dry run says. |
| `WBS_EMBER_PORT` | `9000` | The Ember+ provider. |
| `WBS_EMBER_FILE` | `ember.json` beside the log | Ember+ settings. |
| `WBS_EMBER_LIVE` | none | `1` lets the Ember+ provider serve the network whatever the profile or a dry run says. |
| `WBS_AES70_PORT` | `9018` | The AES70 (Audio Engineering Society standard 70, device control) device, TCP. Its port is a row of `core/linux/tap-ports.tsv`. |
| `WBS_AES70_LIVE` | none | `1` lets the AES70 device serve the network whatever the profile or a dry run says. |
| `WBS_LAFF_DIR` | `Music/Laff Box` in the home folder | The LAFF BOX's folder of sounds. |
| `WBS_AUDIENCE_DIR` | `Music/Audience` in the home folder | The AUDIENCE rack's folder, one folder for each audience. |
| `WBS_RPC_PORT` | `9016` | The RPC server. |
| `WBS_RPC_FILE` | `rpc.json` beside the log | RPC settings. |
| `WBS_RPC_LIVE` | none | `1` serves RPC on every interface whatever the profile or a dry run says. |
| `WBS_OSC_PORT` | `9017` | The OSC server (UDP and TCP, OSCQuery on the same TCP port). |
| `WBS_OSC_FILE` | `osc.json` beside the log | OSC settings (CONTROL). |
| `WBS_OSC_LIVE` | none | `1` serves OSC on every interface whatever the profile or a dry run says. |
| `WBS_MOS_LOWER` | `10540` | MOS (Media Object Server protocol) 2.8.5 lower port (TCP). |
| `WBS_MOS_UPPER` | `10541` | MOS upper port (TCP). |
| `WBS_MOS_QUERY` | `10542` | MOS query port (TCP). |
| `WBS_MOS_WEBSOCKET` | `10543` | MOS 4.0 WebSocket, and the media files of profile 6 (`GET /mos/media/<file>`). |
| `WBS_MOS_FILE` | `mos.json` beside the log | MOS settings, peers, running orders and objects. |
| `WBS_MOS_LIVE` | none | `1` serves MOS on every interface whatever the profile or a dry run says. |
| `WBS_IMPORT_SOURCES` | none | The folders that IMPORT may read, with `:` between them (`;` on Windows): the folder of the cards, a drive. Whole paths. Files in them are only read. Without it every import from a folder is refused. |
| `WBS_IMPORT_STORES` | none | The folders that IMPORT may write into, listed in the same way. Each has to be there: it is not made. Without it every import is refused. |
| `WBS_IMPORT_WATCH` | none | The watch folders of IMPORT, listed in the same way, each inside a folder of `WBS_IMPORT_SOURCES`. An audio file that somebody puts there is imported by itself when it stopped growing. It stays in the watch folder; what was taken is remembered in `import-watch.json` beside the log. Without it nothing is watched. |
| `WBS_IMPORT_WATCH_STORE` | the store, when `WBS_IMPORT_STORES` has one | The folder of `WBS_IMPORT_STORES` that the watched files go into. |
| `WBS_IMPORT_WATCH_SETTLE_SECONDS` | `30` | How long the length and the time of a watched file have to stay the same before it is taken, 1 to 86400. |
| `WBS_DELIVERY_FOLDER` | none | The folder for the delivery packages. A whole path. It has to be there: it is not made. Without it every delivery is refused. |
| `WBS_DELIVERY_PROFILES` | none | A file with delivery profiles in place of those of the Tap, in the form of `utils/delivery-package/delivery-profiles.json`. |
| `WBS_MOS_MEDIA` | `mos-media` beside the log | The folder of the Tap's MOS media files (profile 6). |
| `WBS_MOS_MEDIA_BASE` | `http://<host>.local:<WebSocket port>/mos/media/` | The address that the Tap's MOS objects give for their files. |
| `WBS_MXL_REPLAY_URL` | none | The replay server (http://…) for the M5040 replay face. |
| `WBS_REAL_REPLAY_URL` | none | Tests only: a running mxl-replay server (http://host:8150) for the ignored test of the REPLAY module (`cargo test -p wbs-x-replay real -- --ignored`). |
| `WBS_REAL_AVANA_NMOS_URL` | none | Tests only (`cargo test -p wbs-x-tsig -- --ignored`, against a running server): the NMOS (Networked Media Open Specifications) address of the sync analyser. |
| `WBS_REAL_AVANA_URL` | none | Tests only (`cargo test -p wbs-x-tsig -- --ignored`, against a running server): the sync analyser. |
| `WBS_REAL_AVGEN_DOMAIN` | none | Tests only (`cargo test -p wbs-x-tsig -- --ignored`, against a running server): the domain id of the generator. |
| `WBS_REAL_AVGEN_URL` | none | Tests only (`cargo test -p wbs-x-tsig -- --ignored`, against a running server): the generator. |
| `WBS_REAL_PLAYER_URL` | none | Tests only (`cargo test -p wbs-x-tsig -- --ignored`, against a running server): the test player. |
| `WBS_REAL_CC_URL` | none | Tests only (`cargo test -p wbs-x-conditioning -- --ignored`, against a running server): the colour corrector. |
| `WBS_REAL_FRC_URL` | none | Tests only (`cargo test -p wbs-x-conditioning -- --ignored`, against a running server): the frame rate converter. |
| `WBS_REAL_SRT_URL` | none | Tests only (`cargo test -p wbs-x-gateways -- --ignored`, against a running server): the SRT (Secure Reliable Transport) gateway. |
| `WBS_REAL_SOURCE_DOMAIN` | none | Tests only (`cargo test -p wbs-x-gateways -- --ignored`, against a running server): the domain of the source flow. |
| `WBS_REAL_SOURCE_FLOW` | none | Tests only (`cargo test -p wbs-x-gateways -- --ignored`, against a running server): the source video flow. |
| `WBS_REAL_ST2110_URL` | none | Tests only (`cargo test -p wbs-x-gateways -- --ignored`, against a running server): the ST 2110 gateway. |
| `WBS_REAL_ST2110_NODE_URL` | none | Tests only (`cargo test -p wbs-x-gateways -- --ignored`, against a running server): the gateway's node address. |
| `WBS_REAL_DOMAIN` | none | Tests only (`cargo test -p wbs-x-encode -- --ignored`, against running servers): the domain id of the flows the monitor shows. |
| `WBS_REAL_VIDEO_FLOW` | none | Tests only (`cargo test -p wbs-x-encode -- --ignored`, against running servers): the video flow the monitor shows. |
| `WBS_REAL_AUDIO_FLOW` | none | Tests only (`cargo test -p wbs-x-encode -- --ignored`, against running servers): the audio flow the monitor plays. |
| `WBS_REAL_MONITOR` | none | Tests only (`cargo test -p wbs-x-encode -- --ignored`, against running servers): the WebRTC monitor. |
| `WBS_REAL_MONITOR_NMOS` | none | Tests only (`cargo test -p wbs-x-encode -- --ignored`, against running servers): the NMOS (Networked Media Open Specifications) address of the WebRTC monitor. |
| `WBS_REAL_OBS` | none | Tests only (`cargo test -p wbs-x-encode -- --ignored`, against running servers): the WebSocket address of a throwaway OBS; the test records on it. |
| `WBS_REAL_OBS_PASSWORD` | none | Tests only (`cargo test -p wbs-x-encode -- --ignored`, against running servers): the password of that OBS. |
| `WBS_REAL_SRT_GATEWAY` | none | Tests only (`cargo test -p wbs-x-encode -- --ignored`, against running servers): the SRT (Secure Reliable Transport) gateway that sends. |
| `WBS_REAL_SRT_PEER_GATEWAY` | none | Tests only (`cargo test -p wbs-x-encode -- --ignored`, against running servers): the SRT gateway at the far end. |
| `WBS_REAL_SRT_PRIMARY` | none | Tests only (`cargo test -p wbs-x-encode -- --ignored`, against running servers): the primary SRT address. |
| `WBS_REAL_SRT_SECONDARY` | none | Tests only (`cargo test -p wbs-x-encode -- --ignored`, against running servers): the secondary SRT address. |
| `WBS_REAL_SDI_URL` | none | Tests only (`cargo test -p wbs-x-gateways -- --ignored`, against running servers): the SDI (Serial Digital Interface) function, with no channel set up. |
| `WBS_REAL_INTERCOM_URL` | none | Tests only (`cargo test -p wbs-x-gateways -- --ignored`, against running servers): the intercom bridge. |
| `WBS_REAL_INTERCOM_TSL` | none | Tests only (`cargo test -p wbs-x-gateways -- --ignored`, against running servers): the address that takes the TSL tally of the intercom bridge. |
| `WBS_REAL_TALKTOME_URL` | none | Tests only (`cargo test -p wbs-x-gateways -- --ignored`, against running servers): the TalkToMe server. |
| `WBS_REAL_TALKTOME_KEY` | none | Tests only (`cargo test -p wbs-x-gateways -- --ignored`, against running servers): the API key of that TalkToMe server. |
| `WBS_CLOCK_LIST_READY` | `/run/wbs-clock-list/ready` | The file that the root job of the clock list (`linux/clock-list`, XTM #447) makes at each run. While it is there and chrony is the time service, the Tap holds a lost clock source until RETURN. Set it only for a test. |
| `WBS_COMPANIONS_DIR` | `~/.local/share/ward-beck-audio-tap/companions` | The folder of the imported Companion plugins. |
| `WBS_NODE` | newest Node of nvm, else `node` | The Node program that runs the Companion plugins. |
| `WBS_COMPANIONS_REFUSED_PORTS` | the Tap port and the panel ports | Set by the Tap for the Node manager of the Companion plugins, not by a person: the ports of this Tap, which a plugin may not connect to ([HTTP-API.md](HTTP-API.md#companions-apicompanions)). |
| `WBS_MIDI2_UMP` | off | `1`: the MIDI 2.0 node opens a UMP (Universal MIDI Packet) port of the sequencer, else and failing that a MIDI 1.0 port. Not tried on a live sequencer yet. |
| `WBS_ADM_SAMPLES` | none | Tests only (`cargo test -p wbs-audio-definition-model -- --ignored`): the folder of the public Audio Definition Model files. |
| `WBS_ADM_PYTHON` | none | Tests only (the same crate, `tests/second_reader.rs`): the Python that has the new EBU renderer. |
| `WBS_ADM_OLD_PYTHON` | none | Tests only (the same test): the Python that has the released EBU renderer. |
| `WBS_ADM_KEEP` | none | Tests only: a folder that keeps the files that the Audio Definition Model tests write, for another reader. |
| `WBS_KEEP_CAPTURE` | none | Tests only (`apps/transport-stream-sender/tests/cues.rs`): a path that keeps the captured transport stream. |
| `WBS_LONG_TAKE` | none | Tests only (`cargo test -p wbs-x-player -- --ignored`): a recording above 4 gigabytes to play to its end. |
| `WBS_LONG_TAKE_FOLDER` | none | Tests only (SPROCKETS, `-- --ignored`): the folder for a take of 10 gigabytes. |
| `WBS_PTP_LIVE_SECONDS` | 30 | Tests only (`cargo test -p wbs-aoip -- --ignored`, needs a PTPv2 grandmaster): how long the test listens. |
| `WBS_PTP_LIVE_EXPECT_LOST` | off | Tests only (the same test): `1` when the grandmaster is stopped during the test, so that the node must lose its lock. |
| `WBS_REAL_KEEP` | none | Tests only (`apps/x-encode`, the real recording tests): set it to keep the files that they record. |
| `WBS_RECORD_FOLDER` | none | Tests only (COMS and NDI): a folder that keeps the sound that a test recorded. |
| `WBS_RECORD_FILE` | none | Tests only: set by those tests themselves from `WBS_RECORD_FOLDER`. |
| `WBS_WRITE_PICTURES` | none | Tests only (the OBS plugins, `core/src/render`): a folder that keeps the pictures that the reference tests draw. |
| `WBS_PASS_PROOF_TRACE` | off | Tests only (`wbs-pass-proof`): set it to print what an audio pass allocated and opened. |
| `WBS_COMS_TEST_FOLDER` | none | Tests only: set by a COMS test on its own child process. |
| `WBS_FADERS_TEST_FOLDER` | none | Tests only: set by a FADERS test on its own child process. |
| `WBS_IS07_PLUGIN_TEST_CHILD` | none | Tests only: set by an NMOS IS-07 test on its own child process. |
| `WBS_MIDI_NO_PORT_TEST_CHILD` | none | Tests only: set by a MIDI test on its own child process. |
| `WBS_NDI_RECORDING_TEST_CHILD` | none | Tests only: set by an NDI test on its own child process. |
| `WBS_SPROCKETS_RECORDING_TEST_CHILD` | none | Tests only: set by a SPROCKETS test on its own child process. |
| `WBS_TEST_SAVE_CONSOLES_FOR_EVER` | none | Tests only: set by the console file test on its own child process. |
| `WBS_CONSOLE1_FILE` | `console1.json` beside the log | Where the Console 1 settings are kept: the MIDI ports that were picked. |
| `WBS_TALLY_CAP_CHILD` | none | Tests only: set by the tally store test on its own child process. |
| `WBS_MXL_SRT_GATEWAY_URL` | none | The SRT (Secure Reliable Transport) gateway of the encode face. |
| `WBS_SRT_PASSPHRASE` | none | The SRT passphrase of the encode face. |
| `WBS_MXL_WEBRTC_MONITOR_URL` | none | The WebRTC (Web Real-Time Communication) monitor of the encode face. |
| `WBS_MXL_WEBRTC_MONITOR_NMOS_URL` | none | The NMOS (Networked Media Open Specifications) address of that monitor. |
| `WBS_OBS_WEBSOCKET_URL` | none | The OBS (Open Broadcaster Software) WebSocket that the encode face drives. |
| `WBS_OBS_PASSWORD` | none | The password of that OBS WebSocket. |
| `WBS_PTZ_FREED` | none | `<address>:<port>` to read FreeD camera positions back (for example `0.0.0.0:40000`). |
| `WBS_WRITE_README` | none | Tests only: `1` lets `cargo test -p wbs-x-control-protocols` write each crate's "Control by a protocol" block. |
| `WBS_SNMP` | `tap.json`, else not installed | `1` / `0`: SNMP installed or not. |
| `WBS_SNMP_PORT` | `161` | The SNMP agent's UDP port. |
| `WBS_SNMP_ROOT` | `1.3.6.1.4.1.32473.1` | The root OID of the Tap's tree (two arcs or more). |
| `WBS_SNMP_FILE` | `snmp.json` beside the log | SNMP settings. |
| `WBS_SPECTROLITH` | `tap.json`, else not installed | `1` / `0`: the spectrolith installed or not ([GPU.md](GPU.md) §5.6). |
| `WBS_SPECTROLITH_BIN` | beside the Tap, else the `PATH` | The worker `ward-beck-spectrolith`. |
| `WBS_SPECTROLITH_OUT` | `wbs-spectrolith` beside the shm folder | The folder of the data ring (`spectrolith.ring`, `flows.json`). |
| `WBS_SPECTROLITH_SHM` | `WBS_SHM_BASE` | The rings the worker reads. |
| `WBS_SPECTROLITH_SPECTRA` | `16` | Flows with a spectrum (the first N); all flows get the meters. |
| `WBS_SPECTROLITH_CPU` | off | `1`: the CPU path even with a GPU. |
| `WBS_LOGIC_FILE` | `logic.json` beside the log | LOGIC programs. |
| `WBS_SHOWS_FILE` | `shows.json` beside the log | The declared shows. Their on-air states are in the file of the same name that ends in `.on-air`. |
| `WBS_BUCKET_MIDI_LIVE` | none | `1` starts the MIDI ports of the buckets (also the MIDI 2.0 port) even in a Tap that announces nothing (another profile, a dry run). |
| `WBS_MIDI_FILE` | `midi.json` beside the log | MIDI settings. |
| `WBS_CARTS_DIR` | `~/Music/Carts` | The cart files. |
| `WBS_AVPLAYER_DIR` | `~/Videos/Playout` | The media folder of the A/V PLAYER (PLAYOUT). |
| `WBS_AVPLAYER_LOOP_BYTES` | `1500000000` | The most bytes of pictures the A/V LOOP PLAYER holds in memory. |
| `WBS_LIKENESS_TRIAL` | off | `1` turns on the trial of the search by likeness (`/api/catalogue/alike`). Its numbers are in `likeness.jsonl` beside the log; it can be deleted at any time. |
| `WBS_PROXY_CACHE_DIR` | `~/.cache/ward-beck-audio-tap/proxies` | The cache of peak files, pictures and listening proxies of recordings. It can be deleted at any time. Not in a folder with recordings. |
| `WBS_PROXY_CACHE_BYTES` | `5000000000` | The most bytes that cache holds. When it is full, it takes no new proxies, unless `WBS_PROXY_EXPIRE_DAYS` is set. |
| `WBS_PROXY_EXPIRE_DAYS` | none | Nothing goes out of that cache by itself. A number of days: what was not used for so long goes, and what was not used for the longest time makes room for new proxies. Never what is under a legal hold. |
| `WBS_HOLD_LIFTED_BY` | none | Everybody may place a legal hold. Lifting one is a privileged action: the request has to come from a caller whose role has the rights tier, which is this computer with the token (`WBS_API_TOKEN`) until the owner has a `catalogue-roles.json`. A Tap with no token cannot lift a hold. This list narrows it further: the names of the persons who may lift, with commas between them. A name is what somebody types, and no proof: the Tap has no users. |
| `WBS_EBU_SCHEMES` | none | The folder with the classification schemes of the EBU (European Broadcasting Union): `metadata/cs` of a clone of <https://github.com/ebu/ebu_cs>. The lists are not in the program. With the folder a genre is [checked against its list](HTTP-API.md#terms-and-their-lists-apicatalogueterms) and can be picked from it; without it a term is a link and a label that nobody compared with a list. Read once at the start. |
| `WBS_LOCAL_SCHEMES` | none | A folder with our own schemes, one `*.json` file each (the form is in `utils/controlled-vocabularies/src/local.rs`). Their names start with `local:`. Read once at the start. |
| `WBS_STORAGE_FOLDERS` | none | The folders that can be [storage tiers](HTTP-API.md#storage-tiers), or have tiers in them, separated as in `PATH`. Without it there can be none. |
| `WBS_STORAGE_OLD_COPIES_GO` | none | `1`: a person may switch on that the old copy of a recording goes after a move to a storage tier. Without it every old copy stays. |
| `WBS_PROXY_FREE_BYTES` | `2000000000` | The free space it leaves on its disk (not checked on Windows). |
| `WBS_PROXY_BIT_RATE` | `64000` | The bit rate of the listening proxy (Opus), 6000 to 510000. |
| `WBS_LOOPS_DIR` | `~/Music/Loops` | The LOOP PLAYER library: the loop files, each with its stems. |
| `WBS_PAGING_DIR` | `~/Music/Paging` | The PAGING ROUTER message files (the pickers list them). |

**Build and tests only**

| Variable | Default | Purpose |
|---|---|---|
| `WBS_TAP_PAGE` | none | Build: the XTM's one-file Tap page (`dist-tap/tap.html`) that `host/build.rs` embeds; else `host/web/tap.html`. |
| `WBS_TAP_PAGE_SOURCE` | set by `host/build.rs` | Build: `xtm` or `built-in`, the page that was embedded. Not for the user. |
| `WBS_GOLDEN_BLESS` | `0` | `1`: the golden tests write their files instead of comparing. |
| `WBS_SCHEMA_BLESS` | `0` | `1`: the API schema tests (FADERS, COMS) write the schema files. |
| `WBS_TEST_SCRATCH` | temp folder | Scratch folder of the MXL tests. |
| `WBS_TEST_SECONDS` | 60 | Only the ignored test of COMPUTER that watches a running Tap: how long it watches |
| `WBS_TEST_SUPERVISOR` | (none) | Only that test: the PID of the supervisor to watch |
| `WBS_EMBER_TEST_ADDR` | `127.0.0.1:9000` | The live Ember+ tree for the ignored wire test. |
| `WBS_EXPLORER_FLOW` | the first audio flow | MXL Explorer test: `<domain>/<flow>` to meter. |
| `WBS_EXPLORER_DUMP` | none | MXL Explorer test: folder for its two replies. |
| `WBS_ST2138_DUMP` | none | ST 2138 test: folder for the device models. |
| `WBS_RPC_DEMO_SECS` | `600` | The RPC demo example's run time. |
| `WBS_AUDIO_PROFILE_DIR` | `audio-profiles` beside the log | The folder of the stored loudness of recordings, which MATCH of the recording players reads. `apps/audio-profiles` fills it in the background, and `wbs-audio-profile --store <folder>` by hand. |
| `WBS_SAMPLES_URL` | the public wbs-samples library | Another copy of the sample track library for the carts and the loop player (a test, or a mirror on a network with no internet). |
| `WBS_MOS_MEDIA_QUOTA` | 16 GiB | The size limit, in bytes, of the folder that MOS (Media Object Server protocol) media is copied into. A copy that would pass it is refused. |
| `WBS_SIP_PASSWORD` | none | The password of the telephone account, for the command line trial `wbs-telephone` only (SIP (Session Initiation Protocol); utils/telephone). |
| `WBS_NDI_GATEWAY` | not set | Tests only: the address of a running lm-mxl-ndi gateway, for the ignored real-gateway test of the NDI module. |
| `WBS_NDI_SOURCE` | not set | Tests only: the full name of the NDI (Network Device Interface) source that the same test takes. |
| `WBS_TEST_EXCHANGE` | set by test-exchange/run.sh | Tests only: the address of the test telephone exchange (utils/telephone). |
| `WBS_TEST_EXCHANGE_CONTAINER` | set by test-exchange/run.sh | Tests only: the container of the test telephone exchange, which one test restarts. |
| `WBS_TEST_EXCHANGE_AUTHORITY` | set by test-exchange/run.sh | Tests only: the file with the certificate authority of the test telephone exchange, which the secure lines trust. |
| `WBS_TEST_FLOW_WRITER` | set by the test | Tests only: the shared memory folder of the writer process that host/tests/flow_liveness.rs starts and kills. |
