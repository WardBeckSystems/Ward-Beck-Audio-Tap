# Ward-Beck Audio Tap — Linux

**Download:** [ward-beck-audio-tap-linux.tar.gz](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/ward-beck-audio-tap-linux.tar.gz)
(x86_64 and ARM64 / Raspberry Pi 4–5 in one download) · newest build:
[nightly](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/download/nightly/ward-beck-audio-tap-linux.tar.gz)

Needs PipeWire (with `pipewire-pulse`) or PulseAudio, and `libudev1` (on every normal install; the Stream Deck driver).
Building from a git checkout needs `libasound2-dev libudev-dev pkg-config libclang-dev`.

```bash
tar xzf ward-beck-audio-tap-linux.tar.gz
cd ward-beck-audio-tap-linux
bash install.sh        # installs ~/.local/bin/ward-beck-audio-tap and a systemd user service
```

**One list, one question.** After the profile, the installer prints everything it will change and asks once. Nothing is
installed or written before the answer. Enter = as marked (all but SNMP and chrony), numbers (`2 5`) = change those lines, `n` = stop.
Only what this computer needs is on the list:

The installed program has mode 0750: the capabilities of `caps` belong to the file, so no other local user may run it.

| Name | What it is | Left out |
|---|---|---|
| `gstreamer` | the GStreamer packages | the GStreamer streams stay off |
| `caps` | permission to hear PTP (setcap on the program) | no PTP until you run the command on the Timing tab |
| `realtime` | real-time priority for the audio threads: adds you to the system group `pipewire`, so it works after the next login. Listed only where that group gives the priority (`@pipewire - rtprio 95` in `/etc/security/limits.d`) and you are not in it | the audio can drop out on a busy computer |
| `udev` | `/etc/udev/rules.d/70-ward-beck-streamdeck.rules` | no Stream Deck |
| `browsers` | browser policy for the Ward-Beck sites | the browser asks once |
| `firewall` | the profile's ufw or firewalld rules | the firewall stays as it is; the installer prints the ports |
| `bridge` | user service `xtm-audio-bridge` | the XTM page asks to share the screen's sound |
| `obs` | the OBS Studio plugin [WBS TAP](https://github.com/WardBeckSystems/Ward-Beck-OBS-Plugin), listed when you have OBS (or `--with obs`): MASTER, SUB 1-8 and AUX 1-4 in OBS, the OBS sounds in the Tap | no WBS TAP source in OBS; the `WBS …` sound cards still work there |
| `snmp` | **off unless you choose it**: SNMP in the Tap | no SNMP |
| `site` | the XTM (the `-site` download) | use https://xtm.wbsps.ca |
| `nvidia` | the NVIDIA image (lab) | no NVIDIA controller |
| `spectrolith` | the spectrolith worker, listed only with `--spectrolith` | no spectrolith |
| `chrony` | **off unless you choose it**: it takes the place of the computer's clock service (systemd-timesyncd on Debian and Ubuntu) | the clock service stays, and the Timing tab reads it |

sACN (lighting, UDP 5568) only sends; a network that filters outbound multicast must let 239.255.0.0/16 : 5568 out.

From a script: `bash install.sh --profile full --yes` accepts the list; `--without NAME,NAME` leaves lines out, `--with snmp,chrony`
puts lines in. An update starts from your choices (`tap.json`: `"left_out"`, `"snmp"`). With no terminal and no `--yes`, an
update keeps them and a new install stops with exit 2. A rule, policy or package that an earlier install put in stays when its line is
left out later (`uninstall.sh` removes the rules and the policy); the bridge, the OBS plugin, SNMP and the XTM do go.

**Modules** (`--modules router,INPUTS` / `--modules-file FILE`, [docs/INSTALL-PROFILES.md](../docs/INSTALL-PROFILES.md) §2a): what is not named is not started; a new install on a terminal asks, an upgrade keeps the choice.

**With the XTM, offline** ("Tap with benefits"): [ward-beck-audio-tap-linux-site.tar.gz](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/ward-beck-audio-tap-linux-site.tar.gz)
carries the XTM in `site/`; `install.sh` puts it in `~/.local/share/ward-beck-audio-tap/site` and then
http://localhost:8467/ is the XTM (the Tap's own page moves to http://localhost:8467/tap). `--site` / `--no-site`
choose by hand; the plain download over a with-site install keeps the site; `uninstall.sh` removes it.

**SNMP** is an install option ([SNMP.WBSps.ca](https://github.com/WardBeckSystems/M161-SNMP.WBSps.ca)): MIB receivers (a link, a name, a password: v2c or v3,
every object walked) and an agent on UDP 161 sending the NMOS IS-12 tree, the IS-07 tallies and the MIBs picked for
re-transmission. It is a line of the list, off unless you choose it; `--snmp` / `--no-snmp` choose by hand; an upgrade keeps the choice (`"snmp"` in `tap.json`).

**Profile** ([docs/INSTALL-PROFILES.md](../docs/INSTALL-PROFILES.md) §2): what the Tap may do on the network, and the
firewall rules (ufw or firewalld) that go with it. A new install asks with a menu, with no default; without a terminal
give `--profile` (and `--yes`). An upgrade keeps the profile in `tap.json`; `--profile` changes it, and the rules of every other
profile are removed first.

| `--profile` | the Tap | firewall, in |
|---|---|---|
| `listen` | receives and meters; sends and announces nothing | <!-- ports:listen -->UDP 319, 320, 5353, 9875 and RTP multicast 5004-65535<!-- /ports:listen --> |
| `local` | this computer only | nothing |
| `full` | receives, transmits, announces | <!-- ports:full -->Listen + TCP 9000, 9010, 9011, 9012, 9013, 9014, 9015, 9016, 9017, 9018, 10540-10543; UDP 9017; UDP 161 with SNMP<!-- /ports:full --> |
| `lab` | full + the NMOS toolkit, the CBC stack and the NVIDIA NMOS controller in Docker | <!-- ports:lab -->Full + TCP 3000, 5000, 8010, 8011<!-- /ports:lab --> |

`kit-test.sh --check` follows the profile (in listen and local it checks the Tap sends nothing). `uninstall.sh` removes
every profile's rules and keeps `tap.json`; `uninstall.sh --purge` removes it too. Docker: `WBS_PROFILE` (default `listen`).

**Lab** (`--profile lab`, Linux x86_64): needs Docker Engine and your user in the `docker` group (the installer checks
both and says the fix). The Tap then starts and watches the AMWA NMOS toolkit (registry :8010, testing :5000) and the
CBC MXL stack (:9600-9602, :9699). The installer asks for an NVIDIA NGC API key (Enter skips): with it, it signs in to
`nvcr.io` and pulls the NVIDIA NMOS controller, which the Tap runs on :3000. NVIDIA's images are under the NVIDIA AI
Product Agreement; the Tap ships none of them, and your key accepts those terms.

**CONDITIONING** (the list's line `conditioning`): there when Docker Compose is installed, the module is picked and the
profile is `full` or `lab` (or with `--with conditioning`). It runs the colour corrector and the frame rate converter
from `conditioning/compose.yml` (images from ghcr.io), writes `tmpfiles.d/ward-beck-audio-tap-mxl.conf` for
`/dev/shm/mxl`, and tells the Tap the program that APPLY runs (`WBS_CONDITIONING_APPLY`). Both containers listen on this
computer's network. APPLY needs your user in the `docker` group, which **gives the rights of root**: the installer adds
you only after it asked at a terminal, or with `--with conditioning`, and it counts from the next login. The containers
write the domains folder as user 1000: for a user with another number they cannot write it, and the installer warns.
`--without conditioning` removes them and keeps their settings volumes (the installer prints the command that removes
those); the uninstaller removes them too, and with `--purge` the volumes of containers that are still installed.

**FRAME RATE MOTION on a GPU** (the list's line `motion`): off until you choose it (its number, or `--with motion`).
Without it the converter gets no GPU and MOTION blends. With it, `conditioning/compose.gpu.yml` gives the converter one
NVIDIA GPU. The line is there only with the line `conditioning` and when both of these are true:

- `nvidia-smi --query-gpu=compute_cap --format=csv` shows 7.5 (Turing) or more. The converter has no code for an older
  GPU (a GeForce GTX 10 series, for example) and stops at its first picture there. With several GPUs, the first one that
  can do it is used, and the converter sees only that one.
- The NVIDIA Container Toolkit is installed (the program `nvidia-container-runtime-hook`), and Docker was restarted after it.

Otherwise the installer says why, and `--with motion` stops with exit 2 before anything is changed. If Docker cannot
start the converter with the GPU (the image asks for an NVIDIA driver with CUDA 12.6 or newer, or driver 470, 535 or 550), the
installer starts it without one and says so. An update keeps the choice, and looks at the GPU again; `--without motion`
takes the GPU away. MOTION runs when `mode_effective` is `motion` at `http://localhost:8200/api/v1/status`.

**TEST MODE** (off on a new install): the test transmitters (tones, Bit Spitter, batch, arpeggio, Shepard tones,
DA outputs, wrapped streams) stay off the network until you light TEST MODE in the XTM's SETTINGS. It does not stop timecode and clock
senders, but Discovery does not announce the clock, scoreboard and ANC (ancillary data) streams while it is off. See [docs/DEPLOYMENT.md](../docs/DEPLOYMENT.md).

`install.sh` picks the binary for this CPU and starts the Tap at login. After your answer it uses sudo for the lines that
belong to the system (packages, the PTP permission, the group `pipewire`, the udev rule, the browser policy, the firewall). Without sudo the Tap is
still installed and says what it left out. From a git checkout it builds the workspace (`host/`, `apps/`, `utils/`)
instead; the build packages are then on the list, and cannot be left out.

| | |
|---|---|
| Web app | https://ward-beck.ca · https://xtm.wbsps.ca |
| Tap API | http://127.0.0.1:8467 |
| Log | `~/.local/state/ward-beck-audio-tap/tap.log` · `journalctl --user -u ward-beck-audio-tap -f` |
| Report a problem | send the zip from http://127.0.0.1:8467/api/support.zip |
| Remove | `bash uninstall.sh` (it asks for your password one time, for the firewall rules, the browser policy and the udev rule; without it, it names each one that stays and the command that removes it) |

Also here: `run.sh` (build and run from a checkout) and `Dockerfile` / `docker-compose.yml` (the container; `docker-compose.avahi.yml` with `apparmor/wbs-tap-avahi` adds mDNS discovery).

**Setup manual with pictures:** `manual/linux.html` in the download ([docs/manual/linux.html](../docs/manual/linux.html) here).
