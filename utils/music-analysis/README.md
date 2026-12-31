<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# music-analysis: the tempo and the key of a finished recording

WardBeckSystems/WBSps.ca-Site-building-tools#151. `analyse(path, …)` reads a WAVE file (RIFF, RF64 or BW64), at the lowest
priority on the thread of `apps/catalogue`, and gives a tempo and a key. Each has a confidence from 0 to 1, or the reason why
it is unknown. The routes are in [docs/HTTP-API.md](../../docs/HTTP-API.md).

| Value | How | Unknown when |
|---|---|---|
| Tempo | The detector of the live tempo (`src/detector.rs`, used by `apps/bpm` too) gives a reading each second; the readings vote | fewer than 5 readings, or a confidence below 0.5 |
| Key | The peaks of the spectrum from 100 to 2000 hertz give the weight of each note, after the tuning is found; the notes are compared with the 24 keys | fewer than 5 different notes, no note stands out, or a confidence below 0.5 |

What it cannot do:

- **Half or double.** From the sound alone nobody can tell 70 from 140. The search takes both for a tempo that was heard, the other one with half the grade.
- **One value for the file.** A song that changes its key or its tempo gets the most common one, or "unknown".
- **From 60 to 200 beats per minute** only. Other tempos are heard at their half or double, or not at all.

The tests use sounds that are made in the test. It was not measured on recordings of real music.

## The trial: which recordings sound alike

`src/similarity.rs`. It is off unless the Tap starts with `WBS_LIKENESS_TRIAL=1`, and it is easy to take out: this file, its
tests, the second half of `apps/catalogue/src/listener.rs`, and `likeness.jsonl` beside the database.

Each recording gets 20 numbers that a person can understand (the balance of twelve bands, brightness, noisiness, how the level
moves, starts in a second, gaps, length). No trained model, no download, no outside service. The answer says in what two
sounds are alike and in what they differ.

```sh
cargo test --release -p wbs-music-analysis -- --ignored --nocapture the_trial
```

Measured on 240 made-up sounds of 12 kinds (footsteps, rain, bell, speech …), each with its own pitch, speed, colour and length:

| Question | Right | By chance |
|---|---|---|
| Is the first answer of the same kind? | 100 % | 7.9 % |
| Mean average precision over the kind | 0.95 | 0.08 |
| Does a copy at a third of the level find its original first? | 100 % | 0.4 % |
| … a copy with a dull microphone (6 kHz) | 67 % (100 %: the right kind) | 0.4 % |
| … a copy with noise 50 dB below full scale | 61 % (88 %: the right kind) | 0.4 % |
| … with all three, and only its first 70 % | 23 % (73 %: the right kind) | 0.4 % |

The first two rows flatter it: made-up kinds are further apart than real ones. The last rows say more: noise and another
microphone mislead it. One rule (leave out what is 40 dB below the loudest) was added after a first look at these sounds.

Size: 80 bytes of numbers for each recording, about 250 in the file. Time on the computer of the test: 25 ms for a minute of
audio at 48 kHz without the disk, 4 ms to compare one recording with 100,000.
