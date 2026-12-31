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
  spaces. A held body is at most 8192 bytes, and 2 mebibytes for `/api/settings` (413 above it); the page shows all of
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
| `/api/catalogue?uuid=<uuid>` | The asset: `role` (`archived`, `export`), `revision`, `files`, and `entries` by data type, each `{entry_id, value, source, changed_at, may_leave}`. `may_leave` false: the value goes into no document. A person beside a value (`attributor`, `agent`) without `agreed` is left out of the documents, and the value is not; a rating by such a person (`provider`) stays out as a whole |
| `/api/catalogue?search=<words>` | `{found: [{uuid, entry_id, data_type, language, text}]}`. `&language=fr`, `&data_type=titles`, `&limit=` |
| `/api/catalogue?lineage=<uuid>` | The relations of an asset from both ends, `relations: [{entry_id, relation, asset, target, side}]`, and over every step its `ancestors` and `descendants`, `[{uuid, steps, in_catalogue}]`. `complete` is false when there are more than 10000 of either |
| `/api/catalogue?assets=<offset>` | The assets, the last changed one first. `&limit=` |
| `/api/catalogue?reconcile=<uuid>` | What is planned beside what was published: `{planned: [{planned, as_run, matched_by, late_seconds, longer_seconds}], not_planned}`. `matched_by` is `identifier` or `time`; `&tolerance=<seconds>` (1800) is the most between two times |
| `/api/catalogue?broadcast_day=<2026-12-30>` | `{dates: [{uuid, entry_id, kind, broadcast_day, date, time}]}`: the dates on that broadcast day, in the order in which they happen. An item at 1 a.m. with the broadcast day before is there. With no declared broadcast day, the day is that of the date |
| `/api/catalogue?queue=1` | The files of the write-back queue: `queued`, `running`, `done`, `refused` or `failed`, with the `message` |
| `/api/catalogue?provider=1` | `{provider}`: who provides the EBUCore documents, or `null` |
| `/api/catalogue/ebucore?uuid=<uuid>` | The EBUCore document (XML, Extensible Markup Language). `&form=rdf`: the same as linked data, RDF (Resource Description Framework) in XML, with the terms of the EBUCore ontology; a comment at its end names what the ontology has no place for |

| POST body | Does |
|---|---|
| `{"action": "register", "path"}` | Reads the identity in a WAVE file and keeps the asset with this place. `"uuid"` in place of `"path"`: an asset with no file |
| `{"action": "add", "uuid", "data_type", "value", "source"?, "revision"?}` | Adds a value |
| `{"action": "change", "uuid", "entry_id", "value", "source"?, "revision"?}` | Puts a value in the place of another |
| `{"action": "remove", "uuid", "entry_id", "revision"?}` | Removes a value |
| `{"action": "import", "uuid", "xml", "source"?, "revision"?}` | Adds the values of an EBUCore document; `imported.not_read` says what was left out |
| `{"action": "archive", "uuid"}` | Makes an export archived, for good |
| `{"action": "profile", "name", "data_types"}` | Makes an export profile: the data types that may go into a file. `null` removes it |
| `{"action": "file_profile", "path", "profile"}` | Gives an export file its profile and writes it. `null`: nothing is written any more |
| `{"action": "retry", "path"}` | Puts a `refused` or `failed` file into the queue again |
| `{"action": "provider", "provider"}` | Declares who provides the EBUCore documents: a party as in `people`, `{who: "organisation", names: [{text}], link?}`. A person needs `agreed: true`. `null`: nobody. Every export file with a profile is written again |

`source` is `{kind, name?, reference?}`, `kind` being `operator`, `file`, `import` or `measurement`. With `revision`, the
answer is 409 when somebody else changed the asset since. 400: a wrong request. 404: no such asset, entry or file. 503: the
database is locked, damaged or of a newer version. The log has the action and the UUID, not the values.

```sh
curl -s -X POST http://127.0.0.1:8467/api/catalogue -d '{"action": "add", "uuid": "<uuid>", "data_type": "titles",
  "value": {"kind": "main", "texts": [{"language": "en", "text": "Winter concert"}, {"language": "fr-CA", "text": "Concert d’hiver"}]}}'
```

### Make a new file from a recording: `POST /api/sprockets/asset`

