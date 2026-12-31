# wbs-broadcast-log

The log of a service for one broadcast day: what is planned, in order, and room for what was aired
([WBSps.ca-Site-building-tools#166](https://github.com/WardBeckSystems/WBSps.ca-Site-building-tools/issues/166)).

This crate has the record, its checks, and a reader of text logs with fixed columns. It opens no file, finds no recording, plays nothing and makes no plan. The
as-run plugin (`apps/as-run`) reads logs with it.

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

## Reading a text log with fixed columns

```rust
let layout = Layout::read(RIVENDELL_STANDARD)?;
let header = BroadcastLog { day_start, ..BroadcastLog::new("Example Radio", "2026-12-31") };
let log = layout.read_log(&bytes, Encoding::Latin1, header, new_identifier)?;
```

What stands in which column is data, in [`layouts/`](layouts). A program can read a layout of its own.

| Layout | Used by, according to its documentation |
|---|---|
| [`rivendell-standard`](layouts/rivendell-standard.json) | PowerGold, RadioTraffic.com, Music 1 |
| [`rivendell-counterpoint`](layouts/rivendell-counterpoint.json) | CounterPoint, WideOrbit Traffic |

Both are written from Rivendell's own table of formats
([scheduler_formats.ods](https://github.com/ElvishArtisan/rivendell/blob/master/docs/misc/scheduler_formats.ods)). Rivendell
is under the GPL (GNU General Public License): only its documentation was used, and no code was copied. No real export file
was seen; the test logs are made up.

**Each line of the text is one line of the log.** One that does not fit the layout is `unknown`, with its number, its text and
the reason:

- a time that is not `HH:MM:SS`, or a blank start or length;
- a house number that is blank, or that is not one to six digits;
- text in a column that the layout does not have, or a control character: a sign of another layout, or of columns that moved;
- bytes that are not in the encoding. The importer says which encoding it is: UTF-8, or ISO 8859-1 (one byte for each letter).

`BREAK` as the number gives a `traffic_break`; `VOICETRACK` as the title gives a `voice_track_place`. The whole text is refused
only when it is empty or over a limit (4 MiB (mebibytes), 20 000 lines).

**What cannot be seen**: a last line that is cut inside its identifier looks complete. The documentation says that each line ends with
carriage return and line feed; a line feed alone, and a last line without either, are read too.

A layout is `schema` (`wbs-fixed-column-layout/1`), `name`, `columns` (`field`, `first_column` from 1, `width`, `needed`), `words`
(`field`, `word`, `kind`) and `most_house_number_digits`. A column counts characters.

## Where it will be used

- **`apps/as-run`**: `resolve` finds the recording of each line by its house number (steps L4 and L5 of #166),
  `hand_over_plan` gives the plan to the catalogue, `compare` puts it beside what was played. No log is stored: the
  caller keeps the record that comes back. There is no import page yet.
- **The cart rack (M748L Cart Library)**: `cart_log` gives it a short part of a log, which plays by itself (R5 of #165).
- **The as-run log** (#169): `as_run`, and the file that goes back to the scheduler.
- **The newsroom** (#167): the lines of a running order.

## Test

```sh
cargo test -p wbs-broadcast-log
```
