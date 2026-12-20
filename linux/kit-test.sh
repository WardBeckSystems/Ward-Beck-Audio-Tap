#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
#
# The IP (Internet Protocol) Plant Kit install test (Linux): from nothing to a working plant, timed.
#
#   1 download    the newest Linux release (or nightly)
#   2 install     linux/install.sh (a user service, starts at login)
#   3 tap         the Tap answers on 127.0.0.1:8467
#   4 xtm         XTM (Ward-Beck XTM console) opens at https://xtm.wbsps.ca and may talk to the Tap (CORS (Cross-Origin
#                 Resource Sharing) + private network)
#   5 meters      the meter stream runs and the test signals have level
#   6 discovery   Discovery lists the Tap's own AES67 sender, and its SAP (Session Announcement Protocol) announcement is on the wire
#   7 playback    an AES67 receiver plays that sender back (RTP (Real-time Transport Protocol) packets with audio in them)
#   8 nmos        the NMOS (Networked Media Open Specifications) IS-04 node of the Tap shows up in the registry of the
#                 NMOS toolkit
#
# Usage:
#   bash kit-test.sh               the whole test with a person: downloads, installs, opens XTM, asks what you see
#   bash kit-test.sh --check       self-test: every step that needs no person, against the Tap already running
#   bash kit-test.sh --check --install   the same, but downloads and installs first (no questions)
#   options: --nightly (the nightly build), --port N (default 8467), --keep (leave the test sender on),
#            --profile=P (listen|local|full|lab: given to install.sh; a new install needs it)
#
# The steps follow the Tap's profile (GET /api/profile, shown after step 3): in listen and local the Tap must send and
# announce nothing, so step 6 checks that no transmitter runs, step 7 is skipped and step 8 checks the registry does
# not list the Tap. With TEST MODE off the Tap holds its test flows: step 6 checks none runs and step 7 is skipped.
#
# Exit status: 0 when every step passed, 1 otherwise. A report is written to
# ~/.local/state/ward-beck-audio-tap/kit-test-<time>.txt: send it with anything that got stuck. The report names the
# OS, the Tap version, the browser and each step's own time, and (with a person) ends with "where did you get stuck?".
# It writes your home folder as ~. It holds the computer's network address and the NMOS node name (often the host name).
set -uo pipefail

CHECK=0; INSTALL=1; NIGHTLY=0; PORT=8467; KEEP=0; PROFILE_ARG=""
for argument in "$@"; do
  case "$argument" in
    --check) CHECK=1; INSTALL=0 ;;
    --install) INSTALL=1 ;;
    --nightly) NIGHTLY=1 ;;
    --keep) KEEP=1 ;;
    --port=*) PORT="${argument#--port=}" ;;
    --profile=*) PROFILE_ARG="${argument#--profile=}" ;;
    -h|--help) sed -n '3,29p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $argument (see --help)"; exit 2 ;;
  esac
done
if [ "$CHECK" = 1 ] && [[ " $* " == *" --install "* ]]; then INSTALL=1; fi

TAP="http://127.0.0.1:$PORT"
XTM="https://xtm.wbsps.ca"
STATE="${XDG_STATE_HOME:-$HOME/.local/state}/ward-beck-audio-tap"
mkdir -p "$STATE"
REPORT="$STATE/kit-test-$(date +%Y%m%d-%H%M%S).txt"
START_SECONDS=$(date +%s)
PASS=0; FAIL=0

