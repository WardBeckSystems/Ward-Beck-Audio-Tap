<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# Backup of a Tap, and the restore test

`tap_backup.py` copies the settings, the saved consoles, the asset catalogue and the recordings with their sidecar files
and journals, while the Tap runs (WardBeckSystems/WBSps.ca-Site-building-tools#164). Python 3.8 or later on Linux, nothing
to install, no network. It has no default folders and no copy to another place: you name each folder. A timer for one
backup each day is here and is not installed ([below](#a-backup-each-day)).

```sh
mkdir /mnt/backup-disk/tap            # an empty folder on another disk
python3 linux/backup/tap_backup.py backup --store /mnt/backup-disk/tap --new-store \
    --state ~/.local/state/ward-beck-audio-tap \
    --configuration ~/.config/ward-beck-audio-tap \
    --recordings "$HOME/Recordings/WBS Sprockets"
```

Leave `--new-store` out from the second backup on: when the disk is not mounted, the backup is then refused and does not
fill the computer's own disk. More folders of media: `--media carts=/path/to/carts` (as often as needed).

```sh
python3 linux/backup/tap_backup.py list    --store /mnt/backup-disk/tap
python3 linux/backup/tap_backup.py verify  --store /mnt/backup-disk/tap                                  # reads every stored file
python3 linux/backup/tap_backup.py restore --store /mnt/backup-disk/tap --backup latest --into /path/to/new-folder
```

`restore` needs an empty folder. It checks each file against the manifest, reads each restored file a second time, checks
the database, and writes `restore-report-<date>.txt` and `.json` into the folder. It never writes into an installed Tap:
stop the Tap and copy the files from there yourself.

| Exit | Meaning |
|---|---|
| 0 | good |
| 1 | finished, but look at the lines: a file was not copied (a take that runs), or a stored file is damaged |
| 2 | refused, nothing was done |
| 3 | stopped before the end, such as by a full disk: there is no new backup, the earlier ones are good |

## What is in a backup

| Source | How it is copied |
|---|---|
| `*.json` of the state and configuration folders, `consoles/` | whole and valid JSON (JavaScript Object Notation) only, without secrets |
| each SQLite database, such as `catalogue.sqlite` | the online backup of SQLite: one moment, the Tap goes on writing |
| recordings and everything beside them | byte for byte, with date and mode; not while a program writes to them or for 30 seconds after (`--settle-seconds`) |
| links | as links; what they point to is copied only when it is in a source folder |

Everything else in the state folder is copied too: the asset ledger (`asset-ledger/`, each line as it is), the roles of the
catalogue (`catalogue-roles.json`), the queue of the loudness measurements and the memory of the watch folder. The loudness
profiles themselves and the proxies are in cache folders outside the state folder: they are made again and are not copied.

Left out, and told in the manifest: the log, the speech models, the heard stream descriptions, the long delay's ring, half
files (`*.tmp`) and the chat record (personal data that the Tap keeps for 30 days; `--include-chat` takes it).

**Not covered:** what only the browser keeps (automation takes, carousel lists, page settings in no saved console), and
secrets in the environment or a service file.

## Secrets

These files hold passwords, tokens or keys when they are set. Their secret fields are left out, by name, in every settings
file and saved console; the manifest and the restore report list the places. After a restore they must be entered again.

| File | Field |
|---|---|
| `telephone-accounts.json` | `passwords` |
| `tally_lamps.json` | `mqtt` / `password` |
| `x-encode.json` | `obs_password`, `passphrase` |
| `codec.json` | `links` / `tx` / `password`; a login in the address of `rx` |
| `snmp.json` | `community`, `sources` / `user` and `password` |
| `vmix.json` | `link` / `token` |

A file that is not JSON and shows a secret (and `*.pem`, `*.key`, `*.p12`, `*.pfx`) is left out whole. `--include-secrets`
keeps all of them; **the store is not encrypted**. A journal or a sidecar file is evidence and is never changed: when one shows a
secret, the backup says `SECRET INSIDE`.

## The store

Each stored file is named by its SHA-256 (Secure Hash Algorithm, 256 bits), so a later backup writes only what is new, and the store
can be read without this tool (its `README.txt` says how). A backup gets its name when its manifest is on the disk; a stopped
one keeps the ending `.unfinished` and is never used. Nothing deletes a backup or a stored file.

A recording with the same size, dates and file number as in the last backup is not read again. `--read-everything` reads all: it
finds a source disk that changes files silently, and stores a damaged stored file again.

One backup store is one copy. A second disk and a copy in another building are for the owner to choose.

## A backup each day

`ward-beck-audio-tap-backup.service` and `.timer` are user units for systemd. **No installer copies them and nothing
enables them**: a backup that runs by itself needs a store that a person chose. To use them:

```sh
mkdir -p ~/.config/ward-beck-audio-tap-backup ~/.config/systemd/user
cp linux/backup/backup.env.example ~/.config/ward-beck-audio-tap-backup/backup.env   # then write your folders into it
cp linux/backup/ward-beck-audio-tap-backup.service linux/backup/ward-beck-audio-tap-backup.timer ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user start ward-beck-audio-tap-backup.service      # one backup now; make the store with --new-store before
journalctl --user -u ward-beck-audio-tap-backup.service        # what it said
systemctl --user enable --now ward-beck-audio-tap-backup.timer # from now on each day at 03:30
```

The time is a suggestion: change `OnCalendar` to an hour with no show. A computer that was off then makes the backup after its
next start. The backup runs at the lowest priority of the processor and of the disk. When a take runs at that time it is not
copied, and the unit shows as failed (exit 1) so that somebody looks: `systemctl --user --failed`. To stop it:
`systemctl --user disable --now ward-beck-audio-tap-backup.timer`.

**The owner's to choose:** the store is not encrypted, so the disk, or the folder on it, has to be (LUKS (Linux Unified Key
Setup) or the like), and a copy in another building is not made by this tool.

## Tests

```sh
python3 linux/backup/test_tap_backup.py
```

The test of a full disk needs a small disk. In a container without network:

```sh
docker run --rm --network none --user "$(id -u):$(id -g)" --tmpfs /small:size=8m,mode=1777 --tmpfs /tmp:mode=1777 \
    -v /usr:/usr:ro -v "$PWD:/code:ro" -e WBS_BACKUP_TEST_SMALL_DISK=/small -e PYTHONDONTWRITEBYTECODE=1 \
    ubuntu:24.04 python3 /code/linux/backup/test_tap_backup.py
```
