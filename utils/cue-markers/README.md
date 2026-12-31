# wbs-cue-markers

The cue markers of a recording: where it starts and ends, where the voice begins and has ended, the hook, and where the
next item starts ([WBSps.ca-Site-building-tools#165](https://github.com/WardBeckSystems/WBSps.ca-Site-building-tools/issues/165)).

This crate has the record and its checks. It opens no file and plays nothing. Nothing in the running Tap uses it yet.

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

## Where it will be used

- **The cart rack (M748L Cart Library)**: a start on an exact sample, ramps and follow-on (step R2 of #165).
- **The import of files**: the timers of the `cart` chunk become markers set by a `file` (R3).
- **The asset catalogue**: the place where the markers are kept, as EBUCore (European Broadcasting Union metadata) parts
  (R4).
- **`utils/broadcast-log`**: markers for one place in a log.
- **A page to set markers by hand**, and later the carousel (R6, R7).

## Test

```sh
cargo test -p wbs-cue-markers
```
