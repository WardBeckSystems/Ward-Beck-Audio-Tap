<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# asset-catalogue: the metadata of the recordings

What is known of each recording, apart from its audio (WardBeckSystems/WBSps.ca-Site-building-tools#140), in one SQLite
file. The crate `wbs-asset-catalogue` is a library; `apps/catalogue` gives it its routes (`/api/catalogue`,
[docs/HTTP-API.md](../../docs/HTTP-API.md)).

## Rules

- **The key is the UUID** (Universally Unique Identifier) that the recorder wrote into the file. A path is only the place
  where a file was last seen.
- **Declared, never guessed.** Each value has its source (`operator`, `file`, `import`, `measurement`). What nobody
  declared is absent: no empty text and no "unknown".
- **An edit is one transaction.** The search finds it as soon as it is answered. It writes to no audio file.
- **An archived asset is never written to.** Every asset is archived, but for one whose file says that it is an export: it
  names its source, and its recipe is an export.
- **The names are those of EBUCore** (EBU (European Broadcasting Union) Tech 3293, schema 1.10.1). A term has a label and,
  when there is one, a link that resolves. The vocabularies are in `ebu/ebu_cs`: use the term, never a list by hand.

## Relations and lineage

A relation (`src/types/relations.rs`) has the name of its EBUCore element: `isDerivedFrom`, `isVersionOf`, `hasPart`. Its
target is an asset by its UUID, or another identifier, a link or a text. Those between two assets are the edges of the
lineage graph (`src/lineage.rs`):

- **A node is an asset with a UUID**: a recording or a file. A live mix has no node until it is recorded. **An edge** is a
  relation; `isDerivedFrom` is what the Tap writes itself.
- **An edge is kept once**, with the asset that declares it, and is in the document of that asset only. Both ends read it.
  The same edge from the other end (`hasVersion` for an `isVersionOf`) is refused, with the asset that has it.
- **No loops** inside one family: what an asset was made from (derivation, version, master, parent), the whole and its
  parts, what replaces what, and a sequence. `isRelatedTo`, `references`, `requires`, `sameAs` and the formats can loop.
- **An export, a repaired copy or a FLAC copy** gets `isDerivedFrom` with the source that its file names, when it is
  registered. SPROCKETS registers each one as soon as it is made. A file above 4 gigabytes (RF64, BW64) and a FLAC copy are
  registered too, and nothing is ever written into them. When
  the relation is impossible, the asset is registered without it and the answer says why, in `not_kept`.
- The target does not have to be in the catalogue. What was made from a lost take can still be found.
- **What a bad source affects** (`src/affected.rs`): everything that has its audio in it, over every step: what was made from
  it, copies in other formats, and the whole that it is a part of. A walk goes to each asset once, so it ends in a loop
  too, and to 200000 assets at most. `apps/catalogue` joins it with the quarantine of IMPORT and the last check of the ledger.

## States and legal holds

[HTTP-API.md](../../docs/HTTP-API.md#states-and-legal-holds) has the rules. Here is how they are kept:

- **Two data types**, `lifecycle` and `holds`, whose values are the history: who is the source of the entry, when is its time, why
  is in the value. They are not in EBUCore, go into no document, and come from none. The database refuses to delete or change
  them (triggers), and `check_beside` checks each change, so that no other way of adding a value goes around the rules.
- **The question before a deletion** is `Store::why_held` (`src/holds.rs`). Another part of the Tap asks it with the crate
  [`wbs-hold-gate`](../hold-gate/src/lib.rs), which takes no answer as a no. Its test `every_path.rs` lists every source file that
  deletes or renames, and fails when there is a new one.
- **The write-back** asks in the transaction of the rename: no hold can come between. For another process a hold that is
  placed in the moment between the answer and the deletion comes too late.
- **Virtual clips are not followed**: the catalogue does not have them. Place the hold on the recordings that they point into.

## Positions and people

- **A position** (`src/timeline.rs`) is a number of samples from the start of the asset, with its sample rate, and, when it
  is known, a duration in samples and the timecode of the source. A time in seconds or in frames is not turned into
  samples: an import tells it.
- An EBUCore time is either samples or a timecode, and an `event` has none. What does not fit goes into a **holder**: a
  `part` with no name and no type, around one element, with the start (and the duration). The import takes it off again.
- **A person or an organisation beside a value** is always the `Party` of `src/types/people.rs`: the author of a tag, a
  description or a note, who did an action, who used a microphone. The name and the link of a person are personal data. A
  person without `agreed: true` is left out of every document and file, and the value leaves without that person. A
  document does not say who agreed, so a person from an import is private.
- **Three values stay in the catalogue as a whole** when their person did not agree: one of the people themselves (#173);
  a rating (#189), because a score without who gave it would mislead; and a set of rights (#185), which would say something
  else without its holder.

## Finding takes (#151)

- **`src/take_search.rs`** joins words, category, tempo, key, code and dates in one question. Its head has the table of the grades.
- **A tempo or a key that the Tap heard is no value of the asset.** It is in the table `music_heard`, with its confidence or the
  reason why it is unknown. A person declares one with the data type `music`, which no measurement can write. EBUCore has no
  element for them, so `music` goes into no document until our own namespace is decided (#194).
- **The categories of UCS** (Universal Category System): `src/sound_categories.rs` reads the file that the user downloads. The list
  is not in this repository, because it names no licence.
- **The day a recording was made** is read from the chunk `bext` when the file is registered (`src/types/dates.rs`).

## Decision: artefacts (#193), for the owner to confirm

**Only the microphones and the equipment that matter to the audio.** They are the data type `equipment`, a part of the
EBUCore element `artefact`, with the typeLabel `microphone` or `audio equipment`. Costumes, food, animals, stage properties
and every other artefact are metadata of the picture and out of scope: an import tells them as not read. Of an artefact,
its prices, dates of purchase, owners and suppliers and its box on the picture are not kept.

## Write-back

An export file gets the EBUCore document in its chunk `axml` (EBU Tech 3285 supplement 5) after three things: it is
registered, there is an export profile (a name and the data types that may leave), and the file has that profile. From then
on each edit puts it into the queue. The writer makes a new file beside the old one, checks the audio in it against the
stored checksum, and renames it into place; every other chunk is copied as it is. It refuses an archived asset, a link, a
file above 4 gigabytes, a file whose audio has changed, and a file with an `axml` chunk of another program.

## The files

| File | What it has |
|---|---|
| `src/types/<name>.rs` | One data type |
| `src/types/mod.rs` | The list of the data types |
| `src/entry.rs` | The contract of a data type: the trait `Entry` |
| `src/shared.rs` | The shapes that many types share: `LanguageText`, `Term`, `Dates` |
| `src/store.rs`, `search.rs` | The assets, the edits, the search |
| `src/take_search.rs`, `sound_categories.rs` | The search for takes, and the picker of sound categories |
| `src/timeline.rs` | What some types share: a position on the timeline |
| `src/lineage.rs` | The relations read from both ends, the ancestors and the descendants |
| `src/lifecycle.rs`, `src/holds.rs` | The states, the purge list, the legal holds and what they cover |
| `src/storage_tiers.rs` | The storage tiers, the rule for each state, and how far each move is ([utils/storage-tiers](../storage-tiers/README.md)) |
| `src/held_files.rs` | Are the files of the held assets still there |
| `src/affected.rs` | Everything that has the audio of a bad source in it |
| `src/ebucore.rs`, `xml.rs` | The EBUCore document |
| `src/exchange.rs` | What the document has beside the data types: its provider and the checksum of the audio |
| `src/linked_data.rs` | The document as linked data, RDF (Resource Description Framework) |
| `src/write_back.rs`, `wave.rs` | The queue, and the WAVE files |
| `migrations/core/`, `migrations/exchange/`, `migrations/storage_tiers/` | The shared tables, the provider, and the storage tiers |
| `migrations/<name>/` | The tables of one data type |

## CONTRIBUTING: add a data type

Titles (`src/types/titles.rs`) and identifiers (`src/types/identifiers.rs`) are the examples. Titles have all the shared
shapes; identifiers have a value that every asset has (`always`) and a part that is told as not read. You make four new
files and add one line. No other file changes, so many people can each add a type at the same time.

1. **The migration**, `migrations/<name>/1.sql`: a table for the columns that are only of this type. Its key is always

   ```sql
   entry_id INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE
   ```

   A second table for a list inside one value has the same reference, without `PRIMARY KEY`. Do not make columns for text
   with a language, for terms or for dates: `row.save_texts`, `save_term` and `save_dates` keep them in the shared tables.
2. **The type**, `src/types/<name>.rs`: a structure with `#[serde(deny_unknown_fields)]`, optional fields as `Option` with
   `#[serde(default, skip_serializing_if = "Option::is_none")]`, and `impl Entry` for it. The structure is the JSON form of
   the API. Choose the tier: `Technical` and `Rights` cannot be edited through the route until people have roles (#161).
3. **The tests**, `src/types/<name>_tests.rs`: the "Done when" of the issue, a round trip through EBUCore XML with
   `check_schema`, and one wrong value for each check. Count only the entries of your own type: other types come later.
4. **The line**, in `src/types/mod.rs` under the comment of your issue: `<name>::<Structure>,`. Leave the comments: they
   keep two branches from a merge conflict.

Then:

```sh
cargo test -p wbs-asset-catalogue
EBUCORE_SCHEMA=/path/to/ebucore.xsd cargo test -p wbs-asset-catalogue    # with the schema, see below
```

Special cases:

- **Inside a shared parent element** (#178, #179 and #180 are all in `format`): write `place` with
  `core.child_named("ebucore:format").push(element)`, and `find` to look there. Name `format` in `ELEMENTS` of each.
- **Read from the file** (#178): write `from_file`. Its value is kept when the file is registered, with the source `file`, in
  the place of what the file said before. A header that does not say something leaves it absent.
- **The revision when a file is registered**: a new asset is at revision 0 with all that its file gives (`from_file` and
  `from_source`). An asset that was there goes up by one when the file gives something new.
- **Personal data** (#173): keep whether it is declared, and give that from `may_leave`. A value that may not leave stays
  out of every document and every file.
- **The tier `Rights`** (#185): no export profile takes it, so it goes into no file, and a value with the source `file` is
  refused. In a document it goes only when `may_leave` says so.
- **A person or an organisation inside a value** (who wrote a tag): use `Party` of `src/types/people.rs`, with `Party::save`,
  `load`, `read_beside`, and `add_attributor` or `related_agent`. It leaves out a person who did not agree to be named, and the value itself still leaves.
- **What an import cannot keep**: `xml::tell_others` tells the names of the lost parts, and never their values.
- **Only a person may set it** (#182): `const BY_PERSON_ONLY: bool = true;`.
- **A value that depends on others** (a relation that would close a loop): refuse it in `check_beside`, which has the
  database and runs just before the value is kept.
- **A value that the file of an export gives by naming its source** (#181, #183): `from_source`. It is kept once, when the
  file is first registered.
- **A link to another value** (a publication and its rights): keep the identifier of EBUCore (`rightsID`) as text. A foreign
  key to the table of another type would make the order of the types matter.
- **A change to a released type** is `migrations/<name>/2.sql`, added to `MIGRATIONS`. A file that has run is never
  changed: the program refuses the database when it is.
- **Not in EBUCore**: a Ward-Beck element goes into a namespace of our own (#194), never into that of EBUCore.

The schema is not in this repository: its licence is Creative Commons BY-NC-SA. Get
`https://www.ebu.ch/metadata/schemas/EBUCore/ebucore.xsd` and the two schemas that it imports, and point its two
`schemaLocation` at the local copies. The check needs `python3` with `lxml`.

The EBUCore ontology is not here either (Creative Commons BY-SA). Get
`http://www.ebu.ch/metadata/ontologies/ebucore/ebucore.rdf`, and name the file in `EBUCORE_ONTOLOGY`: the tests of the linked
data then check that it has each class and property that `src/linked_data.rs` writes.

## The database

- SQLite is compiled in (`rusqlite`, MIT; SQLite is in the public domain). It adds about 2.4 megabytes to a release program, with
  the rest of this crate.
- It is in the WAL (Write-Ahead Log) mode: two programs can use it, a reader never waits, a second writer waits 5 seconds
  and is then told. Keep it on a disk of this computer, not on a network drive. A copy for a backup needs the files
  `-wal` and `-shm` too, or the Tap stopped.
- A damaged file, a file of another program and one of a newer version are refused and left as they are. The Tap goes on
  without the catalogue; it never starts an empty one in its place.
- The search ignores capitals and accents and finds the start of a word. Languages without spaces between words (Chinese,
  Japanese) are found only from the start of a run of text.
