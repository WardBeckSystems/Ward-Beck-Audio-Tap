<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# wbs-ingest

An audio file from a card, a folder or an upload becomes an asset of a store
([WBSps.ca-Site-building-tools #144](https://github.com/WardBeckSystems/WBSps.ca-Site-building-tools/issues/144)).
The queue and the routes are in [`apps/import`](../../apps/import) ([HTTP-API.md](../../docs/HTTP-API.md)).

## The steps

1. The source is opened for reading only, inside a folder that the owner named. No link is followed.
2. It is copied to `<store>/.wbs-import/<uuid>.partial`, with a SHA-256 (Secure Hash Algorithm, 256 bits).
3. The copy goes to the disk and is read back from there. Another checksum: the copy is removed, and the import fails. A
   source that changed during the copy fails too.
4. The headers go into one typed record (`Headers`): bext (versions 0 to 2), iXML, `cue `, `LIST` (`adtl` and `INFO`),
   `smpl`, ID3 texts, the presence of `axml`, and the sizes of RIFF, RF64 and BW64. Each chunk is listed with its place.
   The raw form is the file itself: it keeps every byte, also of chunks that nobody here knows.
5. Is the same audio, in the same format, in the store already? Then nothing is added. The file in the store is read again
   first, so that "already there" is true when a person empties the card.
6. The UUID (Universally Unique Identifier) of the file is kept. Without one, an identifier is given in the record only. When
   other audio has the same UUID already, the file gets a new one and the record keeps both.
7. The gates are asked. Then the file gets its name, read-only, and its record `<name>.json`.

A stop at any moment leaves only `.wbs-import`, which is cleared when the store opens. The copy then starts again from its
beginning. A store is open in one Tap at a time.

## The quarantine

A file goes to `<store>/Quarantine`, with the reasons in its record, when it is no WAVE file, has no usable format or no
audio, when its audio is cut short, when an RF64 size is missing, when its audio is not the audio that SPROCKETS sealed
with a checksum, or when a gate says so. It is a verified copy too: a damaged take must not be lost with the card. Any other
fault is a `finding` in the record, and the file is imported.

A person can take out a file that only a gate rejected (`Store::release`). It is read again first. Then it gets a name in the
store, and `overrides` in its record says when, who, why, and against which reasons. The name is what the request says: the
Tap has no users. The record is a plain file. It becomes proof against changes only with the ledger of #154. A file with
damage stays in the quarantine.

## Limits against hostile files

| What | Limit |
|---|---|
| Chunks | 1024 |
| Bytes read of one chunk, of all chunks | 16 MiB, 64 MiB |
| Markers, loops, INFO texts, ID3 texts | 10 000, 1000, 1000, 1000 |
| iXML elements with a text, tracks, depth | 5000, 1024, 32. No document types, no entities of the file's own |
| One text in the record | 8192 characters |
| Files, depth and entries of a folder import | 10 000, 8, 200 000. Above it nothing is imported |

## Where the next parts join

`Hooks` (`src/hooks.rs`) has gates (the checks of #145, [utils/asset-checks](../asset-checks/README.md)) and followers (`apps/import/src/follow.rs`: the catalogue of #140, the proxies of #147 and the ledger of #154).
A gate can also give warnings: they stand in `warnings` of the record of a file that goes in.
`apps/import/src/desk.rs`, `Desk::from_environment`, puts them in. The record has `asset.uuid` and `asset.audio_sha256` in the
same places as the sidecar of a SPROCKETS take.

`Store::read_part` (`src/give_back.rs`) gives a part of an imported file back as it is, so that a page can lose its own copy (#141).
It gives nothing from the quarantine.

## Known limits

- A format other than WAVE is not read: it goes to the quarantine. Nothing is converted.
- A file in the store that is renamed without its record is not recognised.
- A take of SPROCKETS in its own bin is not in the index of a store.
- The time of the last access of a source stays on Linux, when the user of the Tap owns the file. Folders are listed in the
  normal way, which can change their access time.

## Proposal: one crate for the header and the identity

The names of the iXML elements, the rule for the size of the audio and the checksum are in M411-Sprockets (`identity.rs`),
which is a plugin crate. A library may not depend on a plugin (`host/tests/modular.rs`), so they are written here again. They
belong in one crate of Ward-Beck-Module-Core (`utils/wave-file`: the chunk walk and the headers of this crate, with
`WaveHeader`, `read_identity` and `audio_checksum` of SPROCKETS on top) that both use.

## Tests

`cargo test -p wbs-ingest`. One test needs a small disk and is started by hand:

```sh
docker run --rm --network none --user 1000:1000 --tmpfs /small:size=1m,mode=1777 -e TMPDIR=/small \
  -v "$PWD/target/debug/deps/<wbs_ingest test program>:/t:ro" ubuntu:24.04 /t --ignored
```
