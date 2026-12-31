<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# Plugin contract of the Audio Tap

This document tells you how to add an application to the Ward-Beck Audio Tap. The source is `plugin/src/`
(crate `wbs-plugin`). The source is correct if this document is different.

## New in the contract (newest first)

| Date | Change |
|---|---|
| 2026-12-24 | New domains: `LabTestBench`, `Captioning`, `Synchronization` (NTP, Network Time Protocol, and PTP, Precision Time Protocol), `Clocks`. |
| 2026-12-23 | `/api/modules` changes the install choice while the Tap runs. |
| 2026-12-23 | The domain `CAPTURE` has the new name `Recording`. |

## Rules

- An application depends only on `plugin/` and `utils/`. It does not depend on a different application.
- An application gets data from a different application through `plugin/src/services.rs`. Each service has an inert
  default. Thus a build can leave out each application.
- `cargo test` checks these rules (`host/tests/modular.rs`).

## The `Plugin` trait

All methods except `name` have a default.

| Method | Use |
|---|---|
| `name()` | Short name for the log and `/api/plugins`. |
| `start()` | Starts the background work. The host calls it after all plugins are registered. |
| `get(path, query)` | Answers a GET. Give `Some` only for your route. |
| `post(path, body)` | Answers a POST. |
| `post_bytes(path, body)` | Answers a binary POST (`/api/ingest/…`). |
| `egress(path, query)` | Sends data on a WebSocket (`/api/egress/…`). |
| `boot()` | Prints the start-up text. |
| `check()` | Does the self-test for `--check`. |
| `quiet_post(path, body)` | `true` keeps the POST out of the log. Use it if the body has a password. |
| `endpoints()` | Gives the routes. Write `wbs_plugin::endpoints!();` to make the list from your sources. |
| `devices()` | Gives each device that you made, with the flows that it `writes` and `reads`. |

## A socket that listens

Each socket that the code opens is declared (Tap #115), and CI (continuous integration) fails on one that is not:

1. A port that receives has a row in `linux/tap-ports.tsv`: tier, port, `bind` and who may call. The legend is at the top
   of the file. A `profile` row takes its address from `wbs_common::profile::bind_ip("<service>", escape)`.
2. The file that opens the socket has a line in `host/tests/listeners.tsv` with the number of places and the rows.
3. A `control` row names a test that shows a caller off the list cannot write (`WRITE_REFUSAL` in
   `host/tests/listeners.py`).

A socket that only sends is declared in `listeners.tsv` as `send`, with no row. Local only must open nothing that another
computer can use.

## Add an application

1. Make the crate `apps/<name>`. Add `build.rs`:

   ```rust
   fn main() {
       wbs_plugin_build::endpoints();
   }
   ```

2. Implement `Plugin`. Write the route paths as string literals. The build step reads them.

   ```rust
   struct Example;

   impl Plugin for Example {
       wbs_plugin::endpoints!();
       fn name(&self) -> &'static str {
           "example"
       }
       fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
           (path == "/api/example").then(|| Ok(json_reply(&serde_json::json!({"on": false}))))
       }
   }

   pub fn plug() {
       wbs_plugin::register(&Example);
   }
   ```

3. Add the crate to the workspace dependencies.
4. In `host/Cargo.toml`, add it as an optional dependency and add it to the `plugins` feature. The host build calls
   `plug()`.
5. In `host/racks.toml`, add a process line at the end. This keeps the PID (Process Identifier) slots of the other
   processes.
6. If the install choice must list it, add a row to `linux/tap-modules.tsv`.
7. Run `cargo test` and `target/release/ward-beck-audio-tap --check`.

A GET must not do an action. Controllers read each value.

## Answers

| Function in `wbs_plugin::reply` | Answer |
|---|---|
| `json_reply(value)` | 200 with JSON (JavaScript Object Notation). |
| `json_error(status, message)` | `{"error": message}`. |
| `refused(message)` | 409 `{"refused": message}`. The install profile does not permit the action. |

A route that gives `Err` makes the host answer 500.

## Parameters

Declare each control one time, in `plug()`, with `wbs_plugin::params::declare(list)`.

```rust
Param::number("example", "example/1/level", "EXAMPLE 1 · LEVEL", -80.0, 0.0, "dB", 0.1)
    .read("/api/example", "/level_db")
    .write("/api/example", r#"{"level_db": $v}"#)
    .on_air()
```

- Kinds: `boolean`, `number`, `options` (enum), `text`, `action`.
- `read` gives the GET path and a JSON pointer. `write` gives the POST path and a body. `$v` is the value.
- `on_air` marks a parameter that can remove signal from air. It is a mark, not a lock: only an undo asks for `arm`
  first. LOGIC writes nothing, marked or not, until its program is ARMED. No control protocol refuses a marked parameter;
  RPC (`OnAir`) and ST 2138 (the hint `on_air`) tell the controller. What limits a protocol is its CONTROL key (on by
  default) and `WBS_CONTROL_PEERS` ([HTTP-API.md](HTTP-API.md), Access rules).
- `without_undo` marks a parameter of the moment: a listen key (SOLO, PFL, AFL) or a clear key. Its changes are not in
  the change log, so an undo never presses it again. Its value and its revision change as for any other parameter.
- `two_presses("<row>")` names the row of the table of `GET /api/two-presses` that the parameter belongs to (XTM #400).
  While a show is ON AIR, a page asks for a second press before it turns such a parameter on. The Tap reads the mark
  nowhere: `POST /api/params`, LOGIC and every control protocol act on one message. Only a row of the table is a mark.
- `own_tally` marks a parameter whose module sets the tally of the same path itself, at the change
  (`wbs_tally::set`), because the registry reads a value some tenths of a second late (XTM #401: the on-air tallies of
  the FADERS). NMOS IS-07 then writes the registry value of this parameter only when it differs from the tally and the
  tally was quiet for 1 second. So the module is never set back by an older read, and a lost tally comes back.

Each parameter is then available, with the same path, on these protocols:

| Protocol | Port |
|---|---|
| NMOS (Networked Media Open Specifications) IS-12 | 9014 |
| NMOS IS-07 | 9013 |
| Ember+ | 9000 |
| SMPTE (Society of Motion Picture and Television Engineers) ST 2138 | 9015 |
| RPC (Remote Procedure Call) | 9016 |
| OSC (Open Sound Control) | 9017 |
| SNMP (Simple Network Management Protocol), read only | 161 |

A set from a protocol needs the CONTROL switch of that protocol. Only the Full install profile opens these ports to
the network.

The protocols serve only modules. They do not serve other protocols or finders (`PROTOCOLS` in `plugin/src/lib.rs`).

## MXL flows and domains

MXL (Media eXchange Layer) flows are in shared memory. An application that makes flows must declare one `App`:

```rust
wbs_plugin::shape::App { name: "AUTOMIX", model: "D4N", domain: wbs_plugin::shape::Domain::Mixers, flows: &["wbs-a566-bus", "wbs-a566-pilot"] }
```

Call `wbs_plugin::shape::declare` with it one time. `flows` holds the start of each flow identifier. The transmitters
put the name and the shape of the domain in the SDP (Session Description Protocol). `host/tests/sdp_paths.rs` fails
if a crate makes flows and declares no `App`. `plugin/src/path.rs` holds the description of the signal path.

## Related

[HTTP-API.md](HTTP-API.md) · [PROCESSES.md](PROCESSES.md) · [INSTALL-PROFILES.md](INSTALL-PROFILES.md)
