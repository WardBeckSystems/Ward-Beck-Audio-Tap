# The as-run log

What was really played, when, from which recording, on which output and for how long
(WardBeckSystems/WBSps.ca-Site-building-tools#169). `apps/as-run` has the routes
([HTTP API](../../docs/HTTP-API.md#as-run-log-apias-run)). It has no prices and makes no bills.

## From the player to the disk

1. A player tells what it does with `wbs_as_run::Airing` (Module-Core, `utils/as-run`), in its audio pass. The call takes no
   memory, opens no file and never waits.
2. The note goes into a queue of 512. **When it is full, the note is lost, and counted**: the log gets an entry `lost` with the
   number, the program log a warning, and every answer of the routes shows it.
3. The writer, one thread in each process that has a player, takes the notes and writes them into the chain in the folder
   `as-run-log` beside the log. The chain is that of the [asset ledger](../asset-ledger/README.md), with what it protects against
   and what it does not.

| Player | One airing is | Its time comes from |
|---|---|---|
| `carts` | one play of a cart | the sample of the media clock that it starts on |
| `loops` | one row of a PL800, because a row is one file | the same |
| `avplayer` | one file on the deck or in the loop player | the clock of the computer, at the frame |

## The entries

`started`, then one of `ended` (to its end), `stopped` (nothing took its place), `cut` (something did, or it began again) and
`program_stopped`. `failed`: it was to be played and could not be. The entry of the end says everything again, so it stands alone
when that of the start was lost. A start without an end is shown as `is_open`.

The recording is its UUID (Universally Unique Identifier) when the file has one. Else its checksum follows in an entry `identified`,
read at 20 megabytes in a second at most. A file that changed since the player loaded it is only named, with the reason. The name is
that in the library of the player, never a whole path; a file name can hold the name of a person, and it stays on this computer.

A file that moved keeps its identity. When a player found it outside its library, the log has its name without the folders and its
UUID. When it is not found, the log has its address `urn:uuid:…` as the name, and the same UUID.

An item that loops is one airing. Stopped after it was played to its end at least once, it is `completed`, with the reason.

## Beside a planned log

`compare` takes a log of [broadcast-log](../broadcast-log), which also reads the text of a traffic system, and gives it back with its
`as_run` filled. An airing belongs to a line with the same UUID, or else when its house number is exactly the name of the file
without its ending, and when it started within the tolerance (30 minutes). For an item that comes more than once, the order stays.
A title never finds anything. Lines and airings without a partner stay visible. A broadcast day can start at 05:00 and end after
midnight. The times of the log are taken on the clock of this computer.

## The recordings of a day log

`resolve` finds the recording of each line that plays one. The house number of the line must be all of an identifier of exactly
one asset of the [asset catalogue](../asset-catalogue/README.md): `000100` does not find `100`. No asset, or more than one: the line
stays in the log with `not_found` or `more_than_one`, and its position is in the answer. A title never finds anything. The log is
ready when every line that plays has one asset and every line was read. No real export of a scheduler was tried.

## To the catalogue

`hand_over_plan` gives each resolved line to the data type `planning` of its asset, once: its date and time on the clock of this
computer with the distance from UTC (Coordinated Universal Time), its planned length, the service of the log, and the channel when
the outputs of that service declare one. The catalogue then puts the plan of an asset beside its publication history
(`GET /api/catalogue?reconcile=<uuid>`). This part asks the catalogue by its route.

`hand_over` gives each finished airing to the publication history of the [asset catalogue](../asset-catalogue/README.md), once, by its public
function. Only outputs that somebody declared as a service are publications.

## The cue markers and the log of the cart rack

`keep_markers` and `markers_of` keep the [cue markers](../cue-markers/README.md) of a recording in the catalogue, as values of `parts`.
`cart_log` puts a short part of a planned log into the form that the cart rack plays: for each line the address `urn:uuid:…` of its
recording, its transition, and the markers that a person set or accepted. Markers in the line itself come before those of the
catalogue. What only a tool or a file proposed is not sent, and is named.

## Limits

- An airing on the border of two days can belong to a line of both: a comparison sees one day.
- Each entry waits for the disk. When the Tap stops, it waits 2 seconds at most for the last ends; on a slow disk with many
  players on air, some can be missing, and those airings stay without an end.
- A day is found by reading the whole log.
- The notes of a player that ends without a word (a crash) are lost with it: at most 0.1 seconds of them.
