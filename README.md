# Ward-Beck Audio Tap

[![License](https://img.shields.io/badge/License-Ward--Beck%20Systems-1a3b5c.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/Platform-Linux%20(Windows%20%7C%20macOS%20preview)-38bdf8.svg)](#-downloads)
[![CI](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/actions/workflows/ci.yml/badge.svg)](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/actions/workflows/ci.yml)
[![Release](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/actions/workflows/release.yml/badge.svg)](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/actions/workflows/release.yml)
[![Rust](https://img.shields.io/badge/Rust-1.80+-f97316.svg)](#requirements)

**Ward-Beck Audio Tap** is a low-latency virtual audio patchbay, test point inserter, and live VU meter bridge daemon engineered for the **Ward-Beck Systems XTM-4 & POD-22 Broadcast Metering Ecosystem**.

It allows Linux users to route desktop audio, YouTube, Spotify, DAWs, and media players directly into browser-based broadcast visualizers (such as [xtm.wbsps.ca](https://xtm.wbsps.ca)) with **zero microphone feedback risk**, **zero browser screen-sharing banners**, and sub-millisecond meter synchronization.

---

## Manual

**What it is for.** The Audio Tap is a small program that runs on your computer. It gives the XTM real sound, network
streams and clocks. Without it, the XTM shows its modules but most of them have no sound.

**How it works.** The XTM is a page in your browser. It speaks with the Tap at `127.0.0.1`, port 8467. The Tap reads the
sound of the computer, the audio network and the clock. It puts each sound in a flow of MXL (Media eXchange Layer), and
each module of the XTM picks a flow. The install profile decides what the Tap may do on the network.

The step-by-step guides, with pictures, are in the [manual](docs/manual/index.html). In a checkout or a download, open the
file in a browser.

| You want to | Guide |
|---|---|
| Install the Tap | [Linux](docs/manual/linux.html) · [Windows](docs/manual/windows.html) · [macOS](docs/manual/macos.html) |
| Go from nothing to a working system in 15 minutes (Linux) | [First 15 minutes](docs/manual/kit.html) |
| Receive a network stream | [Your first AES67 stream](docs/manual/first-stream.html) |
| Send a running order | [Your first MOS (Media Object Server) link](docs/manual/first-mos.html) |

### How to see the sound of your computer on the meters

1. Install the Tap ([Quick Start](#-quick-start)) and select a profile.
2. Open https://xtm.wbsps.ca.
3. Permit the page to reach devices on your network when the browser asks.
4. Play a sound on the computer.
5. Push an INPUT key on a meter. INPUTS, ROUTING changes what feeds it.

The meter moves with the sound.

### How to change what the Tap may do on the network

1. Open http://127.0.0.1:8467/tap on the computer of the Tap.
2. Select the profile at the PROFILE module: Listen only, Full node, Local only or Lab.
3. Run the installer again with that profile, for example `bash install.sh --profile full`, to change the firewall too.

The Tap changes at once and keeps the profile. [INSTALL-PROFILES.md](docs/INSTALL-PROFILES.md) tells what each one permits.

### How to stop the Tap

1. Run `systemctl --user stop ward-beck-audio-tap` in a terminal (Linux).
2. Play a sound to make sure that the loudspeakers work.

The Tap removes its audio routes when it stops, and gives the sound back to the loudspeakers.

### When it does not work

| What you see | Cause | What to do |
|---|---|---|
| The XTM shows NO TAP. | The Tap does not run, or the browser blocks the page. | Open http://127.0.0.1:8467. When it answers, permit network access for the XTM in the browser. |
| The page gets error 403. | The address of the page is not on the list of the Tap. | Add the address to `WBS_ALLOW_ORIGINS` ([DEPLOYMENT.md](docs/DEPLOYMENT.md)). |
| No network stream is in the lists. | The profile is Local only, or the multicast does not arrive. | Select a different profile, then follow [Your first AES67 stream](docs/manual/first-stream.html). |
| A key shows the alarm TEST MODE. | TEST MODE is off, so test signals do not go to the network. | Push TEST MODE in the SETTINGS of the XTM. |

## New features (newest first)

| Date | Feature | Where |
|---|---|---|
| 2026-12-31 | **Storage tiers** for recordings: checked copies on a slower or a removable disk, and back. The old copy stays unless the owner says otherwise. | [HTTP API](docs/HTTP-API.md#storage-tiers) |
| 2026-12-31 | **States and legal holds** of recordings: nothing under a hold is deleted, moved or replaced by the Tap. Old proxies expire, with a dry run. | [HTTP API](docs/HTTP-API.md#states-and-legal-holds) |
| 2026-12-30 | **Proxies of recordings**: peak files, a waveform picture and a small Opus file to listen to. | [HTTP API](docs/HTTP-API.md#proxies-of-recordings-apiproxies) |
| 2026-12-24 | **Domain shapes** LAB TEST BENCH, CAPTIONING, SYNCHRONIZATION and CLOCKS. | [docs/PLUGIN-CONTRACT.md](docs/PLUGIN-CONTRACT.md) |
| 2026-12-24 | **D4N** (the A566 automatic mixer) writes eight gain pilot tones, `wbs-a566-pilot1` … `8`. | `modules/A566.WBSps.ca` |
| 2026-12-24 | **LIGHTING**: 24 fixtures in each zone, each with a fader and an address. A bump gives full level while you hold it. | [apps/x-lighting](apps/x-lighting/README.md) |
| 2026-12-24 | **COMPANIONS**: import and run Bitfocus Companion plugins without Companion. | [HTTP API](docs/HTTP-API.md#companions-apicompanions) |
| 2026-12-24 | **VLC REMOTE**: control a VLC media player. | [HTTP API](docs/HTTP-API.md#vlc-remote-apivlc) |
| 2026-12-23 | **Six timecode readers** (LTC, Linear Timecode). | [HTTP API](docs/HTTP-API.md#timecode-readers-apiltc) |
| 2026-12-23 | **Install choice** while the Tap runs. | [HTTP API](docs/HTTP-API.md#install-choice-apimodules) |
| 2026-12-23 | **M446 OT157 oscillator** flow, `wbs-flow-ot157`. | [HTTP API](docs/HTTP-API.md#m446-ot157-oscillator-apimxlot157) |
| 2026-12-23 | **Console 1** surface on MIDI (Musical Instrument Digital Interface) ports that you pick. Not tested on a unit. | [docs/MIDI.md](docs/MIDI.md) |
| 2026-12-23 | **Snapshots and cues** of the console. | [HTTP API](docs/HTTP-API.md#snapshots-and-cues-apisnapshot) |

**For developers:** [Console 1 keys and inserts](docs/CONSOLE1.md) · [plugin contract](docs/PLUGIN-CONTRACT.md) · [HTTP (HyperText Transfer Protocol) API (Application Programming Interface)](docs/HTTP-API.md) · [MIDI support](docs/MIDI.md) · [discovery of the ports](docs/PORT-DISCOVERY.md) · [defects seen while drawing the block diagrams](docs/BLOCK-REVIEW-FINDINGS.md).

---

## ⬇️ Downloads

| Build | Download | Newest build | How to install |
|---|---|---|---|
| **Linux** (x86_64 + ARM64) | [ward-beck-audio-tap-linux.tar.gz](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/ward-beck-audio-tap-linux.tar.gz) | [nightly](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/download/nightly/ward-beck-audio-tap-linux.tar.gz) | [linux/README.md](linux/README.md) |

Linux is the one download: the only build proven to tap the computer's own sound.

**Two installs of each build:** `ward-beck-audio-tap-<os>` is the Tap alone (the XTM comes from the web), and
`ward-beck-audio-tap-<os>-site` (for example [ward-beck-audio-tap-linux-site.tar.gz](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/ward-beck-audio-tap-linux-site.tar.gz))
is the Tap with the XTM beside it: <http://localhost:8467/> is then the XTM with no network, and the Tap's own page is
`/tap`. **Each new install asks the profile** (Listen only, Full node, Local only, Lab on Linux), with no default. Then
it shows **one list of everything it will change** (packages, services, policy files, firewall rules) and asks once: Enter
= all, numbers = leave those out. Nothing is installed before the answer, and the computer's clock service changes only if
you choose chrony; SNMP too is off unless you choose it. Scripts give `--yes`. The DOS release for Windows has no installer and asks nothing (see [dos/README.md](dos/README.md)). The profile table is in [docs/INSTALL-PROFILES.md](docs/INSTALL-PROFILES.md#2-install-profiles);
`tap.json`, the flags, TEST MODE and every `WBS_*` variable are in [docs/DEPLOYMENT.md](docs/DEPLOYMENT.md).

### Developer previews (system audio written, not yet tested)

They run the core (web app API, MXL rings, generators, AES67, SAP/NMOS/PTP/NTP, logging). **Windows** taps what
the computer plays by WASAPI loopback (`core/utils/sys/src/loopback.rs`, no driver), not yet tested on a Windows
machine with sound. **macOS** (14.2+) does it by a Core Audio process tap (`core/utils/sys/src/process_tap.rs`, no
driver), not yet tested on a Mac. Each returns to the table above once it passes the install test.

### Tests that pass audio

| Test | What goes through | Where |
|---|---|---|
| `host/tests/e2e-audio.mjs` | a 1 kHz flow → AES67 out → the network → a receiver → an M462 insert; level within 0.1 dB, no dropouts | release.yml, Linux (60 s; 10 min nightly) |
| `host/tests/system-audio.mjs` | the operating system's sound server: a card in → the Tap's crosspoint → a card out, and a player → the Tap's input bus → HW 1, in a private PipeWire of its own; level, crosstalk, clean, no dropouts, the test point's meters | release.yml, Linux (20 s; 120 s nightly) |

| Build | Download | Newest build | How to install |
|---|---|---|---|
| **DOS release** (Windows 10.0 or higher, x64; one .bat, no installation) | [ward-beck-audio-tap-dos.zip](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/ward-beck-audio-tap-dos.zip) · [with the XTM](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/ward-beck-audio-tap-dos-site.zip) | [nightly](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/download/nightly/ward-beck-audio-tap-dos.zip) · [with the XTM](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/download/nightly/ward-beck-audio-tap-dos-site.zip) | [dos/README.md](dos/README.md) |
| **macOS** 14.2+ universal | [ward-beck-audio-tap-macos.zip](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/ward-beck-audio-tap-macos.zip) | [nightly](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/download/nightly/ward-beck-audio-tap-macos.zip) | [macos/README.md](macos/README.md) |

**Uninstall** (on Linux and macOS it also removes the firewall rule and the browser policy the installer set):

| Build | Command |
|---|---|
| Linux | `ward-beck-audio-tap-uninstall` (or `bash linux/uninstall.sh` from the download) |
| DOS release | quit with **Q** and delete the folder (nothing was installed); [what stays, and an older installed release](dos/README.md#remove) |
| macOS | `bash ~/Library/Application\ Support/Ward-Beck/Audio\ Tap/uninstall.sh` |

On Linux and macOS it asks for your password one time, for the system parts. Without it, it names each part that stays
and the command that removes it.

All releases: <https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases>. Every push to `main` refreshes *nightly*; every `v*` tag makes a release
([`.github/workflows/release.yml`](.github/workflows/release.yml)).


**Setup manual** (step-by-step pictures and what to expect on each system): [docs/manual](docs/manual/index.html), also in every download as `manual/index.html`.

**Something wrong?** Send the zip from <http://127.0.0.1:8467/api/support.zip>: the report, the log and the module settings, with passwords and keys left out.

## 🗂️ Layout: a host, plug-in applications, utilities, three builds

| Folder | What |
|---|---|
| [`host/`](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/tree/main/host) | The binary (`ward-beck-audio-tap`): HTTP server on `:8467`, plugs every application in |
| [`core/`](https://github.com/WardBeckSystems/Ward-Beck-Module-Core) | Submodule Ward-Beck-Module-Core, shared with the module repositories: `plugin/` (the contract every application plugs into: routes, start-up, and the services they offer each other) and the utilities `log`, `sys` (Linux / Windows / macOS), `common`, `values`, `net`, `mxl` (the MXL ring format and writer, and the home domain every plugin finds flows in), `rackio` (the MXL reader every bucket module shares), `sdp` (SDP / SAP / RTSP pieces), `nmos-model`, `tally`, `samples`, `golden`, `plugin-build` (a plugin's own endpoint catalogue, from its build.rs) |
| [`apps/`](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/tree/main/apps) | One crate per application (table below) — no application uses another directly |
| [`utils/`](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/tree/main/utils) | The libraries of the Tap alone, one crate each: `audio-profile` (loudness and quality control of a finished recording, with a command line; [utils/audio-profile](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/tree/main/utils/audio-profile)), `music-analysis` (the tempo and the key of a finished recording, each with a confidence or "unknown"; [utils/music-analysis](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/tree/main/utils/music-analysis)), `sacn` (sACN, ANSI E1.31: the packet, the CID, the 44 Hz sender), `is05-writer`, `ingest` (an audio file into a store: the verified copy, the header reader, the record), `asset-checks` (what sends such a file to the quarantine: sample rate, timecode, clock, channel layout), `transport-stream` (MPEG transport stream for audio: the demultiplexer, and a constant rate multiplexer with UDP / RTP output and 302M packing; SCTE 35 splice cues both ways; nothing in the running Tap uses it yet), `scte35` (SCTE 35 splice cues: the splice_info_section read and written, the HLS cue tags, SCTE 104 requests made into SCTE 35; the transport stream input and output use the sections), `virtual-clips` (a clip as pointers into recordings, and the renderer that makes its samples; the delivery packages use it; [utils/virtual-clips](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/tree/main/utils/virtual-clips)), `cue-markers` (the cue markers of a recording, in samples, and as the catalogue keeps them; the as-run plugin and the log of the cart rack use it; [utils/cue-markers](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/tree/main/utils/cue-markers)), `broadcast-log` (the log of a broadcast day: planned lines, and room for what was aired; a reader of fixed-column text logs; the as-run log uses it; [utils/broadcast-log](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/tree/main/utils/broadcast-log)), `as-run-log` (what the players really played: the writer, the comparison with a planned log, the recording of each line by its house number, the hand-over of the plan and of the airings to the catalogue; [utils/as-run-log](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/tree/main/utils/as-run-log)), `audio-groups` (the map of the audio groups in one wide flow; the M445 changeover judges each group by itself with it, and the players of recordings give each group its own player; [utils/audio-groups](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/tree/main/utils/audio-groups)), `telephone` (one SIP telephone line: registration, one call, mono G.722 or G.711 both ways; a workspace of its own; the console flows are `apps/telephone` (M447 TELEPHONE), the face is in the XTM; [utils/telephone](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/tree/main/utils/telephone), `audio-definition-model` (ADM, the Audio Definition Model: the `axml` and `chna` chunks of Broadcast WAVE, RF64 and BW64 files, read, checked, and added to a recording as a new linked file; the delivery packages use it; [utils/audio-definition-model](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/tree/main/utils/audio-definition-model)), `delivery-package` (files for a receiver: rendered to a profile, checked, in one folder with a manifest; [utils/delivery-package](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/tree/main/utils/delivery-package)) |
| [`linux/`](linux) | PipeWire / PulseAudio build: `install.sh`, systemd user service, `run.sh`, Docker image |
| [`dos/`](dos) | DOS release: `WARD-BECK-TAP.bat` (no installation) |
| [`macos/`](macos) | macOS build: `install.sh` (LaunchAgent) |
| `modules/<repo>/` | the XTM modules' plugins, a submodule each ([Submodules](#-submodules)) |
| `apps/x-meter-sacn/`, `apps/x-lighting/` | **Lighting over sACN** ([docs/SACN.md](docs/SACN.md)): every lamp of every bar meter (POD-22, micro POD-22, a needle VU as a bar) is one DMX fixture in its colour, made from the levels of all the meters 44 times a second and sent as ANSI E1.31 (multicast 239.255.x.y or unicast, UDP 5568), `/api/meter-sacn`; and the LIGHTING bucket of MXL VIDEO: scenes, CUE GO / BACK, master, KEY / FILL / BACK / SET a floor, `/api/lighting`. Off until SACN DMX OUTPUT is pressed. |
| `Generators/`, `PTP/`, `Watermark/` | submodules the workspace builds in (Ward-Beck Generators, the APK PTP sniffer, the [Ward-Beck Watermark](https://github.com/WardBeckSystems/Ward-Beck-Watermark) decoders) |
| the module DSPs | not in this repo: Cargo fetches each from its module's repo (through Ward-Beck-Plugin-Core `inserts`): [M404](https://github.com/WardBeckSystems/MODULES.FILTERS.M404-Equalizer), [M462](https://github.com/WardBeckSystems/MODULES.FILTERS.M462-Equalizer-Module), [M462A](https://github.com/WardBeckSystems/MODULES.FILTERS.M462A-Equalizer-Module), [M462B](https://github.com/WardBeckSystems/MODULES.FILTERS.M462B-Equalizer-Module), [M464](https://github.com/WardBeckSystems/MODULES.FILTERS.M464-High-Pass-Low-Pass-Filter), [M466](https://github.com/WardBeckSystems/MODULES.DYNAMICS.M466-Limiter-Compressor-Module), [M467](https://github.com/WardBeckSystems/MODULES.DYNAMICS.M467-Noise-Gate-and-Meter-Module) |

Build from source anywhere: `git submodule update --init "SUB MODULE - Generators" "SUB MODULE - PTP" "SUB MODULE - Watermark" modules && git submodule update --init --recursive "modules/SUB MODULE - COMS.WBSps.ca" && cargo build --release`
(the binary lands in `target/release/`).

## 🧩 Submodules

Each folder below is its own repository, checked out at the commit the Tap records.

### Outside projects, shared code and tools

| Folder | Repository | What |
|---|---|---|
| `SUB MODULE - MXL-SDK/` | [dmf-mxl/mxl](https://github.com/dmf-mxl/mxl) | the official MXL (Media eXchange Layer) SDK (Software Development Kit), untouched; `linux/build-mxl-sdk.sh` builds libmxl, loaded at run time by `apps/mxl-sdk` |
| `SUB MODULE - mxl-hands-on/` | [cbcrc/mxl-hands-on](https://github.com/cbcrc/mxl-hands-on) | the CBC / Radio-Canada MXL HANDS ON workshop around the MXL SDK; `start-mxl-demo.sh` takes its exercise 4 domain definition and clips |
| `SUB MODULE - core/` | [Ward-Beck-Module-Core](https://github.com/WardBeckSystems/Ward-Beck-Module-Core) | Ward-Beck Module Core: the Rust crates that the module repositories and the Tap share |
| `SUB MODULE - Generators/` | [M452S-Generators.WBSps.ca](https://github.com/WardBeckSystems/M452S-Generators.WBSps.ca) | every Ward-Beck test-signal generator, shared by the XTM and the Tap; built into the workspace |
| `SUB MODULE - PTP/` | [LikeDotAudio/APK.plugin.clock.PTP](https://github.com/LikeDotAudio/APK.plugin.clock.PTP) | the APK PTP (Precision Time Protocol) v1, v2 and gPTP listener, with `ptp-monitor`; built into the workspace |
| `SUB MODULE - Watermark/` | [Ward-Beck-Watermark](https://github.com/WardBeckSystems/Ward-Beck-Watermark) | finds the Nielsen watermark in a stream; its decoders are built into the workspace |
| `SUB MODULE - OBS/` | [Ward-Beck-OBS-Plugin](https://github.com/WardBeckSystems/Ward-Beck-OBS-Plugin) | WBS TAP for OBS: an OBS Studio plugin for Linux that joins OBS and the Tap in both directions, with no sound card between them |

### Modules

Each repository holds the module's face (`web/`, the XTM's) and its plugin (`rust/`, a workspace member here) together.

| Folder | Repository | What |
|---|---|---|
| `modules/SUB MODULE - COMS.WBSps.ca/` | [M451-COMS.WBSps.ca](https://github.com/WardBeckSystems/M451-COMS.WBSps.ca) | M451 COMS: the intercom; holds the Microcom-Simulator submodule |
| `modules/SUB MODULE - Sprockets.WBSps.ca/` | [M411-Sprockets.WBSps.ca](https://github.com/WardBeckSystems/M411-Sprockets.WBSps.ca) | SPROCKETS: the recorder and player |
| `modules/SUB MODULE - Cart-Library.WBSps.ca/` | [M748L-Cart-Library.WBSps.ca](https://github.com/WardBeckSystems/M748L-Cart-Library.WBSps.ca) | M748L Cart Library |
| `modules/SUB MODULE - P160.WBSps.ca/` | [P160-AutoFader.WBSps.ca](https://github.com/WardBeckSystems/P160-AutoFader.WBSps.ca) | the P160 AUTOFADER bucket |
| `modules/SUB MODULE - PreMix.WBSps.ca/` | [M457-PreMix.WBSps.ca](https://github.com/WardBeckSystems/M457-PreMix.WBSps.ca) | the M457 PRE-MIXERS bucket |
| `modules/SUB MODULE - Faders.WBSps.ca/` | [M470F-Faders.WBSps.ca](https://github.com/WardBeckSystems/M470F-Faders.WBSps.ca) | FADERS: the faders, routing and sub-groups of the console |
| `modules/SUB MODULE - LTC.WBSps.ca/` | [M752G-LTC.WBSps.ca](https://github.com/WardBeckSystems/M752G-LTC.WBSps.ca) | M752G timecode generators and M752R timecode reader |
| `modules/SUB MODULE - PLACE.STAGE.WBSps.ca/` | [PLACE.STAGE.WBSps.ca](https://github.com/WardBeckSystems/PLACE.STAGE.WBSps.ca) | the screen of the STAGE and the PLACE.* venues |
| `modules/SUB MODULE - ENGINE.PLACE.WBSps.ca/` | [ENGINE.PLACE.WBSps.ca](https://github.com/WardBeckSystems/ENGINE.PLACE.WBSps.ca) | the placement engine: positions and busses of the STAGE and the venues (Rust) |
| `modules/SUB MODULE - Distribution.WBSps.ca/` | [M605N-Distribution.WBSps.ca](https://github.com/WardBeckSystems/M605N-Distribution.WBSps.ca) | the DAs, announced through Discovery's service |
| `modules/SUB MODULE - Monitor.WBSps.ca/` | [M475A-Monitor.WBSps.ca](https://github.com/WardBeckSystems/M475A-Monitor.WBSps.ca) | the M475As' headphones / monitors and Bluetooth |
| `modules/SUB MODULE - A566.WBSps.ca/` | [A566-Automixer.WBSps.ca](https://github.com/WardBeckSystems/A566-Automixer.WBSps.ca) | the automatic mixer: eight microphones gain-shared onto one MXL flow, `/api/a566` |
| `modules/SUB MODULE - Statebase.WBSps.ca/` | [M749S-Statebase.WBSps.ca](https://github.com/WardBeckSystems/M749S-Statebase.WBSps.ca) | STATE-A-BASE: the one copy of names and picks, `/api/statebase` want / get / the pipe |
| `modules/SUB MODULE - NMOS-IS-07.WBSps.ca/` | [N9013-NMOS-IS-07.WBSps.ca](https://github.com/WardBeckSystems/N9013-NMOS-IS-07.WBSps.ca) | every lamp and key of the console an AMWA IS-07 tally event: its own NMOS node on :9013, WebSocket + MQTT, SIG on every MXL flow, `/api/is07` |
| `modules/SUB MODULE - NMOS-IS-12.WBSps.ca/` | [N9014-NMOS-IS-12.WBSps.ca](https://github.com/WardBeckSystems/N9014-NMOS-IS-12.WBSps.ca) | every module an AMWA IS-12 device, its API blocks MS-05-02 objects, on its own NMOS node on :9014; and an IS-12 controller for the devices out there, `/api/is12` |
| `modules/SUB MODULE - NMOS-IS-04.WBSps.ca/` | [N9012-NMOS-IS-04.WBSps.ca](https://github.com/WardBeckSystems/N9012-NMOS-IS-04.WBSps.ca) | every IS-04 resource found on Bonjour nodes and registries, `/api/is04`; the NMOS toolkit in Docker: nmos-cpp registry + nmos-js, AMWA testing, `/api/nmos-toolkit` |
| `modules/SUB MODULE - NMOS-IS-05.WBSps.ca/` | [N705-NMOS-IS-05.WBSps.ca](https://github.com/WardBeckSystems/N705-NMOS-IS-05.WBSps.ca) | every sender and receiver's Connection API state, `/api/is05` |
| `modules/SUB MODULE - CLD.WBSps.ca/` | [M423C-CLD.WBSps.ca](https://github.com/WardBeckSystems/M423C-CLD.WBSps.ca) | the Crazy Long Delay: one input, outputs 15, 30, 60 and 120 minutes late, `/api/cld` |
| `modules/SUB MODULE - ANC.WBSps.ca/` | [M5040-ANC.WBSps.ca](https://github.com/WardBeckSystems/M5040-ANC.WBSps.ca) | SMPTE ST 2110-40 ancillary data: the M5040G generator of ATC timecode, CEA-608 captions and metadata, the M5040R receiver, `/api/anc`; the M5040C closed captioner: speech to text in Rust with Whisper on candle, `/api/captions` |
| `modules/SUB MODULE - Timer.WBSps.ca/` | [M752U-Timer.WBSps.ca](https://github.com/WardBeckSystems/M752U-Timer.WBSps.ca) | the UP/DOWN TIMER: two keypad timers, each count sent as LTC, `/api/timer` |
| `modules/SUB MODULE - SNMP.WBSps.ca/` | [M161-SNMP.WBSps.ca](https://github.com/WardBeckSystems/M161-SNMP.WBSps.ca) | receivers that walk any agent's MIB (v1 / v2c / v3) and a transmitter of the IS-12 tree and IS-07 tallies, `/api/snmp` |
| `modules/SUB MODULE - Ember-Plus.WBSps.ca/` | [E9000-Ember-Plus.WBSps.ca](https://github.com/WardBeckSystems/E9000-Ember-Plus.WBSps.ca) | the WBS Ember+ tree of every module's IS-12 device, a viewer and a tester, `/api/ember` |
| `modules/SUB MODULE - NMOS-BCP-008.WBSps.ca/` | [N708-NMOS-BCP-008.WBSps.ca](https://github.com/WardBeckSystems/N708-NMOS-BCP-008.WBSps.ca) | AMWA BCP-008 status for every receiver, transmitter, module and bucket, and a monitor of every status heard, `/api/bcp008` |
| `modules/SUB MODULE - SMPTE-ST2138.WBSps.ca/` | [M9015-SMPTE-ST2138.WBSps.ca](https://github.com/WardBeckSystems/M9015-SMPTE-ST2138.WBSps.ca) | every module an ST 2138-A REST device, an ST 2138 consumer and tester, `/api/st2138` |
| `modules/SUB MODULE - NDI.WBSps.ca/` | [M776-NDI.WBSps.ca](https://github.com/WardBeckSystems/M776-NDI.WBSps.ca) | four NDI audio transmitters and four receivers between the MXL pool and NDI, the NDI runtime loaded at run time, `/api/ndi` |
| `modules/SUB MODULE - MIDI.WBSps.ca/` | [M5202-MIDI.WBSps.ca](https://github.com/WardBeckSystems/M5202-MIDI.WBSps.ca) | the MIDI layer: WBS CC and Mackie HUI to and from the FADERS bucket, the MIDI ANALYZER, `/api/midi` |
| `modules/SUB MODULE - Stream-Deck.WBSps.ca/` | [M5203-Stream-Deck.WBSps.ca](https://github.com/WardBeckSystems/M5203-Stream-Deck.WBSps.ca) | STREAM DECK: pages of 36 keys and 6 knobs bound to any parameter, on screen and pushed to an Elgato Stream Deck + XL, `/api/streamdeck` |
| `modules/SUB MODULE - Computer.WBSps.ca/` | [CM444-Computer.WBSps.ca](https://github.com/WardBeckSystems/CM444-Computer.WBSps.ca) | CM444 COMPUTER: CPU per core, memory and the Tap's load spread by module, bottlenecks logged, `/api/computer` |
| `modules/SUB MODULE - Browser.WBSps.ca/` | [M490W-Browser.WBSps.ca](https://github.com/WardBeckSystems/M490W-Browser.WBSps.ca) | the page's own audio in and out: the shared tab and the browser's microphone as MXL flows, the headphone monitor's egress, `/api/egress` |
| `modules/SUB MODULE - RPC.WBSps.ca/` | [M9016-RPC.WBSps.ca](https://github.com/WardBeckSystems/M9016-RPC.WBSps.ca) | M9016 RPC (Remote Procedure Call) |
| `modules/SUB MODULE - MXL-Explorer.WBSps.ca/` | [X700-MXL-Explorer.WBSps.ca](https://github.com/WardBeckSystems/X700-MXL-Explorer.WBSps.ca) | X700 MXL DOMAIN EXPLORER: the MXL domains and flows on this machine |
| `modules/SUB MODULE - WebRTC.WBSps.ca/` | [M775-WebRTC.WBSps.ca](https://github.com/WardBeckSystems/M775-WebRTC.WBSps.ca) | WEB RTC (Real-Time Communication) |
| `modules/SUB MODULE - Variable-Filter.WBSps.ca/` | [M464V-Variable-Filter.WBSps.ca](https://github.com/WardBeckSystems/M464V-Variable-Filter.WBSps.ca) | M464V Variable Filter |
| `modules/SUB MODULE - Trim.WBSps.ca/` | [M425-Trim.WBSps.ca](https://github.com/WardBeckSystems/M425-Trim.WBSps.ca) | M425 Trim |
| `modules/SUB MODULE - Signal-Presence.WBSps.ca/` | [M458S-Signal-Presence.WBSps.ca](https://github.com/WardBeckSystems/M458S-Signal-Presence.WBSps.ca) | M458S Signal Presence Indicator |
| `modules/SUB MODULE - Feedback-Suppressor.WBSps.ca/` | [M401F-Feedback-Suppressor.WBSps.ca](https://github.com/WardBeckSystems/M401F-Feedback-Suppressor.WBSps.ca) | M401F Feedback Suppressor |
| `modules/SUB MODULE - Ambient-Compensator.WBSps.ca/` | [M417-Ambient-Compensator.WBSps.ca](https://github.com/WardBeckSystems/M417-Ambient-Compensator.WBSps.ca) | M417 Ambient Compensator |
| `modules/SUB MODULE - Long-Delay.WBSps.ca/` | [M423-Long-Delay.WBSps.ca](https://github.com/WardBeckSystems/M423-Long-Delay.WBSps.ca) | M423 Long Delay |
| `modules/SUB MODULE - Parametric-EQ.WBSps.ca/` | [M462P-Parametric-EQ.WBSps.ca](https://github.com/WardBeckSystems/M462P-Parametric-EQ.WBSps.ca) | M462P Parametric Equalizer |
| `modules/SUB MODULE - Codec-Link.WBSps.ca/` | [M429-Codec-Link.WBSps.ca](https://github.com/WardBeckSystems/M429-Codec-Link.WBSps.ca) | M429 CODEC LINK |
| `modules/SUB MODULE - Matrix-Mixer.WBSps.ca/` | [M826-Matrix-Mixer.WBSps.ca](https://github.com/WardBeckSystems/M826-Matrix-Mixer.WBSps.ca) | M826 Matrix Mixer |
| `modules/SUB MODULE - Paging-Router.WBSps.ca/` | [M718P-Paging-Router.WBSps.ca](https://github.com/WardBeckSystems/M718P-Paging-Router.WBSps.ca) | M718P Paging Router |
| `modules/SUB MODULE - Graphic-EQ.WBSps.ca/` | [M402G-Graphic-EQ.WBSps.ca](https://github.com/WardBeckSystems/M402G-Graphic-EQ.WBSps.ca) | M402G Graphic Equalizer |
| `modules/SUB MODULE - Crossover.WBSps.ca/` | [M418-Crossover.WBSps.ca](https://github.com/WardBeckSystems/M418-Crossover.WBSps.ca) | M418 Crossover |
| `modules/SUB MODULE - Leveler.WBSps.ca/` | [M406L-Leveler.WBSps.ca](https://github.com/WardBeckSystems/M406L-Leveler.WBSps.ca) | M406L Leveler |
| `modules/SUB MODULE - FIR-Filter.WBSps.ca/` | [M404F-FIR-Filter.WBSps.ca](https://github.com/WardBeckSystems/M404F-FIR-Filter.WBSps.ca) | M404F FIR (Finite Impulse Response) Filter |
| `modules/SUB MODULE - Pitch-Shifter.WBSps.ca/` | [M426-Pitch-Shifter.WBSps.ca](https://github.com/WardBeckSystems/M426-Pitch-Shifter.WBSps.ca) | M426 Pitch Shifter |
| `modules/SUB MODULE - RTA.WBSps.ca/` | [CM-14-RTA.WBSps.ca](https://github.com/WardBeckSystems/CM-14-RTA.WBSps.ca) | CM-14 Real-time Analyser |
| `modules/SUB MODULE - Transfer-Function.WBSps.ca/` | [CM-15-Transfer-Function.WBSps.ca](https://github.com/WardBeckSystems/CM-15-Transfer-Function.WBSps.ca) | CM-15 Transfer Function Analyser |
| `modules/SUB MODULE - Loop-Player.WBSps.ca/` | [PL800-Loop-Player.WBSps.ca](https://github.com/WardBeckSystems/PL800-Loop-Player.WBSps.ca) | PL800 Multi-track Loop Player |
| `modules/SUB MODULE - Expander.WBSps.ca/` | [M467E-Expander.WBSps.ca](https://github.com/WardBeckSystems/M467E-Expander.WBSps.ca) | M467E Expander |
| `modules/SUB MODULE - RMS-Limiter.WBSps.ca/` | [M466R-RMS-Limiter.WBSps.ca](https://github.com/WardBeckSystems/M466R-RMS-Limiter.WBSps.ca) | M466R RMS (Root Mean Square) Limiter |
| `modules/SUB MODULE - Multi-Tap-Echo.WBSps.ca/` | [M465E-Multi-Tap-Echo.WBSps.ca](https://github.com/WardBeckSystems/M465E-Multi-Tap-Echo.WBSps.ca) | M465E Multi-tap Echo |
| `modules/SUB MODULE - Flanger.WBSps.ca/` | [M427-Flanger.WBSps.ca](https://github.com/WardBeckSystems/M427-Flanger.WBSps.ca) | M427 Flanger |
| `modules/SUB MODULE - Frequency-Shifter.WBSps.ca/` | [M428-Frequency-Shifter.WBSps.ca](https://github.com/WardBeckSystems/M428-Frequency-Shifter.WBSps.ca) | M428 Frequency Shifter |
| `modules/SUB MODULE - Cinema-Processor.WBSps.ca/` | [M419-Cinema-Processor.WBSps.ca](https://github.com/WardBeckSystems/M419-Cinema-Processor.WBSps.ca) | M419 Cinema Processor |
| `modules/SUB MODULE - Channel-Shuffler.WBSps.ca/` | [M468S-Channel-Shuffler.WBSps.ca](https://github.com/WardBeckSystems/M468S-Channel-Shuffler.WBSps.ca) | M468S Channel Shuffler |
| `modules/SUB MODULE - B-Chain-EQ.WBSps.ca/` | [M419B-B-Chain-EQ.WBSps.ca](https://github.com/WardBeckSystems/M419B-B-Chain-EQ.WBSps.ca) | M419B B-Chain Equalizer |
| `modules/SUB MODULE - Touch-Panel-Builder.WBSps.ca/` | [M5204-Touch-Panel-Builder.WBSps.ca](https://github.com/WardBeckSystems/M5204-Touch-Panel-Builder.WBSps.ca) | TOUCH PANEL BUILDER: pages of controls the user draws; each one a LOGIC block and a parameter, `/api/touchpanel` |
| `modules/SUB MODULE - Captioner.WBSps.ca/` | [C303-Captioner.WBSps.ca](https://github.com/WardBeckSystems/C303-Captioner.WBSps.ca) | the C303 Captioning Modules: one Whisper process for each announcer, panel and line, `/api/c303` |
| `modules/SUB MODULE - Loudness.WBSps.ca/` | [M437-Loudness.WBSps.ca](https://github.com/WardBeckSystems/M437-Loudness.WBSps.ca) | M437 Loudness |
| `modules/SUB MODULE - OSC.WBSps.ca/` | [M9017-OSC.WBSps.ca](https://github.com/WardBeckSystems/M9017-OSC.WBSps.ca) | M9017 OSC (Open Sound Control) |
| `modules/SUB MODULE - Studio-Clock.WBSps.ca/` | [M752C-Studio-Clock.WBSps.ca](https://github.com/WardBeckSystems/M752C-Studio-Clock.WBSps.ca) | M752C Studio Clock: the LEITCH CLOCKS bucket |
| `modules/SUB MODULE - MOS.WBSps.ca/` | [M10540-MOS.WBSps.ca](https://github.com/WardBeckSystems/M10540-MOS.WBSps.ca) | M10540 MOS (Media Object Server) |
| `modules/SUB MODULE - AES70.WBSps.ca/` | [M9018-AES70.WBSps.ca](https://github.com/WardBeckSystems/M9018-AES70.WBSps.ca) | M9018 AES70 (Audio Engineering Society control standard) |

[Microcom-Simulator](https://github.com/WardBeckSystems/Microcom-Simulator) (the MicroCOM matrix engine, `/api/microcom`) is a submodule inside COMS: `modules/SUB MODULE - COMS.WBSps.ca/SUB MODULE - Microcom-Simulator/`.


---

## ⚙️ How the core works

### Why it is needed

The XTM (and every Ward-Beck web panel) runs in a browser tab. The browser alone cannot do what a broadcast plant needs:

| A browser tab cannot… | So the Tap… |
|---|---|
| hear the computer's own playback without a screen-share banner, and only through the mic path (echo cancelling, gain riding, feedback risk) | captures system audio itself (PipeWire / PulseAudio null sinks, `parec`) and hands the page clean samples |
| send or join multicast: AES67, RAVENNA, ST 2110-30, SAP, PTP, NMOS, mDNS | owns the sockets: transmitters, receivers, SAP / RTSP / NMOS discovery, the PTP sniffer and leader |
| read shared memory (MXL / EBU DMF flows other programs write in `/dev/shm/mxl`) | maps the rings and serves them |
| keep processing when the tab sleeps, reloads or closes | runs as a service: the console keeps mixing, routing, recording and transmitting with no page open |
| share one signal between many panels, screens or machines | is the one copy: every page, panel port (`:788n` / `:789n`) and M7880 station talks to the same engine |
| run DSP at sample rate on many channels without the UI stuttering | runs each bucket module (EQ, compressor, fader, mixer, intercom) as Rust on its own thread |

The pages draw and send what the operator does; the Tap is where the audio really is.

### The three parts

```
 ┌────────────────────────── ward-beck-audio-tap (one process) ──────────────────────────┐
 │                                                                                        │
 │  host/          HTTP on :8467 · SSE meter stream · the flow stream · shutdown           │
 │    │  plug_all(): generated from host/Cargo.toml (build.rs), in start-up order          │
 │    ▼                                                                                   │
 │  core/plugin/   the contract: trait Plugin { name, start, get, post, endpoints, devices }│
 │    │            services::*: what applications offer each other (inert when absent)     │
 │    ▼                                                                                   │
 │  apps/<name>    patchbay · mxl · receivers · aes67 · discovery · racks · inserts · …    │
 │  modules/<repo>/rust   Faders · COMS · P160 · Monitor · NMOS-IS-07 / IS-12 · …          │
 │    │                                                                                   │
 │    ▼ core/utils/ log · sys (Linux/Windows/macOS) · common · net · rackio · sdp           │
 └────┼───────────────────────────────────────────────────────────────────────────────────┘
      │ audio                                       ▲ control (JSON over HTTP)
      ▼                                             │
  /dev/shm/mxl/<domain>/<flow>/  ◄── MXL rings ──►  XTM pages, panels, other programs
```

1. **Host** (`host/`): the binary, the shell. It plugs every application in (`plug_all`, generated by
   `host/build.rs` from the host's `Cargo.toml`: its source names no module), starts them, and serves HTTP. It knows nothing of audio: it owns only the transport (the dashboard, the meter stream, the flow
   stream, CORS, logging every POST with who sent it, and shutdown).
2. **Plugin contract** (`core/plugin/`): the only thing an application depends on, besides the utilities. No application calls
   another directly.
3. **Applications** (`apps/<name>`, and each XTM module's `rust/` under `modules/`): everything that does work.

### Modularity: nothing depends on anything but the shell

The rule (owner, 2026-12-11): *"nothing is dependent on anything else, just shell and shell libraries"*.

- **Shell** = `host/`. **Shell libraries** = `core/plugin/`, `core/utils/*` and `utils/*` (plus the libraries a module brings for itself:
  `Generators/`, `Watermark/`, the module DSPs). A **plugin** is any crate with a `plug()`: every `apps/<name>` and
  every `modules/<repo>/rust`.
- A plugin depends only on shell libraries, never on another plugin; a library only on libraries. What one plugin
  needs of another goes through a service (`core/plugin/src/services.rs`) or the MXL home domain (`wbs_mxl::engine()`),
  both with inert defaults, so any plugin can be left out of the build.
- The host takes a plugin in through one line of `host/Cargo.toml`; nothing else names it. Its self-test asks each
  plugin (`Plugin::check`), its banner is the diagnostics' `Plugin::boot`, a POST it keeps out of the log is the
  plugin's say (`Plugin::quiet_post`).
- **Endpoints** belong to their plugin: `Plugin::endpoints()`, written at build time from the plugin's own sources
  (`wbs_plugin_build::endpoints()` in its `build.rs`, `wbs_plugin::endpoints!()` in its `impl Plugin`) or listed at
  run time (the venues). NMOS IS-12 makes its devices from them; no build step reads another crate.
- **Devices** belong to their plugin: `Plugin::devices()` lists the instances it has made now (RX 1…16, PL400 1…8,
  DAs, places …), each with the flows it writes and reads and the endpoints that control it.
- `GET /api/plugins` lists every plugin with its endpoints and devices.
- `cargo test` checks the rule (`host/tests/modular.rs`): a plugin that depends on a plugin, a host that names one,
  or a build step that reads another crate fails the build.

### Plugging in

Each application has a `plug()` that does two things:

```rust
pub fn plug() {
    wbs_plugin::register(&PLUGIN);                       // its routes and its start-up work
    wbs_plugin::services::provide_mxl(Box::new(Svc));    // what it offers the others (if anything)
}
```

- **Routes.** A request is offered to each plugin in registration order (`route_get` / `route_post`); the first that
  answers `Some(..)` owns it. Unknown routes are 404.
- **Start-up.** Once every plugin is registered and every service provided, `start_all()` calls each `start()` in
  the same order. The order matters and is the order of the plugins in `host/Cargo.toml`: the MXL engine first (everything writes to it),
  then the patchbay (it builds the buses), then the buckets, then the network layers (AoIP, AES67, Discovery), then the
  ones that describe everything else (NMOS IS-04 / 05 / 07 / 12, diagnostics).
- **Services.** `core/plugin/src/services.rs` holds one trait per service (`Mxl`, `Patchbay`, `Aoip`, `Receivers`,
  `Inserts`, `Aes67`, `Hardware`, `Headphones`, `Nmos`, `Pipeline`, `Ntp`, `Ipmxl`, `Discovery`, …). An application
  reaches another only through its getter (`services::mxl().scan_all_domains()`). Every method has an inert default,
  so a service that is not in the build answers "nothing" instead of panicking: any application can be left out.
- **Parameters.** A module also declares its parameters once (`core/plugin/src/params.rs`,
  `wbs_plugin::params::declare(params())` in its `plug()`): each a stable path (`faders/3/level`), the console's label
  (`FADERS 3 · LEVEL`), a kind (bool / number with range, unit and step / enum / text / action), where it is read (GET
  path + JSON pointer), how it is set (POST path + body template, `$v` the value) and `on_air`. The registry reads the
  values itself (no page needed: every 2 s, every 250 ms while someone looks, at once after a POST that sets one) and
  serves `GET /api/params?since=rev`; NMOS IS-07 publishes each as a typed tally (numbers as numbers with range and
  unit, enums with their values), NMOS IS-12 as one object per parameter in the module's device (settable while
  CONTROL is on), and the XTM's API card and LOGIC palette read it. Declared today: faders, coms, headphones (Cue/HP),
  pods, a566, premix, stage, dist, sprockets, carts, ltc (about 4,000).

### The data plane: MXL rings

All audio inside the Tap travels as **MXL flows** (EBU Dynamic Media Facility) in shared memory:

- A **flow** is a folder `<shm>/<domain>/<flow>.mxl-flow/` with `flow_def.json` (id, label, channels, rate) and a
  ring of planar Float32 samples, 10 s long, with a write head stamped in TAI nanoseconds (SMPTE 2059-1).
- **One writer, many readers.** The application that makes a flow writes it (`write_planar`); anyone reads it
  read-only, from the head back. Readers never block the writer; a reader that falls behind skips to the live edge
  (`core/utils/rackio`, `MAX_BLOCK`).
- **A module is reader → DSP → writer.** Every bucket module (FILTERS, COMPRESSOR, FADERS, P160, COMS, STAGE, …) opens
  its input flow (`rackio::Reader::open`: one of the engine's own, or any flow in any domain), processes a block, and
  writes its own output flow. Chaining modules is just naming the next one's input.
- **Edges.** Sound in from the computer: PipeWire / PulseAudio null sinks (`wbs_input_bus` "To Tap", `wbs_meter_tap`,
  `wbs_insert_bus`, `wbs_test_point`) read by `parec` into flows. Sound out: flows played to `wbs_hw1` / `wbs_hw2`
  and the sound cards (`apps/hardware`), or sent onto the network as AES67 / ST 2110-30 / IPMX (`apps/aes67`,
  `apps/ipmxl`). Network receivers write what they hear into flows too, so a receiver and a sound card look the same
  to every module.
- **Other programs** (CBC / Radio-Canada containers, any MXL writer) share the same folder: the Tap reads their
  flows, and they can read the Tap's.

Because the rings are plain shared memory, a flow costs nothing to read twice: the meters, a recorder, a
transmitter and a monitor can all listen to one fader at once.

### The control plane: HTTP and the flow stream

- **`GET` reads, `POST` changes.** Every module's state is JSON at `/api/<module>`; a `POST` to the same path changes
  it. Every POST is logged with who sent it.
- **One stream per page.** A page opens `GET /api/stream/flow?id=<id>` (Server-Sent Events) once, then tells the
  Tap what it shows: `POST /api/stream/want {id, want: ["/api/faders", "/api/coms", …]}`. Ten times a second the
  Tap answers each wanted GET inside the process and sends only what changed. When a view goes off screen it drops
  out of the list and the Tap stops working it out: nothing off screen costs anything. An answer over 256 kB goes
  as its head alone (`too_big: true`); the page asks for it the plain way. `GET /api/stream/stats` gives the bytes/s
  of each wanted target (the busiest first).
- **Meters.** `GET /api/stream/meters` pushes the meter tap's levels (stereo + `channels_db`) and the MXL write head
  about 60 times a second; `layout`, `channels` and `selected_source` come in the first line and when they change.
- **MXL VIDEO and the SPOG.** The thirteen `apps/x-*` video plugins (PTZ, CCU, VISION MIXER, VIDEO ROUTER,
  MULTIVIEWER, REPLAY / ISO, GATEWAYS, CONDITIONING, TEST SIGNALS, GRAPHICS, TALLY, ENCODE, VIDEO MEASURE) and LIGHTING
  each carry the controls of one module of Like.audio's [SPOG](https://github.com/LikeDotAudio/APK.softapp.SPOG)
  (Single Pane of Glass), the project's largest single influence: the one-pane idea and the catalogue of what a plant
  needs come from it. Only the elements of control were taken, never its graphics.
- **Meters as lighting.** With SACN DMX OUTPUT on, `meter-sacn` reads the same rings the meters read and sends every
  segment of every bar as an RGB fixture (41 a bar, four bars a universe), [docs/SACN.md](docs/SACN.md).
- **Audio from the page.** A browser tab's own audio comes in on `/api/ingest/…` (a WebSocket of binary frames) and
  becomes a flow like any other.
- **A fixed pool, never a thread per request** (`host/src/server.rs`). Each port has one accept thread; connections
  queue for `WBS_HTTP_WORKERS` workers (default 4 × cores, 8 … 64; keep-alive, 5 s idle). The long-lived streams
  (meters, flow, ingest) leave the pool for threads of their own, at most `WBS_HTTP_STREAMS` (64). A full queue or a
  full set of streams is answered `503` at once. 2,000 concurrent GETs: 240 answered, 1,760 told 503 in under a
  second, the thread count never above the pool + the Tap's own, and the next request answered.

### Every flow says where it came from

An application that writes a flow also describes it (`core/plugin/src/path.rs`): its inputs (other flows, or a signal
from outside: "sound card hw:1 inputs 1-2") and the processes on the way ("M462 Equalizer: HF +3 dB at 10 kHz").
The transmitters walk those hops back to the sources and print the whole chain in their SDP (`a=x-wbs-path`,
`a=x-wbs-step`), so a receiver anywhere on the network can read how the signal was made.

### Start, stop and safety

- **Start:** `plug_all` → bind `:8467` → serve, with `start_all` behind it: the port answers in well under a second
  while the patchbay makes the null sinks (in the order the desktop's sound menu should read them) and moves playing
  apps onto "To Tap"; a route that needs them waits for them.
- **Only while wanted** (`core/utils/common/src/demand.rs`). Every request to the Tap (but its bare front page), and every
  tick of an open stream, is a *want*; a LOGIC program on, or an AES67 transmitter on, *holds*. A fresh Tap sleeps
  until the first want and falls asleep again `WBS_IDLE_SECS` (20) after the last: no `parec` captures, no
  `bluetoothctl`, no meters, no network browsing (`avahi-browse`); every MXL ring writer parks in its write (one pass
  every two seconds, nothing written) and the rings' pages go back to `/dev/shm`, out of the Tap's memory. A request
  starts what it needs on the spot. The house timecode (`wbs-ltc-*`, TC100 UTC) is always written. `WBS_IDLE_SECS=0`
  never sleeps, for a headless Tap that feeds the network with no page and no transmitter of its own. Asleep, a
  fresh Tap (dry run) measured 110 MB resident, no child processes, about 5 % of a core (LTC generator and its two
  transmitters ~2 %), first answer 0.3–0.5 s; before: 1.3 GB, 53 %, 10 `parec` + `bluetoothctl`, 5.3 s.
  Awake, a source's meter `parec` runs only while a page reads the source meters (`/api/status`, the TAP page's
  picker): each read wants each source's key for `WBS_IDLE_SECS` (Tap #26). The XTM on `#fadersroute` keeps 2 `parec`
  (the 5.1 meter tap and the MXL input writer), not 10; a read shows a moving meter in about 0.15 s.
- **Stop:** `SIGINT` / `SIGTERM` / `POST /api/abandon` / `--abandon` all end in `abandon_ship()`: every Tap sink and
  loopback unloaded, playback handed back to the real speakers. The computer is never left silent.
- **Only Ward-Beck pages:** the Tap is on loopback, but so is every web page in the browser. So each request is
  checked (`core/utils/common/src/guard.rs`): a page's `Origin` must be a host that serves the XTM, over https (the exact hosts
  that the installers give local-network access; no other subdomain) or this machine (`http://127.0.0.1:*`, `localhost`); its own
  origin is echoed back, never `*`. Any other page gets 403, its preflight no CORS headers. A request with no
  `Origin` (curl, scripts, plugins) is a process on this machine and is answered. The `Host` must name this machine
  (DNS rebinding). Each refusal is logged once per origin. Add your own with `WBS_ALLOW_ORIGINS`
  (`https://studio.example,https://*.plant.example`) and `WBS_ALLOW_HOSTS`. CI proves it with a hostile page in
  headless Chrome (`host/tests/hostile-origin.mjs`). The remote procedure port (`:9016`) has the same rule for web
  pages; a program that sends no `Origin` is answered there under any host name, from the network too.
- **Feedback guard:** a microphone source is metered but never looped to the speakers.
- **Dry run:** `WBS_DRY_RUN=1` changes nothing in the live audio graph, for a second Tap beside a running one
  (`WBS_PORT`, `WBS_SHM_BASE`). It starts the same applications as a real Tap.
- **Install profile** (`core/utils/common/src/profile.rs`, [docs/INSTALL-PROFILES.md](docs/INSTALL-PROFILES.md) §2): `listen`
  (default), `local`, `full` or `lab`, from `--profile`, `WBS_PROFILE`, or `profile` in `tap.json` (`~/.config/ward-beck-audio-tap/`,
  `WBS_CONFIG` names another file). Listen receives but never transmits or announces; Local also binds 127.0.0.1 and
  joins nothing. `GET /api/profile`; `POST /api/profile {"profile": "listen"}` (from this machine only) switches it
  live and saves it. A transmitter the profile refuses answers 409 `{"refused": …}`.
- **TEST MODE** (`profile::test_mode`, docs/DEPLOYMENT.md): one switch in any profile over the test transmitters (ref
  tones, Bit Spitter set, batch, arpeggio, Shepard tones, DA outputs, Discovery's wrapped streams). Off (the default) holds them all off
  the wire, at the start too, and their keys show the yellow dot alarm "TEST MODE"; on brings them back as they were
  left. It does not stop timecode and clock senders. The streams that the clocks, the scoreboard and the ANC (ancillary data) senders give to Discovery count as wrapped: their packets still go out, but Discovery does not announce them while it is off. The TEST MODE key in the XTM's SETTINGS, `POST /api/profile {"test_mode": true}` or `WBS_TEST_MODE`.
- **The site ("Tap with benefits")** (`core/utils/common/src/site.rs`): with an XTM `dist/` found by `--site <dir>`,
  `WBS_SITE` (old name `WBS_XTM_DIR`), `site` in `tap.json`, `site/` (or `xtm/`) beside the binary, or
  `~/.local/share/ward-beck-audio-tap/site`, `http://localhost:8467/` is the XTM, served from disk (offline), and the
  Tap page moves to `/tap`. `--site off` turns it off. `/api/status` and `/api/version` show which XTM it is
  (`site-version.json`). The release pins the XTM by the commit in `XTM_REF` and ships each OS twice: the Tap alone,
  and `-site` with the XTM beside it (`.github/actions/build-site`; Docker `:site`).

### Following one sound through

1. A browser plays music to **To Tap** (`wbs_input_bus`).
2. The patchbay loops it to the meter tap and the insert bus; the MXL engine reads it into a flow.
3. The ROUTER sends that flow to RTR 1; the FILTERS bucket's M462 reads RTR 1, equalises it, writes its own flow.
4. A fader strip reads the M462's flow; its bus is summed into the master flow.
5. The master flow goes to HW 1 (the speakers) and to an AES67 transmitter; its SDP lists steps 1–4.
6. The XTM page, wanting `/api/faders`, sees the fader move and the meters on the flow stream; nothing it does not
   show is computed.

---

## 🎛️ The PipeWire buses (patchbay)

```
   [ Desktop Audio / YouTube / DAW ]
                   │
                   ▼
       wbs_input_bus (Null Sink)
                   │
         ┌─────────┴─────────┐
         ▼                   ▼
  wbs_meter_tap        wbs_insert_bus
 (Direct to XTM-4)     (Optional Processing / Bypass)
         │                   │
         │         ┌─────────┴─────────┐
         │         ▼                   ▼
         │   Physical Speakers   wbs_test_point
         │   (Feedback Guarded)  (Audio Analysis)
         ▼
  [ Ward-Beck XTM-4 Web Visualizer ]
```

1. **`wbs_input_bus`**: Isolated virtual null-sink capturing system playback.
2. **`wbs_meter_tap`**: Parallel mult tapped directly by XTM-4 and internal VU meters.
3. **`wbs_insert_bus`**: Inserter stage allowing real-time DSP bypass or external processing.
4. **`wbs_test_point`**: Secondary tap for analysis tools, spectrum analyzers, or recording.
5. **Physical Speaker Split**: Mirror leg feeding room speakers or headphones, equipped with an **acoustic feedback guard** that automatically blocks direct microphone loops.

---

## 🚀 Quick Start

> Docker and native Linux packaging: see **[docs/DEPLOYMENT.md](docs/DEPLOYMENT.md)**. Step by step with pictures: **[the manual](docs/manual/index.html)**.

### 1. Download and install

**Linux** (x86_64 and ARM64; PipeWire or PulseAudio):

```bash
curl -LO https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/ward-beck-audio-tap-linux.tar.gz
tar xzf ward-beck-audio-tap-linux.tar.gz
cd ward-beck-audio-tap-linux
bash install.sh
```

The installer asks what this Tap may do on the network (Listen only, Full node, Local only or Lab; no default), shows
one list of everything it will change and asks once. From a script: `bash install.sh --profile full --yes`. It
installs `ward-beck-audio-tap` to `~/.local/bin/` as a systemd user service that starts with your desktop session.

**Windows** (developer preview): unzip [ward-beck-audio-tap-dos.zip](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/ward-beck-audio-tap-dos.zip)
and double-click `WARD-BECK-TAP.bat` (no installation). **macOS** 14.2+ (developer preview): unzip
[ward-beck-audio-tap-macos.zip](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/ward-beck-audio-tap-macos.zip)
and run `bash install.sh` in Terminal.

### 2. Open the XTM and see the meters

Open **https://xtm.wbsps.ca** (or [ward-beck.ca](https://ward-beck.ca)); if the browser asks to reach devices on your
network, allow it. Play some sound on the computer. On a meter, press an **INPUT** key: INPUT 1 to 4 are the router's
MTR 1 to 4, and **INPUTS → ROUTING** changes what feeds them. The Tap's own page is **http://127.0.0.1:8467**.

### Build from source

One native binary, written in Rust. `linux/run.sh` builds it on first use (needs [cargo](https://rustup.rs), and
`libasound2-dev libudev-dev pkg-config libclang-dev`). The generators come from the
[Ward-Beck Generators](https://github.com/WardBeckSystems/M452S-Generators.WBSps.ca) submodule, so clone with
`--recursive`.

```bash
git clone --recursive https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap.git && cd Ward-Beck-Audio-Tap
linux/run.sh             # = cargo build --release && target/release/ward-beck-audio-tap
linux/run.sh --no-browser # headless; also --check (self-test) and --abandon (teardown)
linux/install.sh         # or install what you built as the user service
```

### Docker (deployable image)
```bash
mkdir -p /dev/shm/mxl
export UID GID=$(id -g)
docker compose -f linux/docker-compose.yml up -d --build      # builds the image and starts it
```
The container shares the host network, your PipeWire/Pulse sockets, `/dev/shm/mxl` and
`/dev/snd`, and runs as your user. It gets no system D-Bus: mDNS discovery through Avahi is
[opt-in](docs/deploy/linux-docker.md#mdns-discovery-opt-in). PTP is read passively from the APK
MQTT broker. Step-by-step instructions for the TAP, the CBC / Radio-Canada MXL test set
(`./start-mxl-demo.sh`), PTP, SAP/SIP, Avahi discovery and XTM, with live service checks, are
on the TAP's own page, **http://127.0.0.1:8467**: each live check in its bucket (TAP API, SAP, PTP, SIP, MXL) has a
SETUP key with its part of the guide.

---

## 🛡️ Built-in Acoustic Feedback Protection

Bare loopback commands can accidentally link live physical microphones directly into physical speakers, causing immediate acoustic feedback howling. 

**Ward-Beck Audio Tap** includes kernel-level safety logic:
- Physical microphone sources are visually flagged with `🎤 [Mic/Input]`.
- If a microphone source is selected, it is metered on the VU taps but **automatically blocked from directly routing to physical room speakers**, preventing loud feedback while keeping metering intact.

---

## 🌐 HTTP REST API & Telemetry

The full description, with request bodies, is in [docs/HTTP-API.md](docs/HTTP-API.md).

The daemon provides a CORS-enabled HTTP server on port `8467`:

| Endpoint | Method | Description |
|---|---|---|
| `/` | `GET` | Local telemetry dashboard & gateway to live visualizer (`ward-beck.ca`) |
| `/api/status` | `GET` | JSON status, telemetry, meter dBFS/VU levels, and routes. It is megabytes with a big network (every NMOS source): `?fields=source_count,selected_source` makes and sends only those keys |

| `/api/aes67` | `GET`, `POST` | The AES67 transmitters. `running` is the switch: a transmitter that is on sends from its start until it is switched off: the source audio, or paced silence while the source gives none. `idle` is true while it sends silence because its source gave no audio for 2 seconds. `blocked` is true while its packets do not leave (a loop, no GStreamer pipeline, a send error; `error` says why); `packets` counts only what was handed to a socket or a pipeline. `?fields=flow_id,running&flow=a,b` (on a POST: `"fields"`, `"flow"` in the body) gives only those keys (`flow_id` always) and transmitters; the whole answer is about 300 kB, 70 % of it SDPs. `"flow": ""` gives no transmitter |
| `/api/set_source` | `POST` | Switch active patch input source (`{"source": "name"}`) |
| `/api/toggle` | `POST` | Toggle route legs (`{"route": "meter_tap \| insert_stage \| speaker_split \| test_point_split"}`) |
| `/api/restart` | `POST` | Re-initializes virtual buses from clean state |
| `/api/abandon` | `POST` | Emergency teardown: unloads all virtual modules and restores hardware default sink |
| `/api/params` | `GET` | The parameter registry: `?since=rev` (only values changed after it), `&module=faders`, `&limit=500&from=i` (a page; `more` is the next `from`); each with path, label, kind, range, GET + pointer, POST + body, `on_air`, value |
| `/api/params` | `POST` | Set one parameter through its module (`{"path": "faders/3/level", "value": -12}`; a number clamped, an enum checked; `{"path"}` alone fires an action) |

### MXL domains and flows

The TAP reads every MXL domain under the shm base (`/dev/shm/mxl`, or `WBS_SHM_BASE`), not only its own
(`apps/mxl`, `scan_all_domains`).

- **Nested domains.** The scan goes up to 4 folders deep. CBC containers mount `/dev/shm/mxl/domain_1` as
  their MXL root, so a domain they pick lands in `domain_1/<domain>/` (for example
  `/dev/shm/mxl/domain_1/domain-wbs-test-signals/`). A folder counts as a domain when it has a
  `domain_def.json` or at least one flow folder with a `flow_def.json`.
- **Same-label domains merge.** Domains are keyed by `label` from `domain_def.json` (else the folder name).
  Two folders with the same label become one entry; their flows are merged, deduplicated by `flow_id`.
- **Per flow**, the scan adds to `flow_def.json`: `domain_label`, `domain_id`, `folder`, `path`, `flow_id`
  (`id`, else `flow_id`, else the folder name without `.mxl-flow`), `active` (true while the writer holds
  the lock on `data`, the MXL convention), `started_at` (Unix seconds: folder birth time, else the
  `flow_def.json` mtime) and `age_sec` (seconds since `started_at`).

**Receivers and the test point take a flow from any domain.** A receiver of kind `mxl` names a flow by
`flow_id`, `id` or folder name. The TAP's own engine flows are tried first; anything else is read in the
CBC continuous-flow layout (`ExtFlow`, cached 5 s per flow id):

| File | Offset | Type | Field |
|---|---|---|---|
| `data` (2064-byte header) | `0x30` | u32 | batch size hint (frames per read, clamped 1 to 48000) |
| | `0x88` | u32 | channel count (used when `flow_def.json` has no `channel_count`) |
| | `0x8C` | u32 | ring length in frames (0 = not receivable) |
| | `0xC8` | u64 | absolute head index; ring position = head mod ring length |
| `channels` | | float32 LE | planar ring: channel `c`, frame `i` at byte `(c * ring_length + i) * 4` |

Sample rate comes from `flow_def.json` (`sample_rate`, a number or `{numerator}`; default 48000).
All integers are little-endian.

**API fields.** `GET /api/mxl` returns `domains`: the scan above, as
`{label: {id, label, path, description?, flows: [...]}}`. `GET /api/status` carries the same object as
`all_domains`; the patchbay lists those flows as MXL sources.

---

## 📦 Requirements

- **Linux**: Ubuntu, Debian, Fedora, Arch Linux, openSUSE, or any distribution running PipeWire or PulseAudio.
- **Rust**: 1.80+ to build (`cargo build --release`); the result is a single binary with the UI pages built in.
- **Audio utilities**: `pulseaudio-utils` (`pactl`, `parec`, `pacat`); optional `pipewire-bin`, `wireplumber`, `alsa-utils`, `avahi-utils` for the pipeline and AoIP layers.

---

## 🦀 Source Layout

Every application is its own crate under `apps/` (or an XTM module's `rust/` under `modules/`) and depends only on `core/` and `utils/` (checked by `host/tests/modular.rs`). It
plugs into the host with `plug()`: its HTTP routes, its start-up work, and the service it offers
the others (`wbs_plugin::services::mxl()`, `aoip()`, `patchbay()`, ...). A service nobody provides
answers with an inert default, so any application can be left out of a build.

| Application | Routes | Offers |
|---|---|---|
| `apps/x-companions` | `/api/companions` | COMPANIONS: the importer and wrapper of Bitfocus Companion plugins (needs Node) |
| `apps/x-vlc` | `/api/vlc` | VLC REMOTE: a relay to the web interface of a VLC media player |
| `apps/x-camera-follow` | `/api/camera-follow`, `/api/camera-follow/log` | CAMERA FOLLOW: an automatic camera director; an ATEM switcher or the VISION MIXER follows the person who talks ([README](apps/x-camera-follow/README.md)) |
| `apps/daw` | `/api/daw` | The list of Ward-Beck plug-ins that run in a DAW (Digital Audio Workstation) on this computer |
| `apps/ledger` | `/api/ledger` | The asset ledger: what happened to each recording, and the scrubber that finds changed audio ([utils/asset-ledger](utils/asset-ledger/README.md)) |
| `apps/audio-profiles` | `/api/audio-profiles` | The loudness of finished recordings and imported files, measured in the background for MATCH ([README](apps/audio-profiles/README.md)) |
| `apps/as-run` | `/api/as-run` | The as-run log: what the players really played, beside a planned log; the recordings of a day log, its plan and the cue markers in the catalogue; the short log of the cart rack ([utils/as-run-log](utils/as-run-log/README.md)) |
| `apps/delivery` | `/api/delivery` | Delivery packages: files rendered to a delivery profile, checked, with a manifest ([utils/delivery-package](utils/delivery-package/README.md)) |
| `apps/recording-player` | `/api/recording-player` | Four players of finished recordings and virtual clips, by UUID and to the sample, with MATCH and a comparison of two ([utils/recording-player](utils/recording-player/README.md)) |
| `apps/snapshot` | `/api/snapshot` | Snapshots and cues of the console |
| `apps/proxies` | `/api/proxies` | Peak files, waveform pictures and Opus listening proxies of finished recordings, in a cache ([utils/audio-proxies](utils/audio-proxies/README.md)) |
| `apps/import` | `/api/import` | IMPORT: audio files from a card, a folder or an upload into a store, verified by their hash, with every header in one record ([utils/ingest](utils/ingest/README.md)) |
| `apps/patchbay` | `/api/status`, sources, routes, test tone, Bit Buddy, Reset All, restart | the TAP buses, sources and meters |
| `apps/mxl` (`wbs-mxl-app`; the ring itself is `core/utils/mxl`) | `/api/mxl*` (rings, waveform, binary `/pcm`, levels, slice), `/api/bitspitters`, `/api/bitspitter/<1·2·4·8·16>` | the MXL / EBU DMF shared-memory data plane: the **WBS reader and writer** |
| `apps/mxl-sdk` | `/api/mxlsdk` (`reader` WBS/MXL, `writer`, `flows`), `/api/mxlsdk/compare?flow=` | the **MXL reader and writer**: the official MXL SDK (submodule `MXL-SDK` = github.com/dmf-mxl/mxl, untouched; `linux/build-mxl-sdk.sh` builds libmxl, loaded at run time, `WBS_MXL_SO` overrides). Either reader in play; the MXL writer copies the engine's flows into `domain-wbs-mxl-sdk`; compare reads one flow through both |
| `apps/receivers` | `/api/testpoint`, `/api/receiver` | the test point and the network / MoIP receivers |
| `apps/aoip` | `/api/aoip*` | SAP / SDP, SIP, the PTP sniffer and the PTP leader |
| `apps/aes67` | `/api/aes67` | AES67 transmitters (RTP + SAP + RAVENNA per flow; the Bit Spitter set on .11–.15, its 16 ch at 125 µs and as 2 × 8 on .16–.18, its 44.1 / 88.2 / 96 kHz flows on .19–.21, its 8-channel arpeggio song (`/api/arpeggio`: a 4-bar × 4-octave note roll per channel) on .22; every one GOOD / BAD / UGLY; each mirrored by an ipMXL-67-30-gst twin on .101–.122) |
| `apps/room-response` | `/api/room-response` | the measured decay of a room: a logarithmic sine sweep on `wbs-room-sweep` (no default output), one chosen microphone flow, the impulse response and its decay slices for CM-6 WATERFALL ([docs/HTTP-API.md](docs/HTTP-API.md)) |
| `apps/discovery` | `/api/discovery` | **Discovery**, the flow discovery engine in three columns: sources in the wild (SAP with its raw SDP, RAVENNA sessions with their SDP by RTSP, NMOS nodes, Dante devices: only what answered), this Tap's own transmitters, and wrapped pseudo devices (a wild stream, a pasted SDP or an RTSP URL, homogenized in Dante's line order and announced again on SAP and / or RAVENNA, :9011); AUTO translation with RAV2SAP's 35 s wait and no doubles; `.r2s` import / export; it also announces the streams other plugins own, through its service (DISTRIBUTION's DA outputs) |
| `apps/ipmxl` | `/api/ipmxl` | **ipMXL-67-30-gst**, the GStreamer streamer (IPMX · MXL · AES67 · ST 2110-30 · gst): the twin transmitters' and the `gst` receivers' pipelines. Optional: without GStreamer it says how to install it ([docs/ipMXL-67-30-gst.md](docs/ipMXL-67-30-gst.md)) |
| `apps/hardware` | `/api/hw` | HW 1 / HW 2 and hardware inputs to the sound cards |
| `modules/Monitor.WBSps.ca/rust/headphones` | `/api/headphones` | headphones on Cue/HP and every hardware output's M475A monitor (soft start, limiter, ceiling) |
| `apps/inserts` | `/api/inserts` | the module DSPs (M404, M462 / A / B, M464, M466, M467) as inserts in the receivers' path; each control of an insert in a chain is a parameter `inserts/<slot>/<module>/<setting>` |
| `apps/console1` | `/api/console1` | The Softube Console 1 and Console 1 Fader on the MIDI ports that you pick. No port is picked at first. Not tested on a unit ([docs/MIDI.md](docs/MIDI.md)) |
| `apps/racks` | `/api/racks`, `/api/racks/flows`, `/api/racks/pairs`, `/api/racks/video` | the FILTERS / COMPRESSOR buckets: each module an MXL reader → DSP → MXL writer; the M423's picture delay ([utils/video-delay](utils/video-delay/README.md)) |
| `modules/P160.WBSps.ca/rust` | `/api/pods` | the P160 bucket: POD16 stereo audio faders and the fader side module |
| `modules/PreMix.WBSps.ca/rust` | `/api/premix` | the PRE-MIXERS bucket: two M457 4 × 2 pre-mixers (SENSITIVITY, MIXER LEVEL, A / B onto two summing buses) and the M457A master (MIX or EXTERNAL, MASTER LEVEL); six N-channel flows wbs-premix-… |
| `modules/SUB MODULE - ENGINE.PLACE.WBSps.ca/rust/stage` | `/api/stage` | the STAGE: a 3D set of sixteen positions, each an MXL receiver summed to mono; where it stands its pan (across L … R, depth front … surround), how tall its level (−60 off … +10 dB); one mix, wbs-stage-mix, 2.0 / 4.0 / 5.1, MASTER |
| `modules/SUB MODULE - ENGINE.PLACE.WBSps.ca/rust/venues` | `/api/arena`, `/api/stadium`, `/api/studio`, `/api/gathering`, `/api/audience`, `/api/concerthall`, `/api/openfield`, `/api/bobsleigh`, `/api/tennis`, `/api/pingpong`, `/api/hockey`, `/api/boxing`, `/api/swimming` | the places mixed like the STAGE, sixteen positions each (where it stands = pan, how tall = level): ARENA in the round (angle = direction, distance from the centre = focus), STADIUM an oval bowl (and distance = lateness, 343 m/s, gliding), STUDIO the live room (across = L … R, depth = how much room reverb), GATHERING and STUDIO AUDIENCE (the audience behind turning to the surrounds), CONCERT HALL (the orchestra on the stage, the stalls behind, a long warm hall), OPEN FIELD (no walls: as the ARENA, late and quieter by distance, 50 m); the SPORTS BOBSLEIGH, TENNIS, PING PONG, HOCKEY, BOXING, SWIMMING (as the ARENA, late by each venue's size, outdoors quieter by distance, indoors in their room); one M477 MASTER each, 2.0 / 4.0 / 5.1, wbs-<place>-mix |
| `modules/Cart-Library.WBSps.ca/rust` | `/api/carts` | the CARTS bucket: the cart library (~/Music/Carts or WBS_CARTS_DIR; WAV, AIFF, FLAC, MP3, AAC / M4A, ALAC, Ogg Vorbis), its playlists (carts.json, SAVE / SAVE AS / DELETE) and eight PL400 four-cart players (PLAY from the top / stop, LOOP, the top screw = next four tracks); one stereo flow each, wbs-carts-pl400-1 … 8 |
| `modules/COMS.WBSps.ca/rust` | `/api/coms` | the INTERCOM (COMS) bucket: M451 talkback, eight M494 lines, two IFBs, the matrix |
| `modules/Sprockets.WBSps.ca/rust` | `/api/sprockets` | SPROCKETS: the timecode-locked multitrack Broadcast WAVE recorder and player |
| `apps/ntp` | `/api/ntp` | NTP status, configuration and the log of answers |
| `apps/nmos` | `/api/nmos` | NMOS IS-04 / AoIP device discovery |
| `apps/pipeline` | `/api/pipeline*` | the ALSA → PipeWire → MXL → AoIP report |
| `apps/listen` | `/api/listen` | "What should the meters hear?" picker |
| `apps/watermark` | `/api/watermark` | the Nielsen watermark on any flow (Nielsen's licensed PCM decoder, when installed) or HLS stream (Nielsen ID3 tags); shown on the XTM loudness scope |
| `apps/cbc` | `/api/cbc/*` | CBC / Radio-Canada MXL test-set proxy |
| `apps/diagnostics` | `/api/diagnostics*`, `/api/log` | the report and bundle a tester sends |
| `apps/setup` | `/api/settings` | every app's saved state in one go (the .WBS console file) |

The host keeps only the transport: the dashboard (`/`, `host/web/`), the SSE meter stream and shutdown.

`cargo test` runs every crate's unit tests. For side-by-side testing next to a running daemon:
`WBS_PORT=18467 WBS_SHM_BASE=/tmp/mxl-test WBS_DRY_RUN=1 target/release/ward-beck-audio-tap --no-browser`
(dry run skips every change to the live audio graph). See [TEST.md](TEST.md) for the tests of the shell.

---

## 🧾 Files

The shell: the host, the plugin contract and the shell libraries (`core/utils/mxl`, `utils/rackio` and `utils/sdp` list
their files in the comment of their `lib.rs`). Each application in `apps/` and each module in
`modules/<repo>/` lists its own files.

| File | Job |
|---|---|
| `host/src/main.rs` | The entry point: the command line, `plug_all()`, the self-test (`--check`), the signal handlers, the start |
| `host/src/http.rs` | The routes of the Tap port: the guard, the demand, GET / POST to the plugins, `/api/abandon`, the bind |
| `host/src/server.rs` | The HTTP/1.1 transport: the worker pool, the request parse, the response, the stream slots |
| `host/src/site.rs` | The site files (an XTM `dist/`) from disk: locale paths, app routes, cache headers |
| `host/src/panels.rs` | The intercom panel sockets (M7880 on 7881 … 7888, M7886 on 7891 … 7898) |
| `host/src/sockets.rs` | The WebSockets: the ingest socket (`/api/ingest/…`) and the egress socket (`/api/egress/…`) |
| `host/src/stream.rs` | The Server-Sent Events: the meter stream and the flow (`/api/stream/flow`, `/api/stream/want`, `/api/stream/stats`) |
| `host/src/pages.rs` | The pages connected to the Tap (origin, headless or not, connected since, open streams), added as `pages` to `GET /api/computer` |
| `host/build.rs` | Writes `plug_all()` from the `[dependencies]` of `host/Cargo.toml` |
| `host/tests/modular.rs` | The modularity test: no crate depends on a plugin |
| `host/web/tap.html` | The Tap page |
| `core/plugin/src/lib.rs` | The plugin contract: the `Plugin` trait, `Endpoint`, `Device`, `Egress`, `endpoints!()` |
| `core/plugin/src/registry.rs` | The list of plugged-in plugins, and the calls that route each request and start-up step to them |
| `core/plugin/src/services.rs` | The services that the applications offer each other, each with an inert default |
| `core/plugin/src/params.rs` | The parameter registry (`/api/params`, `/api/plugins`) |
| `core/plugin/src/path.rs` | The signal path of each MXL flow, for the SDP of the transmitters |
| `core/plugin/src/reply.rs` | The answer of a route, and the query / body helpers |
| `core/plugin/src/buses.rs` | The names and channel maps of the TAP buses |
| `core/plugin/src/batch.rs` | The Bit Spitter batch flows and their multicast groups |
| `core/utils/common/src/lib.rs` | The process settings (port, MXL root, dry run), the shutdown flag, the panic guard, dB helpers |
| `core/utils/common/src/cmd.rs` | Run a command with a timeout; find a program on PATH |
| `core/utils/common/src/guard.rs` | Which callers can talk to the Tap port and the RPC port: the Origin and Host checks, the CORS headers |
| `core/utils/common/src/pactl.rs` | The audio-graph commands, with the dry run |
| `core/utils/common/src/lock.rs` | The re-entrant state lock (Python STATE_LOCK) |
| `core/utils/common/src/clock.rs` | Unix time and TAI time |
| `core/utils/common/src/demand.rs` | The demand gate: the Tap works only while something needs it (XTM #36) |
| `core/utils/common/src/profile.rs` | The install profile, its gates and `tap.json` |
| `core/utils/common/src/profile/upstream.rs` | The UPSTREAM lamp: the Tap hears its own announcements |
| `core/utils/common/src/site.rs` | The lookup of the site that the Tap serves |
| `core/utils/values/src/lib.rs` | Loose JSON request values (switch, text, number) and rounding to decimal places; [docs/PYTHON-COMPATIBILITY.md](docs/PYTHON-COMPATIBILITY.md) |
| `core/utils/log/src/lib.rs` | The log: console, rotating file, in-memory tail, limited repeats, failed commands |
| `core/utils/log/src/clients.rs` | The clients of the Tap: who connects, and the summary of each minute |
| `core/utils/sys/src/lib.rs` | The OS calls: signals, sessions, file locks, symlinks, SO_REUSEPORT, interfaces |
| `core/utils/sys/src/loopback.rs` | Windows only: the WASAPI loopback capture |
| `core/utils/net/src/lib.rs` | The address of this host and the RFC 7273 reference clock |
| `core/utils/plugin-build/src/lib.rs` | The build step of a plugin: its endpoint catalogue |
| `core/utils/nmos-model/src/lib.rs` | The NMOS IS-12 device ids and URLs; `model.rs` / `classes.rs` the MS-05-02 device model (IS-12 serves it, SNMP and Ember+ mirror it) |
| `core/utils/tally/src/lib.rs` | The one store of IS-07 tallies; `tally.rs` one tally's IS-07 messages (IS-07 serves it, SNMP mirrors it) |

---

## Reference documents

- [docs/releases/next-pfl-afl.md](docs/releases/next-pfl-afl.md): PFL, AFL and the SOLO mode (not yet released)
- [docs/releases/next-send-budget.md](docs/releases/next-send-budget.md): Send budgets on network adapters (not yet released)
- [docs/releases/v26.12.31.md](docs/releases/v26.12.31.md): Ward-Beck Audio Tap 26.12.31
- [SBOM.md](SBOM.md): Software Bill of Materials (SBOM) — Ward-Beck-Audio-Tap
- [docs/PAM-DESIGN.md](docs/PAM-DESIGN.md): Production asset management: the one design of the recordings, the catalogue, the ledger and the delivery, and where each part lives
- [docs/AUDIO-FORMATS.md](docs/AUDIO-FORMATS.md): The audio file formats that each part reads and writes, RF64 above 4 GB, FLAC copies, and edit lists
- [docs/AUDIO-FILE-WRITERS.md](docs/AUDIO-FILE-WRITERS.md): Every writer of audio files, and the rule that a finished recording is not written to
- [docs/METADATA-IN-FILES.md](docs/METADATA-IN-FILES.md): What goes into a sidecar and what into a header, which file is never touched, and which record wins
- [reaper/README.md](reaper/README.md): Actions for REAPER that insert a recording by its UUID and find it again after it has moved
- [docs/ELASTIC-DSP.md](docs/ELASTIC-DSP.md): Elastic DSP: the console and the intercom grow with the show, never a dropout
- [docs/GPU.md](docs/GPU.md): GPU compute for the Tap's DSP (experimental)
- [docs/PROCESSES.md](docs/PROCESSES.md): One process for each job
- [docs/SITE-SIGNING.md](docs/SITE-SIGNING.md): Signing of site.zip
- [docs/TALLY-LAMPS.md](docs/TALLY-LAMPS.md): Tally lamps: the sACN channel map and the MQTT topics
- [docs/deploy/linux-native.md](docs/deploy/linux-native.md): WARD BECK TAP on Linux, native (no Docker)
- [docs/deploy/windows-deploy.md](docs/deploy/windows-deploy.md): WARD BECK TAP on Windows: deployment and packaging
- [docs/deploy/windows-native.md](docs/deploy/windows-native.md): WARD BECK TAP on Windows 10/11 (native)
- [docs/manual/kit-runs.md](docs/manual/kit-runs.md): IP Plant Kit: outside install runs
- [docs/releases/v2.2.2.md](docs/releases/v2.2.2.md): Ward-Beck Audio Tap 2.2.2
- [docs/releases/v2.2.3.md](docs/releases/v2.2.3.md): Ward-Beck Audio Tap 2.2.3
- [docs/releases/v2.2.4.md](docs/releases/v2.2.4.md): Ward-Beck Audio Tap 2.2.4
- [docs/releases/v2.2.5.md](docs/releases/v2.2.5.md): Ward-Beck Audio Tap 2.2.5
- [docs/releases/v2.2.6.md](docs/releases/v2.2.6.md): Ward-Beck Audio Tap 2.2.6

## No connection or affiliation

This is an independent project. It has **no connection to, affiliation with, sponsorship by or endorsement from** any
company, broadcaster, standards body or project named in it, including CBC/Radio-Canada (its MXL test set), Nielsen (the watermark and ID3 formats), the Linux Foundation and the EBU (MXL / Dynamic Media Facility), AMWA (NMOS), SMPTE (ST 2110, ST 2059), the AES (AES67), RAVENNA, Dante, NVIDIA, Apple, Microsoft, Google (Chrome), Docker, GitHub, PipeWire, PulseAudio and ALSA.

Those names, and any trademarks they carry, belong to their owners. They are used here only to say what this software
works with, reads or follows (a format, a protocol, a standard, a test set), which is a description, not a claim of any
relationship. Nothing here is a product of those organisations, and they do not support it: questions go to this
repository's issues, never to them.

## 📄 License

Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
