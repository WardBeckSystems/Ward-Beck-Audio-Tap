# x-gfx — GRAPHICS (MXL VIDEO ▸ GRAPHICS BUCKET)

GRAPHICS (MXL VIDEO ▸ GRAPHICS BUCKET): X770 CG (OGraf templates in the mxl-browser-source, MIT, its own container), X771 CLOCK / TIMER GFX and X772 PROMPTER (pages the Tap serves to a browser source); each control an IS-12 parameter.

The crate `wbs-x-gfx` is a plugin of the Ward-Beck Audio Tap (MXL VIDEO). Its face is in the XTM; its engine, routes and
parameters are here (`src/plugin.rs` declares the parameters).

<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->
## Control by a protocol

Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under `1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: `Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: `wbsIs12ObjectTable`). By RPC, `gfx/cg/layer` is `GetGfxCgLayer` and `SetGfxCgLayer`; by OSC, the address `/gfx/cg/layer`.

A set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).

Module (device name): `gfx`.

| Path | Label | Kind | Read | Set | RPC |
|---|---|---|---|---|---|
| `gfx/cg/layer` | X770 CG · LAYER | number 1 … 8, step 1 | yes | yes | `GetGfxCgLayer`, `SetGfxCgLayer` |
| `gfx/cg/template` | X770 CG · TEMPLATE | text | yes | yes | `GetGfxCgTemplate`, `SetGfxCgTemplate` |
| `gfx/cg/field` | X770 CG · FIELD | text | yes | yes | `GetGfxCgField`, `SetGfxCgField` |
| `gfx/cg/value` | X770 CG · FIELD TEXT | text | yes | yes | `GetGfxCgValue`, `SetGfxCgValue` |
| `gfx/cg/take` | X770 CG · TAKE | action | – | yes (on air) | `FireGfxCgTake` |
| `gfx/cg/next` | X770 CG · NEXT | action | – | yes (on air) | `FireGfxCgNext` |
| `gfx/cg/clear` | X770 CG · CLEAR | action | – | yes (on air) | `FireGfxCgClear` |
| `gfx/cg/on_air` | X770 CG · ON AIR | bool | yes | – | `GetGfxCgOnAir` |
| `gfx/clock/face` | X771 CLOCK GFX · FACE | enum: clock, timer-a, timer-b, clock-a, a-b | yes | yes | `GetGfxClockFace`, `SetGfxClockFace` |
| `gfx/clock/zone` | X771 CLOCK GFX · ZONE | enum: local, UTC, America/St_Johns, America/Halifax … (13 values) | yes | yes | `GetGfxClockZone`, `SetGfxClockZone` |
| `gfx/clock/style` | X771 CLOCK GFX · STYLE | enum: bug-tr, bug-tl, lower, full | yes | yes | `GetGfxClockStyle`, `SetGfxClockStyle` |
| `gfx/clock/page` | X771 CLOCK GFX · PAGE | action | – | yes (on air) | `FireGfxClockPage` |
| `gfx/clock/shows_page` | X771 CLOCK GFX · PAGE LAMP | bool | yes | – | `GetGfxClockShowsPage` |
| `gfx/prompter/speed` | X772 PROMPTER · SPEED | number 0 … 300 px/s, step 5 | yes | yes | `GetGfxPrompterSpeed`, `SetGfxPrompterSpeed` |
| `gfx/prompter/size` | X772 PROMPTER · SIZE | number 24 … 120 px, step 1 | yes | yes | `GetGfxPrompterSize`, `SetGfxPrompterSize` |
| `gfx/prompter/playing` | X772 PROMPTER · PLAY | bool | yes | yes | `GetGfxPrompterPlaying`, `SetGfxPrompterPlaying` |
| `gfx/prompter/mirror` | X772 PROMPTER · MIRROR | bool | yes | yes | `GetGfxPrompterMirror`, `SetGfxPrompterMirror` |
| `gfx/prompter/uppercase` | X772 PROMPTER · UPPERCASE | bool | yes | yes | `GetGfxPrompterUppercase`, `SetGfxPrompterUppercase` |
| `gfx/prompter/script` | X772 PROMPTER · SCRIPT | text | yes | yes | `GetGfxPrompterScript`, `SetGfxPrompterScript` |
| `gfx/prompter/home` | X772 PROMPTER · HOME | action | – | yes | `FireGfxPrompterHome` |
| `gfx/prompter/page` | X772 PROMPTER · PAGE | action | – | yes (on air) | `FireGfxPrompterPage` |
| `gfx/prompter/line` | X772 PROMPTER · LINE | number 0 … 1000000, step 1 | yes | – | `GetGfxPrompterLine` |
<!-- /made:protocols -->