if [ -t 1 ]; then GREEN=$'\e[32m'; RED=$'\e[31m'; YELLOW=$'\e[33m'; BOLD=$'\e[1m'; NORMAL=$'\e[0m'; else GREEN=; RED=; YELLOW=; BOLD=; NORMAL=; fi
# Why: the report goes to people outside the team, so the home folder (it holds the user name) is written as ~.
log() { local line="$*"; printf '%s\n' "${line//$HOME/\~}" >> "$REPORT"; }
elapsed_seconds() { echo $(( $(date +%s) - START_SECONDS )); }
ok() { PASS=$((PASS+1)); printf '  %s✔%s %s\n' "$GREEN" "$NORMAL" "$1"; log "PASS $(elapsed_seconds)s $1"; }
no() { FAIL=$((FAIL+1)); printf '  %s✘%s %s\n' "$RED" "$NORMAL" "$1"; [ -n "${2:-}" ] && printf '    %s%s%s\n' "$YELLOW" "$2" "$NORMAL"; log "FAIL $(elapsed_seconds)s $1${2:+ :: $2}"; }
skip() { printf '  %s–%s %s\n' "$YELLOW" "$NORMAL" "$1"; log "SKIP $(elapsed_seconds)s $1"; }
# Why: each report must show which step took the time, not only the time since the start.
STEP=""; STEP_START=0
step_end() { [ -n "$STEP" ] && log "-- $STEP took $(( $(elapsed_seconds) - STEP_START ))s"; STEP=""; }
step() { step_end; STEP="$1"; STEP_START=$(elapsed_seconds); printf '\n%s%s%s  %s(%ss)%s\n' "$BOLD" "$1" "$NORMAL" "$YELLOW" "$(elapsed_seconds)" "$NORMAL"; log "-- $1 at $(elapsed_seconds)s"; }
ask() {  # ask "question" → 0 yes / 1 no; a person's answer is part of the report
  [ "$CHECK" = 1 ] && return 0
  local answer; read -r -p "  ? $1 [y/n] " answer </dev/tty
  log "ASK $(elapsed_seconds)s $1 → $answer"
  [[ "$answer" =~ ^[Yy] ]]
}
# Why: where a person got stuck is the one thing the script cannot see; the answer goes into the report as it is typed.
tell() {  # tell "question" → free text into the report (no question in --check)
  [ "$CHECK" = 1 ] && return 0
  local answer; read -r -p "  ? $1 " answer </dev/tty
  log "TELL $(elapsed_seconds)s $1 → ${answer:-(nothing)}"
}
# Why: each report must describe the machine it ran on: the operating system by name, and the browser the person used.
os_name() { (. /etc/os-release 2>/dev/null && printf '%s' "${PRETTY_NAME:-$NAME}") || uname -s; }
browser() {
  local default_browser version browser_command
  default_browser=$(xdg-settings get default-web-browser 2>/dev/null)
  for browser_command in google-chrome google-chrome-stable chromium chromium-browser microsoft-edge brave-browser firefox; do
    command -v "$browser_command" >/dev/null 2>&1 && { version=$("$browser_command" --version 2>/dev/null | head -1 | sed "s/ *$//"); break; }
  done
  printf '%s' "${default_browser:-default unknown}${version:+ · $version}"
}
need() { command -v "$1" >/dev/null 2>&1 || { echo "needs $1"; exit 2; }; }
need curl; need python3
get() { curl -fsS -m "${2:-30}" "$TAP$1"; }
post() { curl -fsS -m 30 -H 'Content-Type: application/json' -d "$2" "$TAP$1"; }
run_python() { python3 -I -c "$@"; }

log "Ward-Beck Audio Tap · IP Plant Kit install test · $(date -Is) · $(uname -srm) · check=$CHECK install=$INSTALL"
log "OS $(os_name)"
log "BROWSER $(browser)"
echo "${BOLD}Ward-Beck Audio Tap · IP Plant Kit install test${NORMAL}  (report: $REPORT)"

