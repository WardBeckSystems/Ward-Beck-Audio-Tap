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
- **A file whose UUID is in a record beside it** (an import) is registered with `register_place` (`src/places.rs`), which takes
  the UUID from the caller. `places` gives every place that the catalogue knows (#141).
- **An archived asset is never written to.** Every asset is archived, but for one whose file says that it is an export: it
  names its source, and its recipe is an export.
- **The names are those of EBUCore** (EBU (European Broadcasting Union) Tech 3293, schema 1.10.1). A term has a label and,
  when there is one, a link that resolves. The vocabularies are in `ebu/ebu_cs`: use the term, never a list by hand
  ("Vocabularies and extensions", below).

## Who may change what (#161)

Each field of each data type has one of three tiers (`Entry::FIELDS`; `GET /api/catalogue?fields=1` lists them):

| Tier | What is in it | Who |
|---|---|---|
| `descriptive` | Titles, people, descriptions, tags, markers and their places | Everybody who may use the Tap |
| `technical` | `formats` (with the start on the timeline), `loudness`, `publication_history`, and the timecode of every position in `events`, `parts`, `text_lines` and `equipment` | A privileged action |
| `rights` | `rights`, and the rights that a planned or published event names (`rights_ids`) | A privileged action |

- **The fields decide, not the data type.** Everybody may move a marker, and not change, add or remove its timecode. A field
  that is in no list is closed, and `tests/every_field.rs` fails until it has a tier.
- **A privileged action** is an edit or an import with `"privileged": {"reason": "…"}`. It needs a role with the tier, and a
  reason.
- **A role belongs to a kind of caller, not to a person.** The Tap has one shared token and no users. The guard
  (`utils/common/src/guard.rs` in the core) tells four kinds apart. [roles.json](roles.json) gives each a role:

| Caller | Means | Role as delivered |
|---|---|---|
| `inside` | A control protocol, a LOGIC program, another part of the Tap, or a request that came through another route | `editor`: descriptive. It can never have more |
| `another-computer` | It gave the token: each user on the network does | `editor` |
| `this-computer` | A loopback address with no token: a page in a browser here, a script | `editor` |
| `this-computer-with-token` | A loopback address, and it gave `WBS_API_TOKEN` although it did not need to | `keeper`: all three tiers |

So with no `WBS_API_TOKEN` nobody does a privileged action. The owner changes the roles in `catalogue-roles.json` beside
the database, in the form of `roles.json`. No route writes that file. When it cannot be read, no privileged action is done.

**The history** (`GET /api/catalogue?history=<uuid>`) has every change of the technical and the rights tier and every
privileged action: when, the caller, the role, the reason, the old and the new value. It is written in the transaction of the
change, and the database refuses to change or remove a record. `client` and `declared_name` are what the caller says of itself:
nobody checks them. It is in the catalogue and not in the asset ledger (#154), which takes no names, no values and no free
text by design.

Every way in has the same check: the routes, an import of a document (what is refused is in `not_read`), and a file that is
registered again. A header can be edited, so a technical value of a known file is taken only when the file was finished since,
and is told in `not_kept` otherwise. The undo of the Tap (REWINDLE) does not reach the catalogue. A write-back only reads the
catalogue, and puts no field of the tier `rights` into a file.

### What this cannot protect

- **It does not know who somebody is.** Everybody with the token on this computer is the same caller. The history says which
  kind of caller it was, not which person.
- **Whoever can write the files of this user** can change the database, the history and the roles without the Tap. The history
  has no hash chain. Only the permissions of the computer and a copy in another place help.
- **A proxy, a tunnel (`ssh -L`) or a remote desktop** that ends on this computer looks like this computer.
- **A page that has the token** can use it: a page that keeps it, or a listed page with a fault, gives it away. A page should ask for
  it at each privileged action and forget it.
- **Reading is not restricted.** Everybody who may use the Tap reads the rights and the history, with the names in them.
- **The first registration of a file is believed**: a header that was wrong before the catalogue saw it is what the catalogue has.
  A recording with no checksum of its audio is known by its UUID alone.
- Rights leave the catalogue in one way: in the document of `GET /api/catalogue/ebucore`, when a privileged action set `may_leave` (#185).
- A name in the history stays there, also when the value is removed.

## A correction goes down the lineage (#162)

A corrected name or notice goes from one asset to everything that was made from it, in two steps: a preview, and the same thing done.

**Inherited or local.** A field is one data type of one asset. Where the values have a `kind`, each kind is a field: the main titles are
one, the alternative titles another. `inheritance` of an asset gives the state of each:

| State | Means | A correction |
|---|---|---|
| `inherited` | The values came from the asset `from`, or a person said that they are inherited | Changes them |
| `local` | The asset has values of its own, or a person said that the field is local, also when it is empty | Leaves them |
| Not in the list | No values, and nobody said anything | Fills the field |

- Values that were there before stay `local`. A person opens a field with `{"action": "inheritance", "local": false}`.
- Every edit of an inherited field makes the whole field local, also an import and the removal of its last value.
- **What is of the file stays with the file**: a descendant never gets the `note` of the origin, and keeps its own.
- Can be inherited (`Entry::INHERITED`): `titles`, `people`, `subjects`, `descriptions`, `types`, `coverage`, `ratings`, `rights`.
  All the others are about their own file or asset: the format, the loudness, the markers, the text lines, the identifiers.
- Rights need a privileged action with a role for them. `may_leave` is never copied: it has to be said for each asset. Rights with
  `format_ids` name a format of their own file and are not passed on.
- `agreed` of a person is copied with the name: it says that this person's name may leave.

**The preview** (`GET /api/catalogue?propagate=<uuid>&data_type=titles`) lists each value that changes, with the old and the new one, the
files that are then written, and each asset that stays, with why. `plan` is the checksum of all of it. **To do it**, send this `plan`. It
is made again in the transaction that writes, and refused (409) when anything in it is different: an edit, a new descendant, a hold.
All of it is done, or nothing.

- It goes to every descendant, each once, so a loop ends. It also goes on behind an asset that has a value of its own.
- A value from a nearer asset stays: when the edit gave the mix its title, the take does not change it. So does one from another
  source. With two sources the one that came first stays; `made_from` shows them.
- **A delivered asset stays as it is**, unless the request has `delivered`. Delivered means: it has a value in `publication_history`,
  which is the only sign that the catalogue has.
- **An archived file is never written.** The catalogue has the corrected values of an archived asset all the same. The write-back
  queue writes the exports with an export profile, as after every edit.
- An asset under a legal hold stays as it is: `check_hold` in store.rs is the one function that says so.
- At most 200 000 descendants. When there are more it does nothing. 20 000 took 1 second to preview and 5 seconds to do on a desktop
  computer (release build). While it writes, the other requests to the catalogue wait, and
  another program that edits it gets "busy" after 5 seconds.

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
- **A write to a held asset** is refused by `check_hold` in `src/store.rs`: an edit, an import, an archiving, a correction from another
  asset, the write-back. Two things do not ask: the states and the holds themselves, and what a file says of itself the first time
  that it is registered. Only their own calls write a state or a hold: a privileged action (#161) cannot lift one.
- **The write-back** asks in the transaction of the rename: no hold can come between. For another process a hold that is
  placed in the moment between the answer and the deletion comes too late.
- **Virtual clips are not followed**: the catalogue does not have them. Place the hold on the recordings that they point into.

## Version stacks

A stack (`src/stacks.rs`, #158) puts the takes, mixes, stems and masters of one work under one record. It is no second list: the
stack is an asset with no file, and each member is one of its relations `hasVersion`, with the role as the type, the running
order number and a note. The label of a version (`Mix 3`) stays with the member (`versions`, #186). Only the current one and
the places of a person are in tables of their own.

- **It changes no file and no member**: the stack declares the relations. So the document of a mix has its label, and the
  document of the stack has what it is a version of.
- A recording is in one stack at most. A bad take does not affect the others of its stack (`src/affected.rs`).
- **Proposals** (`src/stack_proposals.rs`) come from a relation of the lineage, from one source UUID, or from one timecode with one
  length. Each has its reason, never a title, and nothing is made until a person saves the stack with the roles.
- **The comparison** (`src/stack_compare.rs`) aligns two members by an offset that is asked for, else by the places that a person
  set, else by the timecode. With only one place set it refuses. `apps/catalogue` gives the result to the players.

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
  element for them, so `music` goes into no document ("Vocabularies and extensions", below).
- **The categories of UCS** (Universal Category System): `src/sound_categories.rs` reads the file that the user downloads. The list
  is not in this repository, because it names no licence.
- **The day a recording was made** is read from the chunk `bext` when the file is registered (`src/types/dates.rs`).

## Vocabularies and extensions (#194, and the genre of #177)

- **A term is a link and a label** (`typeLink` and `typeLabel` of EBUCore). `src/vocabularies.rs` asks the crate
  `wbs-controlled-vocabularies` what a list says of it.
- **The lists of the EBU are not in this repository** (the README of that crate says why). The Tap reads them from the folder
  that `WBS_EBU_SCHEMES` names and gives them to the catalogue with `vocabularies::set`. Our own schemes come from
  `WBS_LOCAL_SCHEMES` and are always named `local:<name>`; their owner declares their namespace, and none of Ward-Beck is built in.
- **A type, a genre or an audience** (`types`) whose link names a scheme that the Tap has is refused when the scheme has no
  such term, or has it under another label. So with the folder a genre is picked from the scheme and not typed
  (`GET /api/catalogue/terms?scheme=ContentGenreCS` is the picker). A retired term is kept: an old record has it.
- **Without the folder**, and for a scheme that is not in it, a term is still a link and a label. `Store::terms_checked`
  (`GET /api/catalogue/terms?uuid=`) says of each term of an asset what was found: `in its list`, …, or
  `not checked against a list`.

**The extensions.** EBU Tech 3293 asks that what EBUCore lacks is in a namespace of its own and is documented. This
catalogue writes **no element and no attribute of its own into an EBUCore document**: a document has the two namespaces
`urn:ebu:metadata-schema:ebucore` and `http://purl.org/dc/elements/1.1/` and no other, and `tests/every_type.rs` checks one
with every data type against the schema. Each thing that is not EBUCore, and where it is instead:

| What is not EBUCore | Data type or place | Namespace | In an EBUCore document |
|---|---|---|---|
| The states of an asset (#153) | `lifecycle` | none | no |
| The legal holds (#153) | `holds` | none | no |
| Tempo and key (#151) | `music` | none | no |
| Storage tiers, version stacks, review notes, what is inherited, who agreed to be named | tables of their own | none | no |
| A sound category of UCS (Universal Category System) | a `subjects` value with the link `https://universalcategorysystem.com/#<code>` | that of its publisher | yes, as an EBUCore `subject` |
| A term of our own | a scheme `local:<name>` | the one that the owner of the scheme declares | yes, as the link and the label of an EBUCore element |
| The identity, the checksum, the capture start and the capture context of a recording | the iXML chunk of the file, vendor object `WARD_BECK` (the README of SPROCKETS) | iXML has no namespaces: the object is named for its vendor, as iXML asks | no |

A test fails when a data type that has no EBUCore element is not named in this table.

## Review notes

A review note (#157) is a line of timed text with the type `review note`. Beside what EBUCore has, it has `written_at`, `state` and
`answers`; these three stay in the catalogue and are in no document.

- **The edits** are in `src/notes.rs`. Each note and each answer has an identifier that the program of its writer made, so
  nothing comes twice. A change names the revision of the note that was read; an answer changes the note too.
- **Along the lineage** (`src/follow.rs`): the relations say what a file was made from, and the recipe in the header of the file says
  which part: `first_sample` to `end_sample` of an `export`; everything of a `flac`, a `repair` and an `adm`; or, for a program that
  renders a virtual clip, its record under `clip`. The place is counted in seconds as whole fractions over all steps, and becomes a sample
  only at the end.
- **A place is never guessed.** With no readable file, no recipe that is known, or no sample rate, the note is given without a place and with
  the reason. A note does not go up to the source, nor across to another file of it.
- **A new recipe** needs its line in the table of `src/follow.rs`. Until then its notes are shown without a place.
- **As markers** (`src/markers.rs`): only into an export whose profile has `review_note_markers`. Our cue points have numbers from
  0x57420000, and only those are ever replaced. A file with the markers of another program is refused. Notes that are done and
  the names of the writers are left out.

## Decision: artefacts (#193)

Decided in the run of 2026-12-31, for review in WardBeckSystems/XTM.WBSps.ca #455.

**Only the microphones and the equipment that matter to the audio.** They are the data type `equipment`, a part of the
EBUCore element `artefact`, with the typeLabel `microphone` or `audio equipment`. Costumes, food, animals, stage properties
and every other artefact are metadata of the picture and out of scope: an import tells them as not read. Of an artefact,
its prices, dates of purchase, owners and suppliers and its box on the picture are not kept.

## The Audio Definition Model (#179)

The data type `audio_definition_model` (`src/types/audio_definition_model.rs`) is the declaration of the beds and objects of
a recording. In a document it is an `audioFormatExtended` in `format`, without the performer and the role. Only a model that
the catalogue wrote is read back: a model of another maker does not say which track is which without its file.
`apps/catalogue` has the route `/api/catalogue/adm`, which also makes the ADM file.

## Write-back

An export file gets the EBUCore document in its chunk `axml` (EBU Tech 3285 supplement 5) after three things: it is
registered, there is an export profile (a name and the data types that may leave), and the file has that profile. From then
on each edit puts it into the queue. The writer makes a new file beside the old one, checks the audio in it against the
stored checksum, and renames it into place; every other chunk is copied as it is. It refuses an archived asset, a link, a
file above 4 gigabytes, a file whose audio has changed, and a file with an `axml` chunk of another program.

## Sidecars (#163)

An archived recording keeps its bytes. Where a person asks for it, the catalogue writes its EBUCore document beside it, as
`take.wav.ebucore.xml`. [docs/METADATA-IN-FILES.md](../../docs/METADATA-IN-FILES.md) has the rules, what is never in it, and how a lost
catalogue is filled from the sidecars.

- The queue is the table `sidecar`, and `run_sidecar` works on it. `changed` in store.rs puts a sidecar there with every edit.
- The table `sidecar_written` has the checksum of each document that this catalogue wrote. A sidecar with another checksum is
  never replaced. So a new catalogue, or one restored from an old copy, cannot destroy a better sidecar.
- `src/tests/archived_bytes.rs` has one test for each way to edit metadata: every byte of the recording stays. Add yours there.

## The files

| File | What it has |
|---|---|
| `src/types/<name>.rs` | One data type |
| `src/types/mod.rs` | The list of the data types |
| `src/entry.rs` | The contract of a data type: the trait `Entry` |
| `src/fields.rs` | The tier of every field, and which tiers an edit changes |
| `src/roles.rs`, `roles.json` | Which kind of caller may do a privileged action |
| `src/history.rs` | The record of these changes |
| `src/inheritance.rs` | Which fields are inherited and which are local |
| `src/propagation.rs` | The preview of a correction, and doing it |
| `src/shared.rs` | The shapes that many types share: `LanguageText`, `Term`, `Dates` |
| `src/store.rs`, `search.rs` | The assets, the edits, the search |
| `src/take_search.rs`, `sound_categories.rs` | The search for takes, and the picker of sound categories |
| `src/timeline.rs` | What some types share: a position on the timeline |
| `src/lineage.rs` | The relations read from both ends, the ancestors and the descendants |
| `src/lifecycle.rs`, `src/holds.rs` | The states, the purge list, the legal holds and what they cover |
| `src/storage_tiers.rs` | The storage tiers, the rule for each state, and how far each move is ([utils/storage-tiers](../storage-tiers/README.md)) |
| `src/held_files.rs` | Are the files of the held assets still there |
| `src/notes.rs` | The edits of the review notes |
| `src/follow.rs` | The notes of an asset and of its sources, at their places in it |
| `src/markers.rs` | The review notes as the chunks `cue ` and `adtl` |
| `src/affected.rs` | Everything that has the audio of a bad source in it |
| `src/stacks.rs`, `stack_proposals.rs`, `stack_compare.rs` | The version stacks, what could be one, and how two members lie beside each other |
| `src/ebucore.rs`, `xml.rs` | The EBUCore document |
| `src/exchange.rs` | What the document has beside the data types: its provider and the checksum of the audio |
| `src/linked_data.rs`, `linked_data_groups.rs` | The document as linked data, RDF (Resource Description Framework): the asset, its file, its rights and its publications; and the other groups, with the list of the data types that are linked and of those that are not |
| `src/clip_parts.rs` | A virtual clip as parts of its recordings (#191) |
| `src/vocabularies.rs` | What the lists of terms say of the terms of an asset (#194) |
| `src/write_back.rs`, `wave.rs` | The queue, and the WAVE files |
| `src/sidecar.rs`, `sidecar_import.rs` | The sidecars of archived recordings, and the way back from them |
| `migrations/core/`, `exchange/`, `history/`, `inheritance/`, `storage_tiers/`, `sidecars/`, `stacks/` | The shared tables, the provider, the history, what is inherited, the storage tiers, the sidecars, and the version stacks |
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
   the API. List every field in `FIELDS` with its tier, and what is inside it: `descriptive("type").with(TERM)`. `TIER` is
   the lowest of them. A technical or a rights field changes only by a privileged action. When what was made from the asset
   has the same values, set `INHERITED` to their kinds, and `.passing(…)` for a field that is about the file.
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
- **An enumeration with a tag inside or without one** (`untagged`): `tests/every_field.rs` cannot see its fields and asks for a check
  of its own.
- **Personal data** (#173): keep whether it is declared, and give that from `may_leave`. A value that may not leave stays
  out of every document and every file.
- **The tier `Rights`** (#185): no export profile takes it, and a field of it in another data type is left out of the file. A
  value of a rights data type with the source `file` is refused. In a document it goes only when `may_leave` says so.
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
- **Not in EBUCore**: the data type has no element (`ELEMENTS` is empty) and is not written into the document. Name it in the
  table of "Vocabularies and extensions"; a test fails when it is not there. Nothing of our own goes into the namespace of EBUCore.
- **Linked data** (#195): name the data type in `EXPORTED` or in `NOT_EXPORTED` of `src/linked_data_groups.rs`, and write
  its function there when the ontology has a property for it. A test fails when the data type is in neither.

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
  and is then told. Keep it on a disk of this computer, not on a network drive. For a backup use
  [linux/backup](../../linux/backup/README.md): a plain copy of the file misses the newest edits, which are in `-wal`.
- **Before a migration the catalogue copies the database**, to `catalogue.sqlite.before-migration-<time>-<process>` beside it
  (`VACUUM INTO`: one whole file, with what was in `-wal`). When the copy cannot be made, nothing is migrated and the catalogue
  is unavailable with the reason. The newest 3 copies stay; a new, empty database gets none. To go back: stop the Tap, move
  `catalogue.sqlite` with its `-wal` and `-shm` away, and give the copy the name `catalogue.sqlite`, with the older program.
- **All records as one document**: `Store::export_whole` gives the assets with their places, values, sources and what is
  inherited as JSON (JavaScript Object Notation), `wbs-asset-catalogue/1`, and `Store::import_whole` puts them into another
  catalogue, where an asset that is there already stays as it is (`whole.rs`,
  [the route](../../docs/HTTP-API.md#asset-catalogue-apicatalogue)). `left_out` in the document names what it does not have:
  the history, the holds and the states, the queue, the stacks. It has the rights and every name: it is not a document for delivery.
- A damaged file, a file of another program and one of a newer version are refused and left as they are. The Tap goes on
  without the catalogue; it never starts an empty one in its place.
- The search ignores capitals and accents and finds the start of a word. Languages without spaces between words (Chinese,
  Japanese) are found only from the start of a run of text.
