# wbs-broadcast-log

The log of a service for one broadcast day: what is planned, in order, and room for what was aired
([WBSps.ca-Site-building-tools#166](https://github.com/WardBeckSystems/WBSps.ca-Site-building-tools/issues/166)).

This crate has the record and its checks. It opens no file, finds no recording, plays nothing and makes no plan. Nothing
in the running Tap uses it yet.

## The record

One JSON (JavaScript Object Notation) text for each service and day.
[tests/records/version-1.json](tests/records/version-1.json) is a full example.

| Field | What it is |
|---|---|
| `schema` | `wbs-broadcast-log/1` |
| `service` | the station or the channel |
| `broadcast_date` | the date on which the broadcast day starts, `YYYY-MM-DD` |
| `day_start` | optional: the local time at which it starts, such as `06:00:00` |
| `time_zone` | optional: a name such as `America/Toronto`, kept for the program that needs it |
| `origin` | optional: `music`, `traffic`, `newsroom` or `manual` |
| `source_system`, `source_layout`, `source_file`, `source_sha256`, `imported_at` | optional: where an imported log comes from |
| `lines` | the planned lines, in order |
| `as_run` | optional: what was aired |

| Field of a line | What it is |
|---|---|
| `line_identifier` | a UUID (Universally Unique Identifier), made when the line is made |
| `position` | the order; the numbers go up from 1. **The order rules, not the time** |
| `kind` | `asset`, `traffic_break`, `voice_track_place`, `note`, `command` (kept and shown, never run), or `unknown` |
| `scheduled_start` | optional: local time, `00:00:00` to `47:59:59` |
| `start_rule`, `transition` | optional: `follow` or `at_time`; `play`, `segue` or `stop` |
| `scheduled_length_seconds` | optional |
| `house_number` | the number in the playout system, as text: `012345` is not `12345` |
| `asset`, `resolution` | the UUID of the recording, and `resolved`, `not_found` or `more_than_one`. No `resolution`: nobody looked yet |
| `return_identifier`, `event_identifier`, `advertising_identifier`, `recording_code` | optional; the first goes back to the source untouched |
| `title`, `artist` | optional, for people. They never find a recording |
| `marker_overrides` | optional: `sample_rate` and `markers` of [`utils/cue-markers`](../cue-markers/README.md), for this place only |
| `source_line_number`, `source_line` | the line of the source, unchanged; the first is 1 |
| `problem` | why an `unknown` line could not be read |

A `voice_track_place` has no `asset` until a recording fills it.

| Field of an as-run result | What it is |
|---|---|
| `line_identifier` | the planned line; absent for an item that was not planned |
| `asset` | the recording that was played |
| `status` | `completed`, `cut_short` or `not_played` |
| `started_at` | date, time and distance from UTC (Coordinated Universal Time) |
| `played_samples`, `sample_rate` | optional: the length that was played |
| `reason` | optional |

A result never changes a planned line. Whether each line has its result is for the as-run log to say (#169); that it was
not changed later is for the audit ledger.

**Versions.** An older program refuses a higher number. New fields can come with the same number; a program that does not
know them keeps them and writes them again.

## Midnight

A broadcast day can end after midnight. Two ways to write that are read, and both can be in one log:

- `25:10:00` is 01:10:00 on the next date;
- with `day_start` at `06:00:00`, `01:10:00` is on the next date too.

`BroadcastLog::local_start` gives the date and the time. Without `day_start`, `00:05:00` after `23:50:00` is not guessed to be
the next date: `starts_that_go_back` gives the position of that line, for a person to look at. No time is converted: on the
two days when the clocks change, an hour is missing or comes twice, and the order of the lines still holds.

## Where it will be used

- **`apps/broadcast-log`** (step L5 of #166, it does not exist yet): the import page and the store for each day.
- **The cart rack (M748L Cart Library)**: a short log that plays by itself (R5 of #165).
- **The as-run log** (#169): `as_run`, and the file that goes back to the scheduler.
- **The newsroom** (#167): the lines of a running order.

## Test

```sh
cargo test -p wbs-broadcast-log
```
