# Defects seen while drawing the block diagrams (2026-12-27)

Found by reading the code. None was reproduced or tested. Paths are relative to the module repository unless they
start with a repository name.

## Audio and behaviour

- Faders: auxiliaries 5 to 8 are silent (`rust/src/mix.rs:83`, `rust/src/worker.rs:491`, while `rust/src/body.rs:265` accepts 1 to 8).
- Faders: a patched sub-group meter omits the SUB bus and is before the inserts (`rust/src/worker.rs:443`).
- Old audio can replay: Crossover `rust/src/lib.rs:74`; FIR-Filter `rust/src/lib.rs:256`; Ward-Beck-Plugin-Core `inserts/src/delay.rs:37`; Pitch-Shifter `rust/src/lib.rs:399`; Matrix-Mixer `rust/src/matrix.rs:119`.
- Allocation on the audio path: Cinema-Processor `rust/src/decoder.rs:401`; Long-Delay `rust/src/lib.rs:235,324,326`; Crossover `rust/src/lib.rs:66`.
- Ambient-Compensator: the gain slew depends on the block size (`rust/src/lib.rs:113`).
- Loudness page: no −10 LU relative gate (`web/dsp/loudness.ts:36,126`); high-pass numerator differs from the Rust meters (`web/dsp/k-weighting.ts:37`).
- Transfer-Function: a lead of more than 16 samples puts the impulse peak off the display (`rust/src/lib.rs:333,415`).
- Trim: the `now_db` meter omits the FINE trimmers (`rust/src/lib.rs:241`).
- Cinema-Processor: steering lamps keep old values in PASSIVE and THROUGH (`rust/src/decoder.rs:397`).

## Protocols and data

- ANC: captions and SCTE triggers use the same multicast group and port (`rust/captions/src/send.rs:33`, `rust/src/scte.rs:55`).
- NMOS-IS-07: a body over 1 MiB is cut, not refused (`rust/src/http.rs:95`).
- MOS: heartbeats from the upper and query connections go to the lower port (`rust/src/link.rs:355`); no idle timeout seen (`rust/src/link.rs:297`).
- AES70: the object filter decodes only `%2F` (`rust/src/plugin.rs:33`); subscriptions accept any object number (`rust/src/server.rs`).
- SMPTE-ST2138: `/connect` accepts any HTTP method (`rust/src/server.rs:468`).
- Stream-Deck: the redraw check can miss a change (`rust/src/deck.rs:126,137`).
- SNMP: advertises the retransmit endpoint that it refuses (`rust/src/lib.rs:216,257`).

## Profiles that miss parameters

- MIDI: `midi/buckets/send` and `midi/buckets/receive`. AES70: `aes70/control`.
- Crossover `align`, Variable-Filter `type` and `family`, FIR-Filter `type`, Parametric-EQ `shape`.
- Studio-Clock lists 12 `ltc/…` parameters that its code does not implement.
