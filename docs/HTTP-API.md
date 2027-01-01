<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# HTTP API of the Audio Tap

The Tap answers on `http://127.0.0.1:8467`. API means Application Programming Interface. HTTP means HyperText
Transfer Protocol. JSON means JavaScript Object Notation.

`GET` reads. `POST` changes. To get the full list of routes of your build, send `GET /api/plugins`. Each route there
shows if it takes `GET`, `POST`, or both. A build or an install choice can leave out a route (404).

## Access rules

- The Tap listens on 127.0.0.1. `WBS_BIND` changes the address.
- A request from this computer needs no token. A request from any other address (the Tap port and the panel ports)
  must give the token in `WBS_API_TOKEN`: `Authorization: Bearer <token>`, or HTTP Basic with the token as the
  password. Without it the answer is 401. When `WBS_API_TOKEN` is not set, all other addresses get 401.
  The connection is not encrypted: use a token only on a network that you trust.
- The control protocols (RPC, OSC, NMOS, ST 2138, Ember+, AES70, MOS) have their own ports. They take a write only
  from this computer until you name the controllers in `WBS_CONTROL_PEERS` ([DEPLOYMENT.md](DEPLOYMENT.md)).
- A request with an `Origin` must come from a host that serves the XTM (exact names over https, for example
  `https://xtm.wbsps.ca` or `https://ward-beck.ca`; no other subdomain) or from this computer. Other origins get 403.
  `WBS_ALLOW_ORIGINS` adds origins. `WBS_ALLOW_HOSTS` adds host names.
- A request with no `Origin` (a script or a program) is permitted (from another address, with the token).
- A page that another computer loads from the Tap sends its own `Origin` with each `POST`. Put that origin
  (`http://192.168.1.5:8467`) in `WBS_ALLOW_ORIGINS`.
- These `POST` routes work only from this computer: `/api/profile`, `/api/site/update`, `/api/processes/upgrade`,
  `/api/modules`, `/api/companions`, `/api/abandon`.
- **Confirm on the Tap.** When a page that is not served by this computer (for example `https://xtm.wbsps.ca`) asks
  for one of these, the request is held and the answer is 428 with
  `{"error", "confirm": {"identifier", "page", "expires_seconds"}}`: `/api/abandon`, `/api/processes/upgrade`,
  `/api/modules`, `/api/profile`, `/api/settings`, `/api/companions` (`import`, `capture`, `remove`),
  `/api/site/update` (`now`, `rollback`, `channel`). A person confirms or refuses it on `http://127.0.0.1:8467/tap/confirm` within 5 minutes.
  The asking page reads `GET /api/confirm/<identifier>`: `{"state": "waiting" | "running" | "refused" | "done",
  "status", "body"}`. A script (no `Origin`) and a page served by this computer are not held. A LOGIC program may not
  call `/api/profile`, `/api/site/update`, `/api/companions` or `/api/settings`, and its `POST` path has no query or
  spaces. Ember+, IS-12 and ST 2138 do not offer these four as commands, and a request that an application of the
  Tap itself makes (to the address of a device that is the address of the Tap) gets 403. A Companion plugin cannot connect to the Tap that runs it. A held body is at most 8192 bytes, and 2 mebibytes for `/api/settings` (413 above it); the page shows all of
  it. A restore of a console file from another computer is confirmed on the Tap's computer too. The limit of this control: a page of this
  computer is trusted, also a copy of the site that the Tap serves and a panel port that serves files from the web.
- A request from another address whose `Host` is a loopback name (`127.0.0.1`, `localhost`, `[::1]`) gets 403, with
  or without the token. A name that `WBS_ALLOW_HOSTS` lists is not refused.
- Send the header `X-WBS-Client` to give your name to the change log.
- 409 `{"refused": …}`: the install profile does not permit the action.
- 503: the worker queue or the stream limit is full.

```sh
curl -s http://127.0.0.1:8467/api/plugins
curl -s -X POST http://127.0.0.1:8467/api/params -d '{"path":"faders/3/level","value":-12}'
```

## New routes (newest first)

### A and B settings of an equaliser `/api/racks`

