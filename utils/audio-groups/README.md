# wbs-audio-groups

The map of the audio groups in one wide flow of up to 16 channels: which channels are the main programme, which are the
described video, in which language, and for which loudspeakers
([WBSps.ca-Site-building-tools#168](https://github.com/WardBeckSystems/WBSps.ca-Site-building-tools/issues/168)).

This crate has the record and its checks. It opens no file and touches no sound.

## What uses it

| Where | What it does with a map |
|---|---|
| The M445 changeover (`apps/changeover`, `POST /api/changeover {"groups": <record> \| null}`) | Judges each group of PRIMARY and SECONDARY by itself. The groups with the content `PRM` decide whether a source is faulty; a map without one: each group but `MOS`. A dead main programme is found while the description still sounds, and a silent description takes nothing. A group that the flow does not have is lost. `GET` shows each group of each source: `sources.<side>.groups: [{name, first_channel, channel_count, decides, faults}]`. One map is for both sources. With no map the flow is judged as one, as before |
| The players of finished recordings (`apps/recording-player`, `{"action": "load_groups", …}`) | Loads each group of one recording into a player of its own, with the tracks of the group: each group is at its own flow `wbs-recording-<n>`. `AudioGroups::outputs` makes the plan |

`AudioGroups::outputs(first_output, output_count, output_channels, only)` gives each group its own output, in the order of
the map, with the tracks for it. Nothing is mixed down: a group that is wider than an output has none, and the reason says
so. A group that is silent on purpose (`MOS`) has none.

Not built: a map that is read from a file or from the asset catalogue by itself (a person or a program gives the record),
a mix down of a wide group, and immersive sound (the layouts `514`, `714`, `IAB`, `ADSS` are carried and named only).

## The record

JSON (JavaScript Object Notation). [tests/records/version-1.json](tests/records/version-1.json) is a full example.

| Field | What it is |
|---|---|
| `schema` | `wbs-audio-groups/1` |
| `channel_count` | the channels of the flow, 1 to 16 |
| `groups` | the groups |

| Field of a group | What it is |
|---|---|
| `content` | table below |
| `layout` | `M`, `DM`, `ST`, `LtRt`, `51`, `71`, `222`, `U01` to `U64` (SMPTE ST 2110-30); `514`, `714`, `IAB`, `ADSS` (SMPTE ST 377-42) |
| `language` | a tag such as `en-CA` |
| `use` | optional: `FCMP` finished, `ICMP` needs mixing, `SMPL` simple version, `SING` one element |
| `first_channel`, `channel_count` | the place in the flow; the first channel is 1 |
| `note` | tells two groups with the same name apart |

| `content` (SMPTE ST 377-41) | Meaning |
|---|---|
| `PRM` | the main programme: dialogue, music and effects together |
| `DV` | the main programme **mixed with** the description |
| `VI` | the describing voice **alone** |
| `SAP` | the main programme with a voice-over, usually another language |
| `HI` | louder dialogue, for people who are hard of hearing |
| `DX`, `MX`, `FX`, `FFX`, `ME` | dialogue, music, effects, filled effects, music and effects |
| `VO`, `PNAR`, `LCM` | voice-over, narration, live commentary |
| `MOS` | silence on purpose |
| `x-…` | a private word, 1 to 4 letters or digits |

SMPTE (Society of Motion Picture and Television Engineers) is the source of the words. ST 377-41 and ST 377-42 have more of them; a
word that is not here is refused by name.

**Written short**, for lists and labels: `PRM.51.en-CA`, `DV.ST.en-CA`, `ME.51` (`Group::short_name`).

**Versions.** An older program refuses a higher number. New fields can come with the same number; a program that does not
know them keeps them and writes them again.

## What is refused, with the reason

- A channel that is in two groups, and a channel that is in none. An unused channel is declared: `MOS`, such as `MOS.U02`.
- A group that goes past the last channel, and a number of channels that is not that of the layout. `222` has 24 channels,
  so it never fits. `IAB` does not say its number, so the map does.
- No language for a content that is words by its meaning (`DV`, `VI`, `SAP`, `HI`, `DX`, `VO`, `PNAR`, `LCM`); `und` is the
  tag for a language that is not known.
- A `use` that ST 377-41 (table 4) does not have for the content.
- Two groups with the same short name and no note that tells them apart.

A map is declared. It is never guessed from the number of channels or from the name of a file.

## For the outputs

- `AudioGroups::channel_order` gives the text for the stream description, such as `SMPTE2110.(51,ST,ST)`. A layout that
  ST 2110-30 has no word for is an undefined group (`U10`). The text cannot say which stereo group is the description.
- `Content::stream_purpose` gives the values for a European transport stream (ETSI (European Telecommunications Standards
  Institute) EN 300 468, table J.3). Where several audio types are valid it gives them all. The North American way is not here.

## Where it will be used

These are the steps of #168 that follow:

- **The transport stream output**, `utils/transport-stream` and `apps/transport-stream-sender`: the purpose of each stream (T2).
- **AES67**, `apps/aes67`: `channel-order` in the stream descriptions (T3).
- **The A/V player**, `apps/x-player`: it keeps all channels of a file, and their map (T4).
- **The changeover (M445)**, `apps/changeover`: `PRM` decides, the others give an alarm (T7).

## Test

```sh
cargo test -p wbs-audio-groups
```
