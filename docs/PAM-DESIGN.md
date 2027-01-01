<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# Production asset management: the one design

PAM (Production Asset Management) is one product in several crates. This page is the design that every part of it is
built to (WardBeckSystems/WBSps.ca-Site-building-tools #136 and #137). Each part has its own README with the detail; this
page has the choices, and where each thing lives. When a part and this page differ, one of them has a fault.

The working rule: **audio essence is immutable and separate from meaning, edit state and storage.**

The choices marked *(run of 2026-12-31)* were made while the owner was away. They are listed for review in
WardBeckSystems/XTM.WBSps.ca #455.

## 1. Boundaries

| Term | Here it means | In scope |
|---|---|---|
| PAM | The working state of a production: recordings while they are made and used, edit state, notes | Yes |
| MAM (Media Asset Management) | The catalogue: what exists, where it is, what is known of it | Yes |
| DAM (Digital Asset Management) | Rights and distribution | **Rights are recorded, never enforced. Distribution is out of scope**: the Tap makes the delivery file and stops *(run of 2026-12-31)* |

- An **asset** is a finished recording or file that the catalogue knows under its UUID (Universally Unique Identifier).
- **Two steps: register, then archive.** A recording is registered when its file closes. Only a person archives.
- Cart, loop and clip folders are registered only when a person asks. Settings of the equipment are not assets.
- Playout, scheduling, newsroom and traffic systems stay outside. PAM has only their contact with an asset: cue markers,
  identifiers, the planned log, the as-run record, MOS (Media Object Server) objects. The Tap is a **source** for master
  control, not a playout server; it **imports** logs and does not schedule; billing stays outside *(run of 2026-12-31)*.

The table of every file and stream with its owner and lifetime is `research/pam-boundaries.md` in the private tools
repository (the document that #137 asked for).

## 2. Where it lives

Everything is in this repository, but for the recorder and the face.

| Layer | Place | Rule |
|---|---|---|
| Libraries | `utils/<name>/`, one crate each | No routes, no threads of their own, no knowledge of the Tap's plugin contract. Tested alone |
| Routes | `apps/<name>/`, one plugin each | Thin: read the request, call the library, answer. The audio thread never calls one |
| The recorder | The module repository M411-Sprockets (`modules/SUB MODULE - Sprockets.WBSps.ca`) | The only part that captures audio to a file. It writes the UUID, the checksum and the capture context |
| The face | The XTM repository, folder `Asset-Catalogue/` (an in-repository module, as `Telephone/` and `Lab-Bench/`) *(run of 2026-12-31)* | Asks the Tap only through its routes. Holds no asset data of its own |
| Scripts for other programs | `reaper/` (spotting), `linux/backup/` (backup and restore test) | Read from the Tap; never write to a recording |

| Crate in `utils/` | Plugin in `apps/` | Issue |
|---|---|---|
| `asset-catalogue` | `catalogue` | #140, #141, #149 to #153, #157, #158, #161 to #163, #170 to #195 |
| `ingest`, `asset-checks` | `import` | #144, #145 |
| `asset-ledger` | `ledger` | #154 |
| `asset-address` (in the shared core, `SUB MODULE - core/utils/asset-address`) | `catalogue` (`?address=`) | #139 |
| `audio-profile` | `audio-profiles` | #146, #180 |
| `audio-proxies` | `proxies` | #147 |
| `storage-tiers`, `hold-gate` | `catalogue` | #148, #153 |
| `virtual-clips`, `recording-player` | `recording-player` | #155, #158, #160 |
| `delivery-package`, `audio-definition-model` | `delivery` | #159, #179, #196 |
| `music-analysis` | `catalogue` | #151 |
| `cue-markers`, `broadcast-log`, `as-run-log`, `audio-groups` | `as-run` | #165 to #169 |
| `controlled-vocabularies` | `catalogue` | #194 |

A new facet is a new crate or a new module of `asset-catalogue`, never a second database and never a second identifier.

## 3. Identity and checksums

| Choice | Value |
|---|---|
| Identifier | UUID version 7, given by the recorder **when the file opens**, so a growing file has one |
| Checksum | SHA-256 (Secure Hash Algorithm, 256 bits) of **the audio data only**, written when the file closes. One hash, not two |
| Address | `urn:uuid:<uuid>`. A path is only the place where a file was last seen; the resolver reads the UUID in the file before it gives it |
| Carried in | iXML (object `WARD_BECK`), the sidecar `take.wav.json`, the catalogue, the journal, saved lists of carts, loops and clips |
| A copy | Keeps the UUID of the original: same audio, same asset |
| A change | A new file with a new UUID that names its source (`isDerivedFrom`) |
| A foreign file | Gets a UUID at import, in a record beside it. Nothing is written into the file |
| Never the audio thread | Hashing is done by the writer thread or a worker |

## 4. Immutable essence

- A finished recording is made read-only and is never written again: not its audio, not its header.
- An edit, a fade, a gain, a repair, a FLAC (Free Lossless Audio Codec) copy, a copy with an audio model: each is a new
  linked file, or a virtual clip that holds pointers and no audio.
- `docs/AUDIO-FILE-WRITERS.md` lists every writer of audio files. A new writer is added there in the same change.
- Formats: Broadcast WAVE, RF64 above 4 gigabytes, FLAC for lossless copies. No container conversion at import.

## 5. The data model

One SQLite file, `catalogue.sqlite` beside the log, for one computer. Not on a network drive.

- **The key of everything is the asset's UUID.**
- **One data type for each EBUCore element group** (EBU (European Broadcasting Union) Tech 3293, schema 1.10.1): a module
  in `utils/asset-catalogue/src/types/`, a folder of migrations in `utils/asset-catalogue/migrations/`, and a test file
  beside the module. The names are those of EBUCore.
- **Declared, never guessed.** Each value has its source (`operator`, `file`, `import`, `measurement`). What nobody
  declared is absent: no empty text, no "unknown", no zero.
- **A person's name leaves only when that person agreed** (`agreed`). Without it the value leaves without the name.
- **Each field has a tier**: `descriptive`, `technical` or `rights`. Technical and rights fields change only by a
  privileged action with a reason, and each such change is in the history. A test fails when a field has no tier.
- **What is not EBUCore** (states, legal holds, storage tiers, stacks, tempo and key, inheritance) has data types of its
  own, goes into no document and comes from none.
- Edit state (virtual clips, stacks, notes) points at assets by UUID and sample position. It never contains audio.

## 6. The EBUCore mapping

One mapping layer, `utils/asset-catalogue/src/ebucore.rs` with `exchange.rs`, `xml.rs` and `linked_data.rs`.

| Group | Data type | Group | Data type |
|---|---|---|---|
| #171 Titles | `titles` | #184 Coverage | `coverage` |
| #172 Identifiers | `identifiers` | #185 Rights | `rights` |
| #173 People and organisations | `people` | #186 Versions | `versions` |
| #174 Subjects and tags | `subjects` | #187 Publication history | `publication_history` |
| #175 Descriptions | `descriptions` | #188 Planning | `planning` |
| #176 Dates | `dates` | #189 Ratings | `ratings` |
| #177 Type, genre, audience | `content_types` | #190 Events and actions | `events` |
| #178 Technical format | `formats` | #191 Parts and the timeline | `parts` |
| #179 Audio Definition Model | `formats`, with the crate `audio-definition-model` | #192 Timed text | `text_lines` |
| #180 Loudness | `loudness` | #193 Artefacts | `equipment`: microphones and audio equipment only |
| #181 Source | `sources` | #194 Vocabularies | the crate `controlled-vocabularies` |
| #182 Language | `languages` | #195 Exchange | `exchange.rs` (XML), `linked_data.rs` (RDF) |
| #183 Relations | `relations` | | |

- Each group reads from and writes to EBUCore XML, and the whole document is valid against the 1.10.1 schema.
- **Each group has a test of its own** that goes there and back through a document.
- What a document has and the catalogue cannot keep is reported in `not_read`, never dropped in silence.
- **Controlled vocabularies** *(run of 2026-12-31)*: a term is a link and a label. The lists are the EBU classification
  schemes. **The lists are not in this repository**, because remarks inside most of the files name Creative Commons
  licences (some non-commercial) that differ from the Apache-2.0 of their repository. The Tap reads them from a folder
  that the operator names, as it does with the sound category list. Our own terms are always marked `local:`.
- **Rights** never go into an audio file. They are in an exported document only when a privileged action set
  `may_leave` for that asset.
- **ADM (Audio Definition Model)**: the default form is the one that EBU Tech 3393 recommends; `track_formats: true`
  is for older readers. A model is added as a new linked file. The catalogue keeps the declaration.

## 7. Storage layout

| What | Where | Kind |
|---|---|---|
| Recordings | The recording folder of SPROCKETS: `<folder>/<date>/<date> <clock>.wav` | Essence, written once |
| Beside each recording | `take.wav.json` (the capture), `take.wav.av.json` (timecodes), `take.wav.ebucore.xml` (the metadata, when a sidecar folder is named) | Meaning, copies |
| Imported files | A store named in `WBS_IMPORT_STORES`, with a record `<name>.json` beside each file and a folder `Quarantine` | Essence |
| The catalogue | `catalogue.sqlite` and `catalogue-roles.json`, beside the log. Before a migration the catalogue copies the database to `catalogue.sqlite.before-migration-…` and keeps the newest 3 | Meaning, the one that is right |
| The ledger | The folder `asset-ledger` beside the log: `ledger-000001.jsonl` …, hash-chained; its notes in `notes_folder`, which should be on another disk | The record of what happened |
| Proxies, peaks, pictures, loudness profiles | The cache folder, tied to UUID and checksum, limited in size | Cache: safe to delete |
| Storage tiers | Folders that a person names; a move is a checked copy, and the old copy stays by default | Essence |
| Delivery packages | A folder of their own with `manifest.json` and `metadata.ebucore.xml` | For the receiver |
| Backups | Where `linux/backup` is told; the catalogue by the online backup of SQLite | Copies |
| The records as one document | `GET /api/catalogue?export=`: JSON (JavaScript Object Notation), `wbs-asset-catalogue/1`, for another catalogue or another program. A privileged action: it has the rights and every name. It is no backup: it says what it leaves out | A copy in an open format |

`docs/METADATA-IN-FILES.md` says which record wins when two differ.

## 8. The interface

**To the rest of the Tap.** A plugin asks another only through the plugin services, never through a crate dependency
on another plugin. Before any part deletes, moves or replaces a file of a recording, it asks `wbs-hold-gate`; no answer
means no. SPROCKETS tells the catalogue that a file is finished, by the route `/api/catalogue` inside the Tap; the
catalogue registers it and writes the ledger entry. The loudness profile is made by `audio-profiles`, which looks into the
recording folders each minute while nothing is recorded; for each finished recording that it finds it also tells the
catalogue (a second registration adds nothing) and the proxies, which make the peaks and the listening proxy at the
lowest priority. The import tells the catalogue and the proxies of each file that came in. A gate check can give
warnings beside its reasons.

**The ledger** has an entry for each thing that happens to an asset, written by the part that did it, at that moment:
made, ingested, sealed, copied, exported, accessed, checked, changed, moved, deleted, override. The table of who writes
which is in [utils/asset-ledger](../utils/asset-ledger/README.md#who-writes-which-entry). An entry never has a name, a
path or a value. **No part of the Tap deletes a recording**: `deleted` is what a person declares for a purge candidate
whose files are gone *(run of 2026-12-31)*.

**To the XTM and to scripts.** Only HTTP, described in `docs/HTTP-API.md`:

| Route | For |
|---|---|
| `/api/catalogue`, `/api/catalogue/ebucore`, `/takes`, `/categories`, `/music`, `/alike`, `/stacks`, `/notes`, `/unregistered` | The catalogue |
| `/api/import` | Ingest and gate checks |
| `/api/ledger` | The ledger and the scrubber |
| `/api/audio-profiles`, `/api/proxies` | Loudness, quality control, peaks and proxies |
| `/api/recording-player` | Audition, MATCH, A/B, virtual clips |
| `/api/delivery` | Delivery packages |
| `/api/as-run`, `/api/mos/assets` | The as-run log and the newsroom |
| `/api/sprockets/asset`, `/api/sprockets/declaration` | The recorder: find, export, repair, declare |

- Reading is open to everybody who may use the Tap. A privileged action needs the token on this computer.
- **The face** asks only through `tapBase()`, reads only while it shows, and sends a POST only on a click. It asks for the
  token at each privileged action and forgets it. It never holds the only copy of anything. It is `Asset-Catalogue/` in
  the XTM (RECORDING, ASSETS): find, one asset, audition with MATCH and A/B, review notes, unregistered files, and the
  state of the import, the ledger, the tiers and the legal hold. Its README says which routes have no view yet
  *(run of 2026-12-31)*.

## 9. Order of building

Identity (#139), immutable essence (#138), the store (#140), ingest (#144), the ledger (#154); then the facets; then the
EBUCore groups as one layer with a test for each group; then the face.
