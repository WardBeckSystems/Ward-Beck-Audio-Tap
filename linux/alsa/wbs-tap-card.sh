#!/bin/sh
# Plays the raw 16 channels of the ALSA (Advanced Linux Sound Architecture) card "wbs_tap" into the TAP CARD sink
# (apps/mxl/src/tapcard.rs: the MXL (Media eXchange Layer) flow wbs-tap-card). wbs-tap.asoundrc starts it; the standard
# input: 16 channels, `S32_LE`, 48 kilohertz.
while :; do
  pacat --playback --raw --device=wbs_tap_card --format=s32le --rate=48000 --channels=16 --channel-map=aux0,aux1,aux2,aux3,aux4,aux5,aux6,aux7,aux8,aux9,aux10,aux11,aux12,aux13,aux14,aux15 --latency-msec=40 --property=node.dont-reconnect=true --client-name="TAP CARD" 2>/dev/null && exit 0
  # no card: throw one second away, so the app that plays never waits
  timeout 1 cat >/dev/null && exit 0
done
