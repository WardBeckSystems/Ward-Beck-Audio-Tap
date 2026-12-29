#!/usr/bin/env bash
# shellcheck disable=SC2015  # "check && pass || bad": pass only prints, it cannot fail
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# The install profiles on Linux (Tap #13), with no root, no firewall and no Tap touched:
#   - linux/tap-profile.sh: the profile choice (--profile, upgrade keeps tap.json, no default, exit 2 without a
#     terminal), the tap.json merge (snmp and test_mode kept), the firewall table of docs/INSTALL-PROFILES.md §2, and
#     that a profile change removes every profile's rules first (dry run);
#   - linux/uninstall.sh removes every port of every profile (firewalld);
#   - linux/install.sh with no --profile and no terminal stops with exit 2 before it installs anything;
#   - linux/kit-test.sh --check against a stand-in Tap in the listen profile: reads only (no POST), checks that no
#     transmitter runs, skips playback, and prints the profile.
#
#   bash host/tests/install-profile.sh
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
TEMPORARY_FOLDER=$(mktemp -d)
trap 'kill "${MOCK:-0}" 2>/dev/null; rm -rf "$TEMPORARY_FOLDER"' EXIT
fail=0
pass() { echo "  ok  $1"; }
bad() { echo "  FAIL $1"; fail=1; }
eq() { if [ "$2" = "$3" ]; then pass "$1"; else bad "$1: got [$2] want [$3]"; fi; }

# shellcheck source-path=SCRIPTDIR/../../linux
# shellcheck source=tap-profile.sh
. "$ROOT/linux/tap-profile.sh"

echo "profile choice"
eq "--profile wins over tap.json" "$(tap_profile_choose listen full yes </dev/null)" listen
eq "an upgrade keeps tap.json" "$(tap_profile_choose "" local yes </dev/null)" local
tap_profile_choose "" "" yes </dev/null >/dev/null 2>&1; eq "new install, no terminal: exit 2" "$?" 2
tap_profile_choose bogus "" yes </dev/null >/dev/null 2>&1; eq "unknown profile: exit 2" "$?" 2
tap_profile_choose lab "" no </dev/null >/dev/null 2>&1; eq "lab where not offered: exit 2" "$?" 2
eq "menu: no default (empty asks again), 2 = full" "$(printf '\n2\n' | WBS_INSTALL_TTY=1 tap_profile_choose "" "" yes 2>/dev/null)" full
eq "menu: 4 = lab on Linux" "$(printf '4\n' | WBS_INSTALL_TTY=1 tap_profile_choose "" "" yes 2>/dev/null)" lab
eq "menu: 4 refused where lab is not offered, then 1" "$(printf '4\n1\n' | WBS_INSTALL_TTY=1 tap_profile_choose "" "" no 2>/dev/null)" listen
printf '' | WBS_INSTALL_TTY=1 tap_profile_choose "" "" yes >/dev/null 2>&1; eq "menu: end of input is exit 2" "$?" 2

echo "tap.json"
TAP_JSON_FILE=$TEMPORARY_FOLDER/configuration/tap.json
tap_json_set "$TAP_JSON_FILE" snmp true
tap_json_set "$TAP_JSON_FILE" profile '"listen"'
tap_json_set "$TAP_JSON_FILE" test_mode false keep
eq "read back" "$(tap_profile_read "$TAP_JSON_FILE")" listen
printf '{"snmp": true, "test_mode": true, "profile": "full", "site": null}\n' > "$TAP_JSON_FILE"
tap_json_set "$TAP_JSON_FILE" profile '"lab"'
tap_json_set "$TAP_JSON_FILE" test_mode false keep
eq "profile changed, snmp + test_mode + site kept" "$(python3 -I -c 'import json,sys;document=json.load(open(sys.argv[1]));print(document["profile"],document["snmp"],document["test_mode"],document["site"])' "$TAP_JSON_FILE")" "lab True True None"
eq "no tap.json reads as nothing" "$(tap_profile_read "$TEMPORARY_FOLDER/none.json")" ""