Each equaliser of the racks (M402B, M402G, M462, M462A, M462B, M462D, M462N, M462P, M462S, M462T) has two settings,
A and B (XTM #445). The module always plays the setting in use: `settings`, `on`, the meters and the parameters are
those of the setting in use, as before. A setting is every control of the module and its IN key (`module_in`).

- `POST /api/racks {"id": "M462B.11", "use": "B"}` puts the other setting in use. The first time, B is a copy of A, so
  the sound stays. With a source the change has no click: 40 milliseconds of the old sound, then 20 milliseconds of
  crossfade. The same letter again changes nothing.
- `POST /api/racks {"id": "M462B.11", "copy_to": "B"}` writes the setting in use over the other one. The letter in use
  is refused (400).
- `POST /api/racks {"id": "M462B.11", "pair": {"in_use": "B", "A": {"lf_gain_db": 3}, "B": {"lf_gain_db": -2}}}` sets
  both at once (a snapshot recall). Each object is put on what that letter has now. `"B": null` takes B away, but not
  while B is, or is to be, in use.
- An entry of `GET /api/racks` has `"pair": {"in_use": "A" | "B", "made": bool, "same": bool}` for these models only.
  `made`: B exists. `same`: both settings are equal. The values of the other setting are not in this answer.
- `GET /api/racks/pairs` gives both in full: `{"pairs": {"M462B.11": {"path": "racks/m462b-11", "in_use": "B",
  "A": {…}, "B": {…}}}}`. It lists each module that has a B, and every M462P (its 32 bands are lists).
- `GET /api/racks/M462B.11?use=B` does the same as the POST, as each setting by address does.
- Parameter `racks/<id>/pair`, a choice of `A` or `B`. It has the mark `covers` (`"covers": "racks/<id>/"` in
  `GET /api/params`): when it changes, the changes of the module's settings in the same read are not in the change
  log, so one press is one line and one undo.
- `racks.json` keeps the other setting as `"pair": {"in_use", "other"}` beside `settings`. An older Tap plays
  `settings` and drops `pair` at its next save.
- A snapshot keeps `pairs` (both settings and the letter of each module that `GET /api/racks/pairs` lists) with the
  part `eq`. A recall writes a pair before the single settings, and only where it differs. A safe on the module, or
  on any setting of it, keeps its pair. UNDO RECALL gives the earlier pairs back. A snapshot from before has no
  `pairs`: its recall writes into the setting in use, and the other one stays.
- Any other model answers 400 to `use`, `copy_to` and `pair`.

### Shows and their on-air state `/api/shows`

The Tap keeps each declared show, its venue and one state: `off_air`, `rehearse` or `on_air` (XTM #399). Every window,
LOGIC and every control protocol read this one copy. The state refuses nothing: routes and recalls work in every state.

`GET /api/shows`:

```json
{"revision": 12, "known": true, "console": "on_air", "limit": 2,
 "shows": [{"slot": 1, "id": "arena:hockey", "label": "HOCKEY", "sport": "hockey", "venue": "arena",
            "banks": 3, "first_bank": 0, "state": "on_air", "since": 1798700000000}],
 "ended": ["arena:tennis"], "states": ["on_air", ""], "names": ["HOCKEY", ""], "venues": ["arena", ""],
 "venue_states": [{"name": "stage", "state": "off_air", "on_air": false, "shows": []},
                  {"name": "arena", "state": "on_air", "on_air": true, "shows": [1]}]}
```

- `console` is the strictest state of all shows. It is `""` until a show was declared for the first time (`known`).
- `states`, `names` and `venues` have 24 entries, one for each slot. `""` means that the slot has no show.
- `venue_states` has all eight venues, always, in a fixed order (XTM #450). The state of a venue is the strictest state
  of its shows. `on_air` is true only in the state `on_air`, never in `rehearse`. Microphones, faders and cameras do not
  change it.
- `first_bank` is the first console bank of the show's block. It is `null` when no block was free. A show that is
  `off_air` keeps the number of the block that it had last.
- `ended` holds the ids of the shows that were ended (the last 64). A page drops such a show.

`POST /api/shows` answers with the new `GET`:

```json
{"action": "declare", "id": "arena:hockey", "label": "HOCKEY", "sport": "hockey", "venue": "arena", "banks": 3}
{"action": "state", "slot": 1, "state": "rehearse"}
{"action": "end", "id": "arena:hockey"}
```

- `declare` adds a show or updates the show with the same id. A new show takes the lowest free slot and is `off_air`.
  With 24 shows the answer is status 400.
- `state` takes `slot` or `id`. A third show `on_air` gives status 400 and `{"error": …}`. Nothing else is refused.
- `end` takes `slot` or `id`.

Parameters (LOGIC, IS-07, IS-12, Ember+, OSC): `shows/<slot>/state` (can be set), `shows/<slot>/name`,
`shows/<slot>/venue`, `shows/console/state`, `venue/<name>/state` and `venue/<name>/on_air`.
The state is not in the change log and in no snapshot: an undo or a RECALL never changes it.

Files beside the log: `shows.json` (the list; a part of the console file) and `shows.on-air` (the states by id; never a
part of the console file). Both survive a restart. After a console file is loaded, a show with the same id keeps its
state, and any other show is `off_air`.

### Line-up tone `/api/faders/tone`

The Faders engine finds line-up tone on the console and one key takes it off (XTM #403; the Faders README has the
rules).

| Path | Method | What |
|---|---|---|
| `/api/faders/tone` | GET | `{on_console, channels: [n], groups: [n], left: [text], looked}`: what TONE OFF would close now, the INTERCOM talks with tone that it leaves, and whether the first look is done |
| `/api/faders` | POST | `{"tone_off": true}`: closes each channel (CH ON off) and each sub-group input that carries tone. Ask `/api/faders/tone` before the press for the list |

`GET /api/graph` gives `"carries": ["tone"]` on the hop of a test generator that runs. Parameters: `faders/<n>/tone`,
`faders/group/<n>/tone`, `faders/tone` (read only) and the action `faders/tone_off`.

### Receipts of the tallies `/api/is07/receipts`

The book of who took each tally (XTM #451; the NMOS-IS-07 README has the rules, [TALLY-LAMPS.md](TALLY-LAMPS.md) has
the lamps).

| Path | Method | What |
|---|---|---|
| `/api/is07/receipts[?path=<tally>]` | GET | `{wait_seconds, faults: [{receiver, label, count, path, since, lost}], tallies: [{path, value, at, state, receivers}]}`. `state` is `none`, `cannot`, `waiting`, `received` or `not_received` |
| `/api/is07/receipts` | POST | `{"owner", "receivers": [{"name", "label", "can", "paths"}]}`: the receivers of one owner, the whole list |
| `/api/is07/receipts` | POST | `{"receipt": {"path", "receiver", "value", "proof"}}` or `{"receipts": [...]}`: what a receiver confirms. `proof` is `sent`, `taken` or `shown` |
| `/api/is07/receipts` | POST | `{"remove": "<receiver>"}`; `{"wait_seconds": 1 … 30}` |

Each tally with a receiver that can confirm has the tally `<path>/received`. A missing receipt goes to
`POST /api/health/report` as `{"source": "receipts", "holds_seconds": 10, "faults": [{key, level, condition, function,
where, what, view}]}`; a Tap without that route ignores it.

### Node clocks, slips and drift `/api/aoip/clock`

`GET` lists this node and each NMOS node that the Tap found, each with its PTP (Precision Time Protocol) lock state,
and the flows of this node with their slips and drift (XTM.WBSps.ca#280). The Tap measures; it does not set a clock.

`{"nodes": [...], "alarms", "limit_nanoseconds", "flows": [...]}`.

- A node: `name`, `address`, `local`, `state`, `locked`, `grandmaster`, `offset_nanoseconds`, `alarm`, `message`.
  `state` is `not_used` (no PTPv2 grandmaster heard), `unlocked`, `locked`, `lost` (it was locked) or `missing` (another
  node that stopped answering). `alarm` is true for `lost`, `unlocked`, `missing` and for a node on another grandmaster.
- What `locked` rests on, for this node: the grandmaster is heard, and the offset of this computer's clock from it is
  within `limit_nanoseconds` (1 ms; the smallest of the last 8 samples, one each second). The offset counts only when
  the last Announce of the grandmaster set the `ptpTimescale` flag and gave `currentUtcOffset`. IEEE 1588 carries that
  flag in the Announce; the Tap reads it there, and does not look at the flag bits of a Sync. A grandmaster that
  announces an arbitrary timescale gives `unlocked` with the reason in `message`. An offset whose sample count stands
  still for 10 s is not a measurement any more.
- The time stamps are taken in the program (software), so the offset holds some tens of microseconds of delay.
- Another node: `locked` and `grandmaster` come from the `ptp` clock of its IS-04 node; a Tap also tells its state and
  offset in its tags.
- A flow: `id`, `label`, `sample_rate`, `written`, `slips` (`overruns` + `underruns`), `drift_parts_per_million`
  (null for the first 2 minutes), `window_seconds`. A network receiver stays on the media clock by dropping and
  repeating samples, so its flow reads near zero; the rate of its sender is `sender_drift_parts_per_million` of
  `GET /api/receiver` (RTP streams that the Tap reads itself; null for 2 minutes and for other sources).

### Import audio files `/api/import`

A file from a card, a folder or an upload goes into a store. The copy is read back and must have the SHA-256 (Secure Hash
Algorithm, 256 bits) of the source before it gets its name. Every header goes into one record beside it. The source is
only read (WBSps.ca-Site-building-tools #144, [utils/ingest](../utils/ingest/README.md)). The folders are set with
`WBS_IMPORT_SOURCES` and `WBS_IMPORT_STORES` ([DEPLOYMENT.md](DEPLOYMENT.md)), not over the network.

| Path | Method | What |
|---|---|---|
| `/api/import` | GET | `{error, sources, stores: [{store, open, assets}], uploads, watch, jobs}`, the newest job first: `{job, store, state, files, counts, current, results}`. `results` has at most 1000 imported files and 1000 others; `counts` has all |
| `/api/import?find=<words>` | GET | `{found: [{uuid, state, file, source_name, store}]}`: the assets whose names and headers have every word |
| `/api/import?quarantine=1` | GET | `{quarantine: [{uuid, path, source_name, reasons}], closed}`: every file in the quarantine of the open stores. `closed`: the stores that are not open, whose quarantine is not known |
| `/api/import?uuid=<uuid>` | GET | The record of an asset; 404 when there is none |
| `/api/import/file?uuid=<uuid>&from=<byte>` | GET | The file of an imported asset as it is, from this byte, at most 4 mebibytes in one answer. At the end the answer is empty. 404 for a file in the quarantine |
| `/api/import` | POST | `{"action": "import", "store", "files": [path]}` or `{"action": "import", "store", "folder": path}` (with the folders in it). The answer is `{job}` |
| `/api/import` | POST | `{"action": "stop", "job"?}`: one job, or all jobs and uploads. A copy that is stopped is removed |
| `/api/import` | POST | `{"action": "upload", "store", "name", "bytes", "sha256"?}`: `{upload, parts}` |
| `/api/import` | POST | `{"action": "override", "store", "file", "by", "why"}`: takes the file with this name out of the quarantine and into the store. `by` and `why` go into its record (`overrides`). A damaged file is `refused`. The answer is `{job}` |
| `/api/ingest/import/<upload>/<offset>` | POST | One part of the upload as it is, at most 4 mebibytes, in order. The last one gives `{received, job}` |

`watch` is `null` until `WBS_IMPORT_WATCH` names a folder. Then it is `{folders, store, settle_seconds, waiting, importing, taken,
failed: [{path, reason}], error}`: an audio file in a watch folder is imported by itself when its length and its time stayed the same
for `settle_seconds`. The file in the watch folder stays. `{error}` alone: the settings cannot be used, and nothing is watched.

Each imported file is told to the asset catalogue (`POST /api/catalogue/unregistered`), which registers it, and to the proxies
(`POST /api/proxies`). A part that does not run fails no import. An override is also an `override` entry in the asset ledger.

A result has `outcome`: `imported` (with `warnings`: what the gate checks found and did not reject), `quarantined` (with `reasons`), `already_there` (with the `uuid` and `file` in the store;
`headers_differ` when only the audio is the same), `failed`, `refused` or `stopped`. 400 is a wrong request. What sends a file
to the quarantine is in [utils/ingest](../utils/ingest/README.md) and [utils/asset-checks](../utils/asset-checks/README.md)
(#145: sample rate, timecode, clock, channel layout).

```sh
curl -s -X POST http://127.0.0.1:8467/api/import -d '{"action": "import", "store": "/srv/assets", "folder": "/media/card/DAY1"}'
curl -s 'http://127.0.0.1:8467/api/import?find=harbour+loon'
```

### Asset ledger and scrub `/api/ledger`

What happened to each recording, in a hash-chained record, and the report of the scrubber, which reads the recordings again and
compares their audio with the checksum on record (WBSps.ca-Site-building-tools #154,
[utils/asset-ledger](../utils/asset-ledger/README.md), with what a hash chain does not protect against). The scrubber only
reads recordings. It repairs nothing.

| GET | Gives |
|---|---|
| `/api/ledger` | `{state, head, missed, scrub: {running, error, run, outcomes, problem_count}}`, with no paths. `head` is the latest entry: keep its `sequence` and `hash` elsewhere to protect the ledger. `state` is `ready`, or `unavailable` with the `error` |
| `/api/ledger?entries=1` | `{lines: [{sequence, time, entry, previous, hash}], unreadable}`, the newest first. `&before=<sequence>`, `&limit=` (50, at most 1000) |
| `/api/ledger?asset=<uuid>` | The same for one recording, by its UUID (Universally Unique Identifier) |
| `/api/ledger?verify=1` | The check of the whole chain and of the notes: `{intact, entries, problems: [{kind, file, line, message}], interruptions, unfinished_bytes, missed, notes_agreed, notes_error, …}` |
| `/api/ledger?settings=1` | The settings below |
| `/api/ledger/scrub` | The last report: `{run, outcomes, problems: [{path, place, outcome, message, good_copies, …}], running, error}`. `run.unread` has the folders and sidecars that could not be read; a run with no `finished` was stopped and goes on |

| POST body | Does |
|---|---|
| `{"action": "scrub", "all"?: true}` | Starts a pass now, or goes on with the one that was stopped. `all`: also the files that were read lately |
| `{"action": "stop"}` | Stops the pass. It goes on at the next one |
| `{"action": "settings", …}` | Changes `scrub` (true: a pass 10 minutes after the start and each day), `interval_days` (30: how long the audio of a file is not read again), `megabytes_per_second` (20; 0: no limit), `folders` (null: those of SPROCKETS), `notes_folder` (null: none). A key that is not given stays |
| `{"action": "note"}` | Adds the latest hash to `wbs-asset-ledger-notes.jsonl` in `notes_folder`, as each pass does |

No route adds an entry. 400: a wrong request. 409: another program holds the ledger. 503: the disk refuses.

```sh
curl -s http://127.0.0.1:8467/api/ledger/scrub
curl -s -X POST http://127.0.0.1:8467/api/ledger -d '{"action": "settings", "notes_folder": "/mnt/other-disk/notes"}'
```

### Background loudness `/api/audio-profiles`

The loudness of finished recordings and of the files in the stores of IMPORT, measured one at a time at the lowest priority and
stored where MATCH of the recording players looks for it (`WBS_AUDIO_PROFILE_DIR`; WBSps.ca-Site-building-tools #146,
[apps/audio-profiles](../apps/audio-profiles/README.md)). A recording is only read.

| GET | Gives |
|---|---|
| `/api/audio-profiles` | `{state, paused, running, waiting, failed, old, unfinished, measured, to_tell, unread, error, automatic_since}`: numbers, with no paths. `state` is `idle`, `waiting`, `measuring` or `paused`; `paused` says why. `to_tell`: finished recordings that the asset catalogue and the proxies were not told of yet |
| `/api/audio-profiles?list=1` | `{running, waiting: [{path, uuid, asked}], failed: [{path, uuid, reason, at}], unread: [{path, reason}], error}`, at most 1000 of each |
| `/api/audio-profiles?uuid=<uuid>` | `{files: [{path, state, reason}]}`: `measured`, `waiting`, `measuring`, `failed`, `old` or `unfinished`; 404 when it is in no known folder |

| POST body | Does |
|---|---|
| `{"action": "measure", "uuid"}` or `{"action": "measure", "path"}` | Asks for one recording, also one that failed: `{queued, measured}`. `measured`: its audio was measured before, and is not read again |
| `{"action": "measure_old"}` | Asks for every recording from before `automatic_since`: `{queued}` |
| `{"action": "stop"}` | Takes back what was asked for: `{removed}` |

```sh
curl -s http://127.0.0.1:8467/api/audio-profiles
curl -s -X POST http://127.0.0.1:8467/api/audio-profiles -d '{"action": "measure_old"}'
```

### As-run log `/api/as-run`

What the players really played, on which output, from when and for how long, in a hash-chained record
(WBSps.ca-Site-building-tools #169, [utils/as-run-log](../utils/as-run-log/README.md)). The players are the carts, the loop
players and the A/V player. It has no prices and makes no bills.

| GET | Gives |
|---|---|
| `/api/as-run` | `{state, head, missed, lost_notes}`. `lost_notes` counts the starts and ends that found no room on their way to the log, in the whole log |
| `/api/as-run?day=2026-12-31` | `{airings: [{airing, player, output, item, asset, status, started_at, ended_at, played_samples, sample_rate, is_open, reason, …}], lost_notes, missed_entries, unreadable}` of one broadcast day. `status`: `completed`, `cut_short` or `not_played` |
| `/api/as-run?entries=1` | `{lines: [{sequence, time, entry, previous, hash}], unreadable}`, the newest first. `&before=<sequence>`, `&limit=` (50, at most 1000) |
| `/api/as-run?verify=1` | The check of the whole chain and of the notes, as for `/api/ledger` |
| `/api/as-run?settings=1` | The settings below |
| `/api/as-run?markers=<uuid>` | The cue markers that the asset catalogue keeps of a recording, as a record of [utils/cue-markers](../utils/cue-markers/README.md): `{markers: {schema, asset, sample_rate, markers} \| null}`. The name of a person is not kept: it reads `a person` |

| POST body | Does |
|---|---|
| `{"action": "compare", "log": {…}, "outputs"?: […]}` | Puts a planned log ([utils/broadcast-log](../utils/broadcast-log)) beside what was played: `{log, rows, not_planned, unknown_lines, starts_that_go_back, lost_notes, …}`. `log` comes back with its `as_run` filled. Without `outputs`: those that the settings declare for its service. Nothing is kept |
| `{"action": "compare_text", "text", "layout", "service", "date", "outputs"?}` | The same with a text log of a traffic or a music system. `layout`: `rivendell-standard` or `rivendell-counterpoint`. The text is UTF-8 |
| `{"action": "resolve", "log": {…}}` | Finds the recording of each line that plays one, by its house number: it must be all of an identifier of exactly one asset (`/api/catalogue?identifier=`). Never by the title. `{log, lines_that_play, resolved, not_found, more_than_one, not_filled, unknown_lines, is_ready}`: the lists have the positions of the lines without a recording, which stay in `log`. `is_ready`: every line that plays has one asset, and every line was read. Nothing is kept: the caller keeps `log` |
| `{"action": "resolve_text", "text", "layout", "service", "date"}` | The same with a text log, as `compare_text` |
| `{"action": "hand_over_plan", "log": {…}}` | Gives each resolved line to the data type `planning` of its asset, once: `{added, there_already, not_taken: [{position, line_identifier, reason}]}`. `/api/catalogue?reconcile=<uuid>` then shows the plan of an asset beside what was published. A text that is read again gives the same plan: the same service at the same time of the same day is there already |
| `{"action": "markers", "record": {…}}` | Keeps the cue markers of a recording in the catalogue, in place of those that it had: `{kept}` |
| `{"action": "cart_log", "log": {…}, "player": 0, "from"?: 1, "count"?: 16, "play"?: true}` | Gives the lines from the position `from` to the cart rack as the log of one PL400 (`POST /api/carts {"log": …}`): the address of each recording, the markers that a person set or accepted (those of the line before those of the catalogue), and its transition. At most 16 items. It ends in front of a line that waits for a person (`stop`) and at a line without a recording. `{items, left_out, proposals_not_used, carts}` |
| `{"action": "hand_over", "day": "2026-12-31"}` | Gives the finished airings of the declared outputs to the publication history of the asset catalogue, each one once: `{added, there_already, not_taken: [{airing, item, reason}], not_declared, lost_notes}` |
| `{"action": "settings", …}` | Changes `day_start` (null: midnight), `tolerance_seconds` (1800: how far from its planned time an item may start), `outputs` (`{"wbs-carts-pl400-1": {"service": "…", "channel"?: "…"}}`), `notes_folder` (null: none), `house_number_scheme` (null: a line finds its recording by an identifier of any scheme; a label such as `house number`: only by one of that scheme). A key that is not given stays |
| `{"action": "note"}` | Adds the latest hash to the notes in `notes_folder` |

No route adds an airing. 400: a wrong request. 409: another program holds the log. 503: the disk refuses.

```sh
curl -s 'http://127.0.0.1:8467/api/as-run?day=2026-12-31'
```

### Recordings in the rundown of a newsroom system: `/api/mos/assets`

A finished recording or a virtual clip becomes an object of the MOS (Media Object Server protocol) module, and a line of a
rundown that has it can be cued and played (WBSps.ca-Site-building-tools #167). The fields and the rules are in the README of
the MOS module, "A recording in a rundown".

| Route | Method | What |
|---|---|---|
| `/api/mos/assets` | GET | `{player, offers, lines, held}`: what is offered, the lines that have it (`problem`: why one cannot be played; `state`: `ready`, `playing`, `paused` or empty), and what newsroom systems asked and a person did not decide yet |
| `/api/mos/assets` | POST | `{"action": "publish", "uuid"}` or with `clip` (and `clips`), `withdraw`, `player`, `cue`, `play`, `pause`, `stop`, `confirm`, `refuse`. The answer is the new state |

A message of a newsroom system never loads, starts or stops a player: it is held for a person. `play`, `pause` and `stop`, and
confirming one of them, need `"arm": true`. No player is chosen at first: `{"action": "player", "player": 1}` chooses it.
400: a wrong request. 409: it cannot be done, with the reason.

### Delivery packages `/api/delivery`

Files for a receiver, rendered from recordings and virtual clips to a delivery profile, checked, in one folder with a manifest
and SHA-256 (Secure Hash Algorithm, 256 bits) checksums (WBSps.ca-Site-building-tools #159,
[utils/delivery-package](../utils/delivery-package/README.md)). A check that fails stops the delivery and says why. The
loudness is told, never corrected. The package stays in `WBS_DELIVERY_FOLDER` ([DEPLOYMENT.md](DEPLOYMENT.md)): no route sends it.

| GET | Gives |
|---|---|
| `/api/delivery` | `{error, profiles: [{name, confirmed_by_owner}], jobs}`, the newest job first: `{job, state, profile, package, uuid, error, faults, files, review_notes}`. `review_notes`, of a job that made a package: for each file of the request `{role, notes, open, answered, done, without_place, cut_away, not_followed}`, the review notes of its recordings that lie in it ([`/api/catalogue/notes`](#review-notes-apicataloguenotes), WBSps.ca-Site-building-tools #157), or `{role, reason}` when the catalogue did not say. Counts only: no note goes into a package. `state` is `waiting`, `running`, `delivered`, `not_passed` (with the `faults`), `refused`, `failed` or `stopped` |
| `/api/delivery?profiles=1` | Each whole profile, with the document that each value comes from |
| `/api/delivery?packages=1` | `{packages: [{package, uuid, title, made_at, profile}]}` |
| `/api/delivery?verify=<package>` | `{is_whole, problems}`: reads all the files of the package again |

| POST body | Does |
|---|---|
| `{"action": "deliver", "profile", "title", "files", …}` | Makes a package. The fields are in [utils/delivery-package](../utils/delivery-package/README.md). The answer is `{job}`. A file of a recording gets the Audio Definition Model that the asset catalogue has declared of it (`/api/catalogue/adm`) when the file has no `audio_model` of its own, the profile takes one, and the declaration says what each channel of the layout is. A performer and a role go along only with `names_agreed`, and a performer only when the declaration says that the person agreed |
| `{"action": "stop", "job"?}` | Stops one job, or all of them. Nothing of a stopped package stays |

400: a wrong request.

```sh
curl -s -X POST http://127.0.0.1:8467/api/delivery -d '{"action": "deliver", "profile": "EBU R 128 exchange", "title": "Harbour at night",
  "files": [{"role": "mix", "layout": "stereo", "asset": "0195d3a0-0000-7000-8000-0000000000aa"}]}'
```

### Players of finished recordings `/api/recording-player`

Four stereo players, each to an MXL (Media eXchange Layer) flow of its own, `wbs-recording-1` … `4`, and the comparison of
two of them to `wbs-recording-compare` (WBSps.ca-Site-building-tools #155, #158, #160,
[utils/recording-player](../utils/recording-player/README.md)). `GET` gives `{players: [{player, flow, state, uuid, position,
first_sample, last_sample, loop, late_samples, file_moved, error, match, …}], compare, compare_flow, stalls}`, with no paths.
Positions are samples of the recording; the first is 0, and `last_sample` is heard. Each `POST` answers with the new state.

`loudness_warning` of a player is a text when the loudness that it plays at (`match.loudness`: the stored one, with the gain
of MATCH when that is on) is more than 2 decibels from -24 LKFS (Loudness, K-weighted, relative to Full Scale), else null. It
warns only: nothing is refused and the sound is not changed. The target is the one of ATSC (Advanced Television Systems
Committee) A/85; the station has not confirmed it. A recording that was not measured has no warning: `match.reason` says why.

| POST body | Does |
|---|---|
| `{"action": "load", "player": 1, "uuid": …}` | Loads a finished recording. Optional: `first_sample`, `last_sample`, `tracks` (one or two, the first is 1), `check_audio` (true: reads the whole file and compares its checksum first) |
| `{"action": "load", "player": 1, "clip": {…}, "clips"?: […]}` | Loads a virtual clip by its record ([utils/virtual-clips](../utils/virtual-clips/README.md)); `clips` are the records of those that are in it |
| `{"action": "load_groups", "uuid": …, "groups": {…}}` | Loads each audio group of one recording into a player of its own, with the tracks of the group (WBSps.ca-Site-building-tools #168). `groups` is the record of the map ([utils/audio-groups](../utils/audio-groups/README.md)); nothing is guessed from the file. The first group goes to the player `first_player` (1), the next to the one after it. Optional: `only` (the numbers of the groups that are wanted, the first is 1), `check_audio`. A group that is silent on purpose (`MOS`) is left out. 400, and no player changes: a group is wider than a player (nothing is mixed down) or no player is left; name the others in `only`. `play` with those players then starts all groups on one sample |
| `{"action": "play", "players": [1, 2]}` | Starts them on one sample of the clock |
| `{"action": "stop", "players": [1]}` | Each keeps its place |
| `{"action": "seek", "places": [{"player": 1, "sample": 48000}]}` | Those that played start again together at the new places |
| `{"action": "align", "players": [1, 2]}` | Moves the second to the time of day of the first, by the timecode of both |
| `{"action": "loop", "players": [1], "first_sample": …, "last_sample": …}` | Without the two samples the loop ends |
| `{"action": "match", "on": true, "players"?: [1]}` | MATCH: equal loudness from the stored profile, held by the true peak. Without `players`: all |
| `{"action": "compare", "players"?: [1, 2]}` | What the comparison is between. Without `players` it ends |
| `{"action": "choose", "player": 2}` | Which of the two is heard; the switch has no gap |
| `{"action": "unload", "players": [1]}` | Empties them |

400: a wrong request. 404: no such recording or player. 409: it cannot be played (another sample rate, not finished, …), with
the reason.

```sh
curl -s -X POST http://127.0.0.1:8467/api/recording-player -d '{"action": "load", "player": 1, "uuid": "<uuid>"}'
curl -s -X POST http://127.0.0.1:8467/api/recording-player -d '{"action": "play", "players": [1]}'
```

### Declare who, where and on what microphone: `/api/sprockets/declaration`

A SPROCKETS recording carries its capture context (WBSps.ca-Site-building-tools #142): the clock, the gains, the modules
before each track, and what is declared here. The Tap adds nothing that it does not know. The form in the file is in
the README of the SPROCKETS module, "The capture context".

| Route | Method | Does |
|---|---|---|
| `/api/sprockets/declaration` | GET | `{room?, operator?, sources: [{flow, channel?, microphone?, preamplifier_gain_db?, performer?}]}`, each value as `{value, source, declared_at}` |
| `/api/sprockets/declaration` | POST | The same keys with plain values; `null` takes one back, a key not given stays. `microphone` is `{maker, model, pattern?, serial_number?}`. `operator` and `performer` are `{name, agreed: true}`: without the agreement the name is refused. `picked_on` (a text) marks a microphone that a page took from a pick on another module; it never replaces a declared one |

Names of people are kept in memory only, until they are taken back or the Tap restarts. This `POST` is not in the log or
in the command journal, and `GET /api/sprockets` does not give the names. A name in a finished file stays in it.

### Asset catalogue `/api/catalogue`

What is known of each recording, by its UUID (Universally Unique Identifier), with the names of EBUCore (EBU (European
Broadcasting Union) Tech 3293) (WBSps.ca-Site-building-tools #140, [utils/asset-catalogue](../utils/asset-catalogue/README.md)).
An edit is in the database and in the search when it is answered. No edit writes to an audio file; a queue writes the
metadata into export files that have an export profile, and never into an archived one.

| GET | Gives |
|---|---|
| `/api/catalogue` | `{state, assets, write_back, data_types, profiles}`. `state` is `ready`, or `unavailable` with the `error` |
| `/api/catalogue?uuid=<uuid>` | The asset: `role` (`archived`, `export`), `revision`, `files`, `inheritance` (`[{data_type, kind, state, from}]`: which fields are `inherited` and which are `local`), and `entries` by data type, each `{entry_id, value, source, changed_at, may_leave}`. `may_leave` false: the value goes into no document. A person beside a value (`attributor`, `agent`) without `agreed` is left out of the documents, and the value is not; a rating by such a person (`provider`) stays out as a whole |
| `/api/catalogue?search=<words>` | `{found: [{uuid, entry_id, data_type, language, text}]}`. `&language=fr`, `&data_type=titles`, `&limit=` |
| `/api/catalogue?lineage=<uuid>` | The relations of an asset from both ends, `relations: [{entry_id, relation, asset, target, side}]`, and over every step its `ancestors` and `descendants`, `[{uuid, steps, in_catalogue}]`. `complete` is false when there are more than 10000 of one of the three |
| `/api/catalogue?address=<urn:uuid:…>` | Which file has this address now: `{address, uuid, state, files: [{path, from}], reason, absent, not_asked}`. It looks at the places that the catalogue has, in the folders of SPROCKETS with the connected drives, and in the stores of IMPORT, and reads the UUID in each file before it gives it. `state` is `found`, `quarantined` (then `files` is empty), `not found`, or `unknown` when a part of the Tap could not be asked. `away`: it is in a [storage tier](#storage-tiers) that is not connected. `absent` has the places that are not connected. The first look at a large drive can take minutes. The carts, the loops and the players find a moved file with it |
| `/api/catalogue?affected=<uuid>` | Everything that has the audio of the asset in it, the nearest first: `{count, complete, affected: [{uuid, steps, source, through: {asset, relation}, in_catalogue, files}]}`. It follows what was made from it (derivations, versions, copies in other formats) and the whole that it is a part of. `&limit=` (1000), `&offset=`; `complete` is false above 200000 assets |
| `/api/catalogue?affected=1` | The same for every recording that is bad now: in the quarantine of IMPORT, or changed, missing or unreadable in the last check of the ledger. `sources: [{uuid, faults: [{fault, path, reasons, good_copies}]}]` says which; `without_identity` has those with no UUID, from which nothing is found. `not_known` names each part that could not be asked: only with an empty `not_known` is an empty list good news |
| `/api/catalogue?assets=<offset>` | The assets, the last changed one first. `&limit=` |
| `/api/catalogue?identifier=<value>` | The assets that have exactly this identifier (a house number, a recording code): `{assets: [uuid]}`. All of the value counts, with its zeros in front and its capitals; `&scheme=<label>` takes only identifiers of that scheme. None, one or several: the caller decides what several mean |
| `/api/catalogue?reconcile=<uuid>` | What is planned beside what was published: `{planned: [{planned, as_run, matched_by, late_seconds, longer_seconds}], not_planned}`. `matched_by` is `identifier` or `time`; `&tolerance=<seconds>` (1800) is the most between two times |
| `/api/catalogue?broadcast_day=<2026-12-30>` | `{dates: [{uuid, entry_id, kind, broadcast_day, date, time}]}`: the dates on that broadcast day, in the order in which they happen. An item at 1 a.m. with the broadcast day before is there. With no declared broadcast day, the day is that of the date |
| `/api/catalogue?queue=1` | The files of the write-back queue: `queued`, `running`, `done`, `refused` or `failed`, with the `message` |
| `/api/catalogue?sidecars=1` | The EBUCore sidecars of archived recordings ([METADATA-IN-FILES.md](METADATA-IN-FILES.md)): `{folders: [{folder, profile}], sidecars: [{path, sidecar, uuid, state, attempts, message, changed_at}]}`. `state` is `queued`, `done`, `refused` or `failed`. No folder as delivered |
| `/api/catalogue?sidecar=<path of the recording>` | The sidecar beside it, compared with the catalogue: `{path, sidecar, sidecar_sha256, uuid, in_catalogue, revision, is_of_this_catalogue, differences: [{data_type, kind, state, same, sidecar: [value], catalogue: [{entry_id, value, source, private}]}], not_read}`. `state` is `only_in_sidecar`, `only_in_catalogue` or `differs`; `private`: no sidecar has that value. It changes nothing. 400: the sidecar is of another recording or cannot be read |
| `/api/catalogue?fields=1` | `{data_types: [{name, tier, fields: [{field, tier}]}], stacks: [{field, tier}]}`: the tier of every field, `descriptive`, `technical` or `rights` |
| `/api/catalogue?roles=1` | Who may do a privileged action: `{roles, callers, from, has_token, error}`. `from` is `delivered`, or `file` for the `catalogue-roles.json` of the owner. With `has_token` false nobody can as delivered |
| `/api/catalogue?export=<offset>&reason=<why>` | The records of the catalogue as one JSON document, to move them to another catalogue or to keep them: `{schema: "wbs-asset-catalogue/1", exported_at, count, offset, next, provider, profiles, left_out, assets: [{uuid, role, revision, audio_sha256, derived_from, registered_at, changed_at, archived_at, files, entries, inheritance}]}`. It has the rights and every name, so it is a privileged action of a role that has every tier, and each asset in it gets `accessed` in the asset ledger. `&limit=` (200, at most 1000); `next` is the offset of the next part, `null` at the end. `left_out` names what is not in it |
| `/api/catalogue?history=<uuid>` | Every change of a technical or a rights field, the newest first: `{history: [{record, uuid, entry_id, data_type, action, tiers: [{tier, field}], old, new, revision, changed_at, authority, caller, role, client, declared_name, source_kind, reason}]}`. `authority` is `privileged` or `program`. `1` in place of the UUID: of all assets. `&before=<record>`, `&limit=` (50, at most 1000) |
| `/api/catalogue?propagate=<uuid>&data_type=<name>` | What a correction of this asset would change in everything that was made from it (WBSps.ca-Site-building-tools #162): `{plan, complete, needs, not_passed_on, count, files, changes: [{uuid, steps, through, role, revision, made_from, files, fields: [{kind, from, changes: [{action, entry_id, old, new}]}]}], unchanged_count, unchanged: [{uuid, steps, through, kind?, reason}]}`. `reason`: `local`, `declared_local`, `inherited_from_another`, `delivered`, `held`, `not_in_catalogue`, `same`. `&delivered=1`: also in what was delivered. `&offset=`, `&limit=` (100, at most 1000) are for both lists; `plan` and the counts are of all of it |
| `/api/catalogue?provider=1` | `{provider}`: who provides the EBUCore documents, or `null` |
| `/api/catalogue?lifecycle=<uuid>` | The state of an asset: `{uuid, state, may_become, history: [{number, from, state, why, by, at}], held, reason, holds: [{hold, asset, through}], hold_history}`. See [States and legal holds](#states-and-legal-holds) |
| `/api/catalogue?purge=<offset>` | The purge candidates, the oldest first: `{count, candidates: [{uuid, since, by, why, held, reason, files}]}`. `&limit=` (50). It is only a list |
| `/api/catalogue?holds=1` | `{active: [{hold, asset, why, by, at, covers, is_complete}], lost, ledger_unreadable, may_be_lifted, lifted_by, files: {assets, without_file, files: [{uuid, path, outcome, since, checked_at}], complete}}`. `files` has the held files that are not where they were. `may_be_lifted` false: the Tap has no token and no roles file, so no caller can lift. `lifted_by`: the names of `WBS_HOLD_LIFTED_BY`, empty when every name is taken |
| `/api/catalogue?held=<uuid,…>` | May these be deleted, moved or replaced? `{answers: [{asset, may_go, reason}]}`. With one asset also `&source=<uuid>` and `&path=`. `unknown` in place of a UUID: the file does not say which asset it is |
| `/api/catalogue/ebucore?uuid=<uuid>` | The EBUCore document (XML, Extensible Markup Language). `&form=rdf`: the same as linked data, RDF (Resource Description Framework) in XML, with the terms of the EBUCore ontology; a comment at its end names what the ontology has no place for |
| `/api/catalogue/ebucore?uuid=<uuid>` | The EBUCore document (XML, Extensible Markup Language). `&form=rdf`: the same as linked data, RDF (Resource Description Framework) in XML, with the terms of the EBUCore ontology; a comment at its end names what the ontology has no place for. `&data_types=titles,languages`: XML with these data types only; rights are refused |

| POST body | Does |
|---|---|
| `{"action": "register", "path"}` | Reads the identity in a WAVE file (RF64 and BW64 too) or a FLAC copy of SPROCKETS and keeps the asset with this place. `"uuid"` in place of `"path"`: an asset with no file |
| `{"action": "add", "uuid", "data_type", "value", "source"?, "revision"?, "privileged"?}` | Adds a value |
| `{"action": "change", "uuid", "entry_id", "value", "source"?, "revision"?, "privileged"?}` | Puts a value in the place of another |
| `{"action": "remove", "uuid", "entry_id", "source"?, "revision"?, "privileged"?}` | Removes a value |
| `{"action": "import", "uuid", "xml", "source"?, "revision"?, "privileged"?}` | Adds the values of an EBUCore document; `imported.not_read` says what was left out |
| `{"action": "archive", "uuid"}` | Makes an export archived, for good |
| `{"action": "clip_parts", "clip", "source"?}` | `clip` is the record of a virtual clip. Each of its pieces becomes a part of the recording that it is cut from, with its start and duration in samples, the type `virtual clip` and the UUID of the clip: `{clip, parts: [{asset, entry_id, position, known}], not_kept}`. `known`: the part was there. Not kept: a piece of a recording that the catalogue does not have, and a piece that is another clip |
| `{"action": "measured", "uuid"}` | Keeps the loudness of the stored profile of the audio of this asset as its `loudness`, in the place of an older measurement. The request has no reading: the catalogue reads the profile that `/api/audio-profiles` stored. 404: no profile is stored. The measurement posts this itself when it stores a profile |
| `{"action": "import_catalogue", "document", "privileged"}` | Adds the assets of a document of `?export=` that this catalogue does not have, with their values as they are: `{assets, added, entries, already_there, not_kept: [{uuid, what, reason}]}`. An asset that is there stays as it is. A role that has every tier |
| `{"action": "deleted", "uuid"}` | A person says that the files of this purge candidate are deleted: the asset ledger gets `deleted`, and the scrubber does not report them as missing. Refused when the asset is no purge candidate or under a hold; 409 while a file is still at a known place. The record stays |
| `{"action": "propagate", "uuid", "data_type", "plan", "delivered"?, "source"?, "privileged"?}` | Does what the preview with this `plan` shows, and the same `delivered`. 409: something changed since. Gives `{uuid, data_type, changed, files}` |
| `{"action": "inheritance", "uuid", "data_type", "kind"?, "local", "revision"?, "privileged"?}` | `local` true: no correction changes this field of the asset. False: the next one does. `kind` where the values have one |
| `{"action": "profile", "name", "data_types"}` | Makes an export profile: the data types that may go into a file. `review_note_markers` among them: the review notes that are not done also go into the file as markers (`cue ` and `adtl`). `null` removes it |
| `{"action": "file_profile", "path", "profile"}` | Gives an export file its profile and writes it. `null`: nothing is written any more |
| `{"action": "retry", "path"}` | Puts a `refused` or `failed` file into the queue again |
| `{"action": "sidecar_folder", "folder", "profile"}` | Writes a sidecar beside each archived recording in the folder, now and after each edit, with the data types of the export profile. `null`: no more; those that are there stay |
| `{"action": "sidecar_import", "path", "sidecar_sha256", "choices"?, "revision"?, "privileged"?}` | Takes the sidecar beside this recording into the catalogue: `{added, removed, not_taken, left, asset}`. By itself it fills only what the asset has nothing of. `choices` has `add`, `replace` or `keep` for a data type: `{"titles": "replace"}`. `left` is the comparison after it. 409: the sidecar or the asset changed since the comparison |
| `{"action": "sidecar_fill", "folder", "offset"?, "limit"?, "privileged"?}` | The same without choices for each recording with a sidecar in the folder: `{count, recordings: [{path, added, not_taken, left, reason}]}`. `limit` is 100, at most 1000 |
| `{"action": "sidecar_accept", "path", "sidecar_sha256"}` | Lets the catalogue write over this sidecar, although it did not write it |
| `{"action": "provider", "provider"}` | Declares who provides the EBUCore documents: a party as in `people`, `{who: "organisation", names: [{text}], link?}`. A person needs `agreed: true`. `null`: nobody. Every export file with a profile is written again |
| `{"action": "state", "uuid", "state", "by", "why"}` | Changes the state of an asset |
| `{"action": "hold", "uuid" or "path", "by", "why"}` | Places a legal hold. A file is registered first. The answer has the UUID of the hold in `hold` |
| `{"action": "lift", "hold", "by", "why"}` | Lifts a hold. Only from a caller whose role has the rights tier: this computer with the token, as delivered. When `WBS_HOLD_LIFTED_BY` is set ([DEPLOYMENT.md](DEPLOYMENT.md)), `by` also has to be one of its names. Who and why are in `hold_history` of `?lifecycle=`; the ledger has `hold-lifted-<hold>` |
| `{"action": "look_at_held"}` | Looks now whether the held files are there. The answer is that of `?holds=1` |

`source` is `{kind, name?, reference?}`, `kind` being `operator`, `file`, `import` or `measurement`. With `revision`, the
answer is 409 when somebody else changed the asset since. 400: a wrong request. 404: no such asset, entry or file. 503: the
database is locked, damaged or of a newer version. The log has the action and the UUID, not the values.

`privileged` is `{"reason": "…"}`. It is the only way to change a technical or a rights field (WBSps.ca-Site-building-tools #161): the
timecode, the format, the loudness, the publications and the rights. As delivered it needs a request from this computer that also
gives `WBS_API_TOKEN` (`Authorization: Bearer <token>`); everybody else gets 400 with the reason. It goes into the history. What it
cannot protect: [utils/asset-catalogue](../utils/asset-catalogue/README.md#what-this-cannot-protect). `register` puts into `not_kept` what
the file says now and the catalogue does not take.

```sh
curl -s -X POST http://127.0.0.1:8467/api/catalogue -d '{"action": "add", "uuid": "<uuid>", "data_type": "titles",
  "value": {"kind": "main", "texts": [{"language": "en", "text": "Winter concert"}, {"language": "fr-CA", "text": "Concert d’hiver"}]}}'
```

#### States and legal holds

WBSps.ca-Site-building-tools #153. A state is what a person declared, with who, when and why. `null`: nobody declared one.

| State | Can become |
|---|---|
| `null` | every state |
| `ingested` | `in_cut`, `approved`, `archived`, `purge_candidate` |
| `in_cut` | `ingested`, `approved` |
| `approved` | `in_cut`, `archived` |
| `archived` | `ingested`, `purge_candidate` |
| `purge_candidate` | `ingested`, `archived` |

- **Nothing deletes a recording.** A purge candidate is a line in a list that a person reads.
- **The state `archived` is not the role `archived`.** The role says that an asset is no export, and an export gets it for good. The
  state can be left again. Nothing is written into the files of an asset that has one of the two.
- **A legal hold is beside the state**, so when it is lifted the asset is in the state that it had. An asset can have more than one hold.
- **A hold covers** what is needed for the asset (what it was made from, its parts) and what came of it (what was made from it, the whole
  that it is a part of, its copies in other formats), over every step. It does not cover what is beside it. `through`
  says which: `itself`, `made_from` (this asset came from the held one) or `needed_for`.
- **While a hold covers an asset**, its values stay as they are: an edit, an import, an archiving and a correction from another asset
  are refused with the hold in the reason, also as a privileged action. Its state can change, a file of it that is new is
  registered, and a review note or an answer to one can be added (nothing that is there changes by it).
- **While a hold covers a file**, the write-back does not replace it, IMPORT does not take it out of the quarantine, its proxies stay, it
  cannot become a purge candidate, and no relation of it can be removed. When the holds cannot be read, the answer is no.
- **A file in a folder of the user can always be deleted outside the Tap**: by a file manager, a script, another program, or with the disk
  itself. No program can stop that. The Tap looks at the held files once in an hour, writes in its log and in the
  asset ledger what is `missing`, `folder_absent` (or on a drive that is not connected), `replaced` or `unreadable`, and tells
  it in `?holds=1`. For real protection keep a second copy where the user of the Tap cannot delete.
- **`lost`**: holds that the asset ledger has and the database does not know. The database was then replaced or lost, and nothing may be
  deleted until it is restored or each of these holds is lifted.
- `by` is what somebody typed: the Tap has no users yet (#161). It is personal data and stays in the catalogue. The
  asset ledger gets the change without the name and the reason.

What a page needs: the state with a button for each of `may_become`; a sign on every asset with `held`, with its
`reason`; a form with who and why for each change; the list of holds, with a warning when `files.files`, `files.without_file` or `lost` is not empty;
the purge list, with the held ones marked and no button that deletes; and for the proxies the dry run before the button that expires.

#### Storage tiers

Where recordings can be kept: a fast disk (`hot`), a slower one (`warm`), and a place that may be away most of the time (`cold`)
(WBSps.ca-Site-building-tools #148, [utils/storage-tiers](../utils/storage-tiers/README.md)). A tier is a folder on this computer: a
second disk, or a network folder that the system has connected. **There is none until a person makes one**, and only in a folder that the
owner named in `WBS_STORAGE_FOLDERS`. Nothing goes to a network service, and nothing moves without a request.

| GET | Gives |
|---|---|
| `/api/catalogue/tiers` | `{tiers: [{identifier, name, speed, folder, always_there, most_full_percent, connected, reason, bytes, free_bytes, files}], rules: {state: tier}, takes_old_away, folders, running: {bytes}}`. `running` is `null` when nothing moves; its `bytes` were read by the running move so far, and each file is read at least twice |
| `/api/catalogue/tiers?plan=<offset>` | **The dry run**: what the rules for the states would move, and why. `{count, there_already, bytes, moves: [{asset, state, since, tier, why, from, files, bytes, is_there, blocked, old_copy_goes, old_copy}]}`. `blocked` says why one cannot move now. `&limit=` (100, at most 1000) |
| `/api/catalogue/tiers?moves=<limit>` | The moves, the newest first: `{moves: [{identifier, asset, tier, purpose, state, from, to, files, message, old_copy, asked_at, changed_at}]}`. `state` is `queued`, `copying`, `copied`, `removing`, `done`, `failed`, `refused` or `cancelled`; `old_copy` says what became of the old copy |

| POST body | Does |
|---|---|
| `{"action": "tier", "name", "folder", "speed", "always_there", "most_full_percent"}` | Makes a tier, or changes the one in this folder. A move never makes the disk fuller than `most_full_percent`; `null` is no limit. Every field is needed. The folder gets a mark, `.wbs-storage-tier.json`, so that an empty mount point is not taken for the disk |
| `{"action": "remove_tier", "name"}` | Forgets the tier. Its files stay, and the catalogue keeps their places |
| `{"action": "rule", "state", "tier"}` | Says where the assets in a state go. `null`: nowhere. It moves nothing |
| `{"action": "run", "assets": […]}` | Moves these assets of the dry run: `{moves, not_taken: [{uuid, reason}]}` |
| `{"action": "move", "uuid", "tier"}` | Moves one asset, whatever its state |
| `{"action": "recall", "uuid", "tier"?}` | Copies it back to the hot tier (name it when there is more than one). `there_already` when a fast place has it. 409 with `in tier X, not connected` when its tier is away |
| `{"action": "cancel", "move"}`, `{"action": "retry", "move"}` | Ends a move before the catalogue has the copy; does one again that failed, was refused or was cancelled |
| `{"action": "take_old_away", "on"}` | Whether the old copy goes after a move. **Off at first**, and refused unless the Tap was started with `WBS_STORAGE_OLD_COPIES_GO=1` |

A move copies the recording with its sidecars and its journal, waits until the disk has them, reads the copy back, compares the SHA-256
of each file and the checksum of the audio, and then puts the new place into the catalogue. The old copy stays. When it may go, the
new copy is read once more, and the old one stays all the same while it is under a legal hold, a program has it open, it changed, or
nobody can tell. A move that a stop interrupted goes on at the next start.

`GET /api/catalogue?address=` gives the fastest place first, with the name of its `tier`. When the only places are in a tier that is not
connected, its `state` is `away`, its `reason` is `in tier X, not connected`, and `away` has `[{tier, path}]`.

### Files that the catalogue does not know: `/api/catalogue/unregistered`

The audio files in the media folders of the Tap that nobody registered (WBSps.ca-Site-building-tools #141). It looks in the
folders of SPROCKETS (but not at a take that is being recorded), the stores of IMPORT and their quarantine, the media folder of
MOS (Media Object Server), and the folders of carts, loops, paging, audience, laughs and the player. It never deletes, moves or
changes an audio file.

| Path | Method | What |
|---|---|---|
| `/api/catalogue/unregistered?limit=&offset=` | GET | `{files: [{path, folder, bytes, uuid, in_catalogue}], count, complete, being_recorded, folders: [{folder, holds, is_there}], not_read}`. `uuid` is `null` when the file has none. `in_catalogue`: the asset is known, but not this place. `complete` false: there are more files than the Tap looks at |
| `/api/catalogue/unregistered` | POST | `{"path"}` or `{"uuid"}` registers one file, and gives the asset. A second time gives the same asset |

A file with no UUID (Universally Unique Identifier) gets one in a record `<name>.json` beside it, as an import does. A record that
is there is never replaced. A damaged file, a file in the quarantine, a link and a path outside these folders are refused with
the reason.

### Find takes: `/api/catalogue/takes`, `/categories`, `/music`, `/alike`

One question with words, category, tempo, key, code and dates (WBSps.ca-Site-building-tools #151). Each part that is given has
to fit. The best take is first.

| GET | Gives |
|---|---|
| `/api/catalogue/takes?words=&category=&tempo=&key=&code=&first_day=&last_day=` | `{count, takes: [{uuid, grade, title, reasons, audition}]}`. `reasons: [{part, grade, text, data_type, entry_id, confidence}]` says why; `text` is `null` when it is private, and `confidence` is a number only for a tempo or a key that was heard in the file. `audition: {uuid, first_sample, last_sample, sample_rate, is_part}` is what to play, the last sample too; `is_part` true: the place on the timeline that has the text. `last_sample` `null`: the length is not known. Also `&tempo_tolerance=<percent>` (3), `&date_kind=created`, `&limit=` (50, at most 200), `&offset=`. An unknown name is refused |
| `/api/catalogue/categories` | The picker: `{list: {system, version, source, count, languages}, top: [{category, name, count}]}`. `list` is `null` until a list is imported. `&language=fr` |
| `/api/catalogue/categories?category=<name>` or `?words=<words>` | `{categories: [{code, name, category, subcategory, explanation, value}]}`. Post `value` with `{"action": "add", "data_type": "subjects"}` to give it to an asset |
| `/api/catalogue/music` | The thread that listens: `{running, waiting, done, failed, last_failure}` |
| `/api/catalogue/music?uuid=<uuid>` | `{heard: {tempo, key, seconds, is_whole, version, heard_at, failure}}`, or `{heard: null}`. `tempo` is `{beats_per_minute, confidence}` and `key` is `{name, tonic, mode, confidence}`; each is `{unknown: <reason>}` when it is not sure |
| `/api/catalogue/alike?uuid=<uuid>` | **A trial, off** (404) unless the Tap starts with `WBS_LIKENESS_TRIAL=1`: `{alike: [{uuid, likeness, alike_in, differ_in, audition}]}` |

| POST | Does |
|---|---|
| `/api/catalogue/categories` `{"list", "version"?}` | Imports the list of UCS (Universal Category System). `list` is the text of `Soundminer/_categorylist.csv` in the download from https://universalcategorysystem.com/. The list is not in this repository: it names no licence. `{"remove": true}` removes it |
| `/api/catalogue/music` `{"listen": <uuid>}`, `{"listen_all": true}` or `{"stop": true}` | Listens to a recording, or to all that were not listened to: the first 10 minutes of each, one at a time, at the lowest priority. Nothing is listened to until somebody asks |
| `/api/catalogue/alike` `{"listen": <uuid>}` or `{"listen_all": true}` | The same for the trial |

- **`words`**: the starts of words. They can be in different texts of the take.
- **`category`**: a code (`AIRBlow`), a name, or a link. A link finds the terms below it too, and so does a top category of UCS.
- **`key`**: `F# minor`, `Gbm`, or `F#` for both modes. **`code`**: an identifier or its start; spaces and hyphens do not count.
- A person declares a tempo or a key with `{"action": "add", "data_type": "music", "value": {"tempo": 120, "key": {"tonic": "F#", "mode": "minor"}}}`.
  What the Tap heard never replaces it, and the search uses what was heard only where nobody declared a value.

### Version stacks and A/B `/api/catalogue/stacks`

The takes, mixes, stems and masters of one work under one record, and the comparison of two of them (WBSps.ca-Site-building-tools
#158, [utils/asset-catalogue](../utils/asset-catalogue/README.md)). A stack changes no file.

| GET | Gives |
|---|---|
| `/api/catalogue/stacks` | `{stacks}`, the last changed one first. `&limit=`, `&offset=` |
| `?uuid=<stack>` | `{uuid, revision, titles, note, current, members, declared_by_themselves}`. A member is `{uuid, role, note, place, is_current, form: {sample_rate, channels, samples, samples_of_day}, titles, versions}`, in the order of the stack |
| `?member=<uuid>` | The stack that has this recording |
| `?proposals=1`, `?proposals=<uuid>` | What could be a stack, for all or for one recording: `{count, proposals: [{count, members: [{uuid, stack}], reasons, complete}]}`. A reason is `lineage`, `source` (one source UUID) or `timecode` (one start and one length). Nothing is kept: `save` accepts one |
| `?compare=<stack>&first=<uuid>&second=<uuid>` | How the two lie beside each other: `{first, second, aligned_by, offset, samples, notes, clips}`. `&offset=<samples>`, `&by=timecode` or `place`, `&first_tracks=3,4`, `&second_tracks=` |

| POST body | Does |
|---|---|
| `{"action": "save", "stack": {"uuid"?, "title"?, "members": [{"uuid", "role", "note"?}], "current"?, "note"?}, "revision"?}` | Makes a stack, or replaces all of one. `role` is `take`, `mix`, `stem` or `master`. `title` is `{language?, text}`, for a new one |
| `{"action": "place", "uuid", "member", "sample", "revision"?}` | Where the first sample of a member is on the common line of the stack. Only the difference between two members counts. `null` takes it away |
| `{"action": "end", "uuid", "revision"?}` | Ends the stack. The members, and the record with its title, stay |
| `{"action": "compare", "stack", "first", "second", "offset"?, "by"?, "first_tracks"?, "second_tracks"?, "players"?, "match"?}` | Loads both into two players (1 and 2) at rest, on the comparison output. The answer has `level` and `player_state` too |

`offset` is the sample of the first one at which the second one starts; it can be negative. It goes first, then the places of both,
then the timecode. **What happens when the two differ:**

| They differ in | Then |
|---|---|
| Length or start | The part that both have is compared. `left_out_before` and `left_out_after` tell the rest. No common part: 409 |
| Sample rate, or it is not 48000 | 409: nothing is converted |
| Channels | One channel is heard on both sides, and `notes` says so. More than two: 409 until the tracks are named |
| Timecode: one has none, or only one has a place | 409, with what to set |
| Midnight between them | They are aligned over it, and `notes` says so |

Each player gets the common part as a virtual clip, so **sample 0 of one sounds with sample 0 of the other**: `play`, `seek`, `loop` and
`choose` of `/api/recording-player` then take the same number for both. `level` is `{first, second, difference, louder, not_known, match}`:
the stored loudness in LUFS (Loudness Units relative to Full Scale) of the whole recordings, without MATCH. MATCH is off until it is asked for
(`"match": true`, or the body in `level.match.request`), and is only possible when both were measured. A player that plays is not
taken: 409.

```sh
curl -s -X POST http://127.0.0.1:8467/api/catalogue/stacks -d '{"action": "compare", "stack": "<uuid>", "first": "<uuid>", "second": "<uuid>", "match": true}'
curl -s -X POST http://127.0.0.1:8467/api/recording-player -d '{"action": "play", "players": [1, 2]}'
curl -s -X POST http://127.0.0.1:8467/api/recording-player -d '{"action": "choose", "player": 2}'
```

### Audio Definition Model `/api/catalogue/adm`

What a recording says of its beds and objects (ADM, ITU-R BS.2076), what an operator declares of it, and the new ADM file.
The recording is only read. The XTM shows it in SPROCKETS: ADM, under the files.

| Request | What it does |
|---|---|
| `GET /api/catalogue/adm?path=<file>` | `{path, uuid, revision, audio: {channel_count, sample_rate, bit_depth}, model, model_error, declaration, undeclared_tracks, layouts: [{pack, name, channels}]}`. `model` is what the file has, of any maker: `{programmes, sources: [{name, tracks, pack, layout, language, dialogue, tags}], findings}`, else `null`. `declaration` is what the catalogue keeps (data type `audio_definition_model`), else `null`. It writes nothing |
| `POST /api/catalogue/adm {"action": "declare", "path", "declaration", "revision"?}` | Registers the file and keeps the declaration, in the place of the one before. Refused when a track is not in the file. 409 when `revision` is old. The answer is that of the GET |
| `POST /api/catalogue/adm {"action": "make", "path"}` | Makes `<name> adm.wav` beside the recording from the declaration, and registers it: `{made: {path, uuid, source_uuid, audio_sha256, recipe, not_read_only, undeclared_tracks}, in_catalogue, not_in_catalogue}`. A file that has a model already, or is not finished, is refused |

A declaration: `{"programme": {"name", "language"?}?, "sources": [{"name", "audio": {"bed": {"pack", "tracks": [1, 2]}} |
{"object": {"track": 3, "position": {"azimuth", "elevation", "distance"?}}}, "performer": {"name", "identifier"?,
"agreed"?}?, "role"?, "language"?, "dialogue"?}], "track_formats"?}`. A performer is in the new file only with
`"agreed": true`. A file without a UUID (Universally Unique Identifier) of its own cannot be declared.

### Terms and their lists `/api/catalogue/terms`

A genre, a type or an audience is a term: a link and a label (WardBeckSystems/WBSps.ca-Site-building-tools #177 and #194).
**The lists of the EBU (European Broadcasting Union) are not in the program.** The Tap reads the classification schemes from
the folder that `WBS_EBU_SCHEMES` names, and our own schemes from `WBS_LOCAL_SCHEMES` (`docs/DEPLOYMENT.md`). Reading only.

| Request | Answer |
|---|---|
| `GET /api/catalogue/terms` | `{lists, folder, local_folder, schemes: [{name, address, terms, version_date, licence_note, local}], remarks: [{file, text}], help}`. `lists` false: no folder was named. `remarks`: what the reading left out or cleaned |
| `GET /api/catalogue/terms?scheme=ContentGenreCS` | `{terms: [{scheme, identifier, label, language, link, retired, depth, value}]}`, in the order of the scheme. `&search=words`: the best label first, in every scheme when none is named. `&language=` (en), `&retired=1`, `&limit=` (200, at most 1000). `value` is ready as the `term` of a genre. 404: no such scheme |
| `GET /api/catalogue/terms?link=…&label=…` | `{checked, label}`: `in its list`, `in its list, and retired there`, `in its list under another label`, `not in its list` or `not checked against a list`; `label` is the one of the list |
| `GET /api/catalogue/terms?uuid=…` | `{lists, terms: [{data_type, entry_id, field, label, link, checked}]}`: every term of the asset that has a link and a label |

A value of the data type `types` whose link names a scheme that the Tap has is refused (400) when that scheme has no such
term, or has it under another label. A retired term is kept. A scheme that the Tap does not have is not checked.

### Review notes `/api/catalogue/notes`

Notes at a sample of a recording, with answers (WBSps.ca-Site-building-tools #157). A note follows the lineage: it shows at the
right sample of every file that was made from the recording ([utils/asset-catalogue](../utils/asset-catalogue/README.md#review-notes)).

`GET /api/catalogue/notes?uuid=<uuid>` gives `{uuid, sample_rate, notes, cut_away, not_followed}`:

| Field | What it is |
|---|---|
| `notes[].asset`, `steps`, `revision` | The asset that has the note, how many steps up the lineage it is (0: this one), and the revision of the note |
| `notes[].note` | `{identifier, text, position: {sample, sample_rate, duration_samples?}, state, written_at, agent?, answers?: [{identifier, text, written_at, agent?}]}`; the position is that in its own asset. `state` is `open`, `answered` or `done` |
| `notes[].places` | Where it is in this asset: `[{sample, sample_rate, duration_samples?, certainty, cut?}]`. `certainty` is `exact`, or `nearest` when it falls between two samples of another sample rate. `cut`: a part of its range is not in this file |
| `notes[].reason` | Why `places` is empty: the place is not known, and it is not guessed |
| `cut_away` | How many notes are about a part that is not in this file |

| POST body | Does |
|---|---|
| `{"action": "add", "uuid", "note": {"identifier", "text", "position", "agent"?, "written_at"?}}` | Adds a note |
| `{"action": "answer", "uuid", "note", "answer": {"identifier", "text", "agent"?, "written_at"?}}` | Answers the note with the identifier `note`. An open note is then `answered` |
| `{"action": "change", "uuid", "note", "text"?, "state"?, "revision"}` | Changes the text or the state |
| `{"action": "clip", "clip"}` | Gives the notes in a virtual clip, from its record; it keeps nothing |

The first three answer `{asset, entry_id, revision, revision_before?, note, known}`. The caller makes each `identifier`. A note or an answer that is there already is not added again (`known: true`), so it can be sent
again after a lost connection. 409: somebody changed or answered the note since `revision`. 404: no such asset or note. 400: also for a `position` with a timecode, which is technical, and for
`change` on a recording under a legal hold: there a note and an answer can still be added, and the text and the state of a note stay as they are. `agent`
is `{who: "person", names: [{text}], agreed?: true}`: without `agreed` the name goes into no document and no file. The log has no
text and no name.

### Make a new file from a recording: `POST /api/sprockets/asset`

A finished SPROCKETS recording is read-only on the disk, and nothing in the Tap writes to it again (WBSps.ca-Site-building-tools
#138, [AUDIO-FILE-WRITERS.md](AUDIO-FILE-WRITERS.md)). A change of audio is a new file beside it, which names its source by
the UUID (Universally Unique Identifier).

| Body | Makes |
|---|---|
| `{"uuid", "make": "export", "first_sample"?, "end_sample"?, "gain_db"?, "fade_in_samples"?, "fade_out_samples"?}` | `<name> export.wav`: a part of the recording with a gain and fades. Refused when the source is not finished or has changed |
| `{"uuid", "make": "repair"}` | `<name> repair.wav`: all the audio of a take that was cut short, with a correct header. Refused while the file is still written |
| `{"uuid", "make": "flac", "context"?: true}` | `<name>.flac`: a FLAC (Free Lossless Audio Codec) copy with the same samples. More than 8 tracks: `<name> tracks 1-8.flac` … With the capture context (room, microphones, names) only when asked. Refused as an export is |

The answer is `{uuid, path, audio_sha256, read_only, not_read_only, clipped_samples, derived_from: {uuid, audio_sha256, file, recipe}}`.
For `flac` it is `{files: [ … ]}` with the same keys for each file, without `clipped_samples`. Each new file goes into the
catalogue with the relation to its source: `in_catalogue`, or the reason in `not_in_catalogue`. It comes when each file is written,
decoded again and compared (minutes for the largest recordings). The formats: [AUDIO-FORMATS.md](AUDIO-FORMATS.md).
In `GET /api/sprockets`, each row of `files` has `read_only`: `null` until the file is closed, `false` when its disk does
not keep file permissions (`error` then gives the reason).

### Find a recording `/api/sprockets/asset`

A SPROCKETS recording is named by its UUID (Universally Unique Identifier), which stays when the file is renamed or
moved (WBSps.ca-Site-building-tools #139). The rows of `files` in `GET /api/sprockets` have it as `uuid`, with
`audio_sha256`, the SHA-256 (Secure Hash Algorithm, 256 bits) of the audio data, once the file is closed.

| Route | Method | Gives |
|---|---|---|
| `/api/sprockets/asset?uuid=<uuid>` | GET | `{uuid, files: [{path, audio_sha256, read_only, derived_from}], searched}`: each file with this UUID in the folders of the BIN; copies are all given |
| `/api/sprockets/asset?uuid=<uuid>&check=1` | GET | Also reads the audio (seconds for a long file): `check: {state, audio_sha256}`, `state` being `unchanged`, `changed`, `not sealed` or `unreadable` |

### Record the strips, and list the recordings of a day: `/api/sprockets`, `/api/sprockets/replay`

For REPLAY (XTM #430): a recording that can be played back onto the strips that it came from.

| Route | Method | Gives |
|---|---|---|
| `/api/sprockets` | POST | `{"record_strips": true}`: each FADERS strip with a source takes its own armed tracks (one for mono, two for stereo, GAIN 0, the trims out). `GET` then has `strip` and `side` on each track, and `strips_left_out` for the strips past 64 tracks. Refused while a take rolls |
| `/api/sprockets/replay?day=2026-12-30` | GET | `{day, recordings: [{uuid, date, start, seconds, tracks, files, strips, sidecar}], refused: [reason]}`: each capture of that day as one recording (its 10-minute files joined), and the files that cannot be played, each with its reason |
| `/api/faders` | POST | `{"ch": 5, "replay_set": true}`: the strip is in the set that REPLAY flips (kept over a restart). `{"replay": false}`: every strip goes back to its inputs, always. `{"replay": true}` is refused with its reason: this Tap cannot put strips on playback yet |
| `/api/faders` | GET | `replay: {on, strips, live: [{strip, cause}]}`, and on each channel `replay_set`, `replay` and `replay_flow` |

The parameters `faders/replay`, `faders/<n>/replay_set` and `faders/<n>/replay` (read only) are in no snapshot. The
player of the recordings and its flows `wbs-sprockets-strip-<n>` are not built yet.

### Command journal `/api/journal`

While SPROCKETS records, the Tap writes the accepted commands of the console, the router, the intercom and the recorder
(the list is `COMMAND_ROUTES` in `host/src/journal.rs`) to `<audio file>.edl.jsonl`, beside the audio (XTM #347). The name
is that of the audio file being written when the journal opens. One JSON (JavaScript Object Notation) object on each line:

| `type` | Holds |
|---|---|
| `header` | the format and its version |
| `keyframe` | `state`: the answers of `GET` on `/api/faders`, `/api/racks`, `/api/router`, `/api/matrix`, `/api/inserts`, `/api/coms`, `/api/pods`, `/api/premix`, `/api/radiomix`, `/api/a566`, `/api/snapshot` and `/api/vrouter` (a route that this Tap does not have is left out). A second line with the same `number` follows a moment later with `/api/params`: only the parameters that can be set, with `path`, `module`, `label`, `kind`, `unit`, `value` and `set`. Keyframe 1 is the start; one more comes for each new audio file of the take, and ten minutes after the last one. `audio`: the audio files that it is the first one for. Its time is when its reading began, `read_until` (TAI) when that ended. A take that stops first has no second line. Journals of an older Tap have the start only, with no `number` |
| `event` | one command: `n`, `path`, `body`, `from`, and `cause` for what a snapshot recall or an undo set (the route that made it). A press and its release are two. A `GET /api/racks/<id>?<settings>` is written as the `POST /api/racks` that does the same. Those that came before the journal opened stand before the `keyframe` |
| `event` of a fade | a snapshot recall with a fade time is one line for each fader, not one for each step: `path` `/api/params`, `body` `{"path", "value", "was", "over_seconds"}` (the fader goes from `was` to `value` in `over_seconds` from the time of the line), `cause` `/api/snapshot`. A fade that is cut (a new recall, an undo) writes `{"path", "value"}` for each fader that was moving, with where it stood. Journals of an older Tap have one line for each step, 50 milliseconds apart |
| `event` by the Tap itself | what a module did with no command, seen four times a second, so up to a quarter of a second late: `body.by_itself` holds it. `/api/pods` `{"id", "by_itself": {"keyed": true or false}}` with `from` `tap/p160`: the DUCKER of a P160 (AUTOFADER) took the programme down because its interrupt input has signal, or let it come back. `/api/a566` `{"ch", "by_itself": {"ducked": true or false}}` with `from` `tap/a566`: an input in AUTO was turned down by the talk, or came back. Such a line is a record, not a command: a player does not send it. Not written: the gain of an automatic mixer, a leveller, a limiter or a compressor from sample to sample |
| `audio` | one for each audio file of the take: `uuid`, its identifier, and `file`, its name then |
| `lost` | `count` commands came faster than the journal could take them and are missing |
| `end` | the take stopped |

Each line has `utc`, `time_reference` (samples at 48 kHz since UTC (Coordinated Universal Time) midnight, as in the
Broadcast WAVE files) and `tai` (TAI (International Atomic Time) seconds). The lines stand in the order in which they were
written: sort by `tai`. The value of a field named like a password, a token or a secret is not written, nor are the
`digits` of `/api/telephone`; a dialled number (`dial`) is written. An address loses its user name,
its password and the keys and tokens of its query.

| Route | Method | Gives |
|---|---|---|
| `/api/journal?after=n` | GET | `{recording, file, count, events}`: the take that rolls, or the last one since the Tap started; at most 500 events with a number above `n`. With `n` 0 or none also `opened` (the header line), `state` (that of keyframe 1), `keyframes` (the lines of the later ones, without `state`) and `lost` (how many commands are missing) |
| `/api/journal?keyframe=n` | GET | `{recording, file, keyframe}`: the whole lines of keyframe `n` |

Where the commands come from. All of them pass one place, `wbs_plugin::command` (core), so a change is written one time,
also when one command makes another (`POST /api/params` sets a fader with `POST /api/faders`: the first is written):

| Who | `from` |
|---|---|
| A page or a script over HTTP | its `X-WBS-Client`, else its address |
| LOGIC | `logic`; the POST block of a program: `logic:<program id>` (a monitor module takes `solo_control` only from a program, XTM #452) |
| CONSOLE 1 surfaces | `console1` |
| MIDI, Stream Deck, touch panels, Ember+, OSC, RPC, AES70, ST 2138, IS-12 | `tap/<name of the thread>`, such as `tap/ember-provider`; a touch panel key pressed on a page has the name of the page |
| An IS-05 controller that connects a receiver | `tap/<name of the thread>`, written as `POST /api/receiver` |
| vMix video follow, CHANGEOVER follow, the wiring of COMS and the inserts | `tap/<name of the thread>` |
| A snapshot recall and its fade, an undo | whoever asked for it, with `cause` |

Nothing waits for the journal: commands go through a queue to one thread. In a split Tap each process sends its own
commands to the supervisor, which writes the file.

Not written: what a module does by itself (a ducker, an automatic mix), and `POST` routes that are not on the list. The Tap
looks at SPROCKETS each 250 ms: when one take follows another, the commands of that moment can be in the journal of the
first.

### Telephone `/api/telephone`

Four SIP (Session Initiation Protocol) telephone lines (M447 TELEPHONE, `apps/telephone`). `GET` gives each line
(account without its password, registration, call, `codec`, caller, ON AIR, HOLD, send sources and the ones left out
for mix-minus, levels), the chains and the flows. `codec` is `"G.722"`, `"G.711 A-law"` or `"G.711 mu-law"` while a
call is connected, else `null`. `POST {"line": 1, …}`: `exchange`, `user`, `password`, `label`,
`answer_by_itself`, `secure`, `longest_call_seconds`, `send` (up to four flow ids), `dial`, `answer`, `drop`, `hold`, `on_air`,
`digits`. `POST {"chain": {"slot": "caller1" … "send4", …}}` changes a chain as `/api/inserts` does. A line is plain
(trusted networks only) unless `secure` is true: then its signalling goes over TLS (Transport Layer Security, port 5061
unless `exchange` names one) with the exchange's certificate checked, its audio is encrypted (SRTP, the Secure Real-time
Transport Protocol, with SDES keys), and it makes and takes no plain call; a change of `secure` starts the line again.
`GET` gives `secure` and `trusted_certificates` (a secure line, and the file `telephone-trusted-certificates.pem` is
there: the certificate authorities trusted besides the public ones, read when the line starts). A certificate that
fails the check shows in `error` with `registration` `"failed"` (`apps/telephone/README.md`).

### Room response `/api/room-response`

The measured decay of a room (`apps/room-response`), for the microphone, SWEEP and ROOM keys of CM-6 WATERFALL. It plays a
logarithmic sine sweep on the flow `wbs-room-sweep`, records one chosen flow at 48 kHz (its first channel) and computes
the impulse response. There is no default output and no default input, nothing sounds until `start`, and nothing starts
again by itself after a restart.

`GET` gives `input`, `level_decibels`, `seconds`, `sweep_flow`, `state` (`idle`, `running`, `computing`, `done`,
`failed`), `progress` (0 … 1), `error`, `flows` (`id`, `label`) and `result`: `null`, or `delay_seconds`,
`slice_seconds`, `run`, and `full` (30 Hz to 16 kHz) and `bass` (20 to 250 Hz), each 64 slices of 120 bands from the direct
sound on (a byte: 0 is -96 dB, 255 is 0). `input_path` is the signal path of the chosen input, in the words of the SDP
(Session Description Protocol) of the transmitters. `output` is `{flow, transmitting, sdp}`: the AES67 transmitter of
the sweep's flow, off until it is switched on by `/api/aes67`, with its SDP; `null` values in a Tap without
transmitters.

| Body (any of these together) | Result |
|---|---|
| `{"input": "<flow id>"}` | Chooses the microphone. Starts nothing. |
| `{"level_decibels": -30}` | The peak of the sweep, -60 … -12 dBFS (default -30). Any other level is refused. |
| `{"seconds": 5}` | The length of the sweep, 2 … 10 (default 5). 2 s more are recorded. |
| `{"start": true}` | Plays and records, one time. Refused with no `input`. |
| `{"stop": true}` | Silence at once. |

While it runs, only `stop` is taken. The sweep stops at once, with `state` `failed` and an `error`, when the input is not
there, gives nothing for half a second, jumps or clips, or when the Tap was held up for more than 0.1 s. A recording
in which the writer of the input counted a gap is refused at its end.

### COMPANIONS `/api/companions`

`GET` gives `{"importer": true}`. `POST` takes `{"do": …}`. It needs Node on the computer.

| Body | Result |
|---|---|
| `{"do": "status"}` | The state. |
| `{"do": "capture"}` | Copies the Companion plugin library to this computer, with its credits. |
| `{"do": "import", "module": "<name>"}` | Imports one plugin. |
| `{"do": "start" \| "stop" \| "remove", "module": "<name>"}` | Starts, stops or removes it. |
| `{"do": "configure", "module": "<name>", "settings": {…}}` | Sets its settings. Start it first. |
| `{"do": "action", "module": "<name>", "action": "<id>", "options": {…}}` | Does one action. |

Each reply has `number`, `error`, `imported`, `library` and `instances`. Passwords do not come back. The Tap does not
log these requests. A request can take 120 s. While one is being done, each other request gets `503` with the
error `BUSY: THE PLUGIN MANAGER DOES ANOTHER REQUEST` at once: ask again later. This route downloads and runs plugin code.

A plugin runs in its own Node process. It reads only its own folder, writes no file and starts no program. Its
network is open, but for one place: it cannot connect to the Audio Tap that runs it (the Tap port and the panel
ports, on any address of this computer, and by any name). A Tap on another computer is reached by its IPv4 address.

Files: `WBS_COMPANIONS_DIR` (default `~/.local/share/ward-beck-audio-tap/companions`). `WBS_NODE` picks the Node
program.

### VLC REMOTE `/api/vlc`

In VLC, set the **Web** interface on and set the Lua HTTP password. `GET` gives `{"relay": true}`.

`POST {"host", "port", "password", "command", "value", "id", "playlist"}`

- Default host: `127.0.0.1`. Default port: 8080.
- Commands: `pl_play`, `pl_pause`, `pl_forceresume`, `pl_stop`, `pl_next`, `pl_previous`, `pl_random`, `pl_loop`,
  `pl_repeat`, `fullscreen`, `volume` (number), `seek` (position, for example `35%` or `+10`). No command reads only.
- Reply: `online`, `error`, `state`, `title`, `time`, `length`, `volume`, `random`, `loop`, `repeat`, `fullscreen`,
  and `playlist` (max. 500 files) when `playlist` is `true`.

The Tap keeps and logs none of these requests.

### A/V PLAYER `/api/avplayer`

`GET` gives `folder`, `library`, `format`, `formats`, `auto`, `loop`, `repeat`, `match`, `fault`, `deck` and `loop_player`
(each with `state`, `name`, `position`, `remaining`, `length`, `cued`, `late_frames`, `fault`), `loop_player_file` and
`playlist` (`file`, `on_air`, `cued`, and `error` when the file is not found, else `null`). `match_decibels` is the gain that MATCH gave the file on air, and in `cued` the gain that it will give the next
one. It is `null` for a file that plays unmatched; `not_measured` says why.

`POST` takes one of: `add`, `add_all`, `remove`, `move` (`[entry, ±1]`), `rescan`, `cue`, `cue_number` (from 1), `play`,
`next`, `stop`, `auto` / `loop` / `repeat` / `match` (`true`, `false` or `"toggle"`), `format`, `loop_load`, `loop_play`,
`loop_stop`. See `apps/x-player/README.md`.

### Timecode readers `/api/ltc`

LTC means Linear Timecode. There are six readers: `reader`, `reader2` … `reader6`.

- `GET /api/ltc` gives each reader's status.
- `POST /api/ltc {"reader": {"source": "<flow identifier>", "channel": 0}}`. An empty `source` stops the reader.
- `compare` gives the time of reader 2 minus reader 1.

### Install choice `/api/modules`

- `GET` gives `{catalogue, costs, asked, processes, fixed_by_environment}`.
- `POST {"modules": ["ROUTER", "coms"]}`. `[]` means all modules. Reply: `{asked, restart_needed}`.
- 409 if `WBS_MODULES` is set. See [INSTALL-PROFILES.md](INSTALL-PROFILES.md).

### M446 OT157 oscillator `/api/mxl/ot157`

`GET` reads. `POST {"on": true, "freq": 1000, "level_db": -18}`. Frequency: 20 Hz to 20000 Hz. Level: -69 dBFS to
1 dBFS. The flow is `wbs-flow-ot157`. It is silent when off. TEST MODE off refuses `"on": true` (409) and silences an oscillator that is on;
`refused` then tells why, and it plays again with TEST MODE on.

### Console 1 `/api/console1`

`GET` gives the picked ports, `attached`, `selected` and the port lists. `POST {"unit": "strip" | "fader",
"in": "<port name>", "out": "<port name>"}`. `GET /api/console1/claimed` gives `{"in": [names], "out": [names]}`, the
picked ports, which the MIDI layer leaves alone. See [MIDI.md](MIDI.md) and [CONSOLE1.md](CONSOLE1.md).

### Snapshots and cues `/api/snapshot`

- `GET /api/snapshot` gives parts, snapshots, safes and cues. `?number=n` gives one snapshot with its values.
- `POST {"action": "store", "number": n, "name"?, "page"?}`
- `POST {"action": "recall", "number": n, "parts"?, "fade_seconds"?, "page"?}`
- `POST {"action": "undo_recall"}` sets back what the last recall changed, one time. The answer's `undo` is the number
  of the snapshot whose recall it undoes, else null.
- `POST {"action": "rename" | "scope" | "delete", "number": n, …}`
- `POST {"action": "safe", "parts"?, "paths"?}`
- `POST {"action": "cues", "list": [{"snapshot": n, "fade_seconds": s}]}`
- `POST {"action": "go" | "back"}` or `{"action": "cue", "cue": n}`. Each takes `"page"?` as a recall does.

### Proxies of recordings `/api/proxies`

Peak files, a waveform picture and a small Opus file of a finished recording ([utils/audio-proxies](../utils/audio-proxies/README.md)).
`uuid` is the UUID (Universally Unique Identifier) of the recording.

| Route | Method | Gives |
|---|---|---|
| `/api/proxies` | GET | The cache, the running job, the queue and what failed. |
| `/api/proxies?uuid=` | GET | One recording: `state` (`ready`, `running`, `queued`, `growing`, `failed`) and what is there. |
| `/api/proxies/peaks?uuid=` | GET | A peak file (audiowaveform `.dat`, version 2, 16 bits). `samples_per_point=` 256, 1024, 4096, 16384 or 65536; `from=` and `count=` in points. At most 8 MB: the header has the number of points. |
| `/api/proxies/picture?uuid=` | GET | A PNG picture, 1200 pixels wide, a lane for each channel. |
| `/api/proxies/listening?uuid=` | GET | An Ogg Opus file. `from=` and `seconds=` give a part, in whole seconds. |
| `/api/proxies?expire=1` | GET | A dry run: `{dry_run, goes: [{uuid, bytes, unused_seconds, by}], bytes, stays: [{…, reason}]}`. `&days=` names what was not used for so long, `&bytes=` how much may stay; without both it is `WBS_PROXY_EXPIRE_DAYS`. |
| `/api/proxies` | POST | `{"make": uuid, "path"?}`, `{"path"}`, `{"cancel": uuid}`, `{"clear": true}` or `{"expire": {"days"?, "bytes"?}}`. The last one deletes what the dry run names. `path` is a file in a folder of SPROCKETS or in a store of the import. |

Under a legal hold, while it is read, or while it is made, a proxy stays: `stays` has the reason, also after `clear`.

A `GET` asks for what is missing: 202 has the state while the work is not done. 404: no such recording. 409: the state
with the reason.

### Lighting `/api/lighting`

`POST {"floor", "ch", "level"}` sets a zone (`ch`: 0 KEY, 1 FILL, 2 BACK, 3 SET). Add `"fixture"` (0 … 23) to set one
fixture. `{"floor", "ch", "fixture"?, "bump": true}` gives full level while you send it again. See
[apps/x-lighting](../apps/x-lighting/README.md).

### Tally `/api/tally`

`POST {"mode": "live" | "reh"}`, `{"test": true}`, `{"lamp", "source"?, "camera"?, "show"?}` or
`{"dest", "name" | "host" | "port" | "proto" | "version" | "address" | "screen" | "on"}`. The Tap keeps the
lamp map and the destination names.

Each lamp follows one show: `show` is its slot, 1 to 24, and 0 is the console state (XTM #399). A lamp whose show is
in REHEARSE is amber on programme, never red. ON AIR and OFF AIR give red. `mode` reads `reh` while the console state
is `rehearse`. `{"mode": "reh"}` moves the followed shows from OFF AIR to REHEARSE, and `{"mode": "live"}` moves them
back; neither changes a show that is ON AIR. While no show is declared, `mode` works alone, as before.

`/api/tally/lamps`: a lamp device can follow a venue, `{"lamp": 4, "follow": "venue arena"}`, as its ON AIR light
(XTM #450, [TALLY-LAMPS.md](TALLY-LAMPS.md)).

**A held TEST (XTM #449).** Each body has `on` and an optional `holder`, the name of the window that holds the key.
The page repeats the hold each second; without a repeat it ends after 3 seconds, and with no `holder` after 10
seconds. The real state is kept and is back at the release. Nothing of a test is saved.

| Route | Body | During the test |
|---|---|---|
| `/api/tally` | `{"test_lamp": 3, "on": true}` | The lamp is red, amber in rehearsal; all that it feeds follows. `lamps[n].test` |
| `/api/tally/lamps` | `{"test": 4, "on": true}`, `{"walk": {"on": true, "seconds": 2}}` | [TALLY-LAMPS.md](TALLY-LAMPS.md) |
| `/api/tally/tsl` | `{"test": "0.5", "on": true}`; without `on`: 3 seconds | Three red lamps and TEST, above a value set by hand, which returns. `displays[key].test` |
| `/api/ndi` | `{"test": {"rx": 1, "on": true}}` | The receiver sends PROGRAM to its source. `rx[n].test` |
| `/api/is07` | `{"test": {"path": "telephone/1/on_air", "on": true}}` | `true` by WebSocket, MQTT and the Events API; `GET`, LOGIC and SNMP read the real value. `tests` |

### Clock source `/api/clock-source`

Which clock the computer follows, and one alarm when it falls to a lower one (XTM #447). The Tap looks each 2 seconds,
with no page open. It only reads: the time service (chrony or systemd-timesyncd), the PTP listener and its own probes
of the network time server. It never sets a clock.

`GET` gives `{"in_use": "network_time", "words": "NETWORK TIME", "first": "ptp", "chosen": false, "fallen": true,
"since": 1798732800.0, "reason": "grandmaster 00-1d-c1 is not heard", "alarm": "CLOCK: PTP LOST, ON NETWORK TIME",
"service": "chrony", "controls": false, "sources": [{"name": "ptp", "words": "PTP", "state": "lost", "held": false},
…]}`. `in_use` is `ptp`, `reference_clock`, `network_time`, `internal`, or `unknown` when no time service can be
read (then there is no alarm). A source `state` is `in_use`, `lost`, `ready` or `not_used`; internal is always last.

`first` is the source that should be in use. While nobody chose it, it is the best source that was in use for 60
seconds, so a site with only network time never gets a PTP alarm. A fall is a source below `first` at two looks, 2
seconds apart. `POST {"first": "network_time"}` chooses it (PTP removed on purpose); internal cannot be first.

`controls` is true only with chrony and the root job of `linux/clock-list` (installed by a person with
`linux/clock-list/install-clock-list.sh`, never by the installer). Then a lost source is held: chrony does not take
it back by itself, and `POST {"return": true}` ends the holds (409 `refused` while the source is not ready). Without
the job the time service returns by itself, the fault leaves, and the log keeps both times.

Kept in `clock-source.json` beside the log, not in snapshots. Parameters: `clock/source`, `clock/words`,
`clock/fallen`, `clock/first`, `clock/return`.

### Named sources `/api/sources`

Studio aliases (XTM #443): up to 64 named sources. Each is a flow with a fixed address, `wbs-source-<n>`, 1 or 2
channels wide. A strip points to the source; the list of the studio in use says what feeds it. USE of another studio
changes only the inputs of the sources: no strip, level, EQ, bus or mute is written. A declared source has its flow
always, silent while it waits, so a strip on it never says GONE.

`GET` gives `{"sources": [{"number": 3, "name": "HOST", "show": "arena:hockey", "channels": 1, "flow":
"wbs-source-3", "input": "wbs-rx9", "first_channel": 5, "gain_decibels": 3, "state": "patched", "why": "", "dbfs":
[…]}], "studios": [{"studio": 2, "name": "STUDIO B", "venue": "studio", "room": 2, "entries": [{"name": "HOST",
"input": "wbs-rx9", "first_channel": 5, "gain_decibels": 3}]}], "in_use": {"": 1, "arena:hockey": 2},
"console_studio": 1, "states": […]}`. `state` is `patched` or `waiting`; `why` says the cause (no studio in use, no
entry, the flow is not found, another rate, too few channels, a loop). `in_use` gives the studio of each show; `""`
is the console, and a show without a studio uses the console's.

`GET ?preview=2&show=arena:hockey` adds `"result": {"changed": 6, "waiting": ["GUEST 2"]}` and changes nothing.

| `POST` body | What it does |
|---|---|
| `{"action": "source", "name": "HOST", "show": "arena:hockey", "channels": 1}` | Makes a source at the lowest free number (at most 64). With `number` it renames that source, and its entries with it (copied while another source has the old name). |
| `{"action": "studio", "studio": 2, "name": "STUDIO B", "venue": "studio", "room": 2}` | Makes studio 1 … 16, or names it again. |
| `{"action": "entry", "studio": 2, "name": "HOST", "input": "wbs-rx9", "first_channel": 5, "gain_decibels": 3}` | Says what the studio gives for a name. `first_channel` from 1; trim -96 … 20 dB. An empty `input` takes the entry away. An entry of the studio in use patches at once. A router output or another source is refused. |
| `{"action": "use", "show": "arena:hockey", "studio": 2}` | Sets the studio in use of the show (no `show`: the console) and patches all its sources in one change. Adds `result`. Studio 0: the show uses the console's studio again. |
| `{"action": "remove", "number": 3}` or `{"action": "remove", "studio": 2}` | Takes a source or a studio away. |

The lists are kept in `sources.json` beside the log. They are in no snapshot, so RECALL never changes the studio.
`GET /api/router` does not list the sources. Parameters: `sources/show/0/studio` (the console's studio) and
`sources/<1-64>/state`. Not built yet: the studio of each show slot as a parameter, the rooms, the venue of the
show, and the faces of the console.

### Camera follow `/api/camera-follow`

`GET` gives AUTO, the shot, the eight microphones and the settings. `GET /api/camera-follow/log` gives the last 500 shots
and talkers with timecode.

- `POST {"auto": true | false, "controller"?: "<page>"}`. AUTO is off at each start. With `controller`, send
  `{"controller": "<page>"}` at least once in 75 s, or AUTO goes off.
- `POST {"microphone": 1 … 8, "input"?, "fader"?}` sets the map. `input` is the source number of the switcher.
- `POST {"mixer"?: "atem" | "vision-mixer", "device"?, "mix_effect"?, "wide"?, "slate"?, "minimum_shot_seconds"?, "hold_seconds"?, "wide_every_seconds"?,
  "two_talkers_wide"?}`. `0` is "none" or "never". `mixer` picks the switcher: an ATEM of `/api/blackmagic` (`device`),
  or the VISION MIXER of `/api/vmix`. The VISION MIXER is not seen while its own AUTO-FOLLOW (X737) is on.

See [apps/x-camera-follow](../apps/x-camera-follow/README.md).

### Plug-in check-in `/api/daw`

`POST {"id", "model", "name", "host", "format", "version"}`. `id` and `model` are necessary (else 400). `GET` gives the
instances of the last 90 s: `{"plugins": […], "keep_seconds": 90}`.

## General routes

| Route | Method | Use |
|---|---|---|
| `/api/params` | GET | Parameters. `?since=rev`, `module=`, `path=a,b`, `limit=` (max. 500), `from=`. |
| `/api/params` | POST | `{"path", "value"}`. An action takes only `path`. |
| `/api/inputs` | GET | The inputs of every module: `{plugin: {input: {source, state, level_db}}}`. `state` is `null` (nothing connected), `connected`, `silent` or `active`. Each input is also three read-only parameters, `inputs/<plugin>/<input>/source`, `/state` and `/level_db`, which every control protocol serves first in the module's tree and the MIDI 2.0 profile lists first. A device lists an input place also while nothing is connected when its `extra` says `"input_places": <count>`. The IS-12 handle of such a parameter is made from its path, so it is the same in every process layout. `python3 host/tests/protocol-trees.py --tap <URL>` compares the tree of each protocol with the registry, name for name. |
| `/api/params/history` | GET | The change log. `?since=rev`, `path=`. It keeps 5 min or 1000 changes. A parameter that `GET /api/params` gives with `"without_undo": true` (a listen key: SOLO, PFL, AFL, SOLO CLEAR, the mode of SOLO) is never in it. |
| `/api/params/undo` | POST | `{"rev": n}`, `{"n": 1}` or `{"redo": true}`. Add `"arm": true` for an on-air parameter. |
| `/api/two-presses` | GET | The table of what takes two presses while a show is ON AIR: `{"window_milliseconds": 3000, "rows": [{"row", "label", "state_of": "console" or "show"}]}`. A parameter of a row has `"two_presses": "<row>"` in `GET /api/params`. The table is for pages: the Tap acts on one message, also for a marked parameter. |
| `/api/plugins` | GET | Plugins, routes, devices. `?plugin=name`. |
| `/api/status` | GET | State and meters. `?fields=a,b` gives only those keys. |
| `/api/version` | GET | Versions of the Tap and the site. |
| `/api/processes` | GET | Processes, CPU (Central Processing Unit) and memory. |
| `/api/processes/upgrade` | POST | Replaces the processes one at a time. |
| `/api/ports` | GET | Each row of the port table and the sockets open for it now ([PORT-DISCOVERY.md](PORT-DISCOVERY.md)). |
| `/api/profile` | GET, POST | Install profile and TEST MODE. |
| `/api/settings` | GET, POST | All saved settings (`apps/setup`), without the passwords, communities, tokens and logins; a `POST` keeps those that this Tap has for the same place. |
| `/api/stream/flow?id=` | GET | SSE (Server-Sent Events) stream of the routes that you want. |
| `/api/stream/want` | POST | `{"id", "want": ["/api/faders"]}`. |
| `/api/stream/meters` | GET | SSE stream of meters. |
| `/api/stream/stats` | GET | Bytes each second of each wanted route. |
| `/api/abandon` | POST | Stops the Tap and restores the sound devices. |
| `/tap/confirm` | GET | The page that confirms held requests. |
| `/api/confirm` | GET, POST | The waiting requests and the decision: the Tap's own page only. |
| `/api/confirm/<identifier>` | GET | The outcome, for the page that asked. |

## Application and module routes

See the table in [README.md](../README.md#-source-layout) and the README of each application or module.
