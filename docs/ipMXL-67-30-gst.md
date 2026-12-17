# ipMXL-67-30-gst: the Tap's GStreamer streamer (AES67 · ST 2110-30 · IPMX)

Research and first build, 2026-11-30.

**Built (v2.2.2):** `apps/ipmxl` (GET `/api/ipmxl`); every transmitter mirrored by a GStreamer twin
(flow id + `.gst`, group +100, "<label> (gst)", SAP + RAVENNA RTSP / Bonjour like its native one; GOOD through
`rtpL24pay`, BAD / UGLY as Tap-made packets through `rtpstreamdepay`); the Bit Spitter's 16 channels at 125 µs (.16)
and as 1-8 / 9-16 (.17 / .18); its 44.1 kHz 8 ch, 88.2 kHz 4 ch and 96 kHz 4 ch flows (`/api/bitspitter/8-44k1`,
`4-88k2`, `4-96k`; transmitters .19–.21); receivers take `"kind": "gst"`; the installers and the Docker image add
GStreamer when they can. Checked on the wire: native and gst packets identical (300 B / step 6 at 125 µs, 1,164 B /
step 48 at 44.1 kHz, step 96 at 96 kHz); gst TX → gst RX at 96 kHz: no loss, −6.02 dBFS as sent.
**Not yet:** RTCP + IPMX Info Block, `mediaclk:sender` clock modes, the NMOS node (§4 steps 4–6).

It answers four requests:

1. Every MXL67 transmitter (X67-1 … 6 and the Bit Spitter set .11 … .15) becomes a GStreamer transmitter (first called **gMXL-67**).
2. A **GStreamer receiver** beside it.
3. **IPMX** (VSF TR-10) audio, done with open stacks and Rust, PTP-independent and syntonous-capable.
4. All of it is **one streamer**, named **ipMXL-67-30-gst**.

## The name

| Part | Means |
|---|---|
| **ip-MX** | IPMX: *IP Media Experience* (VSF TR-10 / AIMS) |
| **MXL** | the Tap's *Media eXchange Layer* flows the streamer reads and writes (`/dev/shm/mxl`) |
| **67** | AES67 (SAP, RAVENNA RTSP / Bonjour, `mediaclk:direct=0`) |
| **30** | SMPTE ST 2110-30 (part 30 of ST 2110: PCM audio) (conformance levels A / B / C, 125 µs ptime) |
| **gst** | GStreamer does the RTP send and receive |

Each transmitter and each receiver is one ipMXL-67-30-gst, with a **profile** per stream:

