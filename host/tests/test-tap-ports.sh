#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Every test Tap moves every control port (Ward-Beck-Audio-Tap#69).
#
# Why: a test Tap beside the live one took Ember+ :9000, IS-12 :9014, ST 2138 :9015, RPC (Remote Procedure Call) :9016,
# OSC (Open Sound Control) :9017 and SNMP (Simple Network Management Protocol) UDP (User Datagram Protocol) 1161 first, and the live Tap's control protocols stayed off. So:
#   1. every port setting the Rust code reads is in host/tests/test-tap-ports.txt (but WBS_PORT and WBS_AES67_PORT,
#      see that file). A port setting is a "WBS_*_PORT", or any "WBS_*" given to a function with "port" in its name
#      (port_from("WBS_MOS_LOWER", 10540); Tap #87). Name a new one so, or the check does not see it;
#   2. every script or Rust test that starts a Tap (sets WBS_PORT) uses that list (test-tap-ports.txt /
#      test-tap-ports.mjs tapPortEnvironment / test_tap_ports.py tap_port_env), unless it runs the Tap in a network namespace
#      of its own (unshare -n / -rn: no port it opens is the live Tap's).
# Reads: every *.rs, *.mjs, *.js, *.py, *.sh of the repository (submodules included, target/ and node_modules/ left out).
# Usage: bash host/tests/test-tap-ports.sh   (exit 1 and what is missing)
set -euo pipefail
cd "$(dirname "$0")/../.."
list=host/tests/test-tap-ports.txt
fail=0
want=$(grep -rhoE --include='*.rs' --exclude-dir=target --exclude-dir=.git '"WBS_[A-Z0-9_]+_PORT"|[a-z_]*port[a-z_]*\( *"WBS_[A-Z0-9_]+"' . \
  | grep -oE 'WBS_[A-Z0-9_]+' | sort -u | grep -vxE 'WBS_PORT|WBS_AES67_PORT' || true)
for variable_name in $want; do
  grep -qx "$variable_name" "$list" || { echo "✘ $variable_name is read by the code but not in $list"; fail=1; }
done
launchers=$(grep -rlE '\.env\("WBS_PORT"|WBS_PORT\s*[:=]\s*(str\(|String\(|[0-9]|f?["'"'"'])' \
  --include='*.rs' --include='*.mjs' --include='*.js' --include='*.py' --include='*.sh' \
  --exclude-dir=target --exclude-dir=node_modules --exclude-dir=.git --exclude-dir=src . \
  | grep -vE '^\./host/tests/(test-tap-ports\.(mjs|sh)|test_tap_ports\.py)$' | sort || true)
launcher_count=0
while IFS= read -r launcher; do
  [ -n "$launcher" ] || continue
  launcher_count=$((launcher_count + 1))
  if grep -qE 'unshare' "$launcher"; then continue; fi
  grep -qE 'test-tap-ports|tapPortEnvironment|tap_port_env' "$launcher" || { echo "✘ $launcher starts a Tap (WBS_PORT) without the free control ports of $list"; fail=1; }
done <<< "$launchers"
[ "$fail" = 0 ] || exit 1
echo "✔ $(echo "$want" | wc -w) control port variables in $list; all $launcher_count Tap launchers move them (or run in a namespace of their own)"
