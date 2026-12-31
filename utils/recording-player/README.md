# wbs-recording-player

Plays finished recordings and virtual clips, to the sample. The Tap uses it in `apps/recording-player`
(`/api/recording-player`, [docs/HTTP-API.md](../../docs/HTTP-API.md)). It is the base for equal loudness at playback
([WBSps.ca-Site-building-tools#155](https://github.com/WardBeckSystems/WBSps.ca-Site-building-tools/issues/155)), the
comparison of takes ([#158](https://github.com/WardBeckSystems/WBSps.ca-Site-building-tools/issues/158)) and clips from
their pointers ([#160](https://github.com/WardBeckSystems/WBSps.ca-Site-building-tools/issues/160)). No page uses it yet.

## What it plays

- **A recording by its UUID** (Universally Unique Identifier), or **a virtual clip** by its record
  ([utils/virtual-clips](../virtual-clips/README.md)), whole or from a first to a last sample.
- WAVE, and RF64 and BW64 above 4 gigabytes, at 48000 samples a second.
- **Refused with a reason:** another sample rate, a file that is not finished (no checksum) or cut short, two files with one
  UUID and different audio, FLAC (Free Lossless Audio Codec), more tracks than channels when none is named.
- `check_audio` compares the audio with its checksum before it is played. That reads the whole file, so it is only done
  when it is asked, and the status says whether it was.
- A file is opened for reading only. Nothing here writes one.

## Threads

| Thread | Does |
|---|---|
| control (a request) | finds and opens the file, gives orders |
| reading, one for each player | reads and decodes 4 seconds ahead |
| audio | copies what is ready to the output. It opens no file, allocates and frees nothing, and only tries a lock |

- **Late audio is silence**, counted in `late_samples`. The clock goes on, so the right place follows and two players stay
  aligned. Old audio is never heard.
- **A seek** is silent until the new place is read (0.25 seconds of audio), then starts exactly there. That is not late.
- **A loop** turns without a gap, also when it is set while the player rolls.
- **A file that is changed or cut** while it is loaded is not read any more: silence, an `error`, and it must be loaded again.
  One that is removed or renamed plays on from the open file, and `file_moved` says so.
- When the audio thread itself was held up for more than 100 milliseconds, all players go on where they were, and `stalls` counts it.

## MATCH

The gain comes from the stored loudness profile ([utils/audio-profile](../audio-profile/README.md)): -23 LUFS (Loudness Units
relative to Full Scale), but never above a true peak of -1 dBTP (decibels relative to full scale, true peak). It is applied
at playback only, it is off at the start, and the status always shows it. Two players that are compared go to the loudness
that both can reach. Without a profile the recording plays as it is, with the state `not measured` and the reason. That also
goes for a clip of more than one piece and for chosen tracks that were not the ones measured. A part of a recording has the
gain of the whole.

## Tests

`cargo test -p wbs-recording-player` makes its files in a new temporary folder, in the form of SPROCKETS: a library does not
depend on a plugin. `cargo test -p ward-beck-audio-tap --test recording_player` plays files that the SPROCKETS writer made,
through the route and to real flows. There one test writes 4.5 gigabytes, so it runs only with `-- --ignored`.
