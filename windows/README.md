# Ward-Beck Audio Tap — Windows (preview)

**Download:** [ward-beck-audio-tap-windows.zip](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/ward-beck-audio-tap-windows.zip)
(Windows 10/11 x64) · newest build: [nightly](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/download/nightly/ward-beck-audio-tap-windows.zip)

1. Unzip.
2. Right-click `install.ps1` › **Run with PowerShell**.
3. Pick the profile, then answer the one list of everything it will change; nothing is installed before the answer. Enter = all but SNMP, numbers (`2 3`) = change those lines, `n` = stop. The lines: `gstreamer` (winget), `firewall`, `browsers` (the policy), `snmp` (off unless you choose it), and `site` in the `-site` download. The computer's clock service is never touched.
4. Accept the one administrator prompt (it comes if `firewall` or `browsers` is on): it sets the Tap's Windows Firewall rule for the profile you picked (Private and Domain networks; none for `local`) and a Chrome / Edge policy so xtm.wbsps.ca and ward-beck.ca may reach the Tap on localhost (Chrome's Local Network Access). Declined or left out, the Tap is installed all the same: Windows Firewall and Chrome each ask once; choose Allow. The Tap is installed for this user only and runs without administrator rights. (GStreamer's own setup may ask too.)

From a script: `install.ps1 -Profile full -Yes`, with `-Without NAME,NAME` / `-With NAME`. An update starts from your choices
(`tap.json`: `"left_out"`, `"snmp"`); with no console and no `-Yes` it keeps them, and a new install stops with exit 2.

**Profile** (`-Profile listen|local|full`, [docs/INSTALL-PROFILES.md](../docs/INSTALL-PROFILES.md) §2): a new install asks with a
menu, with no default (without a console, `-Profile` and `-Yes` are required); an upgrade keeps the profile in
`%APPDATA%\Ward-Beck Audio Tap\tap.json`. The firewall follows it: `local` no rule; `listen` inbound UDP only
(319, 320, 5353, 9875, 5004-65535: rule "Ward-Beck Audio Tap UDP"); `full` the program rule as before. Lab is Linux
only. `uninstall.ps1` removes every `Ward-Beck Audio Tap*` rule and keeps `tap.json`; `-Purge` removes it too.

The Tap installs to `%LOCALAPPDATA%\Ward-Beck\Audio Tap` and starts at sign-in (Task Scheduler:
"Ward-Beck Audio Tap"). The task runs `ward-beck-audio-tap.exe --keep`: it starts the Tap again 3 s after every exit, at
most 5 starts in 60 s, but not after an ABANDON (exit 75).

**With the XTM, offline** ("Tap with benefits"): [ward-beck-audio-tap-windows-site.zip](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/ward-beck-audio-tap-windows-site.zip)
carries the XTM in `site\`; `install.ps1` puts it beside the Tap and opens http://localhost:8467/ (the Tap's own page:
http://localhost:8467/tap). `-Site` / `-NoSite` choose by hand; `uninstall.ps1` removes it.

**Preview:** the core runs (web app API, MXL rings, generators, AES67, SAP/NMOS/PTP/NTP, logging);
metering the PC's own sound (WASAPI loopback, no driver) is written but not yet tested on a Windows PC with sound.

**Test it:** `powershell -NoProfile -ExecutionPolicy Bypass -File kit-test.ps1 --check` checks the running Tap (the
steps 3-8 of [linux/kit-test.sh](../linux/kit-test.sh)) and writes
`%LOCALAPPDATA%\Ward-Beck\Audio Tap\kit-test-<time>.txt`.

| | |
|---|---|
| Web app | https://ward-beck.ca · https://xtm.wbsps.ca |
| Tap API | http://127.0.0.1:8467 |
| Log | `%LOCALAPPDATA%\Ward-Beck\Audio Tap\logs\tap.log` |
| Report a problem | send the file from http://127.0.0.1:8467/api/diagnostics/bundle |
| Remove | right-click `uninstall.ps1` › Run with PowerShell |

**Setup manual with pictures:** `manual/windows.html` in the download ([docs/manual/windows.html](../docs/manual/windows.html) here).
