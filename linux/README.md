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

**With the XTM, offline** ("Tap with benefits"): [ward-beck-audio-tap-linux-site.tar.gz](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/ward-beck-audio-tap-linux-site.tar.gz)
carries the XTM in `site/`; `install.sh` puts it in `~/.local/share/ward-beck-audio-tap/site` and then
http://localhost:8467/ is the XTM (the Tap's own page moves to http://localhost:8467/tap). `--site` / `--no-site`
choose by hand; the plain download over a with-site install keeps the site; `uninstall.sh` removes it.

**SNMP** is an install option ([SNMP.WBSps.ca](https://github.com/WardBeckSystems/SNMP.WBSps.ca)): MIB receivers (a link, a name, a password: v2c or v3,
every object walked) and an agent on UDP 161 sending the NMOS IS-12 tree, the IS-07 tallies and the MIBs picked for
re-transmission. A new install asks; `--snmp` / `--no-snmp` choose by hand; an upgrade keeps the choice (`"snmp"` in `tap.json`).

**Profile** ([docs/INSTALL-PROFILES.md](../docs/INSTALL-PROFILES.md) §2): what the Tap may do on the network, and the
firewall rules (ufw or firewalld) that go with it. A new install asks with a menu, with no default; without a terminal
give `--profile`. An upgrade keeps the profile in `tap.json`; `--profile` changes it, and the rules of every other
profile are removed first.

| `--profile` | the Tap | firewall, in |
|---|---|---|
| `listen` | receives and meters; sends and announces nothing | UDP 319/320, 5353, 9875, RTP multicast 5004-65535 |
| `local` | this computer only | nothing |
| `full` | receives, transmits, announces | listen + TCP 9010/9011 (RTSP), UDP 161 with SNMP |
| `lab` | full + the NMOS toolkit, the CBC stack and the NVIDIA NMOS controller in Docker | full + TCP 3000, 5000, 8010/8011, 9012, 9600-9602, 9699 |

`kit-test.sh --check` follows the profile (in listen and local it checks the Tap sends nothing). `uninstall.sh` removes
every profile's rules and keeps `tap.json`; `uninstall.sh --purge` removes it too. Docker: `WBS_PROFILE` (default `full`).

**Lab** (`--profile lab`, Linux x86_64): needs Docker Engine and your user in the `docker` group (the installer checks
both and says the fix). The Tap then starts and watches the AMWA NMOS toolkit (registry :8010, testing :5000) and the
CBC MXL stack (:9600-9602, :9699). The installer asks for an NVIDIA NGC API key (Enter skips): with it, it signs in to
`nvcr.io` and pulls the NVIDIA NMOS controller, which the Tap runs on :3000. NVIDIA's images are under the NVIDIA AI
Product Agreement; the Tap ships none of them, and your key accepts those terms.

**TEST MODE** (off on a new install): the test transmitters (tones, Bit Spitter, batch, arpeggio, DA outputs, wrapped
streams) stay off the network until you light TEST MODE in the XTM's SETTINGS. See [docs/DEPLOYMENT.md](../docs/DEPLOYMENT.md).

`install.sh` picks the binary for this CPU and starts the Tap at login. It uses sudo for the parts that belong to the
system: GStreamer and chrony when they are missing (on Debian and Ubuntu chrony takes the place of systemd-timesyncd),
the capabilities PTP listening needs, a udev rule for the Stream Deck (vendor `0fd9`,
`/etc/udev/rules.d/70-ward-beck-streamdeck.rules`; `uninstall.sh` removes it), a browser policy that lets the Ward-Beck
sites reach the Tap, and the profile's firewall rules. Without sudo the Tap is still installed and says what it left out. From a git checkout it builds the workspace (`host/`, `apps/`, `utils/`) instead.

| | |
|---|---|
| Web app | https://ward-beck.ca · https://xtm.wbsps.ca |
| Tap API | http://127.0.0.1:8467 |
| Log | `~/.local/state/ward-beck-audio-tap/tap.log` · `journalctl --user -u ward-beck-audio-tap -f` |
| Report a problem | send the file from http://127.0.0.1:8467/api/diagnostics/bundle |
| Remove | `sudo -v; bash uninstall.sh` (without `sudo -v` first, the firewall rules, the browser policy and the udev rule stay) |

Also here: `run.sh` (build and run from a checkout) and `Dockerfile` / `docker-compose.yml` (the container).

**Setup manual with pictures:** `manual/linux.html` in the download ([docs/manual/linux.html](../docs/manual/linux.html) here).