# ---- 1 download, 2 install ---------------------------------------------------------------------
if [ "$INSTALL" = 1 ]; then
  step "1 download"
  HERE=$(cd "$(dirname "$0")" && pwd)
  RELEASES_URL="https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/releases"
  URL="$RELEASES_URL/latest/download/ward-beck-audio-tap-linux.tar.gz"
  [ "$NIGHTLY" = 1 ] && URL="$RELEASES_URL/download/nightly/ward-beck-audio-tap-linux.tar.gz"
  DOWNLOAD_FOLDER=$(mktemp -d)
  if [ "$NIGHTLY" = 0 ] && [ -f "$HERE/install.sh" ] && ls "$HERE"/ward-beck-audio-tap* >/dev/null 2>&1; then
    DOWNLOAD_FOLDER="$HERE"; ok "using the download already unpacked in $HERE"
  elif curl -fsSL -m 600 "$URL" -o "$DOWNLOAD_FOLDER/tap.tar.gz" && tar -xzf "$DOWNLOAD_FOLDER/tap.tar.gz" -C "$DOWNLOAD_FOLDER"; then
    ok "downloaded $(du -h "$DOWNLOAD_FOLDER/tap.tar.gz" | cut -f1) from $URL"
  else
    no "download failed: $URL" "check the network, or download it by hand from $RELEASES_URL"
  fi
  step "2 install"
  INSTALLER=$(find "$DOWNLOAD_FOLDER" -name install.sh -path '*linux*' | head -1); [ -z "$INSTALLER" ] && INSTALLER=$(find "$DOWNLOAD_FOLDER" -name install.sh | head -1)
  # The installer lists what it will change and asks one time (Tap #46). With a person it asks here; --check has no
  # questions, so it accepts the list with --yes (an installer from before #46 does not know --yes, and asks nothing).
  kit_install() {
    set -- ${PROFILE_ARG:+--profile "$PROFILE_ARG"}
    if [ "$CHECK" = 0 ]; then bash "$INSTALLER" "$@" </dev/tty 2>&1 | tee "$STATE/kit-install.log"; return; fi
    if grep -q -- '--yes)' "$INSTALLER"; then set -- "$@" --yes; fi
    bash "$INSTALLER" "$@" </dev/null >"$STATE/kit-install.log" 2>&1
  }
  if [ -n "$INSTALLER" ] && kit_install; then
    ok "installed${PROFILE_ARG:+ (profile $PROFILE_ARG)} (log: $STATE/kit-install.log)"
  else
    no "install.sh failed" "read $STATE/kit-install.log (a new install needs --profile=listen|local|full|lab)"
  fi
fi

# ---- 3 the Tap answers ---------------------------------------------------------------------------
step "3 tap"
UP=0
for _ in $(seq 1 30); do get /api/status 5 >/dev/null 2>&1 && { UP=1; break; }; sleep 1; done
if [ "$UP" = 1 ]; then
  TAP_VERSION=$(get /api/diagnostics 10 2>/dev/null | run_python 'import json,sys;reply=json.load(sys.stdin);tap=reply.get("tap",{});print(tap.get("version","?"),tap.get("os","?"),tap.get("arch","?"))' 2>/dev/null)
  ok "Tap answers on $TAP ${TAP_VERSION:+($TAP_VERSION)}"
  if [ "$NIGHTLY" = 1 ]; then log "TAP ${TAP_VERSION:-version unknown} (nightly)"; else log "TAP ${TAP_VERSION:-version unknown}"; fi
  # the profile decides what the later steps expect (no /api/profile: an older Tap, everything on)
  read -r PROFILE_NAME TEST_MODE ANNOUNCE <<<"$(get /api/profile 10 2>/dev/null | run_python '
import json,sys
reply=json.load(sys.stdin); gates=reply.get("gates") or {}
print(reply.get("profile","full"), "on" if reply.get("test_mode") else "off", "yes" if gates.get("announce", True) else "no")' 2>/dev/null)"
  PROFILE_NAME=${PROFILE_NAME:-full}; TEST_MODE=${TEST_MODE:-on}; ANNOUNCE=${ANNOUNCE:-yes}
  echo "  ${BOLD}Profile: $PROFILE_NAME · TEST MODE $TEST_MODE · announce $ANNOUNCE${NORMAL}"
  log "PROFILE $PROFILE_NAME test_mode=$TEST_MODE announce=$ANNOUNCE"
else
  no "no Tap on $TAP" "systemctl --user status ward-beck-audio-tap; journalctl --user -u ward-beck-audio-tap -n 50"
  echo; echo "${RED}The Tap is not running: the other steps need it.${NORMAL}"; log "ABORT no tap"; exit 1
fi

# ---- 4 XTM ---------------------------------------------------------------------------------------
step "4 xtm"
# with the XTM installed ("Tap with benefits"): the Tap serves it itself, offline
SITE=$(get /api/status 30 2>/dev/null | run_python 'import json,sys;site=json.load(sys.stdin).get("site") or {};print(site.get("dir") or "")' 2>/dev/null)
if [ -n "$SITE" ]; then
  HEADERS=$(curl -sS -m 10 -D - -o "$STATE/kit-site.html" "$TAP/" | tr -d '\r')
  if grep -qi '^content-type: text/html' <<<"$HEADERS" && grep -q 'type="module"' "$STATE/kit-site.html"; then
    ok "the Tap serves the XTM on $TAP/ (site $SITE)"
  else
    no "the Tap has a site ($SITE) but / is not the XTM" "reinstall with: bash install.sh --site"
  fi
  if curl -fsS -m 10 "$TAP/tap" | grep -q 'api/stream/'; then ok "the Tap page is at $TAP/tap"; else no "no Tap page at $TAP/tap"; fi
