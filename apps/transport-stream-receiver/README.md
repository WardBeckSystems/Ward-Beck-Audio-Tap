# transport-stream-receiver — MOIP TRANSPORT STREAM INPUT (M448)

[XTM.WBSps.ca#268](https://github.com/WardBeckSystems/XTM.WBSps.ca/issues/268). An MPEG-TS (Moving Picture Experts Group
Transport Stream) over UDP (User Datagram Protocol) or RTP (Real-time Transport Protocol) in; every audio stream of it
out as an MXL (Media eXchange Layer) flow `wbs-transport-stream-<packet identifier>`, which the shuffler, the router and
each other reader take like any flow. The face is M448 in the XTM (MOIP).

- **Source**: a unicast address of this computer or a multicast group, typed or taken from an SDP (Session Description
  Protocol) text. There is no default address; the receiver is off until one is given.
- **Protection**: two paths (SMPTE (Society of Motion Picture and Television Engineers) ST 2022-7), and FEC (Forward
  Error Correction) of ST 2022-1 on the ports 2 and 4 above each path. Both need RTP.
- **Audio**: MPEG audio, AAC (Advanced Audio Coding, ADTS and LATM), AC-3 (Audio Codec 3) and E-AC-3, each decoded by an
  `ffmpeg` child (`WBS_FFMPEG`); ST 302 (16, 20, 24 bits) unpacked here. At most 32 streams.
- **Timing**: the presentation times, plus `offset_milliseconds`, keep the streams together.
- **Meters**: sample peak, true peak, BS.1770 momentary, short-term and integrated loudness of each stream.
- **Counters**: TR 101 290 priority 1 and 2 (`utils/transport-stream/src/monitor.rs` has the table), the path and FEC
  counts; each is a parameter `transport-stream/…`, so every control protocol of the Tap has it.
- **Video** is not decoded. `video_output` sends the stream, in order and repaired, on to an outside function.
- **Not done**: descrambling; reading the PCR (Program Clock Reference) to follow the sender's clock (a clock that
  drifts away is tied again and counted as a slip).

## API (Application Programming Interface)

`GET /api/transport-stream`: the settings, `online`, `locked`, `programs`, `streams`, `counters`, `protection`, `error`.

`POST /api/transport-stream` with any of: `sdp`, `address`, `second_address` ("address:port"), `real_time_protocol`,
`forward_error_correction`, `interface`, `buffer_milliseconds` (10 … 5000), `offset_milliseconds` (0 … 5000), `program`
(0: all), `packet_identifiers` (a list, or null), `video_output`, `enabled`, `reset`. Each POST starts the receiver
again, with its counters and meters.

## Tests

`cargo test -p wbs-transport-stream -p wbs-transport-stream-receiver -- --include-ignored` (needs `ffmpeg`): the library
(tables, two paths, FEC, injected errors, random damage; `WBS_FUZZ_ROUNDS` for a long run), the engine, the loopback
with FFmpeg's own FEC and dropped datagrams, and the running receiver into flows. Not tested against a hardware encoder,
a real two-network path or a scrambled service.
