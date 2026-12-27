# transport-stream-sender — MOIP TRANSPORT STREAM OUTPUT

[XTM.WBSps.ca#275](https://github.com/WardBeckSystems/XTM.WBSps.ca/issues/275). Console flows out as an MPEG-TS
(Moving Picture Experts Group Transport Stream) over UDP (User Datagram Protocol) or RTP (Real-time Transport
Protocol), unicast or multicast, seven packets a datagram, at a constant rate on the console's media clock.

- **No default**: the output is off until an address and at least one stream with a flow are given.
- **Audio**: up to 16 streams, each with its own packet identifier and ISO (International Organization for
  Standardization) 639 language: MPEG-1 Layer II, AAC (Advanced Audio Coding), AC-3 (Audio Codec 3) through an
  `ffmpeg` child (`WBS_FFMPEG`), or SMPTE (Society of Motion Picture and Television Engineers) ST 302M.
- **Meters** before the coder: sample peak, true peak, BS.1770 momentary, short-term and integrated loudness.
- **Lip-sync**: presentation times from the sample count, the delay of each coder taken out;
  `delay_milliseconds` (500) is from the console to the presentation. A flow that stops or is missing sends silence.
- **Video**: an outside encoder's H.264 transport stream (bare UDP or RTP) on `video_input` is put into the
  programme; `video_offset_milliseconds` sets the picture against the sound by hand. H.265 is not announced.
- **FEC** (Forward Error Correction) of ST 2022-1: columns 2 ports above, rows 4 ports above; needs RTP.
- **SDP** (Session Description Protocol) text of an RTP stream in `GET`.

## API (Application Programming Interface)

`GET /api/transport-stream-output`; `POST` with any of: `address` ("address:port"), `interface`, `time_to_live`,
`real_time_protocol`, `forward_error_correction`, `columns`, `rows`, `bits_per_second` (0: chosen from the streams),
`delay_milliseconds`, `program_number`, `name`, `video_input`, `video_offset_milliseconds`, `enabled`, `streams`
(a list of `flow`, `first_channel`, `channels`, `coding` "mp2" | "aac" | "ac3" | "302m", `kilobits`, `language`,
`gain_decibels`).

## Tests

`cargo test -p wbs-transport-stream-sender -- --include-ignored` (needs `ffmpeg`): the engine (times, the library's TR
101 290 monitor), lip-sync of the four codings, and the running output from flows with an outside picture to FFmpeg
(unicast and multicast on the loopback) and with FEC to the receiver with dropped datagrams.

Not tested: a hardware decoder or encoder, a real network, a TR 101 290 analyser of another maker.
