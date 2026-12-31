# Metadata in files and beside them

Rule (WBSps.ca-Site-building-tools #163): **an archived recording keeps its metadata in the catalogue and in a sidecar beside
it. A file for other people has it in its header.** No edit of metadata changes a byte of an archived recording.

[AUDIO-FILE-WRITERS.md](AUDIO-FILE-WRITERS.md) has the rule for the audio, and lists every writer.

## Which file is written to

| File | Its header | Beside it |
|---|---|---|
| A recording while it is made | SPROCKETS writes it | SPROCKETS writes the facts of the capture |
| A finished recording, a repaired copy, a FLAC (Free Lossless Audio Codec) copy, an imported file, a copy with an audio model | **Never again** | An EBUCore sidecar, when a person asked for one |
| An export that a person archived | Never again | The same |
| An export with an export profile | The write-back puts the metadata into a new file, which takes its place. The audio is compared | Nothing more |
| A file in a delivery package | Written once, when it is made | The manifest, and the metadata when the request asks for it |

## Which record wins

| When they differ in | This one is right | The other |
|---|---|---|
| Who a file is: its UUID (Universally Unique Identifier) and the checksum of its audio | The header of the file | A sidecar with another UUID or checksum belongs to another file, and is refused |
| Whether the audio is still the same | The audio itself, compared by the ledger with the stored checksum | |
| Titles, people, descriptions, markers and all other metadata | The catalogue | The sidecar is a copy of a part of it. An import tells each difference and replaces nothing without being asked |
| Technical values (format, timecode) | The catalogue, which read them from the header the first time | A later difference is told in `not_kept`; a privileged action decides |
| The facts of the capture (tracks, levels, room) | The iXML of the file | `<name>.wav.json` says the same, and is never renewed from the catalogue |
| The catalogue is lost | The sidecar, until its values are in the new catalogue | |

## The files beside a recording

Each name is the whole name of the recording and an ending of its own, so none can take the place of another.

| Name | Who writes it | What it has |
|---|---|---|
| `take.wav.json` | SPROCKETS, once, and the checksum at the end; IMPORT for an imported file (its record) | How the file was made. In SPROCKETS it can have names that were declared for the capture: do not send it along |
| `take.wav.av.json` | SPROCKETS with the video recorder | The two timecodes |
| `take.wav.ebucore.xml` | The asset catalogue | The metadata: this page |
| `metadata.ebucore.xml`, `manifest.json` | A delivery package, in its own folder | What the receiver gets |

## The EBUCore sidecar

The form is EBUCore XML (EBU (European Broadcasting Union) Tech 3293, Extensible Markup Language), as every document of the catalogue.

- **Off as delivered.** A person names a folder and an export profile. From then on each archived recording in it that the
  catalogue knows, also in the folders inside, has a sidecar. Switched off, the sidecars that are there stay.

  ```sh
  curl -s -X POST http://127.0.0.1:8467/api/catalogue -d '{"action": "profile", "name": "archive", "data_types": ["titles", "people", "descriptions", "formats"]}'
  curl -s -X POST http://127.0.0.1:8467/api/catalogue -d '{"action": "sidecar_folder", "folder": "/recordings", "profile": "archive"}'
  ```

- **In it, always:** the UUID (`documentId`) and the SHA-256 (Secure Hash Algorithm, 256 bits) of the audio (`format`, `hash`).
  Both are compared with the header of the recording before the sidecar is written.
- **In it, when the profile has them:** the data types. **Never in it:** rights, a person who did not agree to be named, a rating by
  such a person, who typed a value, the history, a path, and the tempo and key (EBUCore has no place for them). A text that a
  person typed goes in as it is: a name in a title is not recognised.
- **Renewed** after each edit, by the thread of the write-back queue. A new file is written beside it and renamed into place.
- **Only a sidecar that this catalogue wrote is replaced.** One that a person changed, one of an older or a restored catalogue,
  and any other file with that name stay, and the state is `refused` with the reason. The person compares it, and then imports it,
  accepts it, or moves it away.
- A recording that is moved without its sidecar gets a new one when it is registered at its new place. The old one stays behind.
- A recording that is not finished has no checksum, and gets no sidecar until it is registered again.

## When the catalogue is lost

1. Make the export profile. `{"action": "sidecar_fill", "folder": "/recordings"}` registers each recording with a sidecar and takes
   what the sidecar has. Technical values need a privileged action (`"privileged": {"reason": "…"}`).
2. Look at each recording with something `left`: `GET /api/catalogue?sidecar=<path of the recording>` gives every difference.
3. `sidecar_import` with `choices` takes a data type in: `add` beside what is there, or `replace`.
4. `sidecar_accept` lets the new catalogue write over the old sidecar. Until then it is kept.

A sidecar is no backup of the catalogue: what is never in it, and what the profile leaves out, is lost. A copy of the
database keeps everything. A person who was named in a sidecar is private again after the import, because a document does not
say who agreed.

Nothing in a sidecar is trusted: it is at most 16 MiB (mebibytes), with at most 1 000 000 nodes and 64 elements inside each other; a
document type is refused, so there are no entities; no path in it is opened; rights are not taken from it.

## What each export carries today

From the code, with the test that says so. `bext` is the chunk of Broadcast WAVE, `axml` the chunk for XML. ADM is the Audio
Definition Model.

| Export | `bext` | `iXML` | `axml` | ID3 | Test |
|---|---|---|---|---|---|
| SPROCKETS `make: "export"`, WAVE and RF64 | Date, start time, track names | UUID, source, recipe, checksum, timecode, tracks | No | No | `each_new_file_has_its_metadata_in_these_places` (M411-Sprockets, `derive_tests.rs`) |
| The same with an export profile, up to 4 GB | As it was | As it was | EBUCore | No | `the_write_back_adds_the_chunk_axml_and_no_other` (asset-catalogue) |
| SPROCKETS `make: "flac"` | No chunk: `DATE` and `TIME_REFERENCE` are comments of the file | No chunk: its names are comments of the file | No | No | The first one |
| Copy with an audio model, `utils/audio-definition-model` (no route yet) | That of the source | UUID, source, declaration, checksum | ADM, with `chna` | No | `the_source_keeps_its_bytes_and_the_new_file_names_it` |
| Delivery package | Version 2: title, date, start time, loudness | Title, UUID, one source, checksum, tracks | No | No | `a_multichannel_file_names_its_loudspeakers` |
| Delivery package with an audio model | The same | The same | ADM, with `chna` | No | `an_audio_model_is_written_when_it_is_declared` |

**What is missing, and why nothing was added:**

- **ID3** is the tag of MP3 (MPEG-1 Audio Layer III) files. The Tap makes no MP3 file, so there is nothing to put it into.
- **The title in `bext` or `iXML` of a SPROCKETS export.** The write-back copies every chunk but `axml` as it is, and has a test for
  that. A program that does not read `axml` does not see the title. To change this is a decision, not a small addition.
- **EBUCore in an export above 4 GB** (RF64): the write-back refuses it. The document can be had from
  `/api/catalogue/ebucore`.
- **EBUCore in the files of a delivery package**: it goes along as `metadata.ebucore.xml`.
