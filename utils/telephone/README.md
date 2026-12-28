# Telephone line

One SIP (Session Initiation Protocol) telephone line, one mono channel each way (XTM.WBSps.ca#266): the library of
the M447 TELEPHONE module (`apps/telephone`: flows, mix-minus, caller chain; the face is in the XTM) and a command
line trial.

```sh
cargo build --manifest-path utils/telephone/Cargo.toml
WBS_SIP_PASSWORD=... wbs-telephone exchange.example:5060 101 --dial 102 --tone 700 --listen 1900 --seconds 10
WBS_SIP_PASSWORD=... wbs-telephone exchange.example:5060 102 --answer --tone 1900 --listen 700
```

## Library

[rsipstack](https://github.com/restsend/rsipstack) (MIT) does the SIP messages, transactions and dialogs; it is
Rust, so the line builds wherever the Tap does, with no C library to install. baresip (BSD-3-Clause), the other
candidate, brings its own media engine in C, which the console flows would have to be bridged into.

## Security: what is and is not there

- **Not encrypted.** SIP goes over UDP (User Datagram Protocol), the audio as plain RTP (Real-time Transport
  Protocol). Use a trusted network only. TLS (Transport Layer Security): rsipstack has it behind its `rustls`
  feature, not switched on here. SRTP (Secure Real-time Transport Protocol): rsipstack carries no audio, so it has
  to be added to the audio packets here, with its key in the call's description.
- **Credentials.** The password is held in memory only; the trial takes it from the environment, never from the
  command line, and writes nothing. The module stores it in a file that only
  the Tap's user can read (`telephone-accounts.json`), never sends it back to a page and does not log it.
- **Against abuse.** SIP from the exchange's address only; audio from the address of the call's description only;
  one call at a time (others get busy); only digits, `*`, `#` and a leading `+` can be dialled; a call ends after
  the longest call time (4 hours in the trial); nothing is answered unless asked. Not there: a list of numbers that
  may or may not be dialled (toll fraud: set that on the exchange too).

## Codecs

G.722 (wideband, 16 kilohertz), else G.711 A-law or mu-law. A dial offers all three, G.722 first; a caller's offer
that holds G.722 is answered with it wherever it stands in the list; without it, the first G.711 law of the caller's
list is taken. G.722 comes from
[audio-codec](https://github.com/restsend/audio-codec) (MIT). Opus is not there.

## Test

`bash utils/telephone/test-exchange/run.sh` builds a throw-away Asterisk in docker (run apart, not linked), runs the
tests against it and removes the container. No port is published.