fi
if curl -fsS -m 20 -o /dev/null "$XTM/"; then ok "$XTM answers"; else no "$XTM does not answer" "check the internet connection"; fi
HEADERS=$(curl -sS -m 10 -o /dev/null -D - -H "Origin: $XTM" -H 'Access-Control-Request-Private-Network: true' "$TAP/api/status" | tr -d '\r')
if grep -qi "^access-control-allow-origin: \($XTM\|\*\)" <<<"$HEADERS"; then ok "the Tap lets $XTM in (CORS)"; else no "the Tap does not allow $XTM" "reinstall: install.sh sets the allowed origins"; fi
if grep -qi '^access-control-allow-private-network: true' <<<"$HEADERS"; then ok "private-network access allowed (Chrome LNA)"; else no "no private-network header" "Chrome will block the page from reaching 127.0.0.1"; fi
if [ "$CHECK" = 0 ]; then
  (xdg-open "$XTM" >/dev/null 2>&1 &)
  echo "  XTM is opening in your browser. If Chrome asks to reach devices on your network, allow it."
  if ask "Does XTM show the meters, with the Tap's lamp lit (no 'no Tap' warning)?"; then ok "person: XTM found the Tap"; else no "person: XTM did not find the Tap" "note what the page said"; fi
fi

# ---- 5 meters ------------------------------------------------------------------------------------
step "5 meters"
EVENT_COUNT=$(curl -sN -m 4 "$TAP/api/stream/meters" 2>/dev/null | grep -c '^data:')
if [ "${EVENT_COUNT:-0}" -ge 2 ]; then ok "meter stream runs ($EVENT_COUNT updates in 4 s)"; else no "meter stream silent" "GET $TAP/api/stream/meters sends nothing"; fi
BEST_LEVEL=$(get /api/status | run_python '
import json,sys
reply=json.load(sys.stdin)
levels={name:meter.get("db",-100) for name,meter in (reply.get("source_meters") or {}).items()}
best=max(levels.items(),key=lambda entry:entry[1]) if levels else ("none",-100)
print(f"{best[1]:.1f} {best[0]}")')
if awk -v level="${BEST_LEVEL%% *}" 'BEGIN{exit !(level>-60)}'; then ok "a meter has level: ${BEST_LEVEL#* } at ${BEST_LEVEL%% *} dBFS"; else no "no meter has level (best ${BEST_LEVEL:-none})" "the test-signal generators should always be on: see /api/mxl"; fi
if [ "$CHECK" = 0 ]; then
  if ask "Play something on the computer (YouTube, a song). Do XTM's meters move with it?"; then ok "person: the meters move with the computer's sound"; else no "person: meters did not move" "in XTM, pick what the meters hear (the Listen picker)"; fi
fi

# ---- 6 discovery: the Tap's own AES67 sender -----------------------------------------------------
step "6 discovery"
STARTED=""; QUIET=""
case "$PROFILE_NAME" in listen|local) QUIET="$PROFILE_NAME: the Tap transmits nothing" ;; esac
[ -z "$QUIET" ] && [ "$TEST_MODE" = off ] && QUIET="TEST MODE off: the Tap holds its test flows (XTM SETTINGS → TEST MODE to test 6-7)"
running() { get /api/aes67 60 | run_python '
import json,sys
reply=json.load(sys.stdin); test=sys.argv[1]=="test"
test_prefixes=("wbs-flow-ref-tone","wbs-flow-bit-spitter","wbs-flow-batch-")
print(len([transmitter for transmitter in reply.get("transmitters",[]) if transmitter.get("running") and (not test or transmitter["flow_id"].startswith(test_prefixes))]))' "$1"; }
if [ -n "$QUIET" ]; then
  # read only: nothing is switched on to test a Tap that must stay quiet
  KIND="all"; WHAT="AES67 transmitter"
  case "$PROFILE_NAME" in listen|local) ;; *) KIND="test"; WHAT="test-flow transmitter" ;; esac
  RUNNING_COUNT=$(running "$KIND" 2>/dev/null)
  if [ "${RUNNING_COUNT:-x}" = 0 ]; then ok "$QUIET: no $WHAT runs"; else no "$QUIET, but ${RUNNING_COUNT:-?} ${WHAT}s run" "GET $TAP/api/aes67"; fi
  MINE=$(get /api/discovery 60 2>/dev/null | run_python '
import json,sys
print(len([stream for stream in json.load(sys.stdin).get("mine",[]) if stream.get("running")]))' 2>/dev/null)
  if [ "$KIND" = all ]; then
    if [ "${MINE:-x}" = 0 ]; then ok "Discovery announces nothing of the Tap's"; else no "Discovery lists ${MINE:-?} running stream(s) of the Tap's in $PROFILE_NAME" "GET $TAP/api/discovery → mine"; fi
  fi
fi
pick() { get /api/aes67 60 | run_python '
import json,sys
reply=json.load(sys.stdin)
on=[transmitter for transmitter in reply.get("transmitters",[]) if transmitter.get("running") and transmitter["flow_id"].startswith("wbs-flow-bit-spitter-")]  # a known tone
first=(on or [None])[0]
print("" if not first else "\t".join(str(first[key]) for key in ("flow_id","multicast_ip","port","channels","encoding","source_ip","label")))'; }
SENDER=""; [ -z "$QUIET" ] && SENDER=$(pick 2>/dev/null)
if [ -z "$QUIET" ] && [ -z "$SENDER" ]; then
  # no Bit Spitter sending: switch on the 2-channel one (a known test tone onto the network) for the test
  if post /api/aes67 '{"flow_id":"wbs-flow-bit-spitter-2","enabled":true}' >/dev/null 2>&1; then
    STARTED="wbs-flow-bit-spitter-2"; sleep 3; SENDER=$(pick 2>/dev/null)
  fi
fi
IFS=$'\t' read -r SENDER_FLOW_ID SENDER_ADDRESS SENDER_PORT SENDER_CHANNELS SENDER_ENCODING SENDER_SOURCE SENDER_LABEL <<<"$SENDER"
# the Bit Spitter's synthesizer (M452S on MXL (Media eXchange Layer)) must run too, or its transmitter sends nothing
SIZE=$(sed -E 's/^wbs-flow-bit-spitter-([0-9]+).*/\1/' <<<"${SENDER_FLOW_ID:-}")
if [[ "$SIZE" =~ ^[0-9]+$ ]]; then
  SYNTHESIZER_STATE=$(get /api/bitspitter/"$SIZE" | run_python 'import json,sys;print("on" if json.load(sys.stdin).get("active") else "")' 2>/dev/null)
  if [ -z "$SYNTHESIZER_STATE" ] && post /api/bitspitter/"$SIZE" '{"active":true}' >/dev/null 2>&1; then SYNTHESIZER_STATE=started; sleep 2; fi
fi
if [ -n "$QUIET" ]; then :
elif [ -n "${SENDER_FLOW_ID:-}" ]; then ok "the Tap sends AES67: $SENDER_LABEL → $SENDER_ADDRESS:$SENDER_PORT ($SENDER_CHANNELS ch $SENDER_ENCODING)${STARTED:+, switched on for the test}"; else no "the Tap sends no AES67 stream" "AES67 card: switch a transmitter on"; fi
if [ -n "${SENDER_FLOW_ID:-}" ]; then
  SEEN=""
  for _ in 1 2 3 4 5; do
    SEEN=$(get /api/discovery 60 | run_python "
import json,sys
reply=json.load(sys.stdin)
print(next((stream['name'] for stream in reply.get('mine',[]) if stream.get('multicast_ip')=='$SENDER_ADDRESS' and stream.get('running')),''))")
    [ -n "$SEEN" ] && break; sleep 2
  done
  if [ -n "$SEEN" ]; then ok "Discovery lists it: $SEEN"; else no "Discovery does not list $SENDER_ADDRESS" "GET /api/discovery → mine"; fi
  SAP=$(run_python "
import socket,struct,time
listener=socket.socket(socket.AF_INET,socket.SOCK_DGRAM,socket.IPPROTO_UDP)
listener.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
listener.bind(('',9875))
listener.setsockopt(socket.IPPROTO_IP,socket.IP_ADD_MEMBERSHIP,struct.pack('4sl',socket.inet_aton('239.255.255.255'),socket.INADDR_ANY))
listener.settimeout(1); end=time.time()+35
while time.time()<end:
  try: announcement=listener.recv(65536)
  except socket.timeout: continue
  if b'c=IN IP4 $SENDER_ADDRESS' in announcement: print('yes'); break
" 2>/dev/null)
  if [ "$SAP" = yes ]; then ok "its SAP announcement is on the network (239.255.255.255:9875)"; else no "no SAP announcement for $SENDER_ADDRESS heard in 35 s" "a firewall may block UDP 9875, or SAP is off for this sender (no multicast on your network: see kit.html#network)"; fi
fi

# ---- 7 playback: an AES67 receiver -------------------------------------------------------------
step "7 playback"
if [ -n "$QUIET" ]; then
  skip "nothing to receive: $QUIET"
elif [ -n "${SENDER_FLOW_ID:-}" ]; then
  RECEIVED=$(run_python "
import socket,struct,time,math
receiver=socket.socket(socket.AF_INET,socket.SOCK_DGRAM,socket.IPPROTO_UDP)
receiver.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
receiver.bind(('$SENDER_ADDRESS',$SENDER_PORT))  # this group only: other streams share the port
receiver.setsockopt(socket.IPPROTO_IP,socket.IP_ADD_MEMBERSHIP,struct.pack('4sl',socket.inet_aton('$SENDER_ADDRESS'),socket.INADDR_ANY))
receiver.settimeout(0.5); packet_count=0; peak=0; sample_width=3 if '$SENDER_ENCODING'=='L24' else 2; end=time.time()+3
while time.time()<end:
  try: packet,sender=receiver.recvfrom(9000)
  except socket.timeout: continue
  if sender[0]!='$SENDER_SOURCE' or len(packet)<12 or packet[0]>>6!=2: continue  # the Tap's own packets only
  packet_count+=1; contributing_source_count=packet[0]&15; header_length=12+4*contributing_source_count
  if packet[0]&16: header_length+=4+4*int.from_bytes(packet[header_length+2:header_length+4],'big')  # header extension
  payload=packet[header_length:]
  for sample_offset in range(0,len(payload)-sample_width+1,sample_width*7):
    sample=int.from_bytes(payload[sample_offset:sample_offset+sample_width],'big',signed=True); peak=max(peak,abs(sample))
full=(1<<(8*sample_width-1))
print(packet_count, round(20*math.log10(peak/full),1) if peak else -144)
" 2>/dev/null)
  PACKET_COUNT=${RECEIVED%% *}; PEAK_DECIBELS=${RECEIVED#* }
  if [ "${PACKET_COUNT:-0}" -gt 100 ]; then ok "received $PACKET_COUNT RTP packets in 3 s from $SENDER_ADDRESS:$SENDER_PORT (sent by $SENDER_SOURCE)"; else no "no RTP from $SENDER_ADDRESS:$SENDER_PORT" "multicast is not reaching this computer: IGMP snooping, firewall, or the wrong interface (see kit.html#network)"; fi
  if awk -v level="${PEAK_DECIBELS:--144}" 'BEGIN{exit !(level>-60)}'; then ok "with audio in it: peak $PEAK_DECIBELS dBFS"; else no "the packets are silent (peak ${PEAK_DECIBELS:--144} dBFS)" "the sender's source has no signal"; fi
  if [ "$CHECK" = 0 ]; then
    echo "  In XTM: ROUTER → a receiver (RECEIVED) → pick \"$SENDER_LABEL\" from Discovery, then listen on Cue/HP."
    if ask "Do you hear it (or see the receiver's meter move)?"; then ok "person: the receiver plays it back"; else no "person: no playback" "note where it stopped"; fi
  fi
else
  no "nothing to receive (step 6 found no sender)"
fi

# ---- 8 NMOS IS-04 node in the toolkit -------------------------------------------------------------
step "8 nmos"
if [ "$ANNOUNCE" = no ]; then
  # listen / local: the Tap must not register; only a registry already running can show it
  NODE=$(curl -fsS -m 5 http://127.0.0.1:9012/x-nmos/node/v1.3/self 2>/dev/null | run_python 'import json,sys;print(json.load(sys.stdin)["id"])' 2>/dev/null)
  TOOLKIT_QUERY=$(get /api/nmos-toolkit 20 2>/dev/null | run_python 'import json,sys;reply=json.load(sys.stdin);print((reply.get("links") or {}).get("query","") if reply.get("running") else "")' 2>/dev/null)
  if [ -n "$NODE" ] && [ -n "$TOOLKIT_QUERY" ]; then
    if curl -fsS -m 5 "${TOOLKIT_QUERY}v1.3/nodes/$NODE" >/dev/null 2>&1; then no "the toolkit's registry lists the Tap's node in $PROFILE_NAME" "announce is off in $PROFILE_NAME: GET $TAP/api/profile"
    else ok "the toolkit's registry does not list the Tap ($PROFILE_NAME announces nothing)"; fi
  else
    skip "$PROFILE_NAME announces nothing: no NMOS registration to check"
  fi
else
NODE=$(curl -fsS -m 5 http://127.0.0.1:9012/x-nmos/node/v1.3/self 2>/dev/null | run_python 'import json,sys;reply=json.load(sys.stdin);print(reply["id"]+"\t"+reply["label"])' 2>/dev/null)
if [ -n "$NODE" ]; then ok "the Tap's IS-04 node is up: ${NODE#*	} (${NODE%%	*})"; else no "no IS-04 node on :9012" "GET $TAP/api/nmos"; fi
KIT=$(get /api/nmos-toolkit 20 2>/dev/null | run_python '
import json,sys
reply=json.load(sys.stdin)
print(reply.get("docker",""), "yes" if reply.get("running") else "no", (reply.get("links") or {}).get("query",""))' 2>/dev/null)
read -r TOOLKIT_DOCKER TOOLKIT_RUNNING TOOLKIT_QUERY <<<"$KIT"
if [ "$TOOLKIT_RUNNING" != yes ] && [ "$CHECK" = 0 ]; then
  echo "  The NMOS toolkit is not running. In XTM: NMOS → NMOS IS-04 → press TOOLKIT (INSTALL, then LAUNCH)."
  ask "Done? (TOOLKIT lit green)" >/dev/null
  KIT=$(get /api/nmos-toolkit 20 2>/dev/null | run_python 'import json,sys;reply=json.load(sys.stdin);print(reply.get("docker",""),"yes" if reply.get("running") else "no",(reply.get("links") or {}).get("query",""))')
  read -r TOOLKIT_DOCKER TOOLKIT_RUNNING TOOLKIT_QUERY <<<"$KIT"
fi
if [ "$TOOLKIT_RUNNING" = yes ]; then
  ok "the NMOS toolkit runs (registry ${TOOLKIT_QUERY%x-nmos*})"
  FOUND=""
  for _ in $(seq 1 10); do
    curl -fsS -m 5 "${TOOLKIT_QUERY}v1.3/nodes/${NODE%%	*}" >/dev/null 2>&1 && { FOUND=1; break; }; sleep 3
  done
  if [ -n "$FOUND" ]; then ok "the toolkit's registry lists the Tap's node"; else no "the registry does not list the Tap's node" "the Tap registers when it hears _nmos-register._tcp: check avahi-browse -tr _nmos-register._tcp"; fi
else
  no "the NMOS toolkit is not running (docker: ${TOOLKIT_DOCKER:-?})" "XTM: NMOS → NMOS IS-04 → TOOLKIT; or POST $TAP/api/nmos-toolkit {\"do\":\"launch\"}"
fi
fi

# ---- the end -------------------------------------------------------------------------------------
step_end
tell "Where did you get stuck, if anywhere? (one line, Enter for nowhere)"
if [ -n "$STARTED" ] && [ "$KEEP" = 0 ]; then post /api/aes67 "{\"flow_id\":\"$STARTED\",\"enabled\":false}" >/dev/null 2>&1 && echo "  (switched the test sender off again)"; fi
if [ "${SYNTHESIZER_STATE:-}" = started ] && [ "$KEEP" = 0 ]; then post /api/bitspitter/"$SIZE" '{"active":false}' >/dev/null 2>&1; fi
ELAPSED=$(elapsed_seconds)
log "END $ELAPSED s profile=${PROFILE_NAME:-?} pass=$PASS fail=$FAIL"
echo
if [ "$FAIL" = 0 ]; then echo "${GREEN}${BOLD}All $PASS checks passed in $((ELAPSED/60)) min $((ELAPSED%60)) s.${NORMAL}"; else echo "${RED}${BOLD}$FAIL of $((PASS+FAIL)) checks failed${NORMAL} ($((ELAPSED/60)) min $((ELAPSED%60)) s). Report: $REPORT"; fi
[ "$FAIL" = 0 ]
