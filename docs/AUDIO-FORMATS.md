# The audio file formats of the Tap

Rule (WBSps.ca-Site-building-tools #143): an archive stays readable without this program. So SPROCKETS writes Broadcast
WAVE, RF64 above 4 GB, and FLAC (Free Lossless Audio Codec) copies.

[AUDIO-FILE-WRITERS.md](AUDIO-FILE-WRITERS.md) has the rule for what may write to a file, and
[METADATA-IN-FILES.md](METADATA-IN-FILES.md) what metadata each file carries.

## Written

| Part | Format |
|---|---|
| SPROCKETS, `broadcast_wave.rs` | Broadcast WAVE: 24-bit PCM (Pulse-Code Modulation), 48 kHz, 1 to 64 tracks, with `bext` and `iXML`. Above 4 GB: RF64, the same chunks |
| SPROCKETS, `derive.rs` | The same, for exports and repaired copies |
| SPROCKETS, `flac_copy.rs` | FLAC, 16 or 24 bits, up to 8 tracks a file |
| COMS / Microcom talk history, `history.ts` | A short WAVE file in memory, for the page |

## Read

| Part | Reads | RF64 and BW64 |
|---|---|---|
| SPROCKETS, `identity.rs` and `derive.rs` | Its own WAVE files; the identity of a FLAC copy | Yes |
| Cart Library, Loop Player and Paging Router | WAVE, AIFF (Audio Interchange File Format), FLAC, MP3 (MPEG-1 Audio Layer III), AAC (Advanced Audio Coding), ALAC (Apple Lossless Audio Codec), Ogg Vorbis, with symphonia | Yes, with `core/utils/wave` (`wbs-wave`). symphonia 0.5 reads neither, and no more than 26 channels |
| FIR Filter, `wav.rs` | WAVE, PCM and float | Yes |
| A/V player, `media.rs` | What GStreamer reads. 16 tracks or more in an ordinary WAVE file: no sound | Yes, at 48 kHz, with `wbs-wave` (tracks 1 and 2) |
| Transport stream receiver, `decode.rs` | The WAVE stream of its own ffmpeg child, from a pipe | Not needed |
| MOS (Media Object Server protocol), `transfer.rs` | Copies the bytes and reads no format | Not needed |
| Bit set generator, `bit-set-panel.ts` | What the browser decodes | Depends on the browser |

## Above 4 GB: RF64

The sizes in a WAVE file are 32-bit numbers. A SPROCKETS file is at most ten minutes and one second, so it passes 4 GB
from 50 armed tracks.

- Every file starts as an ordinary WAVE file with an empty chunk (`JUNK`, 28 bytes). When the file passes 4 GB, that place
  becomes the chunk `ds64` with the 64-bit sizes, and `RIFF` becomes `RF64`. The audio does not move and is not read again.
- The sizes are corrected each second, before and after the change. A crash loses at most the last second of the *sizes*;
  the audio is there, and `make: "repair"` gives a copy with all of it.
- The checksum is of the audio only, so it is the same in WAVE, RF64 and FLAC.
- Recordings above 4 GB from before this have a header that says 4 GB. The Tap still opens them to their end. An
  export makes a correct RF64 file of them.

**Why RF64 and not BW64.** BW64 (ITU-R BS.2088) is the newer name of the same layout. Tried on 2026-12-31: ffmpeg 6.1 opens
both; libsndfile 1.2.2 opens RF64 and refuses BW64. GStreamer 1.24.2 refuses BW64, and plays only the first 2 GB of an RF64
file. BW64 is the form that ITU-R defines for a file with an
Audio Definition Model (chunks `axml` and `chna`). Such a file is a new linked file, so it can be BW64 (#179). A capture
has no such chunks, and the readers here pass over them.

## FLAC copies

`POST /api/sprockets/asset {"uuid": …, "make": "flac"}`. FLAC has at most 8 channels, so a wider recording becomes a set of
files. Each names the recording by its UUID (Universally Unique Identifier). Each is decoded and compared before it is given.

| Library | Licence | Use |
|---|---|---|
| flac-codec 1.3 (with bitstream-io, md5, no_std_io2) | MIT or Apache-2.0 | Writes FLAC. New: the Tap had no FLAC encoder |
| symphonia-core and symphonia-bundle-flac 0.5 | MPL-2.0 (Mozilla Public License) | Read it back. In the Tap already, for the players |

## Edits

| Form | Today |
|---|---|
| `.edl.jsonl`, an edit decision list in JSON (JavaScript Object Notation) lines | The master form of the AUTOMATION editor, and the command journal of the Tap. The journal names each audio file by its UUID |
| OpenTimelineIO (`.otio`) | AUTOMATION exports the markers on an empty track. It has no clip and names no audio file |
| CSV (comma-separated values), MIDI (Musical Instrument Digital Interface), text | AUTOMATION exports them |
| AAF (Advanced Authoring Format) | Not written and not read |

**Proposed, not built:**

1. In the OpenTimelineIO export, one clip for each audio file of the take, with its name and UUID, from the `audio` lines
   of the journal and the time in the `bext` chunk. Then another editor opens a take with its sound in place.
2. No AAF. It is a binary container that needs a large library, and the programs that need it can convert from
   OpenTimelineIO. Look at it again when a customer asks.
3. The export of the catalogue belongs to the catalogue schema (#140) and EBUCore (#170).
