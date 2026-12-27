<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# Discovery of the Tap's ports

[Issue 114](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/114). The owner's answer (2026-12-26): "yes there
should be discovery per active port". The issue asks for the interpretation to be written before it is built. This page
is that interpretation. **The owner has not approved it yet.**

## What "discoverable" means here

A caller of the Tap can ask which ports exist and which of them are open now, without reading the source or the manual.

- **The one declaration** stays the port table, `core/linux/tap-ports.tsv`. The firewall rules, the binds and the manual
  already come from it.
- **The question** is `GET /api/ports`. It changes nothing. It answers on the port of the API (Application Programming
  Interface), 8467, to the callers that can already read it.
- **Active** means that a process of the Tap holds a socket for that row at the time of the question: a TCP
  (Transmission Control Protocol) socket that listens, or a UDP (User Datagram Protocol) socket with no peer.
- **Nothing new goes on the network.** There is no new announcement and no new listener. The Local only profile is as
  before.

## The answer

```json
{
  "supported": true,
  "rows": [
    {"service": "tap-http", "protocol": "tcp", "port": "8467", "tier": "never", "owner": "tap",
     "bind": "wbs-bind", "callers": "token", "what": "The XTM and the Tap API",
     "active": true, "sockets": [{"protocol": "tcp", "address": "127.0.0.1", "port": 8467, "process": "supervisor"}]}
  ],
  "other": [{"protocol": "udp", "address": "0.0.0.0", "port": 40000, "process": "engine"}],
  "unanswered": []
}
```

| Field | Meaning |
|---|---|
| `rows` | Each row of the port table, but the `retired` ones. |
| `active` | `true` or `false`. `null`: the row gives no number to look for (`any`, `ephemeral`), or the system cannot be asked. |
| `sockets` | The open sockets of the row. `process` is the process of the Tap that holds it (`host/racks.toml`). |
| `other` | Open sockets of the Tap whose number is in no row: a port that the user chose, a port that the system chose, a socket that only sends, or a port that a `WBS_*_PORT` variable moved. |
| `unanswered` | Processes that run and did not give their list. Their sockets are missing from the answer. |

A socket belongs to the narrowest row that holds its number. An `rtp` row takes only a socket that is bound to a
multicast group.

## Limits

- **Linux only.** On Windows and macOS `supported` is `false` and `active` is `null`.
- **Only sockets of the Tap's processes.** A program that the Tap starts (a Companion module, OBS) is not listed.
- **Rows of containers** (`docker`, the lab profile) are looked up by number on the whole computer, so another program
  on the same number also makes the row active. In a profile with no containers these rows are `false`.

## Not decided

- Should the open ports also be **announced on the network**, for example by mDNS (multicast DNS)? Not built.
- Should the XTM (Ward-Beck XTM console) show this list? Not built.
