# wbs-delivery-package

Files for a receiver: rendered from recordings and virtual clips to a declared profile, measured, checked, and put into one
folder with a manifest and checksums
([WBSps.ca-Site-building-tools#159](https://github.com/WardBeckSystems/WBSps.ca-Site-building-tools/issues/159)). The routes
are in `apps/delivery` ([docs/HTTP-API.md](../../docs/HTTP-API.md)). Nothing is sent: a person takes the folder.

## What it promises

- **A failed check stops the delivery** and says why. All the files are checked, so every fault is told at once, with the
  measurements. No file stays.
- **The loudness is told, never corrected.** To change it, a person gives the clip a gain. A level over full scale is a fault.
- **An unfinished package is never taken for a finished one.** It is in `.wbs-delivery/<uuid>.unfinished` and has no manifest
  until its files passed. All files are read again before the folder gets its name, in one step and never over another package.
- **A recording is only read.** Its audio must have the checksum that it was closed with, before the work, and its file must
  be the same after it. A recording that is not finished is refused.
- **What nobody declared is not guessed**: the layout, the audio model, the timecode. A sample rate is not converted, and
  channels are not mixed.
- **Private things stay.** No path, no file name of a source, no name of a clip and no rights go into a package. A performer in
  an audio model is refused until `names_agreed` says that each of them agreed. The title, the roles and the texts of an audio
  model are the words of the person who asks: this program cannot see a name in them.

## A package

```text
Harbour at night/
  Harbour at night mix stereo.wav      Broadcast WAVE, 24 bits, read-only
  metadata.ebucore.xml                 only with metadata_of
  checksums.sha256                     sha256sum --check checksums.sha256
  manifest.json                        wbs-delivery-package/1
```

Each audio file has a bext chunk of version 2 with its loudness, an iXML chunk with its own UUID (Universally Unique
Identifier), its tracks and the checksum of its audio, and an ADM (Audio Definition Model) when one is declared. A file is under
4 gigabytes. When no timecode is declared, the start time in bext is zero, because the field has no other way; the manifest
says `null`.

The manifest has the whole profile with its documents, and for each file its checksums, layout, measurements, judgement and
the UUID and checksum of each source. `clip_had_this_checksum: false`: the clip does not say what the audio of its source was
when it was made.

## A request

| Field | What it is |
|---|---|
| `profile` | The name of a profile |
| `title` | The name of the package. It is in the files |
| `files` | 1 … 100, at least one of them a `programme` |
| `clips` | The records of the clips that are inside other clips |
| `metadata_of` | The UUID of the asset whose metadata goes along, with the data types of the profile |
| `accept_warnings` | true: takes a loudness that is off the target and in the tolerance of its document. The manifest says so |
| `names_agreed` | true: each performer in the audio models agreed to be named |

| Field of a file | What it is |
|---|---|
| `role` | What the file is, such as `mix`. It is in the file name |
| `kind` | `programme` (when not given): judged against the target. `stem`: measured and told, not judged, because the targets are for a programme |
| `layout` | `mono`, `stereo`, `5.1` … as in [utils/audio-profile](../audio-profile/README.md) |
| `asset` or `clip` | A whole recording by its UUID, or the record of a virtual clip ([utils/virtual-clips](../virtual-clips/README.md)) |
| `audio_model` | The declaration of [utils/audio-definition-model](../audio-definition-model/README.md). It has to declare every track |

## The profiles

[delivery-profiles.json](delivery-profiles.json) is data. Each value has its `document`, and says so when it is a choice of this
program. A value that the documents do not have is absent (`sample_rate`, `layouts`): the file keeps what its source has.
`WBS_DELIVERY_PROFILES` names a file to use in place of it. That file can have loudness `targets` of its own, in the form of
utils/audio-profile. An unknown field, a rights data type or a depth that is not 24 bits is refused.

| Profile | Rate | Layouts | Loudness | True peak |
|---|---|---|---|---|
| EBU R 128 exchange | 48 kHz | mono, stereo, 5.0, 5.1 | −23.0 ±0.2 LUFS (±1.0 with `accept_warnings`) | at most −1 dBTP |
| EBU R 128 s1 short-form exchange | 48 kHz | the same | the same target, and short-term at most −18 LUFS | at most −1 dBTP |
| ATSC A/85 short-form | not said | not said | −24 ±2 LKFS | at most −2 dBTP |

`confirmed_by_owner` is false in all three: compare them with the receiver first. ATSC A/85 was read in the edition of 2013; there is
one of July 2026 that was not read.

## What it does not do

No other container or depth, no file above 4 gigabytes, no upload, and no line in the asset ledger. That a receiver takes the
package is known only when the receiver says so.
