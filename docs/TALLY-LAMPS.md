<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# Tally lamps: the sACN channel map and the MQTT topics

The TALLY bucket (X749 TALLY LAMPS) lights lamp devices over sACN (Streaming Architecture for Control Networks,
ANSI (American National Standards Institute) E1.31) and MQTT (Message Queuing Telemetry Transport) 3.1.1. No lamp
firmware is ours: any lamp, or gateway to radio lamps, that follows this page will work. Text stays on network devices.

Up to 32 lamps. Each follows a TALLY MASTER lamp (both lights the same) or a TSL (Television Systems Limited tally
protocol) display (its left and right lamps). An IS-07 tally can give the record state.

## The ON AIR light of a venue

A lamp can follow a venue: `POST /api/tally/lamps {"lamp": 4, "follow": "venue arena"}`. It is then the ON AIR light of
that venue (XTM #450). The Tap makes the state of a venue from the shows in it (`/api/shows`, XTM #399). With two shows
in one venue, the strictest state counts.

| State of the venue | Light | MQTT `state` | sACN channel 7 |
|---|---|---|---|
| `on_air` | red | `programme` | 128 |
| `rehearse` | amber (255, 160, 0) | `rehearse` | 96 |
| `off_air` | dark | `off` | 0 |

- The light is lit for the whole time that a show of the venue is ON AIR. Microphones, faders, cameras and TEST ALL do
  not change it. The record tally is not used for it.
- In REHEARSE no message says red or `programme`. A device that reads only the state never shows red in rehearsal.
  A gateway that does not know `rehearse` or the code 96 must treat them as not on air.
- When the Tap gets no state of the venue, the light keeps its last state. Before the first state after a start, it is
  dark and `GET /api/tally/lamps` gives `"known": false` for it.
- **Fail state.** Venue lamps have their own setting: `POST /api/tally/lamps {"venue_fail_safe": "programme" | "off"}`.
  It starts as `programme`. The MQTT state message then says `"fail_safe": "programme"` only while the venue is ON AIR:
  a Tap that is lost during a show leaves the light red, and a Tap that is lost in rehearsal or off air never makes it
  red. An sACN lamp uses the fail state that is set in the device.
- `GET /api/tally/lamps` lists each venue that has a lamp:
  `"venues": [{"name": "arena", "state": "on_air", "lamps": [4, 5], "unproven": [5]}]`. A lamp is unproven when it
  never sent a health report, or when its reports stopped.
- Anything can follow a venue without a lamp entry in the Tap: the IS-07 node serves the tallies
  `venue/<name>/on_air` (boolean, true only ON AIR) and `venue/<name>/state` by WebSocket and MQTT.

## sACN

One data universe (default 1), multicast or unicast. Lamp `n` uses 8 channels from `(n - 1) × 8 + 1`. A lamp given its
own universe uses channels 1 to 8 of it.

| Channel | Meaning |
|---|---|
| 1, 2, 3 | left light: red, green, blue (already dimmed) |
| 4, 5, 6 | right light: red, green, blue (already dimmed) |
| 7 | state: 0 off, 64 preview, 96 rehearse (only the ON AIR light of a venue), 128 programme, 192 record |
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
| `<prefix>/<n>/state` | Tap | `{"state": "programme", "left": "#ff0000", "right": "#ff0000", "brightness": 100, "identify": false, "fail_safe": "off", "changed_at": "1798700037:200000000"}`; empty when the lamp is taken away |
| `<prefix>/<n>/health` | lamp | `{"battery_volts": 3.9, "signal_decibel_milliwatts": -70, "firmware": "1.0", "address": "aa:bb:cc:dd:ee:ff", "shown": "programme", "shown_changed_at": "1798700037:200000000"}` (each part optional), not retained |

**Fail-safe.** A lamp subscribes to both topics. While `<prefix>/tap` is `offline`, or when it has lost the broker, it
shows the `fail_safe` state of its last state message: `off` or `programme`. The camera lamps share one setting
(`fail_safe`); the ON AIR lights of the venues have their own (`venue_fail_safe`, above).

## Health

A lamp should report at least every 10 seconds, also when nothing changed. After 30 seconds of silence it is stale; a
battery under 3.4 volts is low. Both limits can be set. Each is an IS-07 tally: `tally/device/<n>/stale`,
`tally/device/<n>/low_battery`, and `tally/device/<n>/state`. A lamp or gateway without MQTT posts the same report to
the Tap: `POST /api/tally/lamps {"health": n, "battery_volts": 3.9}`.

## Receipts

A lamp can prove that it took a change: it says what it shows. The Tap then knows "shown", not only "sent".

- The state message has `"changed_at"`: the time of the last change of the light, as text. It changes only when the
  light changes.
- The lamp answers at once in its health message: `"shown": "programme"` (the state that it shows now) and
  `"shown_changed_at"` with the same text as `changed_at`. A lamp or gateway without MQTT posts the same:
  `POST /api/tally/lamps {"health": n, "shown": "programme", "shown_changed_at": "…"}`.
- Without `shown_changed_at`, only a report that comes after the change counts.
- The first `shown` of a lamp makes it a lamp that confirms (`"confirms": true`, saved). Set it by hand for a lamp
  that is dead from the start: `POST /api/tally/lamps {"lamp": n, "confirms": true}`. A lamp that does not confirm is
  only "sent": it is never shown as received, and it holds nothing back.
- Lamp `n` is the receiver `lamp-<n>`. It follows `tally/lamp/<lamp>/colour`, or `tsl/<screen>/<index>/left` and
  `right`, or `venue/<name>/state`. For each of these tallies the IS-07 node serves two more tallies:
  `<tally>/received/lamp-<n>` (this lamp took the last change) and `<tally>/received` (every lamp and screen that can
  answer took it).
- A lamp that does not answer within the wait (1 second; `POST /api/is07/receipts {"wait_seconds": 2}` sets 1 to 30)
  is NOT RECEIVED. A lamp whose reports stopped (stale) is NOT RECEIVED at once. One dead lamp is one line in the
  status list.
- `GET /api/tally/lamps` gives for each lamp `"confirms"`, `"shown"` and `"receipt"`: `sent`, `waiting`, `shown` or
  `not_received`. The same word is the tally `tally/device/<n>/receipt`.
- `GET /api/is07/receipts` lists every followed tally with its receivers. `POST /api/is07/receipts
  {"remove": "lamp-2"}` takes a receiver out of the list.

## TEST and WALK

One press proves a lamp at the far end (XTM #449).

- **TEST** of one lamp: `POST /api/tally/lamps {"test": 4, "on": true, "holder": "window-7c1f"}`. While it is held
  the lamp shows `programme` in red, and amber with the state `rehearse` while its show or venue is in REHEARSE. The
  MQTT state message adds `"test": true`. The page repeats the hold each second. Without a repeat the test ends after
  3 seconds, so a closed tab or a pulled cable ends it; without a `holder` (LOGIC, a control protocol) it lasts 10
  seconds. `{"test": 4, "on": false, "holder": "window-7c1f"}` ends it. A test shows for at least half a second.
- The real state is kept during the test and is back at the release, also when it changed meanwhile.
  `tally/device/<n>/state` stays the real state. TEST wins over IDENTIFY. A restart of the Tap ends every test.
- **WALK**: `{"walk": {"on": true, "seconds": 2}}` tests each lamp in number order, one pass, 1 to 30 seconds each.
  It runs in the Tap: no page has to stay open. `{"walk": {"on": false}}` is STOP. `GET` gives
  `"walk": {"lamp", "position", "count", "seconds", "running", "not_received": [numbers]}`. A lamp is in
  `not_received` when it never reported its health or its reports have stopped at the end of its step.
- `GET` gives `test` for each lamp and `tested`, 32 booleans by lamp number. The parameter of each is
  `tally/device/<n>/test`.
