<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# audio-profile: the loudness and quality control profile of a recording

It reads one finished WAVE recording (RIFF, RF64 or BW64; 8 to 32 bit integer, 32 or 64 bit float) and says what is in
it. It opens the file for reading only. It is not for the audio thread: one hour of 48 kHz stereo takes about ten
seconds of one processor core.

```
wbs-audio-profile --target "EBU R 128" --store <folder> take.wav
```

`--help` gives the options and the exit codes. In a program:

```rust
let queue = ProfileQueue::start(Box::new(|path, result| { /* store or show it */ }))?;
queue.add(path, Options::default())?; // returns at once
```

The queue has one thread at the lowest priority, and a lock file keeps two programs of one user from measuring at once.
[apps/audio-profiles](../../apps/audio-profiles/README.md) measures finished recordings in the Tap: `profile_file_in_turns` waits
while a take is recorded.

## The readings

Each is `measured` (a value and its unit), `minus_infinity` (digital silence, for a level) or `not_measured` (and the
reason). A reading that was not measured is never a zero.

| Name in `measures` | What it is |
|---|---|
| `integrated_loudness` | LUFS, ITU-R BS.1770-4 with both gates |
| `loudness_range` | LU, EBU Tech 3342 |
| `maximum_momentary`, `maximum_short_term` | LUFS, the largest window of 400 ms and of 3 s (EBU Tech 3341), moved by 10 ms |
| `true_peak`, `sample_peak` | dBTP (four times oversampled, BS.1770-4 annex 2) and dBFS, the highest channel |
| `clipped_runs`, `longest_clipped_run` | three or more samples in a row at full scale |
| `dc_offset` | the largest mean of a channel, as a part of full scale |
| `leading_silence`, `trailing_silence`, `longest_silence`, `total_silence` | seconds with every channel under -50 dBFS |
| `lowest_presence` | the share of the time that the emptiest channel is at or over -50 dBFS |
| `phase_correlation`, `lowest_phase_correlation`, `share_out_of_phase` | stereo only: the whole file, the lowest 400 ms, and the share of the windows under 0 |
| `repeated_blocks` | proven: a block that is the same, bit for bit, as the one before it, in sound that is no tone |
| `zero_gaps` | suspected: exact zeros of a whole number of blocks, cut hard on both sides |
| `missing_frames` | only against the number of frames that the recorder expected (`expected_frames`) |
| `invalid_samples` | float samples that are no number or infinite |

`channels` has the peaks, offset, presence, clipping and loudness of each channel alone. `damage` says what is wrong with
the file itself (cut short, not closed, invalid samples). `audio_sha256` is the checksum of the audio alone.

An RF64 or BW64 file (a WAVE file above 4 gigabytes) has the size of its audio in the chunk `ds64`. When that size is missing or
too small, `damage` says so, and the measurement goes to the end of the file. Too small means: what follows the size is no chunk.

**The layout is never guessed.** One channel is mono and two are stereo; a wider file needs the loudspeaker bits in its
header, or `--layout`. Without them it has no programme loudness, only that of each channel. `--layout separate` says
that the channels are separate tracks.

**A profile gets old** when `ENGINE_VERSION` rises: `Profile::is_current` tells.

## Playing at a matched loudness

A player gets its gain from a stored profile and writes nothing:

```rust
let profile = read_profile(folder, audio_sha256)?;             // None: not measured, so it plays unmatched
let levels = profile.stereo_levels(audio_sha256)?;             // an error says why it plays unmatched
let matched = levels.matched_to(matched::TARGET_LOUDNESS);     // the gain, held by the true peak
```

`matched` is `wbs_fault_detectors::matched`, the rule that the carts and the A/V PLAYER use. To compare files, give
`common_loudness` the levels of all of them and match each to its answer: then a file that its true peak holds back does
not play under the others. The carts and the A/V PLAYER measure the decoded audio in their memory with the same detectors
(they also play MP3 and other files that this crate does not read); `tests/audition.rs` checks that both ways agree.

## Delivery targets

[delivery-targets.json](delivery-targets.json) has EBU R 128, EBU R 128 s1 and ATSC A/85 short-form. To change them, or to
add one of your own, save `wbs-audio-profile --print-targets` in a file, edit it, and give it with `--targets`. A limit
names a reading, the range that passes, and the range that is a warning; `null` is no limit on that side. With no target
named, nothing is judged. A reading that was not measured is a warning, and a damaged file fails.

**The values of ATSC A/85 are not confirmed.** They were written without the document at hand (-24 LKFS within 2 dB, true
peak at most -2 dBTP), and on 2026-12-31 the documents of ATSC could not be read from here: the site refuses a program. Its
page names a newer edition, A/85:2026-07, beside A/85:2013. Compare the target with the edition that your delivery asks
for before you rely on it.

## Where it differs from other meters

- The momentary and short-term maxima move by 10 ms and not by 100 ms, as tests 10 and 13 of Tech 3341 need. So they can
  read higher than a meter with coarse steps, for short sounds.
- The loudness range takes the full 3 second windows of the file only. Tech 3342 suggests 1.5 s of silence after a file;
  other programs leave it out, and so does this.
- A single channel counts once. A mono file that is played by two loudspeakers is 3 LU louder than it reads.

Tests: `cargo test -p wbs-audio-profile` makes the test signals of Tech 3341 and 3342 by formula (not the two recordings
of music and film) and compares with the `ebur128` filter of ffmpeg when it is installed.
