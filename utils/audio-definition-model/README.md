# Audio Definition Model

Reads and writes ADM (the Audio Definition Model): the `axml` and `chna` chunks of Broadcast WAVE, RF64 and BW64 files.
It adds a model to a finished recording as a **new linked file**. The recording is opened for reading only.

```rust
let made = add_to_recording("take.wav".as_ref(), &declaration)?;   // makes "take adm.wav"
```

A declaration, as JSON (JavaScript Object Notation). Only a source's name and its `audio` are required; what is absent
here is absent in the file.

```json
{
  "programme": {"name": "News", "language": "en"},
  "sources": [
    {"name": "Stage", "audio": {"bed": {"pack": "AP_00010002", "tracks": [1, 2]}}, "dialogue": "music"},
    {"name": "Host", "audio": {"object": {"track": 3, "position": {"azimuth": -30, "elevation": 0}}},
     "performer": {"name": "A. Person"}, "role": "host", "language": "fr", "dialogue": "commentary"}
  ]
}
```

`describe` gives what the model of any file says in a few words (programmes, objects, tracks, layouts). A program that keeps
names gives `without_names_not_agreed()` to a new file: a performer is personal data, and `agreed` says that the person may be
named. The asset catalogue of the Tap does that (`/api/catalogue/adm`); the crate itself writes what it is given.

## The new file

- Its name is the source's with ` adm`, then ` adm (2)` and so on. A name that is taken is never written over.
- Its iXML chunk has a new identifier, the identifier and file name of the source, the declaration, and the checksum of the
  audio, which is the same audio. It is read back, then made read-only. If a step fails, the new file is removed.
- Refused as a source: a recording that is not finished, or whose audio does not agree with its stored checksum; a file that
  is damaged or cut short; audio that is not PCM (Pulse-Code Modulation) in whole numbers; a file with a model already
  (`write_linked_file` can replace the model in the new file).
- Up to 4 gigabytes it is a RIFF file, above that BW64.
- It reads and writes the whole recording, so call it from a thread that may wait, never from the audio thread.

## Which readers know the result

| Declaration | Written | EBU renderer 2.1.0 (released) | EBU renderer, its repository in 2026 | libadm and libbw64 | EBUCore schema |
|---|---|---|---|---|---|
| usual | edition 2, tracks name their channel | no | yes | yes | no |
| `"track_formats": true` | edition 2, tracks name their track format | yes | yes | yes | yes |
| with a performer or a role | edition 3, because of its tags | no | no | yes | no |

The EBUCore schema is the current one of the EBU (European Broadcasting Union), compared after its namespace was put in the
place of the one that ITU-R BS.2088 shows. Its part for the model is older than edition 2 of ITU-R BS.2076.

## Where each layout comes from

| Part | Source |
|---|---|
| `axml` document, elements, identifiers, times | Recommendation ITU-R BS.2076-3 (2025-02); version `ITU-R_BS.2076-2` is written unless a tag needs edition 3 |
| `chna`, `ds64`, BW64, the EBUCore elements around the model | Recommendation ITU-R BS.2088-2 (2025-11) |
| Common packs and channels | Recommendation ITU-R BS.2094-2 (2025-02), named and not copied into the file |
| `axml` in Broadcast WAVE | EBU Tech 3285, supplement 5 |
| What a new file should have | EBU Tech 3393 |

All are free to download from itu.int and tech.ebu.ch.

## What is kept and what is not here

Elements and attributes that this does not know, and metadata beside the model, stay in their place when a document is read
and written. Loudness, interaction, tags, profiles, zones and blocks that move are kept like that, without types of their own.
Not here: compressed metadata (`bxml`, refused), serial ADM, HOA (Higher Order Ambisonics) beds in a declaration, and rendering.

## Tests

`cargo test -p wbs-audio-definition-model`. Three more need public files, the EBU renderer or 4.3 gigabytes of disk; the top of
`tests/public_samples.rs`, `tests/second_reader.rs` and `src/linked_file_tests.rs` say how to run them.
