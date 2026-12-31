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
- **Splice cues** of SCTE (Society of Cable Telecommunications Engineers) 35, on the packet identifier 768 (0x300) with
  the registration "CUEI":
  - **Passed on** (`pass_cues`, on by default): the cues of the outside encoder go with its picture. The picture gets new
    times, so the same difference is added to the pts_adjustment of each cue (33 bits, with its wrap); all other bytes
    stay. The cue stream is announced when the encoder announces one: the programme table then gets a new version. A
    damaged cue is not passed. Several cue streams of the encoder become one. `delay_milliseconds` must be at least as long
    as the encoder sends its pictures ahead (FFmpeg: 700), or the warning time before a splice gets shorter.
  - **Inserted** (`insert_cues`, off by default): the cue stream is announced from the start, and each
    `POST /api/transport-stream-output/cue` sends one cue, once. Nothing is sent without that request.
  - `GET` has the counts and the last 32 in `cues`; each one is a line in the log.
- **FEC** (Forward Error Correction) of ST 2022-1: columns 2 ports above, rows 4 ports above; needs RTP.
- **SDP** (Session Description Protocol) text of an RTP stream in `GET`.

## API (Application Programming Interface)

`GET /api/transport-stream-output`; `POST` with any of: `address` ("address:port"), `interface`, `time_to_live`,
`real_time_protocol`, `forward_error_correction`, `columns`, `rows`, `bits_per_second` (0: chosen from the streams),
`delay_milliseconds`, `program_number`, `name`, `video_input`, `video_offset_milliseconds`, `pass_cues`, `insert_cues`,
`enabled`, `streams`
(a list of `flow`, `first_channel`, `channels`, `coding` "mp2" | "aac" | "ac3" | "302m", `kilobits`, `language`,
`gain_decibels`). Each POST starts the output again.

`POST /api/transport-stream-output/cue` sends one splice cue. An unknown key is refused. One of:

- `{"command": "splice_insert", "event_identifier": 1207, "direction": "out", "in_milliseconds": 8000,
  "break_milliseconds": 30000, "auto_return": true}`; or `"immediate": true` in place of `in_milliseconds`; or
  `"cancel": true` with the event alone. Also `unique_program_identifier`, `available_number`, `availables_expected`.
- `{"command": "time_signal", "in_milliseconds": 8000, "segmentation": {"event_identifier": 5, "type_identifier": 52,
  "duration_milliseconds": 60000, "identifier_type": 9, "identifier": "<hexadecimal>", "segment_number": 1,
  "segments_expected": 1}}`
- `{"command": "splice_null"}`: a heartbeat.
- `{"section": "<base64 or 0x hexadecimal>", "in_milliseconds": 8000}`: a section made elsewhere; its splice is moved to
  that time.

`in_milliseconds` counts from the sound that is in the console now. The answer is the cue as it went out, with a `warning`
when a break starts less than 4 seconds after its cue.

## Tests

`cargo test -p wbs-transport-stream-sender -- --include-ignored` (needs `ffmpeg`): the engine (times, the library's TR
101 290 monitor), lip-sync of the four codings, and the running output from flows with an outside picture to FFmpeg
(unicast and multicast on the loopback) and with FEC to the receiver with dropped datagrams; splice cues over the wrap of
the encoder's clock, through the running output to the running input and to ffprobe (`--test cues`).

Not tested: a splicer, a hardware decoder or encoder, a real network, a TR 101 290 analyser of another maker.
