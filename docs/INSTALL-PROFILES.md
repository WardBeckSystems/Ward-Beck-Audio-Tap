# Ward-Beck Audio Tap: install profiles, "Tap with benefits", the Tap's own bucket

The reference for the install profiles, the two installs and the Tap page. Written as a plan on 2026-12-10;
each item below says what was built and where. Paths are relative to `Ward-Beck-Audio-Tap/` (Tap) or
`XTM.WBSps.ca/` (XTM). The profile table is kept here only (§2); the other pages link to it:
[README.md](../README.md), [DEPLOYMENT.md](DEPLOYMENT.md) (`tap.json`, flags, every `WBS_*` variable),
[linux](../linux/README.md) / [windows](../windows/README.md) / [macos](../macos/README.md) READMEs, the manual
([manual/linux.html](manual/linux.html)) and [deploy/linux-docker.md](deploy/linux-docker.md).

## Status (2026-12-12)

| Item | What | Issue | State |
|---|---|---|---|
| 1 | Serve the site on :8467 | [Tap #1](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/1) | done |
| 2 | Site lookup and flags | [Tap #2](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/2) | done |
| 3 | XTM: same-origin Tap base (`tapBase()`) | XTM | done (`src/core/tap-base.ts`) |
| 4 | Release: build and pin the site | [Tap #3](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/3) | done |
| 5 | Version in step | [Tap #4](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/4) | Done: `/api/version`; the XTM reloads a stale copy or shows VERSION; release-increment pins `XTM_REF` |
| 6 | Installers: with-benefits option | [Tap #5](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/5) | done |
| 7 | Profile core | [Tap #6](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/6) | done |
| 8 | Gate the transmitters | [Tap #7](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/7) | done |
| 9 | Gate the announcers | [Tap #8](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/8) | done |
| 10 | Local-only | [Tap #9](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/9) | done |
| 11 | TEST MODE | [Tap #10](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/10) | built |
| 12 | Lab profile: QC + CBC | [Tap #11](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/11) | built; the clean Docker box test is left |
| 13 | Lab: NVIDIA commissioning | [Tap #12](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/12) | built; the lab box with an NGC key is left |
| 14 | Installers: profile and firewall | [Tap #13](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/13) | built; the VM install per OS is left |
| 15-17 | XTM `tap.html`, TX-8, Sound server and Profile faces | [XTM #48](https://github.com/WardBeckSystems/XTM.WBSps.ca/issues/48) | done |
| 18 | Tap embeds the built page | [Tap #14](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/14) | done |
| 19 | Docs | [Tap #15](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/15) | done |
| 20 | Site self-update with the user's OK | [Tap #16](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/16) | built; the run against a real release with the site assets is left |

---

## 0. What exists today (short)

**Install and release**
- Since 2026-12-22 Windows ships as the DOS release (`dos/`, `-dos.zip`, no installer). What this document says about `windows/install.ps1` is history.
- One binary `ward-beck-audio-tap` (Tap `Cargo.toml` workspace, version 26.12.7). The XTM is 26.12.10-20 (`XTM package.json:3`). The two version lines are separate today.
- Linux: `linux/install.sh` uses the prebuilt binary or builds it (:17-32), installs GStreamer/chrony when it can (:36-70), runs setcap for PTP (:78), writes the Chrome LNA policy (:85-100), opens ufw/firewalld for UDP 319/320/5353/9875, RTP multicast and TCP 9010/9011 RTSP (:104-119), then installs and starts a systemd **user** unit (:121-131). The unit takes no arguments and has no `Environment=` (`linux/ward-beck-audio-tap.service:8`).
- Windows: `windows/install.ps1` uses one elevated block for the firewall rule and the Chrome/Edge LNA policy (:47-65), then a scheduled task at logon running `--no-browser` (:69-74).
- macOS: `macos/install.sh` sets up a LaunchAgent plist (:12, :56-67), socketfilterfw (:41) and the LNA policy via managed prefs (:47).
- `.github/workflows/release.yml` builds 4 targets (:50-53) and produces `-linux.tar.gz` (:255-266) and `-windows/-macos.zip` (:199-210), containing binary + OS folder + `docs/manual`. Nightly cron (:31) and `v*` tags (:25). Smoke run and e2e (:101-141), signing (:152-183). `docker.yml` publishes a GHCR image from `linux/Dockerfile` (:55-72). `ci.yml` runs test + clippy.
- **No configuration file.** Everything is set by env vars and a few flags (`host/src/main.rs:4-10`: `--no-browser`, `--local`, `WBS_PORT`, `WBS_BIND`, `WBS_DRY_RUN`, `WBS_IDLE_SECS` …).

**What goes on the wire, and its existing switches**
- `plug_all()` (`host/src/main.rs:31-76`) registers 40 plugins. `wbs_plugin::start_all` (`plugin/src/lib.rs:62-67`) starts all of them with no conditions (`main.rs:216`).
- AES67 transmitters are **already off until asked**: started by `POST /api/aes67` or `WBS_AES67=all` (`apps/aes67/src/lib.rs:46`, `autostart` :1935-1952). Other switches: `WBS_AES67_SAP=0` (:233-236), `WBS_AES67_TTL=0` host-only (:218-225), `WBS_AES67_NET` (:243). DRY_RUN turns off Bonjour/RTSP (:229-231).
- Discovery restores wrapped streams and announces them on SAP/RAVENNA after 35 s. It also browses RAVENNA/NMOS/Dante over mDNS (`apps/discovery/src/lib.rs:1227-1238`). The only switch is `WBS_DRY_RUN`/`WBS_DISCOVERY_LIVE` (:40, :79-81).
- DISTRIBUTION restores DAs from `dist.json`, with outputs `on: [true; 8]` by default, and announces them through Discovery (`modules/Distribution.WBSps.ca/rust/src/lib.rs:57-63, 318`).
- Arpeggio is restored from `arpeggio.json` (`apps/mxl/src/arpeggio.rs:90-98`). Bit Spitter synths start when their TX starts (`apps/mxl/src/spitters.rs:472`). The batch only starts via `/api/batch` (`apps/aes67/src/plugin.rs:22`).
- NMOS:
  - IS-07 node on :9013 with WS + MQTT + SIG + wild rx. Always on unless DRY_RUN (`modules/NMOS-IS-07…/rust/src/lib.rs:320-338`).
  - IS-12 node :9014 + controller. Advertises unless DRY_RUN (`modules/NMOS-IS-12…/rust/src/lib.rs:22, 45, 176`).
  - IS-04 browses Bonjour. Its toolkit runs Docker `rhastie/nmos-cpp` (:8010) + `amwa/nmos-testing` (:5000) and announces the registry over mDNS (`modules/NMOS-IS-04…/rust/src/toolkit.rs:1-30`).
- `WBS_DRY_RUN` is **too broad to serve as "listen only"**: it also skips every change to the live audio graph (`utils/common/src/lib.rs:141`).
- CBC: `apps/cbc` probes and proxies the cbcrc MXL hands-on services on 9600/9601/9602/9699 and serves `/CBC` (`apps/cbc/src/lib.rs:1-30`). The stack itself is `docker-compose.mxl-demo.yml` (mediamtx + cbcrc images pinned by digest, ports on 127.0.0.1 only, `/dev/shm/mxl`), started by `start-mxl-demo.sh`. Linux/amd64 only.
- NVIDIA NMOS: **not in any repo** (grep for nvnmos/holoscan/deepstream finds nothing).

**The Tap's own page and serving the site**
- `GET /` returns the built-in `host/web/tap.html` (`host/src/http.rs:28, 290-291`). That is 349 lines of vanilla HTML in the XTM-4 look: app/input picks, a CTRL-hold lock, Reset All, and a link to "Local XTM :8080" (`tap.html:165`). Other built-in page: `/CBC` (the bucket alone; each check module's SETUP key carries the deployment guide that was `/setup`).
- **Half of "with benefits" already exists.** `xtm_file()` (`host/src/http.rs:82-127`) serves an XTM `dist/` from `WBS_XTM_DIR`, or from `xtm/` beside the binary. Failing both, it **fetches from `WBS_LAUNCH_URL` (ward-beck.ca)**, so it does not work offline. The path falls back to index.html for app routes. Only the M7880/M7886 panel ports 7881-7898 use it (`http.rs:57-153`); `:8467` does not.
- Guard: loopback origins on any port are allowed (`utils/common/src/guard.rs`). An XTM served from `http://localhost:8467` passes with no changes.
- XTM: `dist/` is 14 MB and self-contained (the only https links are release downloads). It is a multi-page Vite build already: `main` + `controls` (`vite.config.ts:42`). The Tap address is hard-coded as `http://localhost:8467` in several places (`src/app/params.ts:31`, `api-hover.ts:53`, `midi-layer.ts:22`, `no-sound.ts:12`, `venue/pick.ts:19`, `app.ts:186`).
- XTM CI already builds with `submodules: recursive` (`.github/workflows/ci.yml:20, 40`), so the whole tree is public and buildable in Actions. `deploy.py` bumps `package.json` and uploads over FTP (:161-197).
- The faces the bucket needs:
  - Receivers: none on the Tap page (the RX-8 retired from the receivers tab, WebRouter 4ee66a7; XTM.WBSps.ca#148).
  - Generators: `Generators.WBSps.ca/web/views/bit-spitter-set-panel.ts`, `arpeggio-panel.ts`. Same repo as the Tap's `Generators/` submodule.
  - Transmitters: listed in `src/views/data-stream-view.ts`. No module face of their own.
  - Sound server: `src/app/no-sound.ts` (`/api/sound`, `apps/diagnostics/src/plugin.rs:16`).

---

## 1. Tap with benefits: one binary, two installs

**Design**
- Same binary. "With benefits" = the binary plus a `site/` folder: the XTM `dist/` plus `site-version.json` `{xtm_version, xtm_commit, built}`. Rename the lookup dir from `xtm/` to `site/` and keep `xtm/` as an alias.
- Site lookup order: `--site <dir>` > `WBS_SITE` (alias `WBS_XTM_DIR`) > `site` in the config file > `site/` beside the binary. `--site off` disables it.
- When a site is present on `:8467`:
  - `GET /` and every non-`/api/` GET is the XTM.
  - The Tap page moves to `/tap`, and `/tap` also works in the plain install.
  - `index.html` is sent `no-cache`; `assets/*` (hashed) is sent `immutable`.
  - The ward-beck.ca fetch fallback is **off**, so the install is fully offline.
- Plain install: `/` stays the Tap page. Panel ports keep today's fetch fallback, except in the Local-only profile, where it is off.
- The launch URL with a site is `http://localhost:8467/`, matching the XTM's hard-coded `localhost` so requests are same-origin. Without a site it stays `WBS_LAUNCH_URL`.
- XTM side: the Tap base defaults to `location.origin` when the page is served by a Tap (it detects `/api/status`, or a `<meta name="wbs-tap">` the Tap injects). The "download the Tap" prompts hide.
- Keeping in step: the Tap repo pins the XTM by a file `XTM_REF` (a tag or commit). It is not a submodule, because the XTM has 49 nested submodules.
  - `release.yml` gets a `site` job: checkout `WardBeckSystems/XTM.WBSps.ca@$XTM_REF` recursive, `npm ci && npm run build`, write `site-version.json`, upload `site.zip`.
  - The packaging jobs make two packages per OS: `ward-beck-audio-tap-<os>` and `ward-beck-audio-tap-<os>-site`.
  - docker.yml adds a `:site` tag.
  - The release-increment skill bumps `XTM_REF` together with the versions.
  - `/api/status` gains `tap_version` and `site: {xtm_version, commit} | null`. The XTM compares that with its own build-time version when served elsewhere, and shows a dot alarm when they differ.
- Installers: `install.sh --site` / `install.ps1 -Site`, or automatic when `site/` sits beside the binary. They copy `site/` next to the binary, and the uninstaller removes it.

**Issues**
1. **Serve the site on :8467.** `/` serves the site when present, `/tap` serves the Tap page, offline with no fallback, with cache headers.
   - Accept: with `site/` present and the network down, `/`, `/#routing`, `/fr-CA` and an `assets/*.js` all return 200. `/tap` returns 200. With no site, `/` is the Tap page as today. Hostile-origin test still passes.
2. **Site lookup and flags.** `--site`, `WBS_SITE`, `site/` beside the binary, `xtm/` alias, `--site off`.
   - Accept: unit tests on the order of precedence; `/api/status` shows `site`.
3. **XTM: same-origin Tap base.** Replace the 6 hard-coded `http://localhost:8467` constants with one `tapBase()`; hide the download prompts when served by a Tap.
   - Accept: XTM served from `127.0.0.1:8467` makes no requests to a different origin (DevTools / headless trace).
4. **Release: build and pin the site.** Add `XTM_REF`, the `site` job, `-site` packages for 3 OSes plus Docker `:site`, and a smoke test that fetches `/` and one asset from the `-site` package.
   - Accept: the nightly has 6 packages. The `-site` smoke test passes with the network blocked (`unshare -n` on Linux).
5. **Version in step.** `site-version.json`, `/api/status` versions, the XTM mismatch alarm, and release-increment bumping `XTM_REF`.
   - Accept: a deliberately stale `XTM_REF` shows the alarm. A release run updates the pin.
   - Done (Tap #4): `GET /api/version` gives `{tap_version, site}`. The XTM (`src/core/tap-version.ts`, rule in `version-match.ts`) reads it at start, each 5 min and when the Tap comes back. A page from the Tap with a different build reloads one time (sessionStorage flag). A hosted page shows the yellow dot alarm VERSION on the Profile screen in SETTINGS, both versions in the tooltip. `tools/release_increment.py` deploys the XTM before it tags the Tap and writes that commit into `XTM_REF`.
6. **Installers: with-benefits option** for all 3 OSes, with uninstall cleanup.
   - Accept: install, open `http://localhost:8467/` offline, uninstall, and no `site/` is left.
   - Done (#5): `.github/workflows/install-roundtrip.yml` installs each OS's `-site` package on a clean runner (Linux systemd user service, macOS LaunchAgent, Windows scheduled task), checks `/` is the XTM and `/tap` the Tap page (`host/tests/site-roundtrip-check.sh`), installs the plain package over it (the site stays), uninstalls, and checks no `site`, `site.new` or `site.prev` is left. It runs after each release on main, or by hand: `gh workflow run install-roundtrip -f tag=<tag>`. Offline serving is proven by `host/tests/site-offline.sh` in release.yml.

---

## 2. Install profiles

**Design**
- One config file, `tap.json`:
  - Linux `~/.config/ward-beck-audio-tap/`
  - macOS `~/Library/Application Support/Ward-Beck Audio Tap/`
  - Windows `%APPDATA%\Ward-Beck Audio Tap\`

  ```json
  { "profile": "full", "test_mode": false, "site": null, "overrides": { "announce": null, "transmit": null } }
  ```

  Precedence: `--profile <p>` > `WBS_PROFILE` > file > default `listen` (security audit M1: it was `full`, which opened every control port to the network with nothing asked). The existing `WBS_*` env vars stay and win over the profile for their own item.
- One gate set lives in `utils/common::profile`. It is consulted in plugin `start()` and in the POST handlers that would put something on the wire. A refused POST answers 409 `{refused: "profile listen: no transmitters"}`, which the XTM shows as a dot alarm.

| gate | listen | local | full | lab |
|---|---|---|---|---|
| receive multicast (AoIP/AES67 rx, SAP listen, mDNS browse, PTP sniff) | yes | **no** | yes | yes |
| transmit (AES67/ipMXL/DIST/batch/arpeggio flows) | **no** | **no** | yes | yes |
| announce (SAP send, RAVENNA/NMOS mDNS, RTSP 9010/9011, IS-07 :9013 / IS-12 :9014 nodes, toolkit registry) | **no** | **no** | yes | yes |
| bind | 127.0.0.1 | 127.0.0.1 (forced) | `WBS_BIND` | `WBS_BIND` |
| panel ports fetch fallback | yes | no | yes | yes |
| Docker extras (below) | no | no | no | **yes** |

A network adapter narrows these gates further: a wireless one is local only unless `tap.json` opens it
([DEPLOYMENT.md](DEPLOYMENT.md#network-adapters-and-wi-fi)).

- **TEST MODE** (user, 2026-12-10: "this is for a place called TEST MODE"): one switch, in any profile, set locally (Tap page, XTM SETTINGS, `POST /api/profile {test_mode}`), kept in `tap.json` (`"test_mode": false`):
  - What it holds: the ref tones, the Bit Spitter set, batch, the arpeggio, the Shepard tones, the OT157 oscillator, the two 8-channel generators (channel identification and diagonal), the DA outputs and Discovery's wrapped streams.
  - What it does not stop: timecode and clock senders (owner, 2026-12-26, Tap #31: "test signals only"). Today their Discovery announcements (and those of the scoreboard and ANC senders) are still held with the wrapped streams: the packets go out unannounced.
  - Off: none of them is on the wire, at boot or after; their keys answer with the yellow dot alarm "TEST MODE".
  - On: they all come back as they were left (today's restore), and a TEST MODE lamp glows on the Tap bucket and the XTM.
- **Lab profile** (Linux only; on other OSes the installer says so): full, plus the Tap starting and supervising, via the existing `toolkit.rs` Docker runner:
  - **QC:** the AMWA NMOS toolkit (`rhastie/nmos-cpp` registry :8010 + `amwa/nmos-testing` :5000), already in `toolkit.rs`, launched at start instead of by a button.
  - **CBC:** the cbcrc MXL hands-on stack (`docker-compose.mxl-demo.yml` + `start-mxl-demo.sh` logic moved into `apps/cbc` as a start/stop, with `/dev/shm/mxl` domain setup). amd64 only.
  - **NVIDIA commissioning** (user, 2026-12-10: "the nvidia comissioning things"): Holoscan for Media's NGC containers **NMOS Registry** and **NMOS Controller UI** (`nvcr.io/nvidia/holoscan-for-media/controller-ui`, 0.6.0: a browser graph, drag a sender onto a receiver to connect; `config.json` names the registry URL). Run by `docker run` like the AMWA toolkit, the controller pointed at the lab registry, so the Tap's senders/receivers (IS-04/05) are commissioned from NVIDIA's UI too. To check: whether pulls need an NGC API key (then the installer asks for one) and that no GPU is needed for these two (controller/registry only, not the Media Gateway).
- **SNMP** (user, 2026-12-12: "this SNMP module should be an installation option"): `install.sh --snmp | --no-snmp`, `install.ps1 -Snmp | -NoSnmp`. It is a line of the installer's list of changes, off unless chosen (user, 2026-12-16); an upgrade keeps `"snmp"` in `tap.json` (`WBS_SNMP=1|0` overrides it). Not installed: the plugin starts nothing and `/api/snmp` answers `{installed: false}`. Installed: MIB receivers, and an agent on UDP 161 (firewall opened for it) that is served only in profiles that announce. See [SNMP.WBSps.ca](https://github.com/WardBeckSystems/M161-SNMP.WBSps.ca).
- Installer: `install.sh --profile listen|local|full|lab`. **No forced default** (user, 2026-12-10: "the new install can be both either or"): the installer asks Listen only or Full node (and the others) every new install, an interactive menu with a TTY / a required `--profile` without one; an upgrade keeps the existing file. It writes `tap.json`.
    - Built (Tap #46): after the profile, one list of everything that will change and one question (`linux/install-list.sh`, shared with macOS; the same in `windows/install.ps1`). Nothing is installed before the answer; chrony and SNMP are off unless chosen; `--yes` for scripts; no terminal = an update keeps the choices, a new install stops with exit 2. Tests: `host/tests/install-list.sh`, `host/tests/install-list.ps1`.
  - Firewall rules follow the profile: local opens nothing; listen opens UDP in only (no RTSP TCP); full and lab as today, with lab adding TCP 8010/8011/5000 and the CBC ports.
  - Windows/macOS get the same choice (`-Profile`).
- `GET /api/profile` returns `{profile, gates, source}`. `POST /api/profile` (loopback only) **switches the profile live, locally** (user, 2026-12-10: "they should be able to control locally as well"): the gates change at once (transmitters/announcers stop or may start), from the Tap page's Profile module and the XTM's SETTINGS; only the bind address and firewall need the installer.

**Issues**
7. **Profile core.** `tap.json` + `--profile` + `WBS_PROFILE`, `utils/common::profile` gates, `/api/profile`.
   - Accept: unit tests for precedence and gate tables; `/api/status` and `/api/diagnostics` show the profile.
8. **Gate the transmitters.** aes67, ipmxl twins, DIST, batch, arpeggio refuse with 409 when `transmit` is off.
   - Accept: listen profile, `POST /api/aes67 {start}` returns 409 and tcpdump shows no RTP.
9. **Gate the announcers.** Discovery SAP/RAVENNA/RTSP, aes67 SAP/mDNS/RTSP, IS-07/IS-12 nodes, IS-04 registry announce. Replaces DRY_RUN as the way to keep quiet; DRY_RUN keeps its audio-graph meaning.
   - Accept: listen profile, 10 min of `tcpdump -i <lan> 'udp port 9875 or 5353 or tcp port 9010 or 9011'` shows **no packets sent** by the Tap. An RX line (the XTM RECEIVERS tab) still receives and meters a SAP stream.
10. **Local-only.** No multicast join/send, no mDNS browse, PTP sniffer off, bind forced to loopback, no panel fetch fallback.
    - Accept: `ip maddr` shows no Tap groups; tcpdump on the LAN shows nothing from the Tap; the XTM meters local sound cards.
    - Built (Tap #9): `profile::receive()` / `refuse_receive()`; each multicast join goes through `wbs_net::join_v4` (refused in `local`); aoip starts no SAP/SIP/PTP socket and no PTP sniffer, Discovery no SAP listener and no Bonjour browser ("Local only: not listening on the network"); every module browse (IS-04/07/12, ST 2138, Ember+) asks the gate; network receivers (aoip/gst) refuse. `/api/aoip` and `/api/discovery` give `local_only`. A live switch to `local` stops the SAP/SIP/PTP listeners and the browsers within 1 s; back on needs a restart.
11. **TEST MODE.** One switch (`test_mode` in `tap.json`, `/api/profile`) over tones, Bit Spitter, batch, arpeggio, DA outputs and Discovery's wrapped streams; off = none on the wire (boot included), on = restored as left; lamp + dot alarm.
    - Accept: TEST MODE off, restart: tcpdump shows none of them; on: the arpeggio, DAs and wrapped streams are back as left.
    - Built (Tap #10): `profile::test_mode()` (`WBS_TEST_MODE` > `tap.json` > off), `refuse_test_signal()` (transmit gate, then "TEST MODE off") and `Gates::test_signal()` for the watchers; `set_test_mode()` saves and tells them. Held while off, settings kept: the Bit Spitters, arpeggio and batch synths (no worker, boot included), every AES67 transmitter of a test flow (`wbs-flow-ref-tone*`, `wbs-flow-bit-spitter*`, `wbs-flow-batch-*`; the ones TEST MODE stopped start again on "on"), the DA outputs (DIST gives Discovery none), and Discovery's wraps (no SAP / RAVENNA / NMOS). A start while off answers 409 `{"refused": "TEST MODE off"}`; the statuses carry `refused`, `/api/status` `profile.test_mode`. The REF tones keep playing on this machine (POD-33, local monitoring): only their AES67 transmitters are held. XTM SETTINGS has the TEST MODE key (lit = on).
12. **Lab profile: QC + CBC.** Toolkit auto-launch, the CBC compose start/stop moved into `apps/cbc`, supervision status in `/api/nmos-toolkit` and `/api/cbc`, and `--profile lab` on a non-Linux OS refused with the reason.
    - Accept: a clean Linux box with Docker, `install.sh --profile lab`, gives the registry on :8010, the AMWA testing UI on :5000 passing IS-04 against the Tap's IS-07/IS-12 nodes, and the CBC generator on :9600.
    - Built (Tap #11): `profile::allowed` turns `lab` into `full` off Linux; the log and `/api/profile` `refused` give "lab profile needs Linux (Docker host network, /dev/shm MXL)", and POST `lab` is refused with that text. The toolkit watcher (`NMOS-IS-04 toolkit.rs`) launches the toolkit after the first check with Docker ok, then launches a container that stopped again, at most once a minute; STOP holds it (`nmos-toolkit.stopped` beside `tap.json`) until LAUNCH. `/api/nmos-toolkit` gives `supervised`, `stopped_by_user`, `restarts`. The CBC stack: `apps/cbc` makes the MXL domain and the clip in Rust (`domain.rs`; the clip is fetched on the first POWER, not packaged), finds the compose file in `WBS_TAP_REPO`, `lab/` beside the binary, the data folder's `lab/`, then the build tree; `supervise.rs` powers it on at start and again when fewer containers run than after the last POWER on (once a minute at most); POWER off holds it (`cbc-stack.stopped`). Off x86_64 Linux POWER is refused with the reason (`/api/cbc/status` `stack.fix`). The Linux package has `lab/` (compose file and both scripts); `install.sh` copies it to the data folder, `uninstall.sh` removes it. Not yet run: the clean Ubuntu box with Docker (the accept test above).
13. **Lab: NVIDIA commissioning.** Holoscan for Media NMOS Registry + NMOS Controller UI containers started by the lab profile (toolkit.rs runner), controller `config.json` → the lab registry; NGC key asked by the installer if pulls need one; NGC licence terms checked before shipping any compose file.
    - Accept: on a lab box, the NVIDIA controller UI lists the Tap's senders and receivers and connecting one in its graph changes the Tap's receiver (`/api/receivers`).
    - NGC terms (read 2026-12-12 on the NGC catalog): `nvcr.io/nvidia/holoscan-for-media/controller-ui` (latest tag 0.8.0) and the NGC listing of `nmos-cpp` are under the **NVIDIA AI Product Agreement** (NVIDIA AI Enterprise EULA) and the NGC Terms of Service; a download needs an NGC sign-in. Thus the Tap ships only the `docker run` arguments, never an image and no compose file, and never pulls: the person at the installer signs in with their own NGC API key (which accepts the terms) and pulls. The controller is a web page on nginx (container port 80): no GPU. Its only setting is `config.json` `{"NMOSRegistryBaseUrl": "http://<host>:<port>"}`. The NGC `nmos-cpp` listing pulls `rhastie/nmos-cpp`, the toolkit's registry already, so there is no second registry.
    - Built (Tap #12): the Tap's NMOS node (`apps/discovery`, :9012) has a third device, "Receivers": RX 1-16 as IS-04 receivers (rtp.mcast, audio/L24 + L16). IS-05 `PATCH …/single/receivers/{id}/staged` stages; `activate_immediate` hands the SDP of `transport_file` (else `multicast_ip:destination_port`) to the receivers service (`Receivers::connect`, the same as `POST /api/receiver`), `master_enable: false` stops the receiver; scheduled activations give 501. `active` and the IS-04 subscription follow what was applied (a later change on the XTM clears the sender), and the changed receiver is posted to the registry again. PATCH only in `full` and `lab` (else 403); each PATCH is logged with the peer's address. CORS allows PATCH for a controller page in a browser. `NMOS-IS-04 nvidia.rs`: `wbs-nv-controller` (`-p 3000:80`, `WBS_NV_CONTROLLER_PORT`), config beside `tap.json` → the toolkit registry on :8010, launched by the lab supervision when the image is there and the registry runs, stopped with the toolkit's STOP; `/api/nmos-toolkit` gives `nvidia: {image, installed, running, url, error, fix}`. `install.sh --profile lab` asks for the NGC API key with `read -s` (Enter skips), `docker login nvcr.io` + pull; the lab firewall adds TCP 3000 and 9012. Tests: `nmos::tests::patch_connects_a_receiver` (mock receivers service), `only_full_and_lab_write`, `nvidia::tests`, `host/tests/install-profile.sh`. Not yet run: the lab box with an NGC key (the accept test above) and AMWA IS-05-01 against :9012.
14. **Installers: profile choice and firewall per profile** for 3 OSes, plus Docker `WBS_PROFILE`.
    - Accept: each profile installs and the firewall matches the table; `kit-test.sh --check` passes in each.
    - Built (Tap #13): `linux/tap-profile.sh` (sourced by `install.sh`) holds the menu, the `tap.json` merge and the firewall table; `install.sh --profile listen|local|full|lab` (upgrade keeps `tap.json`, a new install asks with no default, no terminal = exit 2 before anything is installed; lab checks Docker and the docker group). Every change first removes the Tap's rules of every profile (ufw by comment, firewalld by port), then opens the profile's own rows of `linux/tap-ports.tsv` (Tap #83; the port list of each profile is in the [Linux read-me](../linux/README.md)). The Tap reads the same table (`profile::bind_ip`), and each control port binds 0.0.0.0 only in a profile that opens it, else 127.0.0.1 (SNMP too). Windows `-Profile listen|local|full` (local no rule, listen a UDP-only port rule, full the program rule; lab refused), macOS `--profile listen|local|full` (local `--blockapp`, others `--unblockapp`: macOS cannot express UDP-only). Uninstallers remove every profile's rules and keep `tap.json` unless `--purge` / `-Purge`. Docker `ENV WBS_PROFILE=listen`, compose `WBS_PROFILE` (default `listen`). `kit-test.sh --check` reads `/api/profile`, prints it, and in listen/local (or with TEST MODE off) checks read-only that nothing is sent instead of switching a sender on. Test: `bash host/tests/install-profile.sh`. Not yet run: the VM install per OS (Windows/macOS untested here).
20. **Site self-update with the user's OK.** The Tap checks the XTM's newest release (GitHub releases API, once a day, only online, not in Local only); a runtime prompt on the page offers it; OK = download `site.zip`, verify checksum, unpack beside, swap `site/` atomically, keep the previous one for rollback, reload; never without the OK.
    - Accept: an older `site/` + a newer release shows the prompt; OK updates and the page reloads to the new version; "later" asks again next day; offline shows nothing.
    - Built (Tap #16): release.yml `site` job writes `site.zip.sha256` and `site-version.json` beside `site.zip`; `publish` uploads the three as release assets. `apps/siteupdate`: 60 s after the start, then once a day, it reads the Tap release of `tap.json` `site_update.channel` (`latest`, the default, or `nightly`) and its `site-version.json`, and compares `xtm_version` with the site's. No request in Local only, with no site, with a `--site` / `WBS_SITE` folder (a developer's), with no `site-version.json`, or after "never"; offline = no prompt, DEBUG log only. `GET /api/site/update` {available, current, latest, state, error, rollback …}; `POST` (this machine only) {do: now|later|never|ask|rollback|check} or {channel}. "now": download `site.new.zip`, SHA-256 check, Ed25519 signature check when the Tap has a key (`docs/SITE-SIGNING.md`), check that the unpacked version is the release's, unpack to `site.new/` (entries outside refused; needs `index.html` + `site-version.json`), `site` → `site.prev`, `site.new` → `site`, `wbs_common::site::repoint`. Any fault keeps `site/`. Choice in `tap.json` `site_update` {never, later_until, channel}; `WBS_SITE_UPDATE_NOW` fakes the clock. XTM `src/app/site-update.ts`: on a page that a Tap served, the prompt (Update now / Later / Never ask), each step, then a reload. Tests: `cargo test -p wbs-siteupdate` (version compare, later/never, bad checksum refused, a bad zip, swap + rollback in a temp folder), `cargo test -p wbs-common site::` (repoint).

---

## 2a. The install choice: which modules the Tap carries (Tap #84)

What is not chosen is not started: no process, no thread, no poll.

- **The catalogue** is `linux/tap-modules.tsv`: each process of `host/racks.toml`, its footer bucket, the XTM views it serves and the processes it needs. The Tap (`utils/common/src/modules.rs`) and the installer (`linux/tap-modules.sh`) read the same table.
- **The choice** is `"modules": [...]` in `tap.json` (`WBS_MODULES=a,b` overrides it). A name is a module (`router`, `faders`) or a bucket (`INPUTS`, `INTERCOM`). Written as the table writes it, it is that one (the module `filters` is not the bucket `FILTERS`); in another case it is the bucket of that word, else the module. No key, `[]` or `all` = every module.
- **Old bucket names** (the `#was` lines of the table): `PROCESSING`, `CONTROL`, `GAMES` and `TIMING` start what they held.
- **Always running:** `engine`, `statebase`, `is07` and `patchbay` (the patchbay answers `/api/status` and `/api/version`, which every page reads), and the support modules `setup`, `diagnostics`, `siteupdate` and `computer` (profile and settings, the support bundle, site update). Needs are followed (`coms` brings `filters`).
- **Installer (Linux and macOS):** `--modules a,b` / `--modules-file FILE`; a new install on a terminal asks for buckets or modules after the list of changes (Enter = all), says what a pick also starts, and warns when SNMP, the spectrolith or the lab profile is on with its module left out; `--yes` takes every module. An upgrade keeps the choice, `--modules` again replaces it (the service restarts, no rolling upgrade).
- **The XTM** reads `modules.hidden_views` from `/api/version` and takes those keys, and a bucket left with none, off the footer and the side menus.
- **Change later:** SETTINGS → TAP MODULES (M8468) on the XTM, or `POST /api/modules {"modules": [...]}` from the computer that runs the Tap (`[]` = every module; `GET` gives the catalogue, the costs and the choice). A split Tap on Linux applies it at once: the port stays open, the processes added start, the ones left out stop, `patchbay` and `statebase` start again, and every other process runs on. Elsewhere it is saved and applies at the next start. Refused while `WBS_MODULES` is set.
- **Cost of a pick:** `linux/tap-modules-cost.tsv`, written by `linux/tap-modules-measure.py target/release/ward-beck-audio-tap` (a throwaway Tap in its own namespace; rest only, no working load) and built into the Tap. The XTM checklist and the installer's question show it.
- **Windows** (the DOS release, no installer): put `"modules": ["router"]` in `tap.json` beside the other keys, or use SETTINGS → TAP MODULES; macOS and Windows run one process, so a change applies at the next start.
- **Not built:** cost under working load. Not yet run on a real Mac or Windows computer.

**Measured** (2026-12-23, 30 s `/proc` samples of a split test Tap with nothing routed and no page, in its own network and process namespace with no PipeWire; a 12-core computer, load 1 to 15):

| | processes (with the supervisor) | awake (a GET every 5 s), % of one core | asleep | resident |
|---|---|---|---|---|
| every module, two readings | 81 | 28.6 and 29.1 | 12.0 and 12.2 | 1.85 GB |
| `--modules router` | 6 | 1.7 | 0.2 | 0.07 GB |

**After the support modules joined the core** (2026-12-26, the same test Tap under a load of 10 to 90, sums of the processes without the supervisor): `--modules router` is 9 processes and the supervisor, 4.4 % of one core awake, 1.2 % asleep, 105 MB resident. Not yet read on an installed Tap.

---

## 3. The Tap page's own bucket

**Design**
- Build the page in the XTM, where the faces and theme live, as a third Vite entry `tap.html` → `src/tap/main.ts` beside `controls.html` (`vite.config.ts:42`).
- It is one bucket of ten in the wbs-ca theme (buckets of ten, modules fit the height, lazy off screen, if it glows it goes), using the real faces:
  1. TX-8 transmitters: a **new** small face (M-style, a lamp per flow from `/api/aes67`). Home: the Generators repo or a new `Transmitters.WBSps.ca`.
  2. Bit Spitter set (`Generators…/bit-spitter-set-panel.ts`).
  3. Arpeggio (`arpeggio-panel.ts`).
  4. Sound server: `/api/sound`, pipewire clients and sinks, from `no-sound.ts` as a face.
  5. Profile/network: lamps for receive/transmit/announce/multicast/site, plus the version.
  6. Blanks to fill the bucket.
  - No RX-8: the console's receivers tab dropped it (WebRouter 4ee66a7), so the Tap page did too (XTM.WBSps.ca#148). Receivers stay in the XTM's RECEIVERS tab. The existing picks/CTRL-lock/Reset become a module, or stay as the screw-hold deep settings.
- Delivery: a separate single-file build (`vite build --config vite.tap.config.ts`, everything inlined) produces `tap.html`.
  - The Tap's `host/build.rs` embeds `$WBS_TAP_PAGE` when set (release.yml sets it from the `site` job). Otherwise it falls back to today's `host/web/tap.html`, so a plain `cargo build` still works.
  - The plain install therefore gets the bucket offline too.
  - In the with-benefits install, `/tap` may serve `site/tap.html` instead, which is the same build.

**Issues**
15. **XTM `tap.html` entry and bucket shell.** Bucket of ten, theme, lazy flow, single-file config.
    - Accept: `dist-tap/tap.html` under ~1.5 MB, no external requests; screenshot at 1920 and at phone width, modules' tops and bottoms visible.
16. **TX-8 transmitters face.** New module face plus test/module-test.json in its repo.
    - Accept: lamps follow `/api/aes67` within 1 s; a flow refused by the profile shows the yellow dot alarm.
17. **Sound-server and Profile faces.**
    - Accept: killing pipewire-pulse shows the fault; switching profile in `tap.json` and restarting changes the lamps.
18. **Tap embeds the built page.** `build.rs` + `WBS_TAP_PAGE`, release.yml wiring, `self_test` still checks `api/stream/meters` (`http.rs:323-325`).
    - Accept: a release binary's `/tap` is the bucket; a bare `cargo build` serves the old page; CI green.
    - Done (Tap #14): `host/build.rs` copies the page to OUT_DIR and names it in a build warning; `host/src/tap_page.rs` holds it and its checks. `/api/status` and `/api/diagnostics` (`tap.tap_page`) give `tap_page`: `xtm` or `built-in`. The XTM page needs no live URL but must carry `data-wbs-tap-rack` and open `api/stream/` (it uses `/api/stream/flow`). Both pages: no script or style from another host. The `site` job builds `tap-page`, and the `build` job sets `WBS_TAP_PAGE` from it. The page arrives when `XTM_REF` reaches XTM.WBSps.ca#48 or later.
19. **Docs.** Tap README/DEPLOYMENT/manual (profiles, two installs), XTM `docs/DESIGN.md` + `MODULE-CONTRACT.md` (Tap page bucket).
    - Accept: link-qc clean.
    - Done (Tap #15): this file is the reference (status table above, the profile table in §2 only). `docs/DEPLOYMENT.md` has the profiles, the site, TEST MODE, `tap.json`, the order of precedence, the flags and one table of every `WBS_*` variable; `host/tests/env-vars-documented.sh` (CI) fails when the code reads one the table does not name. The manual (`docs/manual/*.html`) has the installer's profile menu, the firewall per profile, the two downloads and TEST MODE; `docs/deploy/linux-docker.md` has `WBS_PROFILE` and `:site`. XTM `docs/DESIGN.md` § The Tap page bucket and `MODULE-CONTRACT.md` § The Tap page.

---

## Decided (user, 2026-12-10)
- New installs: the installer offers the choice (Listen only or Full node, plus Local / Lab); no forced default. Upgrades keep their file.
- With a site, `/` is the XTM and the Tap page is `/tap`.
- NVIDIA = the Holoscan for Media commissioning containers (NMOS Registry + Controller UI) in the lab profile.
- TEST MODE holds every test transmitter (tones, Bit Spitter, batch, arpeggio, DAs, wrapped streams).
- The with-benefits site updates itself, with the user's OK (user: "JUST UPDATE ITSELF WITH THE USERS ok"): the Tap checks the XTM's latest release, a runtime prompt (update now / later / never ask) shows on the page, OK downloads + verifies + swaps `site/` atomically and reloads; offline = nothing asked (issue 20).
- The profile is controlled locally at any time (Tap page Profile module, XTM SETTINGS), not only at install.

## Open questions
1. Lab profile on Windows/macOS: refuse it, or run the Docker parts via Docker Desktop? The MXL `/dev/shm` stack is Linux-only.
2. Where does the TX-8 face live: Generators repo, WebRouter, or a new `Transmitters.WBSps.ca`?
3. Should the Tap and the XTM share one version number now that a `-site` package ships them together?
