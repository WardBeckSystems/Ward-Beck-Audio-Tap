<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# Discovery of the Tap's ports

[Issue 114](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/issues/114). The owner's answer (2026-12-26): "yes there
should be discovery per active port". It also says that the interpretation is to be written on the issue before building.
That was not done: the interpretation is this page, written together with the code. It was taken as built on
2026-12-31 (WardBeckSystems/WBSps.ca-Site-building-tools#132), in a run without the owner: **the owner can still change it.**

## What "discoverable" means here

A caller of the Tap can ask which ports exist and which of them are open now, without reading the source or the manual.

- **The one declaration** stays the port table, `core/linux/tap-ports.tsv`. The firewall rules, the binds and the manual
  already come from it.
- **The question** is `GET /api/ports`. It changes no setting. It answers on the port of the API (Application
  Programming Interface), 8467, to the callers that can already read it. Unlike the other `/api/` questions it is no
  want (`wbs_common::demand`): it does not wake an idle Tap, and a caller that asks again and again does not keep it
  awake. An idle Tap answers with the sockets that are open while it is idle.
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
     "moved_to": [], "active": true, "sockets": [{"protocol": "tcp", "address": "127.0.0.1", "port": 8467, "process": "supervisor"}]}
  ],
  "other": [{"protocol": "udp", "address": "0.0.0.0", "port": 40000, "process": "engine"}],
  "unanswered": [],
  "adapters": [
    {"name": "wlp2s0", "index": 3, "addresses": ["192.0.2.7"], "medium": "wireless", "medium_from": "system",
     "policy": "local_only", "policy_from": "default", "send_budget": null, "send_budget_from": "default"}
  ],
  "adapter_warnings": ["Network adapter wlp2s0 is wireless: the Tap sends no AES67, …"],
  "adapter_sends": [
    {"adapter": "enp3s0", "module": "aes67", "process": "engine", "packets": 120000, "bytes": 39360000,
     "multicast_packets": 120000, "multicast_bytes": 39360000, "packets_each_second": 1000, "bytes_each_second": 328000,
     "dropped": 0, "errors": 0, "stopped": null}
  ]
}
```

| Field | Meaning |
|---|---|
| `rows` | Each row of the port table, but the `retired` ones. |
| `moved_to` | The ports that a `WBS_*_PORT` or `WBS_MOS_*` variable gave the service in place of the default in `port`. A socket on one of them belongs to the row. The firewall rule stays on the default. |
| `active` | `true` or `false`. `null`: the row gives no number to look for (`any`, `ephemeral`), or the system cannot be asked. |
| `sockets` | The open sockets of the row. `process` is the process of the Tap that holds it (`host/racks.toml`). |
| `other` | Open sockets of the Tap whose number is in no row: a port that the user chose, a port that the system chose, or a socket that only sends. |
| `unanswered` | Processes that run, or start, and did not give their list. Their sockets are missing from the answer. |
| `adapters` | Each network adapter of this computer, on every system ([DEPLOYMENT.md](DEPLOYMENT.md#network-adapters-and-wi-fi)). `medium`: `loopback`, `wired`, `wireless`, `virtual` or `unknown` (the system does not tell; never a guess). `policy`: `local_only` or `full`. `medium_from`, `policy_from`: `tap.json` when a person chose it. |
| `adapter_warnings` | What a person must know: an adapter in use that is local only, with the line of `tap.json` that opens it, a wireless adapter that `tap.json` opens in a profile that sends, and each module whose senders were stopped because they passed the send budget of an adapter. |
| `send_budget` (in `adapters`) | The most that one module may send by the adapter each second, `{"packets", "bytes"}`, or `null` for no limit. `send_budget_from`: `tap.json` when a person chose it. |
| `adapter_sends` | What each process of the Tap sent by each adapter, for each module (`aes67`, `sap`, `sacn`, `art-net`, `transport-stream`, `other`), since the process started. The bytes have the IPv4 and UDP headers (28 for each packet). `packets_each_second`, `bytes_each_second`: the last second measured. `dropped`: packets over the send budget, which did not leave. `errors`: packets that the system did not take. `stopped`: the reason, when the module's senders on the adapter were stopped. Packets to this computer itself are not counted, and those of a process in `unanswered` are missing. |

A socket belongs to the narrowest row that holds its number. An `rtp` row takes only a socket that is bound to a
multicast group.

## Limits

- **A UDP socket with a peer is not listed.** It hears that peer only, so nobody else can call it. `ss -uan` shows it
  as `ESTAB`: a list of `ss` is longer than this answer.
- **The answer is one moment.** A socket that opens or closes while the processes answer can be missing.

- **Linux only.** On Windows and macOS `supported` is `false` and `active` is `null`.
- **Sockets of the Tap's processes and of the GStreamer programs that they start** (`gst-launch-1.0`, under the name of
  the process that started it). Other programs that the Tap starts (a Companion module, OBS) are not listed.
- **A GStreamer receiver is in `other`, not in the `rtp` row.** Its socket is bound to `0.0.0.0`, not to the multicast
  group (seen with GStreamer 1.24.2), so the row does not count it.
- **Rows with no number** (`any`, `ephemeral`: rack processes, the PTZ and TALLY TSL (tally protocol) inputs, the
  transport stream receiver, WEB RTC, TELEPHONE) never say which socket is theirs. Their sockets are in `other`, with
  the process name only.
- **Rows of containers** (`docker`, the lab profile) are looked up by number on the whole computer, so another program
  on the same number also makes the row active. In a profile with no containers these rows are `false`.

## Not decided

- Should the open ports also be **announced on the network**, for example by mDNS (multicast DNS)? Not built.
- Should the XTM (Ward-Beck XTM console) show this list? Not built.
