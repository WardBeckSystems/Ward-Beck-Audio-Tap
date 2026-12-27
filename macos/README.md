# Ward-Beck Audio Tap — macOS (preview)

**Download:** [ward-beck-audio-tap-macos.zip](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/ward-beck-audio-tap-macos.zip)
(macOS 14.2+, Apple silicon and Intel) · newest build:
[nightly](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/download/nightly/ward-beck-audio-tap-macos.zip)

```bash
unzip ward-beck-audio-tap-macos.zip
cd ward-beck-audio-tap-macos
bash install.sh        # installs for this user and starts at login (LaunchAgent)
```

After the profile it prints one list of everything it will change and asks once; nothing is installed before the answer.
Enter = all but SNMP, numbers (`2 3`) = change those lines, `n` = stop. The lines: `gstreamer` (Homebrew), `firewall`, `browsers`
(the policy), `snmp` (off unless you choose it), and `site` in the `-site` download. The Mac's clock service is never touched. From a script:
`bash install.sh --profile full --yes`, with `--without NAME,NAME` / `--with NAME`. An update starts from your choices; with no
terminal and no `--yes` it keeps them, and a new install stops with exit 2.

It installs for this user only and asks for an administrator password once, if one of those lines is on: for the macOS firewall, and for a policy that
lets the Ward-Beck sites reach the Tap from Chrome, Edge and Brave. Skipped (Ctrl-D) or left out, the Tap is installed all the same:
macOS and the browser each ask once; choose Allow.

**Modules** (`--modules router,INPUTS` / `--modules-file FILE`, [docs/INSTALL-PROFILES.md](../docs/INSTALL-PROFILES.md) §2a): what is not named is not started; a new install on a terminal asks, an upgrade keeps the choice.

**With the XTM, offline** ("Tap with benefits"): [ward-beck-audio-tap-macos-site.zip](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/ward-beck-audio-tap-macos-site.zip)
carries the XTM in `site/`; `install.sh` puts it beside the Tap and opens http://localhost:8467/ (the Tap's own page:
http://localhost:8467/tap). `--site` / `--no-site` choose by hand; `uninstall.sh` removes it.

**Profile** (`--profile listen|local|full`, [docs/INSTALL-PROFILES.md](../docs/INSTALL-PROFILES.md) §2): a new install asks with a
menu, with no default (without a terminal, `--profile` and `--yes` are required); an upgrade keeps the profile in
`~/Library/Application Support/Ward-Beck Audio Tap/tap.json`. The macOS firewall works per application only: `local`
blocks the Tap, `listen` and `full` allow it. It cannot open "UDP in only", so in `listen` the Tap's own profile gate is
what keeps it from sending or announcing. Lab is Linux only. `uninstall.sh --purge` also removes `tap.json`.

**Preview:** the core runs (web app API, MXL rings, generators, AES67, SAP/NMOS/PTP/NTP, logging).
System audio comes through a Core Audio process tap (`utils/sys/src/process_tap.rs`, macOS 14.2+): a stereo mix of
every app except the Tap, with no driver. It is written and builds, but no Mac has played sound through it yet
(the test is in [Ward-Beck-Audio-Tap#31](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/31)).
The first time it opens, macOS asks for permission to record system audio. If the meters stay silent, allow the Tap in
System Settings > Privacy & Security > Screen & System Audio Recording; the log line `[PROCESS TAP]` says what failed.

| | |
|---|---|
| Web app | https://ward-beck.ca · https://xtm.wbsps.ca |
| Tap API | http://127.0.0.1:8467 |
| Log | `~/Library/Logs/Ward-Beck Audio Tap/tap.log` |
| Report a problem | send the zip from http://127.0.0.1:8467/api/support.zip |
| Remove | `bash uninstall.sh` (it asks for your password one time, for the firewall entry and the browser policy; without it, it names what stays and the command that removes it) |

**Setup manual with pictures:** `manual/macos.html` in the download ([docs/manual/macos.html](../docs/manual/macos.html) here).
