<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# wbs-asset-checks

The gate checks of an import: a file with one of these faults goes to the quarantine of its store, with the reason in its
record ([WBSps.ca-Site-building-tools #145](https://github.com/WardBeckSystems/WBSps.ca-Site-building-tools/issues/145)).
[`utils/ingest`](../ingest/README.md) copies the file and reads its headers; [`apps/import`](../../apps/import) puts
`Checks` in its gates.

| Check | A file is rejected when |
|---|---|
| Sample rate | it is not in the list of `Limits`; the iXML chunk says another rate than the format chunk |
| Start time | it is after the end of the day; bext and iXML say different times; it is counted at another rate than the audio runs at |
| Frame rate | it does not exist; it drops frame numbers and is not 30 frames per second or a multiple (or 1000 / 1001 of it) |
| Clock | SPROCKETS noted that it did not follow the network time, at the start or later, or that it was too far off |
| Channel layout | nothing says what a channel is, in a file with more than two; the loudspeakers or the tracks do not fit the channels; two tracks are on one channel |

A value that the file does not have is not a fault. The one exception is the layout of more than two channels. A number that
is no number is a fault.

## The limits

`Limits::default` in `src/lib.rs` is the one place for them.

| Limit | Default |
|---|---|
| `sample_rates` | 32, 44.1, 48, 88.2, 96, 176.4 and 192 kHz. Empty: any |
| `clock_offset_seconds` | 0.020: half a frame at 25 frames per second |
| `needs_synchronized_clock` | true |
| `channels_without_layout` | 2: one channel is mono and two are stereo |

## What is not found

- A clock that drifted, when nothing in the file says so. Only the headers are looked at, not the audio.
- A break in a timecode signal (LTC, Linear Timecode) that is recorded on a channel. The reader is in the plugin of LTC,
  and a library may not depend on a plugin.
- A gap or an overlap between two files. No header says that one file goes on where another one ends.
- Changes of the clock after the first 8192 characters of the list of changes: the record keeps no more of a text.

## An override

A person can take a rejected file in: `Store::release` in `utils/ingest`, `{"action": "override"}` on
[`/api/import`](../../docs/HTTP-API.md). The record then has the time, the name, the words and the reasons in `overrides`.

## Tests

`cargo test -p wbs-asset-checks`. Each fault has a file that goes through a real store.
