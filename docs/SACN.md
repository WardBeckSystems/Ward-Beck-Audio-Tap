<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# sACN: the meters as lighting, and the LIGHTING bucket

The Tap sends **sACN** (ANSI E1.31-2018, streaming DMX512 over UDP) from two plugins, through one sender:

| Plugin | Crate | What it sends |
|---|---|---|
| `meter-sacn` | `apps/x-meter-sacn` | **The meters as lighting.** Every lamp of every bar meter is one DMX fixture, and each fixture is a colour: the colour of its segment when lit, black (or dimmed) when unlit. The DMX is made from the meter levels of **all the VU meters**, 44 times a second. |
| `lighting` | `apps/x-lighting` | **The studio rig** (the XTM's LIGHTING bucket, MXL VIDEO set): scenes, the cue stack, a master, and KEY / FILL / BACK / SET faders for each floor. |
| (library) | `utils/sacn` (`wbs-sacn`) | The E1.31 packet, the CID, the universe multicast groups, the 44 Hz limit, keep-alive and stream termination. |

User, 2026-12-19: "in the pod 22, I would like the ability to express this as SACN lighting", "so what I want is the
number of lights as fixtures", "Then each is a COLOUR", "AND THE DMX gets generated for all the VU meters", "there
should be a button for sacn dmx output", "the tap should talk about this".

**Default: OFF.** Nothing is sent until someone presses **SACN DMX OUTPUT** (or sets the parameter). Both plugins obey
the install profile: in `listen` and `local` nothing is sent (`refused` in the reply says why).

## 1. The meters as lighting

### Where the levels come from

Every meter of the XTM reads a flow of the Tap (the router's meter columns MTR 1-4, the transmitters, the receivers,
the buses, the module outputs). The plugin reads the same MXL rings, read-only: it never births, wakes or writes a
flow. It meters:

- the flows listed in the setting `meters` (in that order), or
- when `meters` is empty (the default), the **default set**: the console's buses (`wbs-flow-master-stereo`,
  `wbs-faders-master`, `wbs-faders-sub`, `wbs-faders-aux`), then the router's outputs (`wbs-router-out-1` …) by number,
  those of them that are born; or
- with `meters` empty and `every_flow` true, **every born audio flow of the home domain** (by flow id). A large system
  has many hundred bars, more than the universe limit holds: the bars past it are counted in `map.unpatched`.

An earlier version lit every born flow when `meters` was empty. Set `every_flow` for that again.

Each flow gives **one bar for each of its channels** (a stereo POD-22: two bars; a 5.1 flow: six).

### The bar: the POD-22's own lamps

The segments and their colours are the face's own: the Tap mirrors `POD22.WBSps.ca/web/pod22/scale.ts`, `colors.ts`
and the wide segments of `pod22-micro.ts`, and the test `scale::tests::mirrors_the_face` reads those files and fails
if the two ever differ.

| `scale` | Fixtures a bar | What it is |
|---|---|---|
| `STD` (default) | 41 | the POD-22 and every micro POD-22: PR (−45) … +14, PK |
| `EXT` | 57 | the POD-22's extended range: −100 … +22, PK |
| `WIDE` | 16 | the wide bars of the 5.1 strip (AMS-81) |

Fixture 1 is the bottom segment; the last fixture is PK. The colours (classic): green to −7, amber −6 … −2, yellow
−1 and +1, red 0 VU, orange +2 … +8, red +9 and up, deep red PK; silence range (EXT) emerald. `colours = MXL` gives the
MXL set (green → blue, yellow → purple).

| `law` | The bar | Hold dot | PK |
|---|---|---|---|
| `POD-22` (default) | RMS + 18 (0 VU = −18 dBFS), attack 10 ms, fall 24 dB in 3 s | the PPM, 1.5 s, then falls | peak ≥ −0.1 dBFS or PPM at the clip |
| `VU` | a **needle VU as a bar**: RMS + 18 through the VU's 300 ms | none | none |
| `PPM` | peak + 18, attack 10 ms, fall 24 dB in 2.8 s (Type II) | yes | yes |

