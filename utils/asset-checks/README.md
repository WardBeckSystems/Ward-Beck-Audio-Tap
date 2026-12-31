<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# wbs-asset-checks

The gate checks of an import: a file with one of these faults goes to the quarantine of its store, with the reason in its
record. What only needs a look is a warning: the file goes in, and its record has the words in `warnings` ([WBSps.ca-Site-building-tools #145](https://github.com/WardBeckSystems/WBSps.ca-Site-building-tools/issues/145)).
[`utils/ingest`](../ingest/README.md) copies the file and reads its headers; [`apps/import`](../../apps/import) puts
`Checks` in its gates.

| Check | A file is rejected when |
|---|---|
| Sample rate | it is not in the list of `Limits`; the iXML chunk says another rate than the format chunk |
| Start time | it is after the end of the day; bext and iXML say different times; it is counted at another rate than the audio runs at |
| Frame rate | it does not exist; it drops frame numbers and is not 30 frames per second or a multiple (or 1000 / 1001 of it) |
| Clock | SPROCKETS noted that it lost the network time during the take, or that it followed the network time and was too far off |
| Recorded timecode | a track that is named as timecode (`LTC`, `TC`, `TIMECODE`, `TIME CODE`, `SMPTE` in its name or function) has a jump: its labels do not go on by as many frames as there is audio between two words |
| Channel layout | nothing says what a channel is, in a file with more than two; the loudspeakers or the tracks do not fit the channels; two tracks are on one channel |

| Warning | The file goes in, and its record says |
|---|---|
| Clock | the recorder followed no network time when the take started (a Tap with no time synchronisation); an offset of such a clock |
| Recorded timecode | it could not be read for some frames and goes on in step after them; single words were read wrong; a track is named as timecode and has none |

**Why a recorder with no network time only warns** (decided 2026-12-31): a Tap that has no time synchronisation says so in
every take, and a rejection would send all that it records to the quarantine. The file hides nothing. A clock that was wrong
while the network time was there is another matter: the take has a time that moved under it, and it is rejected.

A value that the file does not have is not a fault. The one exception is the layout of more than two channels. A number that
is no number is a fault.

## The limits

`Limits::default` in `src/lib.rs` is the one place for them.

| Limit | Default |
|---|---|
| `sample_rates` | 32, 44.1, 48, 88.2, 96, 176.4 and 192 kHz. Empty: any |
| `clock_offset_seconds` | 0.020: half a frame at 25 frames per second |
| `needs_synchronized_clock` | true. False: the clock gives no fault and no warning |
| `reads_recorded_timecode` | true. False: no track is read |
| `channels_without_layout` | 2: one channel is mono and two are stereo |

## What is not found

- A clock that drifted, when nothing in the file says so and no track carries timecode. The audio is read only where a track
  is named as timecode.
- A recorded timecode on a track whose name does not say so, and timecode that runs backwards (the reader reads forwards).
- A gap or an overlap between two files. No header says that one file goes on where another one ends.
- Changes of the clock after the first 8192 characters of the list of changes: the record keeps no more of a text.

## An override

A person can take a rejected file in: `Store::release` in `utils/ingest`, `{"action": "override"}` on
[`/api/import`](../../docs/HTTP-API.md). The record then has the time, the name, the words and the reasons in `overrides`.
The asset ledger gets an `override` entry with the code `gate-checks` (apps/import, `follow.rs`), with no name and no reason
in it: a record beside a file can be edited, a line of the ledger cannot without a sign.

## The recorded timecode

`src/recorded_timecode.rs` reads LTC (Linear Timecode) with the reader of the timecode readers of the Tap
(`wbs_generators::ltc::Decoder`). The rate of the labels is learned from the words (24, 25, 30, 50, 60 or 100 in a second;
labels that are dropped at the start of a minute are followed). Midnight is no jump. Over a long unreadable stretch one frame
in a thousand may be off, because the source of the timecode and the recorder need not have the same clock.

## Tests

`cargo test -p wbs-asset-checks`. Each fault has a file that goes through a real store. The takes with timecode are made with
the generator of the Tap: one with a jump of ten seconds, and takes over midnight, over a minute with dropped labels and with a
second of silence.
