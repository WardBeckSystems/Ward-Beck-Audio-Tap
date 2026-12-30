# wbs-video-delay

The picture delay of the M423 Long Delay (XTM.WBSps.ca#282, a profanity delay): one v210 progressive MXL (Media
eXchange Layer) video flow held back as long as the sound is, dumped with it and covered while it rebuilds.

It decides nothing about the delay. The M423 (the sound) is the one source of truth; `apps/racks/src/video.rs` sends
its delay, DUMP count and cover to this process, one JSON line each on the standard input, and reads one report a picture
back. More than one picture apart for 0.3 s raises the alarm on the module. The Tap runs itself as
`ward-beck-audio-tap --delay-video <job>`; `wbs-video-delay --delay-video <job>` is the same program.

- The pictures are held in memory, not compressed: `WBS_VIDEO_DELAY_MEGABYTES` (4096).
- A picture that is not held is black, and so is every picture while no sound runs.
- Linux and macOS; libmxl is loaded at run time (`WBS_MXL_SO`).

## Test

`cargo test` here (the line of held pictures). Picture and sound together through GStreamer and MXL, on a private folder
of flows (about two minutes):

```sh
cargo build --release --manifest-path utils/video-delay/Cargo.toml
WBS_MXL_SO=<folder>/libmxl.so WBS_VIDEO_DELAY_PROGRAM=$PWD/utils/video-delay/target/release/wbs-video-delay \
  cargo test -p wbs-racks -- --ignored --exact video::tests::picture_and_sound_together --nocapture
```
