# Telephone line

One SIP (Session Initiation Protocol) telephone line, one mono channel each way (XTM.WBSps.ca#266): the library of
the M447 TELEPHONE module (`apps/telephone`: flows, mix-minus, caller chain; the face is in the XTM) and a command
line trial.

```sh
cargo build --manifest-path utils/telephone/Cargo.toml
WBS_SIP_PASSWORD=... wbs-telephone exchange.example:5060 101 --dial 102 --tone 700 --listen 1900 --seconds 10
WBS_SIP_PASSWORD=... wbs-telephone exchange.example:5060 102 --answer --tone 1900 --listen 700
WBS_SIP_PASSWORD=... wbs-telephone exchange.example:5061 101 --secure --dial 102        # encrypted, see below
```

## Library

[rsipstack](https://github.com/restsend/rsipstack) (MIT) does the SIP messages, transactions and dialogs; it is
Rust, so the line builds wherever the Tap does, with no C library to install. baresip (BSD-3-Clause), the other
candidate, brings its own media engine in C, which the console flows would have to be bridged into.

## Security: what is and is not there

- **Plain unless the line is set secure.** A plain line sends SIP over UDP (User Datagram Protocol) and the audio
  as plain RTP (Real-time Transport Protocol): a trusted network only. A secure line (next section) encrypts both.
- **Credentials.** The password is held in memory only; the trial takes it from the environment, never from the
  command line, and writes nothing. The module stores it in a file that only
  the Tap's user can read (`telephone-accounts.json`), never sends it back to a page and does not log it.
- **Against abuse.** SIP from the exchange's address only; audio from the address of the call's description only;
  one call at a time, three callers waiting (the next gets busy); only digits, `*`, `#` and a leading `+` can be dialled; a call ends after
  the longest call time (4 hours in the trial); nothing is answered unless asked. Not there: a list of numbers that
  may or may not be dialled (toll fraud: set that on the exchange too).

## Secure lines

Off by default: a line is plain until its account has `security` (the module: `"secure": true`; the trial:
`--secure`). A secure line:

- **Signalling over TLS (Transport Layer Security)**, one connection from the line to the exchange (port 5061 unless
  another is given) that carries the registration and the calls both ways; rsipstack's `rustls` part with ring.
  Plain SIP packets are not answered by a secure line.
- **The exchange's certificate is always checked**: for the name the operator gave as the exchange, in date, and
  from a trusted authority. Trusted are the public authorities (the list of Mozilla in the webpki-roots crate, as
  CODEC LINK) and the PEM (Privacy-Enhanced Mail) certificates given in `Security::authorities`. That is how a
  private exchange is trusted: give its authority's certificate (the module reads the file
  `telephone-trusted-certificates.pem` beside the Tap's log; the trial takes `--authorities FILE`). An exchange's own
  self-signed certificate works there too when it is not marked as an authority (the test in `tests/secure.rs`);
  one that is marked as an authority (what `openssl req -x509` makes by default) was not tried. No setting skips the
  check. An exchange that fails it is sent nothing, so no password.
- **Audio as SRTP (Secure Real-time Transport Protocol, RFC 3711)**, suite AES_CM_128_HMAC_SHA1_80, the key of
  each direction in the call's description (`a=crypto`, SDES, RFC 4568; `src/protection.rs`). A packet that is not
  authentic, or that comes a second time, is not played.
- **No plain call, ever.** A dial offers `RTP/SAVP` only; an answer that is plain or has no usable key ends the
  call ("the answer has no encrypted ... audio"); a caller with a plain offer gets 488; a change of a call to plain
  is refused and the call goes on encrypted.

Not there: DTLS-SRTP (the keys of WebRTC), other suites (AES 256, GCM), a key index (MKI) in the packets, RTCP
(the line sends and reads none, plain or secure), a certificate of the line's own (mutual TLS), `sips:` addresses
(the line uses `;transport=tls`), DNS SRV lookup of the exchange. Encryption ends at the exchange: what it does on
its other leg is its own matter.

## Network address translation (NAT)

What the line does today, from the code; none of it has been tried through a real address translator.

- Each request carries `rport`, so the exchange answers to the port the request came from.
- The registration reads `received` and `rport` from the exchange's answer and registers that public address as its
  contact (rsipstack does this).
- A registration is asked for 120 seconds and renewed at half the time granted. Nothing else keeps a UDP path open:
  no keep-alive packets, no OPTIONS. A translator that forgets a UDP path sooner than the renewal loses incoming
  calls in between. A secure line holds one TCP connection instead, which the exchange can call back on.
- The call's description carries the computer's own (private) address and port, and so does the contact of a call
  on a plain line. There is no STUN, TURN or ICE. Audio through a translator therefore works only with an exchange
  that sends its audio back to where the line's audio comes from ("symmetric RTP"; Asterisk: `rtp_symmetric`,
  `force_rport`, `rewrite_contact`). The line sends and receives on one port, which makes that possible.
- Audio is taken only from the address in the exchange's description.

## Codecs

Opus (48 kilohertz, mono, 32 kbit a second, with forward error correction; RFC 7587), else G.722 (wideband, 16
kilohertz), else G.711 A-law or mu-law. A dial offers all four, Opus first; a caller's offer that holds Opus or G.722
is answered with it wherever it stands in the list; without them, the first G.711 law of the caller's list is taken.
G.722 comes from [audio-codec](https://github.com/restsend/audio-codec) (MIT); Opus is libopus, built from its source
by the [opus-codec](https://crates.io/crates/opus-codec) crate, as in WEB RTC. A lost Opus packet is filled in by the
decoder.

## Callers who wait

A line has one call. Up to three more callers ring behind it, unanswered, the longest waiting first; when the line is
free that caller rings on it. A fourth gets busy. A caller who gives up leaves the queue. The exchange's own ring time
limits how long a caller waits.

## Test

`cargo test` needs no exchange: among others the key derivation and key stream of RFC 3711 (appendix B), a whole
packet of the reference library libsrtp, and a stand-in exchange over TLS with a certificate made for the test
(`tests/secure.rs`).

`bash utils/telephone/test-exchange/run.sh` builds a throw-away Asterisk in docker (run apart, not linked), runs the
tests against it and removes the container. No port is published. The exchange has a TLS port with a certificate
from an authority of its own image; extensions 106 and 107 take encrypted audio only, 108 plain audio only.
