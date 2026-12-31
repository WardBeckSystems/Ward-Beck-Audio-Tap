# Proxies of recordings

Peak files, a waveform picture and a small Opus file of a finished recording, so that a page can draw, scrub and
audition it without the full file. `apps/proxies` gives the route: [`/api/proxies`](../../docs/HTTP-API.md).

## What is made

| File | What it is | Size for one hour of stereo at 48 kHz |
|---|---|---|
| `peaks-256.dat` … `peaks-65536.dat` | Lowest and highest sample of each 256, 1024, 4096, 16384 and 65536 samples, for each channel | 7.2 MB together |
| `picture.png` | 1200 pixels wide, a lane for each channel, clear background | some kilobytes |
| `listening.opus` | Ogg Opus, 64 kbit/s; above two channels a mono sum of all | about 29 MB |

The peak format is that of BBC [audiowaveform](https://github.com/bbc/audiowaveform/blob/master/doc/DataFormat.md),
version 2, 16 bits. Opus is libopus (BSD-3-Clause), built by the crate `opus-codec` (MIT or Apache-2.0) that WEB RTC and the
M429 CODEC LINK already use.

## Rules

- **A cache.** All of it can be deleted at any time and is made again when it is asked for. It has a size limit, and leaves
  free space on its disk.
- **What goes out of it** (`src/expiry.rs`): what was not used for the longest time, by age or by size, when somebody asks for it, with a
  dry run first. By itself nothing goes until `WBS_PROXY_EXPIRE_DAYS` is set: a full cache then takes no new proxies.
- **What stays**: what is under a legal hold, what is read and what is being made. When nobody can tell whether there is a hold, it stays.
- **Never a stale one.** Key: the UUID of the recording and the SHA-256 of its audio. The UUID, the stored checksum, the
  length and the time of the last change of the source are compared at each question, and the audio itself while a proxy
  is made. A program that changes a sample and then sets the old time back is not noticed.
- **The source is only read**, and the cache is not in its folder.
- **Only finished recordings with a UUID and a checksum**, as SPROCKETS writes them. Without the source there is no proxy.
- **Quiet.** One thread at the lowest priority (Linux; normal priority elsewhere), one recording at a time. It can be
  cancelled.

## Not read

WAVE files other than 16, 24 and 32-bit PCM and 32-bit float. A sample rate that Opus does not take (44.1, 96 kHz) gets
peaks and a picture, but no listening proxy.

## Settings and test

The `WBS_PROXY_…` variables are in [DEPLOYMENT.md](../../docs/DEPLOYMENT.md). `cargo test -p wbs-audio-proxies -p wbs-proxies`;
the time for an hour of stereo: `cargo test --release -p wbs-audio-proxies an_hour -- --ignored --nocapture`.