echo "firewall table"
rules() { tap_firewall_rules "$1" "$2" | tr '\n' ' ' | sed 's/ $//'; }
eq "local opens nothing" "$(rules local true)" ""
eq "listen: UDP + RTP, no TCP, no SNMP" "$(rules listen true)" "udp 319 udp 320 udp 5353 udp 9875 rtp 5004-65535"
# full opens every control port that it announces on (Tap #83): RTSP (Real Time Streaming Protocol), Ember+, NMOS
# (Networked Media Open Specifications), IS-07, IS-12, ST 2138, RPC (Remote Procedure Call), OSC (Open Sound Control),
# MOS (Media Object Server protocol)
eq "full: listen + the control ports" "$(rules full false)" "udp 319 udp 320 udp 5353 udp 9875 rtp 5004-65535 tcp 9010 tcp 9011 tcp 9000 tcp 9012 tcp 9013 tcp 9014 tcp 9015 tcp 9016 udp 9017 tcp 9017 tcp 9018 tcp 10540-10543"
eq "full + SNMP" "$(rules full true)" "udp 319 udp 320 udp 5353 udp 9875 rtp 5004-65535 tcp 9010 tcp 9011 tcp 9000 tcp 9012 tcp 9013 tcp 9014 tcp 9015 tcp 9016 udp 9017 tcp 9017 tcp 9018 tcp 10540-10543 udp 161"
eq "lab: full + toolkit + CBC" "$(rules lab false)" "udp 319 udp 320 udp 5353 udp 9875 rtp 5004-65535 tcp 9010 tcp 9011 tcp 9000 tcp 9012 tcp 9013 tcp 9014 tcp 9015 tcp 9016 udp 9017 tcp 9017 tcp 9018 tcp 10540-10543 tcp 8010 tcp 8011 tcp 5000 tcp 3000"
eq "the retired ports are still closed" "$(tap_firewall_all | grep -cE '^tcp (9600-9602|9699)$')" 2
# the binds come from the same table (profile::bind_ip / lan; cargo test -p wbs-common checks the rule per profile):
# each control port of the Tap names its row, and none binds 0.0.0.0 by itself
while read -r tier protocol port owner service _; do
  case "$tier" in ''|'#'*) continue ;; esac
  [ "$owner" = tap ] && { [ "$tier" = full ] || [ "$tier" = snmp ]; } || continue
  if grep -rqE "profile::(bind_ip|lan)\(\"$service\"" "$ROOT/apps" "$ROOT/modules" --include=*.rs; then pass "$service ($protocol $port) binds from the table"
  else bad "$service ($protocol $port): no profile::bind_ip(\"$service\") / lan(\"$service\") in the sources"; fi
done < "$ROOT/SUB MODULE - SUB MODULE - core/linux/tap-ports.tsv"
for source_file in apps/discovery/src/nmos.rs apps/discovery/src/rtsp.rs apps/aes67/src/ravenna.rs modules/SUB\ MODULE\ -\ SUB\ MODULE\ -\ NMOS-IS-07.WBSps.ca/rust/src/http.rs modules/SUB\ MODULE\ -\ SUB\ MODULE\ -\ SNMP.WBSps.ca/rust/src/lib.rs; do
  grep -q '"0.0.0.0", ' "$ROOT/$source_file" && bad "$source_file binds 0.0.0.0 by itself" || pass "$source_file: no bind of its own on 0.0.0.0"
done
for profile in listen local full lab; do
  for snmp in true false; do
    extra=$(comm -23 <(tap_firewall_rules "$profile" "$snmp" | sort) <(tap_firewall_all | sort))
    [ -z "$extra" ] || bad "$profile snmp=$snmp has rules the change/uninstall would not remove: $extra"
  done
done
pass "every profile's rules are in tap_firewall_all (removed on a change)"
while read -r protocol port; do
  [ "$protocol" = rtp ] && continue
  grep -q " $port/$protocol" "$ROOT/linux/uninstall.sh" || bad "uninstall.sh does not remove $port/$protocol"
done < <(tap_firewall_all)
pass "uninstall.sh removes every port of every profile (firewalld)"

echo "profile change, dry run"
out=$(TAP_FW=firewalld TAP_FW_DRY=1 tap_firewall_apply listen true)
first_add=$(grep -n -- '--add' <<<"$out" | head -1 | cut -d: -f1)
last_remove=$(grep -n -- '--remove' <<<"$out" | tail -1 | cut -d: -f1)
[ "$last_remove" -lt "$first_add" ] && pass "firewalld: every remove before the first add" || bad "firewalld: adds before removes"
eq "firewalld: listen removes all 24 then adds 5" "$(grep -c -- '--remove' <<<"$out") $(grep -c -- '--add' <<<"$out")" "24 5"
grep -q -- '--add-port=9010/tcp' <<<"$out" && bad "listen opens TCP 9010" || pass "listen opens no TCP"
out=$(TAP_FW=ufw TAP_FW_DRY=1 tap_firewall_apply full false)
eq "ufw: the old rules go first" "$(sed -n 1p <<<"$out")" "ufw delete (every rule commented Ward-Beck Audio Tap)"
grep -q "ufw allow proto udp to 224.0.0.0/4 port 5004:65535 comment Ward-Beck Audio Tap RTP" <<<"$out" && pass "ufw: RTP range in ufw form" || bad "ufw RTP rule: $out"
eq "local: nothing opened" "$(TAP_FW=ufw TAP_FW_DRY=1 tap_firewall_apply local true | grep -c 'allow')" 0
eq "no firewall: nothing done" "$(TAP_FW=none tap_firewall_apply full true)" "✔ No firewall running: nothing to open"

