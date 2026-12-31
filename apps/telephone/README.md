# M447 TELEPHONE

Four SIP (Session Initiation Protocol) telephone lines in the console (XTM.WBSps.ca#266). Each line has its own
account, a mono receive flow `wbs-telephone-<line>`, and a send of up to four flows with automatic mix-minus. The
face is the TELEPHONE module of the XTM (INTERCOM). The line itself (registration, calls, codecs, limits, what is
encrypted, network address translation) is `utils/telephone` and its README. The API (Application Programming
Interface) is `/api/telephone` (`docs/HTTP-API.md`).

## Files, beside the Tap's log

| File | Holds |
|---|---|
| `telephone.json` | the settings of the lines, the chains and the presets; no password |
| `telephone-accounts.json` | the passwords; only the Tap's user can read it |
| `telephone-trusted-certificates.pem` | optional, put there by hand: certificate authorities that the secure lines trust besides the public ones |

## A secure line

`POST /api/telephone {"line": 1, "secure": true}`. Off by default; a line saved before this setting stays plain.

- The line registers again, over TLS (Transport Layer Security), to port 5061 unless `exchange` names a port.
- The exchange's certificate must be for the host in `exchange`, in date, and from a public certificate authority or
  from one in `telephone-trusted-certificates.pem`. For a private exchange: copy its authority's certificate (PEM
  (Privacy-Enhanced Mail) text, several may follow each other) into that file, then set `secure` off and on (the
  file is read when the line starts). `GET` shows `trusted_certificates`: the file is there.
- A certificate that fails shows as `registration: "failed"` with the reason in `error`; nothing is sent to that
  exchange. There is no setting that skips the check.
- The audio is encrypted (SRTP, the Secure Real-time Transport Protocol, AES_CM_128_HMAC_SHA1_80, SDES keys). The
  exchange must have that turned on for the account (Asterisk: `media_encryption=sdes`).
- The line makes and takes no plain call: a dial that the exchange would answer plain ends with the reason in
  `last_end`; a plain caller is refused and does not ring.

## Tests

- `cargo test -p wbs-phone`: the settings, mix-minus (a null test), presets, the files.
- `bash apps/telephone/test-exchange.sh` (needs docker): two lines against a throw-away Asterisk call each other
  with no page open; then two secure lines do the same over its TLS port, first refused until the exchange's
  authority is in the trusted file.

## Trial with a real provider (by hand; not done yet)

Nothing below has been run against a real provider, a real telephone, or through a network address translator.
Only the throw-away Asterisk on this computer's docker network has been used. Needs: an account (host, user,
password; whether the provider has TLS and SRTP), a telephone to call from and to, and the Tap on the network it
will really use. Try it off air.

1. **Registration.** In the face, line 1, ACCOUNT: the provider's host as EXCHANGE (with `:port` if not 5060),
   USER, PASSWORD, SAVE. Expect the green lamp and `"registration": "registered"` in `GET /api/telephone` within
   10 seconds. If `failed`: read `error`. A provider that needs a separate authentication name, an outbound proxy or
   a domain other than the host will fail here: that is not built.
2. **It stays registered.** Leave it 10 minutes with no page open. Expect `registered` all the time, and the
   provider's own page showing the line online.
3. **Incoming.** Call the line's number from the telephone. Expect the number on the face, ANSWER winking. ANSWER:
   the call is connected, the caller hears nothing from the console yet and is not on the receive flow. ON AIR: the
   caller is on `wbs-telephone-1` and hears the send sources. Check both directions by ear, and the meters.
4. **Incoming after a pause.** Wait 5 minutes without touching anything, call again. If it does not ring, the
   network address translator has closed the path between two renewals (see `utils/telephone/README.md`): note it.
5. **Outgoing.** Type the telephone's number (as the provider wants it, with `+` or prefix), DIAL. Expect ringing
   on the telephone; answer; `"call": "connected"`; ON AIR; both directions by ear.
6. **Mix-minus.** Put the programme that carries the caller in SEND. Expect LEFT OUT on that source, and the caller
   does not hear their own voice back.
7. **Keys (DTMF).** During a call to a service with a menu (a voice mail, a conference bridge), type digits and
   DIAL. The line sends the tones in the audio only (no RFC 4733 events, no SIP INFO). Expect the menu to react; on a
   compressed codec (Opus) it may not: note the codec shown on the face.
8. **Hold.** HOLD: silence both ways, the call stays. HOLD again: audio is back. Then put the call on hold from the
   telephone: the call stays, and comes back.
9. **Drop.** DROP ends the call; the telephone shows it ended. Then call again and hang up on the telephone: the
   line goes idle and `last_end` says so.
10. **Codec.** Note `codec` of each call (Opus, G.722, G.711 A-law or mu-law). If the provider lets the account
    choose codecs, try wideband (G.722 or Opus) and the plain telephone codec; check by ear that wideband is wider.
11. **Callers who wait.** During a call, call the number from a second telephone (if the provider gives the account
    more than one call at a time). Expect it under WAITING, and ringing on the line when the first call ends.
12. **Recovery.** With no page open: pull the network cable for a minute, put it back. Expect `registered` again
    within 2 minutes, and an incoming call to ring. Restart the Tap: the same.
13. **A long call.** Hold one call for 30 minutes on air. Expect no drop and no growing delay.
14. **Through an address translator.** If the Tap is behind a router and the provider is on the internet, steps 3,
    4 and 5 are that test. One-way audio or none means the provider does not send its audio back to where the
    line's audio comes from; the line has no STUN, TURN or ICE to help.
15. **Secure, if the provider has TLS and SRTP.** `POST /api/telephone {"line": 1, "secure": true}`, with the
    provider's TLS host (and port if not 5061) as EXCHANGE. Expect `registered`. Repeat steps 3, 5, 7, 8, 9. A
    provider with TLS but without SRTP on the account will refuse the dial, and its calls will not ring: that is
    the line refusing a plain call, as designed. A private exchange: put its authority in
    `telephone-trusted-certificates.pem` first.
16. **The certificate check.** Set EXCHANGE to the provider's address in numbers in place of its name, secure on.
    Expect `failed` with a certificate reason in `error` (the certificate is for the name).

Write down for each step: worked or not, the codec, what `error` and `last_end` said.
