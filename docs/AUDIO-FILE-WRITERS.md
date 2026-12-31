# The writers of audio files

Rule (WBSps.ca-Site-building-tools #138): **no edit, fade or loudness change rewrites captured samples.** A change of
audio is a recipe that is applied when the audio plays, or a new file that names its source.

Audit of 2026-12-30, by reading the code: the Tap at `4e741d6` with the module versions it pins, and the XTM (Ward-Beck
XTM console) at `c34e7899`. The search was for each call that makes, opens for writing, renames, cuts or removes a file,
each started program that can write one, and each download in the pages. Tests, build scripts and offline tools are left
out. The rings in shared memory are left out too: they are live audio, not files.

The metadata in and beside these files has its own page: [METADATA-IN-FILES.md](METADATA-IN-FILES.md).

## Result

One part of the Tap writes captured audio to a file: SPROCKETS. Nothing rewrites a finished take. Three gaps were found
in SPROCKETS and are closed:

| Gap | Now |
|---|---|
| A finished take could be written to by any program | It is read-only from the moment it closes |
| A new file was opened in a way that empties a file of the same name. The name was checked first, but two Taps that record to one network folder can pass that check together | A file that exists is never opened. The new take gets `<name> (2).wav` |
| There was no way to change or repair a take but to write to it with another program | `POST /api/sprockets/asset` makes a new linked file |

## Each writer

| Writer | What it writes | Alters a finished file? |
|---|---|---|
| SPROCKETS, `broadcast_wave.rs` (`WaveWriter`) | The captures (Broadcast WAVE). Audio at the end, sizes in the header each second (above 4 GB the start of the file becomes that of RF64, see [AUDIO-FORMATS.md](AUDIO-FORMATS.md)), changes of the capture context in their room in the header, the checksum at the close | No. The checksum is the last write, then the file is read-only |
| SPROCKETS, `derive.rs` | Exports and repaired copies, through the same `WaveWriter` | No. It opens the source for reading only, and makes a new file |
| SPROCKETS, `flac_copy.rs` | FLAC (Free Lossless Audio Codec) copies, with the UUID of their source. The checksum goes in at the end, then the file is read-only | No. It opens the source for reading only, and makes a new file. When a copy fails it removes only the files that it made |
| Asset catalogue, `utils/asset-catalogue/src/write_back.rs` | Exports only: a new file with the same chunks and the metadata in `axml` (with `review_note_markers` in its profile also the review notes in `cue ` and `adtl`, #157), renamed onto the old one (#140) | No. An archived file is refused, and an export only by a new file whose audio has the stored checksum |
| MOS (Media Object Server protocol), `transfer.rs` | Copies of the media of another machine, in the MOS media folder (`<family>-<machine>_<file>`) | No, since #144. When the name is taken by other bytes, the copy becomes `<name>-2` |
| IMPORT, `utils/ingest/src/store.rs` | Copies of files from a card, a folder or an upload (#144): into `.wbs-import` in the store, read back, then renamed to a name that is free, then read-only. An override renames a file from `Quarantine` to a free name in the store (#145) | No. The source is opened for reading only, and a name that is taken is never used |
| Delivery packages, `utils/delivery-package/src/render.rs` | New files for a receiver (#159): into a hidden folder, measured, read back, then read-only and renamed as one package. The UUIDs of the sources are in the manifest | No. The sources are open for reading only, and have to have their stored checksum. A package never goes over another one |
| Storage tiers, `utils/storage-tiers/src/shelf.rs` | Copies of recordings with their sidecars in another folder (#148): into `.wbs-moving` in the tier, read back, then renamed together to a folder that is free | No. The old copy is opened for reading only. `removal.rs` takes it away only when the owner has switched that on, after the checks at its start |
| Loop Player, `samples.rs` | The sixteen counting voices, when they are missing | No. A file that exists is kept |
| X757 RECORD DESTINATION, `x-encode` | Nothing itself. OBS (Open Broadcaster Software) Studio writes the video file with its sound | Outside the Tap: the file belongs to OBS |
| X751 ISO RECORD, `x-replay` | Nothing itself. mxl-replay writes the cameras | Outside the Tap: the files belong to mxl-replay |

These read audio files, or change audio only in memory, and write no audio file:

- **Cart Library, Loop Player, Paging Router, A/V player**: they decode into memory or give the file to GStreamer. MATCH (loudness) is a gain
  at the time of play: a recipe.
- **SPROCKETS GAIN, equaliser, SCRATCH**: before the capture. **Film offset**: in memory.
- **Sample tracks** (`core/utils/samples`): fetched into memory.
- **COMS / Microcom talk history**: in memory, given to the page as a WAVE file.
- **FIR Filter**: reads an impulse response.
- **Command journal** (`host/src/journal.rs`), the SPROCKETS sidecars and the EBUCore sidecars of the asset catalogue
  (`utils/asset-catalogue/src/sidecar.rs`): text beside the audio file.
- **XTM pages**: no recorder. The downloads are settings, lists, drawings and edit lists. AudioAutomation keeps a take
  as control data, always as a new version.

## Open points

- **OBS and mxl-replay files** are not made read-only. Those programs may still have to finish or remove them.
- **The superuser** can write to a read-only file, and so can a person who gives the permission back.
  `GET /api/sprockets/asset?uuid=…&check=1` finds changed audio in one recording, and the scrubber
  ([utils/asset-ledger](../utils/asset-ledger/README.md), #154) in all of them. It only reads.

Before a file of a recording that is there already is deleted, moved or replaced, the asset catalogue is asked for a legal hold
(WBSps.ca-Site-building-tools #153, `utils/hold-gate`). The test of that crate lists every source file that deletes or renames.

When you add a writer of audio files, make a new file, name the source by its UUID (Universally Unique Identifier), and
add a line here.