echo "install.sh"
# a copy of linux/ with no binary and no source beside it: past the profile step it stops at "no prebuilt binary"
# (exit 1) before it touches anything, so a broken profile step can never reach the live service
mkdir -p "$TEMPORARY_FOLDER/pkg/linux"; cp "$ROOT"/linux/*.sh "$ROOT/SUB MODULE - SUB MODULE - core/linux"/*.tsv "$TEMPORARY_FOLDER/pkg/linux/"
HOME=$TEMPORARY_FOLDER/home XDG_CONFIG_HOME=$TEMPORARY_FOLDER/home/.config bash "$TEMPORARY_FOLDER/pkg/linux/install.sh" </dev/null >"$TEMPORARY_FOLDER/ins.log" 2>&1
eq "new install, no --profile, no terminal: exit 2" "$?" 2
grep -q "give --profile" "$TEMPORARY_FOLDER/ins.log" && pass "it says why" || bad "no reason: $(cat "$TEMPORARY_FOLDER/ins.log")"
[ -e "$TEMPORARY_FOLDER/home/.local/bin/ward-beck-audio-tap" ] && bad "it installed before asking" || pass "nothing installed"
HOME=$TEMPORARY_FOLDER/home bash "$TEMPORARY_FOLDER/pkg/linux/install.sh" --profile nope </dev/null >/dev/null 2>&1
eq "--profile nope: exit 2" "$?" 2
HOME=$TEMPORARY_FOLDER/home XDG_CONFIG_HOME=$TEMPORARY_FOLDER/home/.config bash "$TEMPORARY_FOLDER/pkg/linux/install.sh" --profile listen </dev/null >"$TEMPORARY_FOLDER/ins2.log" 2>&1
eq "--profile listen passes the profile step (then: no binary here, exit 1)" "$?" 1
grep -q "No prebuilt binary" "$TEMPORARY_FOLDER/ins2.log" && pass "stopped at the binary" || bad "$(cat "$TEMPORARY_FOLDER/ins2.log")"

echo "kit-test.sh --check, listen profile (stand-in Tap)"
cat > "$TEMPORARY_FOLDER/mock.py" <<'PY'
import json, sys, http.server
posts = open(sys.argv[2], "a")
REPLIES = {
  "/api/status": {"source_meters": {"ref": {"db": -18.0}}},
  "/api/diagnostics": {"tap": {"version": "mock", "os": "linux", "arch": "x86_64"}},
  "/api/profile": {"profile": "listen", "test_mode": False, "gates": {"announce": False, "transmit": False}},
  "/api/aes67": {"transmitters": [{"flow_id": "wbs-flow-bit-spitter-2", "running": False}]},
  "/api/discovery": {"mine": []},
  "/api/nmos-toolkit": {"running": False},
}
class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *arguments): pass
    def do_GET(self):
        if self.path == "/api/stream/meters":
            self.send_response(200); self.send_header("Content-Type", "text/event-stream"); self.end_headers()
            for _ in range(3): self.wfile.write(b"data: {}\n\n")
            return
        body = json.dumps(REPLIES.get(self.path, {})).encode()
        self.send_response(200 if self.path in REPLIES else 404); self.send_header("Content-Type", "application/json"); self.end_headers(); self.wfile.write(body)
    def do_POST(self):
        posts.write(self.path + "\n"); posts.flush()
        self.send_response(409); self.end_headers()
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
open(sys.argv[1], "w").write(str(server.server_address[1]))
server.serve_forever()
PY
: > "$TEMPORARY_FOLDER/posts"
python3 -I "$TEMPORARY_FOLDER/mock.py" "$TEMPORARY_FOLDER/port" "$TEMPORARY_FOLDER/posts" & MOCK=$!
for _ in $(seq 1 50); do [ -s "$TEMPORARY_FOLDER/port" ] && break; sleep 0.1; done
XDG_STATE_HOME=$TEMPORARY_FOLDER/state timeout 120 bash "$ROOT/linux/kit-test.sh" --check --port="$(cat "$TEMPORARY_FOLDER/port")" >"$TEMPORARY_FOLDER/kit.log" 2>&1
grep -q "Profile: listen · TEST MODE off · announce no" "$TEMPORARY_FOLDER/kit.log" && pass "the profile is shown" || bad "no profile line"
grep -q "listen: the Tap transmits nothing: no AES67 transmitter runs" "$TEMPORARY_FOLDER/kit.log" && pass "step 6: no transmitter runs" || bad "step 6 not inverted"
grep -q "Discovery announces nothing of the Tap's" "$TEMPORARY_FOLDER/kit.log" && pass "step 6: nothing announced" || bad "step 6 discovery"
grep -q "– nothing to receive: listen" "$TEMPORARY_FOLDER/kit.log" && pass "step 7 skipped" || bad "step 7 not skipped"
grep -q "listen announces nothing" "$TEMPORARY_FOLDER/kit.log" && pass "step 8 skipped (no registry)" || bad "step 8"
eq "no POST to a listen Tap" "$(wc -l < "$TEMPORARY_FOLDER/posts")" 0
grep -q "END .* profile=listen" "$TEMPORARY_FOLDER"/state/ward-beck-audio-tap/kit-test-*.txt && pass "report names the profile" || bad "report"

echo
if [ "$fail" = 0 ]; then echo "install-profile: all passed"; else echo "install-profile: FAILED"; sed 's/^/    kit | /' "$TEMPORARY_FOLDER/kit.log"; fi
exit "$fail"