A needle VU has no lamps of its own, so it is sent as a bar of the same 41 fixtures with the `VU` law: the lit
fixtures are where the needle points.

### The fixture, channel and universe map

| `mode` | DMX channels a fixture | The channels |
|---|---|---|
| `RGB` (default) | 3 | red, green, blue |
| `RGBW` | 4 | red, green, blue, white (the white is the grey part of the colour) |
| `DIMMER` | 1 | the lamp's level (255 lit, `unlit` % unlit) |

- A flow whose writer stopped for half a second has no level: its lamps get silence and **fall by the law** to black
  (from 0 VU under the `POD-22` law in about five to six seconds; no cut), and they light again when it writes.
- The first bar starts at `universe` / `address` (default 1 / 1).
- The bars follow on without gaps, but **a bar never crosses into the next universe**: a bar that does not fit starts
  at address 1 of the next universe.
- **A bar keeps its address.** Each bar has a slot that is remembered (`meter-sacn-places.json` beside the log) while its
  flow is away, so no other fixture moves when flows come and go or the `meters` list changes; a new flow takes the next
  free slot, and only when all slots are taken the slot of a flow that is not there. A smaller capacity (scale, mode,
  start, limit) forgets no slot: the bars past it wait unpatched, and come back where they were.
- **Re-address** (`{"readdress": true}`, parameter `meter-sacn/readdress`) forgets the slots: the bars are laid out
  afresh from the start address, in the order of the meters.
- A bar's fall and hold dot go on when other flows come or go.
- At most `max_universes` (default 64); the bars past it are listed in `map.unpatched`.
- **LIGHTING's universes are never written.** While LIGHTING sends sACN it claims its universes (a small file beside
  the log, `sacn-universes-lighting.txt`); a meter bar on one of them is unpatched, `map.withheld` lists the universes
  and `error` says so. The other bars keep their addresses.

| Scale × mode | Channels a bar | Bars a universe | Bar addresses |
|---|---|---|---|
| STD × RGB | 123 | 4 | 1, 124, 247, 370 |
| STD × RGBW | 164 | 3 | 1, 165, 329 |
| STD × DIMMER | 41 | 12 | 1, 42, 83 … |
| EXT × RGB | 171 | 2 | 1, 172 |
| WIDE × RGB | 48 | 10 | 1, 49, 97 … |
| WIDE × RGBW | 64 | 8 | 1, 65 … 449 |

Example, STD × RGB from universe 1: flow A (stereo) is bars 1-2 at universe 1, addresses 1 and 124; flow B (5.1) is
bars 3-8: universe 1 addresses 247, 370, then universe 2 addresses 1, 124, 247, 370. The 0 VU lamp of the first bar
is fixture 26 at addresses 76-78. `GET /api/meter-sacn` gives the exact map now (`map.bars`: flow, label, channel,
universe, first and last address).

`unlit` (0 … 100 %, default 0 = black) dims the unlit lamps to that much of their colour, so the bar's scale shows on
the rig. `level` (0 … 100 %, default 100) scales every lamp.

### Patching it in a lighting desk

1. Make a fixture profile **"WBS meter lamp"**: RGB, 3 channels (red, green, blue), no dimmer channel. For `RGBW` a
   4-channel RGBW profile; for `DIMMER` a 1-channel dimmer.
2. Patch 41 of them for each bar (16 for WIDE, 57 for EXT) from the bar's address, one after the other (3 channels
   apart), in the universes of `map.universes`. Most desks can patch "41 × RGB at 1.1 offset 3".
3. Lay them out as the meters are: fixture 1 at the bottom, PK at the top.
4. The source is named `WBS METERS` (the lighting: `WBS LIGHTING`), priority 100. Raise or lower `priority` if the
   desk merges it with another source of the same universes (the highest priority wins a universe).