A finished SPROCKETS recording is read-only on the disk, and nothing in the Tap writes to it again (WBSps.ca-Site-building-tools
#138, [AUDIO-FILE-WRITERS.md](AUDIO-FILE-WRITERS.md)). A change of audio is a new file beside it, which names its source by
the UUID (Universally Unique Identifier).

| Body | Makes |
|---|---|
| `{"uuid", "make": "export", "first_sample"?, "end_sample"?, "gain_db"?, "fade_in_samples"?, "fade_out_samples"?}` | `<name> export.wav`: a part of the recording with a gain and fades. Refused when the source is not finished or has changed |
| `{"uuid", "make": "repair"}` | `<name> repair.wav`: all the audio of a take that was cut short, with a correct header. Refused while the file is still written |

The answer is `{uuid, path, audio_sha256, read_only, not_read_only, clipped_samples, derived_from: {uuid, audio_sha256, file, recipe}}`.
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

### Command journal `/api/journal`

While SPROCKETS records, the Tap writes the accepted `POST` commands of the console, the router, the intercom and the
recorder (the list is `COMMAND_ROUTES` in `host/src/journal.rs`) to `<audio file>.edl.jsonl`, beside the audio (XTM
#347). The name is that of the audio file being written when the journal opens. One JSON (JavaScript Object Notation)
object on each line: `header`, `keyframe` (the answers, at the start, of `GET` on `/api/faders`, `/api/racks`,
`/api/router`, `/api/matrix`, `/api/inserts`, `/api/coms`, `/api/pods`, `/api/premix`, `/api/radiomix`, `/api/a566`,
`/api/snapshot` and `/api/vrouter`; a route that this Tap does not have is left out), a second `keyframe` a moment
later with `/api/params` (only the parameters that can be set, with `path`, `module`, `label`, `kind`, `unit` and
`value`; a take that stops before it is read has none), `event` (one for
each `POST`, and one for each `GET /api/racks/<id>?<settings>`, written as the `POST /api/racks` that does the same, so
a press and its release are two; those that came before the journal opened stand before the `keyframe`),
`audio` (one for each audio file of the take: `uuid`, its identifier, and `file`, its name then) and `end`. Each line has `utc`, `time_reference` (samples at 48 kHz since UTC (Coordinated Universal Time) midnight, as in
the Broadcast WAVE files) and `tai` (TAI (International Atomic Time) seconds). The value of a field named like a
password, a token or a secret is not written, nor are the `digits` of `/api/telephone`; a dialled number (`dial`) is
written.

| Route | Method | Gives |
|---|---|---|
| `/api/journal?after=n` | GET | `{recording, file, count, events}`: the take that rolls, or the last one since the Tap started; at most 500 events with a number above `n`. With `n` 0 or none also `opened` (the header line) and `state` (that of the keyframe) |

Not written: changes made inside the Tap without a `POST` to it (LOGIC, automation, hardware control surfaces such as
CONSOLE 1, network control protocols such as Ember+ and MIDI), and `POST` routes that are not on the list. A capture that starts inside the Tap (not by
a `POST`) is journalled from the first command that follows. The Tap looks at SPROCKETS each 250 ms: when one take
follows another, the commands of that moment can be in the journal of the first.

### Telephone `/api/telephone`

Four SIP (Session Initiation Protocol) telephone lines (M447 TELEPHONE, `apps/telephone`). `GET` gives each line
(account without its password, registration, call, `codec`, caller, ON AIR, HOLD, send sources and the ones left out
for mix-minus, levels), the chains and the flows. `codec` is `"G.722"`, `"G.711 A-law"` or `"G.711 mu-law"` while a
call is connected, else `null`. `POST {"line": 1, …}`: `exchange`, `user`, `password`, `label`,
`answer_by_itself`, `longest_call_seconds`, `send` (up to four flow ids), `dial`, `answer`, `drop`, `hold`, `on_air`,
`digits`. `POST {"chain": {"slot": "caller1" … "send4", …}}` changes a chain as `/api/inserts` does. Not encrypted:
trusted networks only (`utils/telephone/README.md`).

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
log these requests. A request can take 120 s. This route downloads and runs plugin code.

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
`playlist`.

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
1 dBFS. The flow is `wbs-flow-ot157`. It is silent when off. TEST MODE off refuses `"on": true` (409).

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

### Lighting `/api/lighting`

`POST {"floor", "ch", "level"}` sets a zone (`ch`: 0 KEY, 1 FILL, 2 BACK, 3 SET). Add `"fixture"` (0 … 23) to set one
fixture. `{"floor", "ch", "fixture"?, "bump": true}` gives full level while you send it again. See
[apps/x-lighting](../apps/x-lighting/README.md).

### Tally `/api/tally`

`POST {"mode": "live" | "reh"}`, `{"test": true}`, `{"lamp", "source"?, "camera"?}` or
`{"dest", "name" | "host" | "port" | "proto" | "version" | "address" | "screen" | "on"}`. The Tap keeps the
lamp map and the destination names.

### Plug-in check-in `/api/daw`

`POST {"id", "model", "name", "host", "format", "version"}`. `id` and `model` are necessary (else 400). `GET` gives the
instances of the last 90 s: `{"plugins": […], "keep_seconds": 90}`.

## General routes

| Route | Method | Use |
|---|---|---|
| `/api/params` | GET | Parameters. `?since=rev`, `module=`, `path=a,b`, `limit=` (max. 500), `from=`. |
| `/api/params` | POST | `{"path", "value"}`. An action takes only `path`. |
| `/api/params/history` | GET | The change log. `?since=rev`, `path=`. It keeps 5 min or 1000 changes. |
| `/api/params/undo` | POST | `{"rev": n}`, `{"n": 1}` or `{"redo": true}`. Add `"arm": true` for an on-air parameter. |
| `/api/plugins` | GET | Plugins, routes, devices. `?plugin=name`. |
| `/api/status` | GET | State and meters. `?fields=a,b` gives only those keys. |
| `/api/version` | GET | Versions of the Tap and the site. |
| `/api/processes` | GET | Processes, CPU (Central Processing Unit) and memory. |
| `/api/processes/upgrade` | POST | Replaces the processes one at a time. |
| `/api/ports` | GET | Each row of the port table and the sockets open for it now ([PORT-DISCOVERY.md](PORT-DISCOVERY.md)). |
| `/api/profile` | GET, POST | Install profile and TEST MODE. |
| `/api/settings` | GET, POST | All saved settings (`apps/setup`). |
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
