# wbs-virtual-clips

A virtual clip is a record of pointers into recordings: which recording, from which sample to which, with what gain,
fades, crossfades and gaps, and in what order. No audio is copied
([WBSps.ca-Site-building-tools#160](https://github.com/WardBeckSystems/WBSps.ca-Site-building-tools/issues/160)).

This crate has the record, its checks and a renderer. It opens no file and knows no path. The delivery
packages use it ([utils/delivery-package](../delivery-package/README.md)).

## The record

JSON (JavaScript Object Notation). [tests/records/version-1.json](tests/records/version-1.json) is a full example.

| Field | What it is |
|---|---|
| `schema` | `wbs-virtual-clip/1` |
| `uuid` | the UUID (Universally Unique Identifier) of the clip |
| `name` | optional |
| `sample_rate` | the rate of the clip |
| `timecode_origin_samples` | optional: the timecode of the first sample, in samples since midnight |
| `pieces` | one or more, in the order they are heard |

| Field of a piece | What it is |
|---|---|
| `source` | `kind` (`asset` or `clip`), `uuid`, `sample_rate` (the rate that the positions count at), and for an asset optionally `audio_sha256`, its checksum when the piece was made |
| `first_sample`, `last_sample` | both are heard; the first sample of a source is 0. SPROCKETS says `end_sample`: that is `last_sample + 1` |
| `tracks` | for each track of the clip, the track of the source; the first is 1, `null` is silence |
| `gain_decibels` | optional, -120 to 40 |
| `fade_in`, `fade_out` | optional: `samples` and `shape` |
| `gap_before_samples` | optional: silence before the piece |
| `crossfade_before` | optional: `samples` and `shape`; the end of the piece before sounds together with the start of this one |

The shapes are `linear`, `equal_power` and `raised_cosine`. In a crossfade the levels of `linear` and `raised_cosine` sum
to one (for the same sound on both sides), and the powers of `equal_power` do (for different sounds).

- **Not given is absent.** A written record has only the fields that someone set.
- **Unknown fields are kept** at each level and written again, after the known ones, by name.
- **The version** goes up only when an older program would play the record wrongly. A record with a newer version is
  refused. So is an unknown shape or kind of source.
- **A nested clip is used as it is now.** A change of the inner clip is heard in the outer one.

## What is refused

A missing source; a source with another checksum, or another rate than when the piece was made; a source with another
rate than the clip (nothing is converted); a piece that goes past the end of its source; a track that is not there; a
clip that is in itself; and what is over the limits in [src/lib.rs](src/lib.rs). The refusal names the clip, the piece
and the reason. When there is no checksum to compare, the plan says that the source is not proven unchanged.

## Use

```rust
let clip = Clip::read(&text)?;
let plan = Plan::make(&clip, &sources)?;                  // checks; can read files
let mut renderer = Renderer::new(plan, &sources, 480)?;   // opens the recordings
let frames = renderer.render(&mut block)?;                // no memory is taken
```

`sources` is the program's own [`Sources`](src/sources.rs): the facts of a recording, a clip by its UUID, and a reader
of samples. The samples are 64-bit floating point, in which 24-bit audio is exact; `write_24_bits` rounds them as SPROCKETS
does. The renderer calls the reader on its own thread. A player therefore runs the renderer on a reading thread ahead of
the audio thread, or gives a reader that answers from memory and says `NotReady`.

## Where it will be used

- **SPROCKETS, `rust/src/derive.rs`**: an export of a virtual clip. Its `Recipe` is a clip with one piece and linear
  fades, and this crate gives the same bytes.
- **The player of recordings** (it does not exist yet): `Renderer`, with `seek`.
- **AudioAutomation**: the clip list of the editor writes this record. Its decision list holds moves of controls, and
  stays another format.
- **The asset catalogue**: which recordings a clip uses is `Plan::assets`; a piece as an EBUCore (European Broadcasting
  Union metadata) part has its start from `first_sample` and its duration in samples.

## Test

```sh
cargo test -p wbs-virtual-clips
```
