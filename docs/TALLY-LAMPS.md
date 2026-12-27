<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# Tally lamps: the sACN channel map and the MQTT topics

The TALLY bucket (X749 TALLY LAMPS) lights lamp devices over sACN (Streaming Architecture for Control Networks,
ANSI (American National Standards Institute) E1.31) and MQTT (Message Queuing Telemetry Transport) 3.1.1. No lamp
firmware is ours: any lamp, or gateway to radio lamps, that follows this page will work. Text stays on network devices.

Up to 32 lamps. Each follows a TALLY MASTER lamp (both lights the same) or a TSL (Television Systems Limited tally
protocol) display (its left and right lamps). An IS-07 tally can give the record state.

## sACN

One data universe (default 1), multicast or unicast. Lamp `n` uses 8 channels from `(n - 1) × 8 + 1`. A lamp given its
own universe uses channels 1 to 8 of it.

| Channel | Meaning |
|---|---|
| 1, 2, 3 | left light: red, green, blue (already dimmed) |
| 4, 5, 6 | right light: red, green, blue (already dimmed) |
| 7 | state: 0 off, 64 preview, 128 programme, 192 record |
| 8 | brightness, 0 to 255 |

Programme is red, preview green, rehearsal programme amber (255, 160, 0), record blue. IDENTIFY blinks both lights
white, twice a second, for 5 seconds.

**Fail-safe.** A lamp that gets no packet for 2.5 seconds (the network data loss time of E1.31) shows its fail state.
Unchanged data is sent again every 800 milliseconds. When sACN is turned off, the stream is ended with the "stream
terminated" option.

## MQTT

`<prefix>` is `wbs/tally` unless set. All messages of the Tap are retained, at QoS (Quality of Service) 0. A user name
and password can be set. There is no TLS (Transport Layer Security): keep the broker on a trusted network.

| Topic | From | Payload |
|---|---|---|
| `<prefix>/tap` | Tap | `online`; `offline` as the last will, and when MQTT is turned off |
| `<prefix>/<n>/state` | Tap | `{"state": "programme", "left": "#ff0000", "right": "#ff0000", "brightness": 100, "identify": false, "fail_safe": "off"}`; empty when the lamp is taken away |
| `<prefix>/<n>/health` | lamp | `{"battery_volts": 3.9, "signal_decibel_milliwatts": -70, "firmware": "1.0", "address": "aa:bb:cc:dd:ee:ff"}` (each part optional), not retained |

**Fail-safe.** A lamp subscribes to both topics. While `<prefix>/tap` is `offline`, or when it has lost the broker, it
shows the `fail_safe` state of its last state message: `off` or `programme`.

## Health

A lamp should report at least every 10 seconds, also when nothing changed. After 30 seconds of silence it is stale; a
battery under 3.4 volts is low. Both limits can be set. Each is an IS-07 tally: `tally/device/<n>/stale`,
`tally/device/<n>/low_battery`, and `tally/device/<n>/state`. A lamp or gateway without MQTT posts the same report to
the Tap: `POST /api/tally/lamps {"health": n, "battery_volts": 3.9}`.