## 2. The LIGHTING bucket (X780 – X782)

- **X780 LIGHT SCENES:** the SCENE ring (the armed cue: NEWS, INTERVIEW, WIDE, DRAMATIC, PROMO, BLACKOUT, and stored
  scenes), CUE GO (fade to the armed cue, then arm the next), CUE BACK (fade to the cue before the live one), FADE
  (cut, 1, 2, 3, 5, 10 s), the LIVE screen, the MASTER fader.
- **X781 LIGHT CHANNELS:** one per floor (STUDIO A, STUDIO B; up to 8): KEY, FILL, BACK, SET faders. A fader moved
  during a fade stops that channel's fade (the hand wins).
- **X782 sACN OUT:** the lighting's own DMX OUTPUT key, PROTOCOL (`SACN`, the default, or `ART-NET`), UNIVERSE, SLOTS,
  PRIORITY (sACN only) and the NODE screen (the destination; click it to type an address).

The patch: **one universe a floor** (floor n = `universe + n`, default from 101). Each zone (KEY 0, FILL 1, BACK 2,
SET 3) has **24 fixtures**, so a floor has 96: fixture n (0 … 23) of zone k is at `address + (k × 24 + n) × slots`.
`DIM` 1 slot (intensity), `DIM+CCT` 2 slots (intensity, then colour temperature 0 = 3200 K … 255 = 5600 K). Default
DIM+CCT: KEY 1-48, FILL 49-96, BACK 97-144, SET 145-192.

## 3. On the wire

| | |
|---|---|
| Protocol | ANSI E1.31-2018 data packets (root, framing, DMP layers), null START code, 1 … 512 slots |
| Port | **UDP 5568**, out only (the Tap listens for nothing) |
| Multicast (default) | universe *u* → **239.255.(u ÷ 256).(u mod 256)**, TTL 1 (the local network), on the interface of the setting `interface` (by name or IPv4 address; `""`, the default, = the system picks; an interface that cannot be used sends nothing and `error` says why) |
| Unicast | `dest` = one IPv4 (Internet Protocol version 4) address: every universe goes there (a node that does not join groups). An IPv6 (Internet Protocol version 6) address is refused with a message; a saved destination that cannot be used sends nothing and `error` says why |
| Rate | at most **44 packets a second for each universe**; a changed universe goes at once, then three repeats; an unchanged one a keep-alive each 800 ms |
| Sequence | one counter for each universe |
| Universe discovery | every 10 s the universes being sent are listed on universe 64214 (239.255.250.214; to the one address when the destination is unicast) |
| End | SACN off, a new destination, a smaller map, or a stop of the Tap (quit, restart, upgrade): three packets with "stream terminated" for each universe, so a desk lets go at once |
| CID | a UUID made at the first start and kept in `meter-sacn.json` / `lighting.json` beside the log |
| Priority | 0 … 200, default 100 |

The load: STD × RGB is about one universe for four mono channels; 64 universes at 44 Hz is about 1.8 MB/s, only while
the meters move (unchanged universes drop to the keep-alive).

### Art-Net (the LIGHTING bucket only)

| | |
|---|---|
| Packet | ArtDmx (Art-Net 4, protocol version 14), 512 slots |
| Port | **UDP 6454**, out only |
| Destination | unicast only: `dest` = the node's IPv4 address; without one nothing is sent and `error` says so |
| Port-Address | the universe number itself (universe 101 is Net 0, Sub-Net 6, Universe 5); none above 32767 |
| Rate | at most 44 packets a second for each universe; an unchanged one each 800 ms |
| Not sent | `ArtPoll` discovery, `ArtSync`; Art-Net has no priority and no stream termination |

## 4. Controls

### HTTP

