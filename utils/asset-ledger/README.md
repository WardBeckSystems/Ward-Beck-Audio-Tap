# The asset ledger and the scrubber

What happened to each recording, in a record that shows when a line of it was changed or removed, and a scrubber that reads the
recordings again and finds audio that changed on the disk (WardBeckSystems/WBSps.ca-Site-building-tools#154).

`apps/ledger` has the routes ([HTTP API](../../docs/HTTP-API.md#asset-ledger-and-scrub-apiledger)) and the thread. This crate
has no route and no thread. Nothing in it may be called on the audio thread: an entry waits for the disk.

## The ledger

A folder with `ledger-000001.jsonl`, `ledger-000002.jsonl` … Each line is one entry in JSON (JavaScript Object Notation):

```json
{"sequence":7,"time":"2026-12-31T04:10:22.113Z","entry":{"event":"checked","asset":"019b7212-…","actor":{"kind":"program","program":"asset-scrubber"},"outcome":"unchanged","audio_sha256":"…","place":"3f0c…"},"previous":"<hash of line 6>","hash":"<hash of this line>"}
```

- `hash` is SHA-256 (Secure Hash Algorithm, 256 bits) of the bytes of the line before `,"hash":`. `previous` is inside them.
- `event`: `made`, `ingested`, `sealed`, `copied`, `exported`, `accessed`, `checked`, `changed`, `moved`, `deleted`, `override`.
  [Who writes which](#who-writes-which-entry) is below.
- `actor`: `program`, or `person` through a program. **No field takes free text**, so no personal name can come in. A path can
  hold a name too, so the ledger has `place`, the first 16 characters of the hash of the path. The report has both. A person
  who knows a path can make its `place`: it hides the path from a reader, not from somebody who guesses it.
- `time` is what the clock of the computer said. The order is `sequence`.

```rust
let ledger = wbs_asset_ledger::shared();      // the one ledger of the running Tap; a test makes its own with Ledger::new(&folder)
let mut entry = Entry::new(Event::Override, asset, ActorKind::Person, "gate-checks");
entry.code = Some("sample-rate".into());
ledger.record(&entry)?;                       // Ok: it is on the disk. Tell an error to somebody.
```

In the Tap the folder is `asset-ledger` beside the log (`folder_of_the_tap()`), and `shared()` is its one ledger. Several programs can
write at the same time; a lock puts them in a row. Use a disk of this computer: not every network drive keeps such a lock.

| What happens | What the ledger does |
|---|---|
| A crash in the middle of a line | The half line stays. The next entry has `interruption`: the number of its bytes and their hash |
| The disk is full, or another program holds the ledger for 30 seconds | `record` gives an error. The next entry of this program has `missed`: how many, since when, and the first reason. A program that ends before then takes its count along |
| A file reaches 8 mebibytes | The next entry opens a new file and names the last hash of the old one. No file is ever removed |
| A wrong entry | `record` gives `Refused` with the reason. Nothing is written |

### Who writes which entry

Each entry is written by the part of the Tap that did the thing, at the moment it is done. `code` says which case it is.

| Event | Written by | When, and its `code` |
|---|---|---|
| `made` | the catalogue (`apps/catalogue`, `trail.rs`) | A recording that is still written is registered. `without-file`: an asset with no file. `catalogue-import`: it came in with the records of another catalogue |
| `sealed` | the catalogue | A finished recording with the checksum of its audio is registered: SPROCKETS tells it at the close of a take. One time for an asset |
| `exported` | the catalogue; the delivery (`apps/delivery`) | A file that SPROCKETS made from another recording is registered, with the source in `related`. `delivery-package`: the recording went into a package, which is `related` |
| `copied` | the catalogue | `place-registered`: the same audio is at one more place. `repair`, `conform`, `rewrap` …: a file that was made from the recording in `related`, as its recipe says. A copy to another storage tier, with the tier |
| `moved` | the catalogue | A storage tier took the file away from this computer |
| `ingested` | the import (`apps/import`, `trail.rs`) | A file came into a store: `imported`, or `quarantined` |
| `override` | the import | `quarantine`: a person took a file out of the quarantine. Who and why is in the record beside the file |
| `changed` | the catalogue | A value of the asset changed: `added-<type>`, `changed-value`, `removed-value`, `corrected-<type>`, `imported-ebucore`, `imported-sidecar`, `sidecar-filled`, `archived`, `metadata-written` (the write-back changed the header of a file), a state (`state-…`) and a legal hold (`hold-placed-…`, `hold-lifted-…`). Never the value |
| `accessed` | the catalogue; the recording player (`apps/recording-player`) | The document of the asset was given out (`ebucore-document`, `ebucore-linked-data`, `catalogue-export`), at most one time a minute for an asset and a kind. `audition`: a player opened its audio |
| `checked` | the scrubber (`apps/ledger`); the catalogue for a file under a hold | The audio was read again: `unchanged`, `mismatch`, `missing`, `unreadable` |
| `deleted` | the catalogue | `declared-by-a-person`: a person says that the files of a purge candidate are deleted. No part of the Tap deletes a recording |

Not in the ledger: a search, the list of the assets, and the page of one asset. Why: they are read all the time by the pages, and
an entry for each would hide the others.

`Chain` is the layer below. It knows nothing of assets and takes any JSON, so another log can use it with its own folder.

## What a hash chain does not protect against

`verify` finds a line that was changed, removed, added or moved, when the lines after it are still the old ones. **That is all it
can do.**

- **Somebody who can write the file can write all of it again**, with other entries and good hashes. The chain then agrees with
  itself. There is no secret in it.
- **The end can be cut off**, and the last line can be made to look like a write that a crash cut short. What is left is a good chain.
- Whoever can write the file can add false entries at the end. An entry says what a program told, not what is true.
- It does not prevent anything. It is not a backup, and it does not say what a changed line said before.

**Against the first two: keep the latest hash where that person cannot write.** `note` adds the number and the hash of the
last entry to `wbs-asset-ledger-notes.jsonl` in a folder on another disk or computer; `verify` then compares. In the Tap,
`notes_folder` in the settings does it after each pass. A note protects the entries up to it, not the ones after it, and
only as well as its own place is protected. The Tap also writes the latest hash into its log after each pass. A hash on
paper works too.

## The scrubber

It reads the audio of each known file again and compares its checksum with every one on record: the one in the sidecar, the one
in the file, and the one that it saw before.

| Outcome | Means |
|---|---|
| `unchanged` | All agree |
| `changed` | The audio has none of the checksums on record: a flipped bit, a cut file, or an edit |
| `records_differ` | The audio agrees with one record and not with another: a record was changed, or the audio together with its records |
| `replaced` | The file says that it is another recording |
| `missing`, `unreadable` | It is not there; the disk, the permissions or the header refuse it |
| `not_sealed` | There is no checksum: it is still being recorded, or was never closed. Its audio is not read |
| `without_identity` | It has no UUID (Universally Unique Identifier). It is counted, and never in the ledger |

- **It only reads recordings, and repairs nothing.** For each problem the report names the `good_copies`: other files of the same
  asset that were unchanged when they were last read. A person restores from one.
- A pass looks at every file and reads the audio of those whose interval is over, the longest ago first. After a stop it goes
  on where it was, and reads the file that it was in the middle of from its start.
- A file that goes away together with its sidecar is `moved` (the same UUID is at a new place), deleted (the ledger has a
  `deleted` entry), or `missing`, which is told in one report and stays in the ledger. A disk that is not there is told once, under
  `unread`, not for each file.
- It holds itself to a number of bytes for each second. On Linux it also has the lowest priority for the processor and the disk,
  and asks the system to drop the file from memory first: else a good copy in memory hides a bad disk. A
  controller or a network drive can still answer from its own memory.
- The checksum covers the audio only. A flipped bit in another part of the header is found only when it hits the UUID or the
  checksum, or makes the file unreadable.

What it knows is in `scrub.json`, with the paths. The files come from a `FileList`. `SidecarList` reads the sidecars of SPROCKETS
(WardBeckSystems/WBSps.ca-Site-building-tools#139); the catalogue (#140) can give another one.

## Tests

`cargo test -p wbs-asset-ledger -p wbs-ledger`. The test on a real full disk needs a small one:

```sh
ASSET_LEDGER_TEST_SMALL_DISK=/a/small/disk cargo test -p wbs-asset-ledger -- --ignored
```