| Profile | Adds over plain RTP L24 |
|---|---|
| `aes67` (default, today's behaviour) | SAP + SDP, RAVENNA RTSP + Bonjour, PTP `ts-refclk`, 1 ms |
| `2110-30` | conformance level (A / B / C), 125 µs ptime for wide channel counts, NMOS IS-05 transport file |
| `ipmx` | everything in `2110-30`, plus RTCP Sender Reports with the IPMX Info Block, `mediaclk:sender` / `localmac` when there is no PTP, an NMOS IS-04 / IS-05 node |

The router keeps its names (X67-1 … 6 on its face, `MXL67-1` … `MXL67-6` as keys); "ipMXL-67-30-gst" is the engine behind them. The status JSON gains
`"engine": "gst" | "native"` and `"profile"`.

## 1. What the Tap has today (`apps/aes67`, `apps/receivers`)

| Piece | Today | ipMXL-67-30-gst needs |
|---|---|---|
| RTP L24, PT 96, 1 ms, 48 kHz | native Rust, `rtp_packet()` | same packets (GStreamer `rtpL24pay` matches; see §2) |
| Pacing | 1 packet / ms on a monotonic clock | same |
| RTP timestamps | TAI × rate (`mediaclk:direct=0`), re-anchored on clock steps | PTP: same. No PTP: `mediaclk:sender` + `ts-refclk:localmac` |
| Writer-clock drift | frame slip in the queue (`rate_ppm`) | IPMX profile allows the sender to **resample**; slip is a click |
| SDP / SAP / RAVENNA RTSP + Bonjour | yes | keep; IPMX adds NMOS IS-04/IS-05 transport files |
| RTCP Sender Reports | **none** | **required** by IPMX (TR-10-1), with the IPMX Info Block (TR-10-3) |
| NMOS | discovery only (`apps/nmos`: reads registries) | Node API (IS-04) + Connection API (IS-05) for our senders and receivers |
| GOOD / BAD / UGLY impairments | per packet, counted | keep (see §2.3) |
| Receiver | own UDP socket, decodes L24/L16, no reordering, counts loss | a jitter buffer that reorders; RTCP SR reading for async senders |
| 16-ch Bit Spitter at 1 ms | **2,316-byte datagrams: IP-fragmented** | must fit the MTU (§2.4) |

## 2. GStreamer on this machine (tested)

GStreamer 1.24.2 is installed, with every element needed: `rtpL24pay`, `rtpL24depay`, `udpsrc`, `udpsink`,
`rtpjitterbuffer`, `rtpbin`, `fdsrc`, `fdsink`, `rawaudioparse`, `audioconvert`, `netsim`. `gst-ptp-helper` is there
with its capabilities set. **The development headers are not** (`libgstreamer1.0-dev`, `libgstreamer-plugins-base1.0-dev`),
so the Rust bindings (`gstreamer-rs`) cannot build yet.

Tests on loopback (TTL 0, host-only groups 239.69.250.x):

| Test | Result |
|---|---|
| Tap-style feed (F32LE planar → stdin, 48 frames every 1 ms) → `fdsrc ! rawaudioparse ! audioconvert ! S24BE ! rtpL24pay min/max-ptime=1 ms ! udpsink` | 300-byte packets, PT 96, timestamp step 48: **byte-for-byte the Tap's format** |
| GStreamer sender → `udpsrc ! rtpjitterbuffer latency=5 ! rtpL24depay ! audioconvert ! F32LE ! fdsink` | 2.47 s of 1 kHz at −6 dBFS received intact |
| 16 ch, `mtu=1400` | 1,356-byte packets, 28 frames each (0.583 ms): **breaks the 1 ms ptime** the SDP announces |
| 16 ch, `mtu=9000` | 2,316-byte packets: same fragmentation as the native sender |

### 2.1 Two ways to put GStreamer in the Tap

| | A. `gst-launch-1.0` child process per transmitter / receiver | B. `gstreamer-rs` in process |
|---|---|---|
| Build | no new build dependency; CI unchanged | needs GStreamer dev packages on all 4 CI runners (Windows: MSVC SDK installer; macOS: framework + pkg-config) |
| Runtime | needs GStreamer installed; otherwise fall back to the native sender | same, plus the Tap won't start without the libraries unless it's a cargo feature |
| PTP clock (`GstPtpClock`) | not reachable from `gst-launch` | yes: pipeline clock = PTP, RFC 7273 receive sync |
| RTCP | `rtpbin` sends RFC 3550 SRs; **no IPMX Info Block** | can add the Info Block (RTCP APP/extension) by hand |
| Licence | process boundary, LGPL untouched | dynamic linking to LGPL is fine; keep it dynamic |
| Data path | PCM over a pipe (stdin / stdout) | `appsrc` / `appsink`, no copy through the kernel |
| Logging | child stderr into `wbs_log` | GStreamer bus messages into `wbs_log` |

**Recommendation:** start with **A**. It works today and keeps the Windows/macOS builds green. Make **B** a later
cargo feature (`--features gstreamer`) once the PTP clock or the IPMX Info Block has to live inside the pipeline.

### 2.2 ipMXL-67-30-gst transmitter (A)

```
Tap sender thread (keeps the ring read, queue, slip, 1 ms pacing, loop-out guard)
   │ interleaved F32LE, 48 frames per write
   ▼
gst-launch-1.0 -q fdsrc fd=0 blocksize=<48·ch·4>
  ! rawaudioparse use-sink-caps=false format=pcm pcm-format=f32le sample-rate=48000 num-channels=<ch>
  ! audioconvert ! audio/x-raw,format=S24BE
  ! rtpbin  (RTCP SR → port 5005)
  ! rtpL24pay pt=96 min-ptime=1000000 max-ptime=1000000
            ssrc=<fnv(flow)> timestamp-offset=<TAI·48000 at first packet> perfect-rtptime=true
  ! [netsim for BAD / UGLY]
  ! udpsink host=<group> port=5004 ttl-mc=16 auto-multicast=true multicast-iface=<host IP> sync=false async=false
```

- SAP, SDP, the RAVENNA RTSP and Bonjour stay in Rust and stay unchanged. Only the RTP leg moves.
- `timestamp-offset` must be set **before** PLAYING (setting it later has no effect). On a clock step of more than 10 ms
  (the native re-anchor), restart the child.
- DSCP EF: `udpsink qos-dscp=46`.
- The status JSON gains `"engine": "gstreamer" | "native"` and the child's PID and last stderr line. Nothing else changes, so XTM still works.
- If `gst-launch-1.0` is missing, the native sender runs and the status says why.

### 2.3 BAD / UGLY through GStreamer

`netsim` covers loss (`drop-probability`), late and re-ordered packets (`delay-probability`, `min/max-delay`,
`allow-reordering`) and doubles (`duplicate-probability`). It has **no burst loss, wrong timestamps or damaged
payloads**, and its counts aren't readable from `gst-launch`. Options:

- **(recommended)** On BAD / UGLY, keep the native impairment path: the Tap builds the packets and GStreamer only
  sends them (`fdsrc ! application/x-rtp-stream ! rtpstreamdepay ! udpsink`). GOOD goes through `rtpL24pay`. The
  counters stay exact.
- or accept `netsim`'s coarser model and report `"impairments": null` under GStreamer.

### 2.4 The MTU problem, which applies to both engines

`12 + 48 × ch × 3` bytes per 1 ms packet: 8 ch = 1,164 B (fits), 16 ch = 2,316 B (fragmented). AES67 receivers
(Dante especially) drop fragmented RTP. The fixes, as the standards define them:

- 16 ch at **ptime 125 µs** (6 frames, 300 B; ST 2110-30 level C) or **250 µs** (12 frames, 588 B). The SDP becomes
  `a=ptime:0.125`, with the same pacing loop at 8,000 packets per second.
- or split the Bit Spitter 16 into two 8-channel senders (IPMX profile senders are 8-ch).

### 2.5 GStreamer receiver

```
gst-launch-1.0 -q udpsrc address=<group> port=<port> multicast-iface=<if> auto-multicast=true buffer-size=1048576
    caps="application/x-rtp,media=audio,clock-rate=<rate>,encoding-name=L24|L16,channels=<n>,payload=<pt>"
  ! rtpjitterbuffer latency=<link offset ms> mode=none
  ! rtpL24depay ! audioconvert ! audio/x-raw,format=F32LE,layout=interleaved
  ! fdsink fd=1 sync=false
```

- It plugs in as a new test-point kind (`"gaoip"`) or as an engine switch on the network / MoIP receiver slots. The
  Tap reads stdout into the slot's `TapRing`, so the AMS-81 fold-downs, loop outs and meters are unchanged.
- It gains over the native receiver: re-ordering, late-packet handling and drift handling. Its loss count comes from
  `rtpjitterbuffer` stats, which need `gstreamer-rs`; with `gst-launch`, read the RTCP the receiver sends or keep
  counting sequence gaps in a native tap of the same group.
- It loses: the "joined but silent" NIC diagnosis stays native (run it before the child starts).
- Caps come from the SDP the AoIP listener already parses (`services::aoip().parse_sdp`).

## 3. IPMX audio: what the standards actually ask

Checked against the VSF and IPMX documents (links at the end). The pasted strategy needs these corrections:

| Pasted claim | Correct |
|---|---|
| Audio is TR-10-2; timing is TR-10-4; TR-10-5 is NMOS | Audio is **TR-10-3** (ST 2110-30 in IPMX), timing and asynchronous sources are **TR-10-1**, TR-10-2 is general system requirements, and TR-10-5 is HDCP key exchange |
| "Wide sender" for audio | Narrow and wide are **ST 2110-21 video** traffic-shaping models. Audio has **ST 2110-30 conformance levels** (A: 1-8 ch at 1 ms; B: adds 125 µs; C: up to 64 ch at 125 µs). "Wide" for audio means many channels per stream at level C, at 125 µs |
| Non-PTP SDP: `ts-refclk:localmac=00-00-…` with `mediaclk:direct=0` | Non-PTP is **asynchronous**: `a=ts-refclk:localmac=<the real NIC MAC>` with **`a=mediaclk:sender`**. `direct=` means synchronous to the reference |
| No RTCP | IPMX senders **shall** send RTCP Sender Reports (RFC 3550 §6.4.1), including one for the first packet, carrying the **IPMX Info Block**: the ts-refclk and mediaclk strings, plus a PCM Media Info Block (type 0x0002) with `measuredsamplerate` |
| RTP seq / timestamp start at 0 | Random seq start; timestamp = reference clock × rate (PTP), or a random start on the local clock (async) |
| Skip the send on underrun, advance ts only when sending | The timestamp then falls behind real time after every underrun. Always send (silence) and always advance, as the Tap does now |
| The syntonous pacer steers the packet rate | Fine for an async sender. In PTP mode the rate must stay on the reference: absorb drift with **resampling** (the IPMX profile allows it) or slip |
| 16 ch × 1 ms in one packet "with jumbo frames" | AES67 and ST 2110-30 senders stay under 1,500 B; use 125 µs (§2.4) |

The IPMX PCM Digital Audio Profile v1.0 (December 2025) adds: 48 kHz mandatory, AES67 conformance, an 8-channel
sender stream, and a note that ST 2110-30 / AES67 gear usually sends **no RTCP**. So keep RTCP optional on the
AES67-only transmitters and always on for IPMX ones.

### 3.1 How the pasted two-module plan maps onto the Tap

The Tap already has most of "Module 1" (`rtp_syntonous_tx`): ring ingest, L24, paced sender, a syntonous estimator
(`rate_ppm`) and best-effort sending. "Module 2" (`nmos_sdp_plane`) is only partly there (SDP, SAP, RTSP). Per
the Tap's layout rule (apps talk only through `plugin/src/services.rs`):

| New crate | Does | Talks to |
|---|---|---|
| `apps/ipmxl` (ipMXL-67-30-gst) | GStreamer child pipelines for TX and RX; native fallback | `services::mxl`, `services::receivers`, `services::aes67` |
| `apps/aes67` (grows) | engine switch per transmitter; RTCP SR + IPMX Info Block; `mediaclk:sender` / `localmac` when no PTP leader; 125 µs ptime | `services::aoip().ptp_leader()` (already used) |
| `apps/nmos` (grows) | IS-04 Node API (`/x-nmos/node/v1.3`: self, devices, sources, flows, senders, receivers) + `_nmos-node._tcp`; IS-05 `/x-nmos/connection/v1.1/single/{senders,receivers}/{id}/{staged,active,transportfile}` with `activate_immediate` | `services::aes67` (start, stop, SDP), `services::receivers` (take an SDP) |

The HTTP surface goes on the existing `:8467` host server, under `/x-nmos/`. It needs no tokio or axum: the host
already routes by plugin.

### 3.2 Clock modes (PTP-independent, syntonous-capable, best effort)

| Mode | When | SDP | RTP timestamp | Drift |
|---|---|---|---|---|
| **PTP** | `ptp_leader()` seen and the system clock disciplined (`ptp4l` + `phc2sys`, or the sniffer's offset) | `ts-refclk:ptp=IEEE1588-2008:<GM>:<domain>`, `mediaclk:direct=0` | TAI × rate | resample / slip the source into the PTP rate |
| **Syntonous** | an external rate reference with no time (word clock, the sound card) | `ts-refclk:localmac=<MAC>`, `mediaclk:sender` | local, packet rate follows the reference | `measuredsamplerate` in RTCP |
| **Best effort / async** | nothing | `ts-refclk:localmac=<MAC>`, `mediaclk:sender` | local monotonic | none; the receiver's ASRC handles it (RTCP SR gives it the mapping) |

The Tap switches modes automatically. It reports the mode in `/api/aes67` and logs every change, because testers
can't see the network.

## 4. What it takes, in order

1. **ipMXL-67-30-gst TX (engine A)**: `apps/ipmxl`; the `fdsrc` pipeline from §2.2; native fallback; the status says which engine is running; BAD and UGLY go through `rtpstreamdepay`. *About a day.*
2. **GStreamer RX**: the `udpsrc` pipeline from §2.5 feeding the receiver rings. *About a day.*
3. **MTU fix**: 125 µs ptime for wide flows (both engines, and the SDP). *Half a day.*
4. **RTCP SR + IPMX Info Block** (native, in Rust: RFC 3550 SR plus TR-10-3's block). *1–2 days, plus checking it against the TR-10-3 PDF.*
5. **Clock modes** from §3.2 (`mediaclk:sender`, the real MAC, `measuredsamplerate`). *1 day.*
6. **NMOS IS-04 / IS-05** node for our senders and receivers. *3–5 days.* Test it with AMWA `nmos-testing` and `sdpoker` (which now checks TR-10).
7. **Optional, engine B**: a `gstreamer-rs` cargo feature, for `GstPtpClock` and RFC 7273 receive sync.

Install for engine A (Linux): `gstreamer1.0-tools gstreamer1.0-plugins-base gstreamer1.0-plugins-good`
(`netsim` is in `-bad`). Windows / macOS: the official GStreamer runtime installer. `install.ps1` / `install.sh`
would check for it and say so.

## 5. Decisions for the user

- Does ipMXL-67-30-gst **replace** the native sender, or do both stay, switchable per transmitter (`"engine"`)? The default is GStreamer when installed.
- **Bit Spitter 16**: use 125 µs ptime, or split it into 2 × 8 ch?
- **Windows / macOS**: require the GStreamer runtime, or keep native there?
- **Profile default**: every transmitter on `aes67` until switched, or `ipmx` on all of them? (`ipmx` sends RTCP that Dante ignores but some AES67 gear logs.)
- **Crate name**: `apps/ipmxl` (crate `wbs-ipmxl`) for the streamer?

## Sources

- [VSF TR-10-1 (2024): system timing, asynchronous sources, RTCP](https://static.vsf.tv/download/technical_recommendations/VSF_TR-10-1_2024-02-23.pdf)
- [VSF TR-10-3 (2024): PCM audio, IPMX Info Block](https://static.vsf.tv/download/technical_recommendations/VSF_TR-10-3_2024-02-23.pdf)
- [VSF TR-10-0 (2026-01-13): overview](https://static.vsf.tv/download/technical_recommendations/VSF_TR-10-0_2026-01-13.pdf)
- [IPMX PCM Digital Audio Profile v1.0 (2025-12)](https://ipmx.io/wp-content/uploads/2025/12/IPMX-PCM-Digital-Audio-Profile-Requirements-v1.0-2025-12.pdf)
- [IPMX technical information](https://ipmx.io/technical-information/)
- [Matrox: NMOS with IPMX (`mediaclk:sender` vs `direct`)](https://raw.githubusercontent.com/alabou/NMOS-MatroxOnly/master/NMOS%20With%20IPMX.md)
- [AMWA sdpoker: TR-10 checks (PR #105)](https://github.com/AMWA-TV/sdpoker/pull/105)
- [RFC 7273: RTP clock source signalling](https://www.rfc-editor.org/info/rfc7273/)
- [GStreamer AES67 sender with PTP (gist)](https://gist.github.com/philhartung/72a2296a8c83a3468ffba509cdc9d104)
- [gstreamer-devel: AES67 sender, timestamp-offset before PLAYING](https://lists.freedesktop.org/archives/gstreamer-devel/2019-January/070346.html)
- [Collabora: receiving AES67 with GStreamer](https://www.collabora.com/news-and-blog/blog/2017/04/25/receiving-an-aes67-stream-with-gstreamer)
- [IPMX (Wikipedia): TR-10 part list](https://en.wikipedia.org/wiki/IPMX)
