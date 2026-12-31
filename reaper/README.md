# The audio file formats of the Tap
# Recordings of the Tap in REAPER

Two actions for REAPER, a DAW (Digital Audio Workstation). They insert a SPROCKETS recording by its UUID (Universally
Unique Identifier), keep the UUID in the take, and find the file again after it was renamed or moved
(WBSps.ca-Site-building-tools #156).

**Not yet tried in REAPER.** The test uses a stand-in for it.

| File | What it is |
|---|---|
| `wbs_insert_recording.lua` | Action: insert a recording at the cursor or at its original time |
| `wbs_resolve_recordings.lua` | Action: find the recordings of the selected items again |
| `spotting_reaper.lua` | The calls to REAPER |
| `spotting_logic.lua` | The decisions, without REAPER |
| `test/` | The test |

## What it needs

- REAPER 7 (its Lua is 5.4). Other versions are not tested.
- No extension. ReaScript cannot use the network, so the scripts start `curl`: a part of Windows 10 and later and of
  macOS; on Linux, the package `curl`. If REAPER's own call `ExecProcess` cannot start it, Lua's `io.popen` does.
- The Audio Tap on the same computer, with the route `/api/sprockets/asset` (#139). The Tap gives paths of its own
  computer. For a Tap on another port, set `WBS_PORT` before REAPER starts.

The scripts only read (`GET`). They do not write to a recording. REAPER itself can put a peak file (`.reapeaks`) beside it:
the setting is in Preferences > General > Paths.

## Install

1. In REAPER, open Actions > Show action list.
2. Select New action > Load ReaScript.
3. Select `wbs_insert_recording.lua` and `wbs_resolve_recordings.lua` in this folder. Keep the four files together.

## Try it

Use an empty project and a recording that you can move.

1. Record a few seconds with SPROCKETS and stop.
2. Run **wbs_insert_recording**. The UUID of the newest finished recording is filled in. For another one, take its
   `uuid` from `GET /api/sprockets` or from the `.wav.json` file beside the recording. Click OK. The item is at the
   cursor, on the selected track (with none selected, on a new track). Play it.
3. In Project Settings, set the project start time a little before the recording, in UTC (Coordinated Universal Time),
   not in local time. Run the action again with `original` as the place. The ruler at the start of the item must show the
   UTC time of the recording.
4. Undo one time. Only the last item must go.
5. Split an item, trim it, and save the project. Close it.
6. Rename the file, or move it to another folder inside the BIN of SPROCKETS. Open the project. REAPER says that the
   file is missing.
7. Select the items and run **wbs_resolve_recordings**. It must say `moved`, and the items must play with their
   position, trim and fades.
8. Drag a recording from the file manager into REAPER, select the item and run **wbs_resolve_recordings**. It must say
   that the UUID is now kept in the take.
9. Set the project to 44.1 kHz and play. The pitch and the length must stay: REAPER converts the sample rate as it plays.

## What it does with each take

| The Tap and the take | Result |
|---|---|
| The take plays a file of its recording | `in place` |
| Its file is gone, or is now another recording, and the Tap has the recording elsewhere | The take plays the new file |
| It plays a file outside the folders of the Tap, for example a copy in the project folder | No change |
| It is reversed or a section, and the file has moved | No change; the new path is shown |
| No file has the same `audio_sha256` as the one inserted | No change |
| The recording is not finished | Not inserted. Stop it, or make a repaired copy |
| The original time is before the project start, or the file has no time | Not inserted at that time. Nothing is guessed |

The project file keeps two texts in each take: `P_EXT:WBS_ASSET_UUID` and `P_EXT:WBS_ASSET_SHA256`. A new file that
REAPER makes from an item (glue, render) is not the recording, and need not have them.

An existing track keeps its number of channels: for a recording with more tracks, set it in the track's routing.

## Test

`python3 reaper/test/run.py`: starts neither REAPER nor a Tap. It needs `curl` and Lua 5.4, or only the library `liblua5.4`.
