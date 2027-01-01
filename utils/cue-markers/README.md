# wbs-cue-markers

The cue markers of a recording: where it starts and ends, where the voice begins and has ended, the hook, and where the
next item starts ([WBSps.ca-Site-building-tools#165](https://github.com/WardBeckSystems/WBSps.ca-Site-building-tools/issues/165)).

This crate has the record and its checks. It opens no file and plays nothing. The as-run plugin keeps the markers in the
asset catalogue and sends them to the cart rack with a short log ([HTTP API](../../docs/HTTP-API.md#as-run-log-apias-run)).

## The record

JSON (JavaScript Object Notation). [tests/records/version-1.json](tests/records/version-1.json) is an example.

| Field | What it is |
|---|---|
| `schema` | `wbs-cue-markers/1` |
| `asset` | the UUID (Universally Unique Identifier) of the recording |
| `sample_rate` | the rate that the positions count at: that of the file |
| `markers` | an object with the markers that are set, by name |

| Field of a marker | What it is |
|---|---|
| `sample` | the position; the first sample of the file is 0 |
| `set_by` | `kind` (`person`, `tool` or `file`) and `name` |
| `accepted_by` | the person who accepted it; absent when nobody did |

| Marker | Meaning |
|---|---|
| `audio_start`, `audio_end` | the first and the last sample to play |
| `intro_start`, `intro_end` | the time to talk; the voice begins at `intro_end` |
| `hook_start`, `hook_end` | the part to use in a promotion |
| `outro_start` | the voice has ended: talking is safe again |
| `segue_start`, `segue_end` | the next item starts; the overlap is over |
| `fade_up_end`, `fade_down_start` | full level is reached; the fade out begins |
| `end_of_message` | the content is over; it starts nothing by itself |

All are optional. One that nobody set is absent, never guessed. A tool or a file can propose a marker:
`Marker::is_accepted` tells whether a person set it or accepted it. What a player does with a proposal is for the player
to say.

**Versions.** An older program refuses a higher number. New fields and new markers can come with the same number; a
program that does not know them keeps them and writes them again.

## What is refused

- `audio_start` ≤ `intro_start` ≤ `intro_end`; `hook_start` ≤ `hook_end`; `audio_start` ≤ `segue_start` ≤ `segue_end` ≤
  `audio_end`; `audio_start` ≤ `fade_up_end`; `fade_down_start` ≤ `audio_end`. Markers that are absent are passed over.
- A marker that does not say who or what set it.
- With `check_against`: another sample rate than the recording has, and a marker after its end.

## Another sample rate

`Markers::at_rate` gives the positions for a player that runs at another rate. The part of a sample is dropped, not
rounded: a position is less than one sample early, the order stays, and the last sample stays inside the converted
sound. The record itself always keeps the positions of the file.

## In the asset catalogue

The catalogue keeps each marker as one value of its data type `parts` (EBUCore, European Broadcasting Union metadata):
`CueMarkers::to_parts` makes the values and `CueMarkers::from_parts` reads them.

```json
{"position": {"sample": 9600480, "sample_rate": 48000}, "name": "segue_start",
 "type": {"label": "cue marker", "namespace": "local:wbs-cue-markers"},
 "definition": "set by tool: level finder; accepted by a person"}
```

**The name of a person is not kept there.** The catalogue lets a name leave only when its person agreed, and a part has
no place for that. A marker that comes back says `a person`; what set it (`person`, `tool`, `file`) and whether a person
accepted it stay. `POST /api/as-run {"action": "markers", "record": {…}}` keeps a record in place of the one before, and
`GET /api/as-run?markers=<uuid>` gives it.

## Where it is used

- **The cart rack (M748L Cart Library)**: its log player starts each item on the sample of `segue_start` of the one
  before, plays from `audio_start` to `audio_end`, and follows the two fade markers (steps R2 and R5 of #165). Only a
  marker that a person set or accepted goes to it.
- **The asset catalogue**: as above (R4).
- **`utils/broadcast-log`**: markers for one place in a log. They come before those of the catalogue.

Not built: the timers of the `cart` chunk at import (R3; the text of AES46 could not be opened), a page to set markers
by hand, and the carousel (R6, R7).

## Test

```sh
cargo test -p wbs-cue-markers
```