| | |
|---|---|
| `GET /api/meter-sacn` | the settings, `does`, `running`, `sent`, `packets_per_s`, `error`, `refused`, `metered`, `map` |
| `GET /api/meter-sacn/flows` | every born audio flow (`flow`, `label`, `channels`): what `meters` can name |
| `POST /api/meter-sacn` | any of `enabled, universe, address, mode, scale, law, colours, unlit, level, priority, dest, interface, meters, every_flow, max_universes, name, readdress`; checked whole (a bad field changes nothing), then saved to `meter-sacn.json` |
| `GET /api/lighting` | the desk (floors, channels, scenes, live, armed, fade, master), the output settings, `patch`, `packets_per_s` |
| `POST /api/lighting` | settings `{enabled, protocol, universe, address, footprint, priority, dest, name, fade_s, master, floors}`, a fader `{floor, ch, level}` / `{floor, ch, cct}`, `{go: true}`, `{back: true}`, `{armed}`, `{goto}`, `{store, scene_name?, floor?}`; saved to `lighting.json` |
| `GET /api/plugins` | each plugin's device: `meter-sacn` / `lighting`, kind `sacn-source`, `on`, `reads` (the metered flows), `extra.does`, `extra.universes`, `extra.packets_per_s` |

### Parameters (IS-12 properties, IS-07 tallies, LOGIC, the API card: `/api/params`)

| Path | Kind | |
|---|---|---|
| `meter-sacn/enabled` | bool | **SACN DMX OUTPUT** (default off) |
| `meter-sacn/universe` | 1 … 63999 | the first universe |
| `meter-sacn/address` | 1 … 512 | the first address |
| `meter-sacn/mode` | RGB / RGBW / DIMMER | the fixture |
| `meter-sacn/unlit` | 0 … 100 % | the unlit lamps |
| `meter-sacn/priority` | 0 … 200 | sACN priority |
| `meter-sacn/dest` | text | "" = multicast, else one IPv4 address |
| `meter-sacn/scale`, `/law`, `/colours`, `/level` | | as above |
| `meter-sacn/interface` | text | "" = the system picks, else a network interface by name or IPv4 address |
| `meter-sacn/every_flow` | bool | with no list, every born flow (default off) |
| `meter-sacn/max_universes` | 1 … 1024 | the universe limit |
| `meter-sacn/readdress` | action | lay the bars out afresh |
| `lighting/enabled`, `/universe`, `/priority`, `/dest` | | the lighting output |
| `lighting/protocol` | SACN / ART-NET | the lighting's protocol |
| `lighting/armed` (enum), `lighting/go`, `lighting/back` (actions), `lighting/fade`, `lighting/master` | | X780 |
| `lighting/floor/<n>/key`, `/fill`, `/back`, `/set` | 0 … 1 | X781 |

### How to turn it on

- **The key:** SACN DMX OUTPUT, on SETTINGS ▸ METERS, on the POD-22's deep settings (hold its model number) and on the
  Tap page. Lit = on; its lamp blinks while packets go, and the screen beside it shows the packets a second.
- **Or** `curl -X POST localhost:8467/api/params -d '{"path":"meter-sacn/enabled","value":true}'`, or IS-12
  `meter-sacn/enabled`.
- The install profile must be `full` or `lab` (the profile's transmit gate).

## 5. Tests

`cargo test -p wbs-sacn -p wbs-x-meter-sacn -p wbs-x-lighting`: the packet byte for byte against E1.31 Table 4-1
(lengths 0x726e / 0x7258 / 0x720b for a full universe), the rate limit, repeats, keep-alive and termination on a
receiver at 127.0.0.1 on a random port (never the multicast group), the patch tables above, the POD-22 movement, the
mirror of the face's tables (CI reads them from the XTM at `XTM_REF`, and a missing table fails there), a stopped writer
going dark, the kept addresses, the withheld universes, and a meter and a floor end to end over UDP; the ArtDmx packet byte for byte, its keep-alive
and sequence.
