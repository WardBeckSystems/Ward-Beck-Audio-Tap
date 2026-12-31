# DOS release (Windows 10.0 or higher)

No installation. Unzip [ward-beck-audio-tap-dos.zip](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases/latest/download/ward-beck-audio-tap-dos.zip), double-click **`WARD-BECK-TAP.bat`**.

It starts the Tap from the folder and opens the text screen (the same screen runs on Linux and macOS: `ward-beck-audio-tap --tui`).
Close the text screen with **Q**; the Tap that the file started stops with it.

| Key | Does |
|---|---|
| TAB | PLUGINS / ERRORS |
| ↑ ↓ PgUp PgDn | move |
| O / T | open the XTM / the Tap page |
| W / B | open wbsps.ca / ward-beck.ca |
| R | read again |
| Q | quit |

`WARD-BECK-TAP.bat tui` shows a Tap that already runs; `WARD-BECK-TAP.bat tap` runs only the Tap in the window.
`kit-test.ps1` is the maintainers' test of a release folder.

## Remove

There is no uninstall program, because nothing was installed: no service, no start at sign-in, no registry entry, no
browser policy.

1. Stop the Tap: press **Q** in its text screen. If you closed that screen with its ✕, close the minimised window
   **WARD BECK TAP** too.
2. Delete the folder `ward-beck-audio-tap-dos`. The program, the manual and the XTM (Ward-Beck XTM console) in `site`
   are all in it.

Settings and logs stay, so that a newer release finds them. To remove these too, paste each path in the address bar of
File Explorer and delete the folder that it opens:

| Folder | Holds |
|---|---|
| `%LOCALAPPDATA%\Ward-Beck\Audio Tap` | in `logs`: the log **and most saved settings** (racks, router, snapshots, telephone accounts); the reports of `kit-test.ps1` |
| `%APPDATA%\Ward-Beck Audio Tap` | `tap.json` (profile, TEST MODE) and the remembered AES67 streams and receivers |
| `%TEMP%\ward-beck-audio-tap` | the lock file of the running Tap |
| `%TEMP%\mxl` | the audio buffers. The Ward-Beck plug-ins may use it too: close them first |

Your recordings and media are not in these folders. They stay in your user folder, in `Recordings\WBS Sprockets`,
`Videos\Playout` and the folders `Carts`, `Loops`, `Paging`, `Laff Box` and `Audience` of `Music`, or where you chose.

If you pressed **Allow** when Windows Firewall asked, its rule stays: Windows Security › **Firewall & network
protection** › **Allow an app through firewall** › **Change settings** › select *ward-beck-audio-tap* › **Remove**.

### An earlier release, installed with `install.ps1`

Releases up to 26.12.22 had an installer. That Tap starts at sign-in and holds port 8467. Its uninstall script is on
your computer; in PowerShell:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Ward-Beck\Audio Tap\uninstall.ps1"
```

It removes the scheduled task, the program, its firewall rules and its browser policy (accept the administrator
prompt). It keeps the logs and `tap.json`; `-Purge` at the end removes `tap.json` too. If the script is gone, take
[uninstall.ps1 of 26.12.22](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/blob/v26.12.22/windows/uninstall.ps1).
