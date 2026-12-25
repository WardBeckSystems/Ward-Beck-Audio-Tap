#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# The site served offline (Tap #1, #3): the Tap with a site, in a network namespace of its own with no network
# (unshare -rn: only a loopback), answers /, /#routing, /fr-CA, one assets/*.js named by index.html and /tap with 200;
# a missing asset is 404; with --site off, / is the Tap page again. The Tap page is the built-in one or the rack of the
# XTM (Ward-Beck XTM console)
# (host/build.rs, WBS_TAP_PAGE): both open a stream of the Tap (api/stream/), so the checks ask for that.
#
#   host/tests/site-offline.sh <ward-beck-audio-tap> [site folder]   (no site folder: a tiny fixture XTM is made)
#
# Needs unprivileged user namespaces (Ubuntu runners have them; a box with apparmor_restrict_unprivileged_userns=1
# runs it with sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0 first).
set -euo pipefail
BIN=$(realpath "$1")
SITE=${2:-}
TEMPORARY_FOLDER=$(mktemp -d)
trap 'rm -rf "$TEMPORARY_FOLDER"' EXIT
if [ -z "$SITE" ]; then
  SITE=$TEMPORARY_FOLDER/site
  mkdir -p "$SITE/assets"
  printf '<!doctype html><div id="app"></div><script type="module" src="./assets/main-fixture1.js"></script>\n' > "$SITE/index.html"
  printf 'export const fixture = 1;\n' > "$SITE/assets/main-fixture1.js"
  printf '{"xtm_version":"0.0.0-fixture","xtm_commit":"fixture","built":"1970-01-01T00:00:00Z"}\n' > "$SITE/site-version.json"
fi
SITE=$(realpath "$SITE")
export BIN SITE TEMPORARY_FOLDER

unshare -rn bash -euo pipefail -c '
  ip link set lo up 2>/dev/null || true
  export WBS_PORT=8467 WBS_SHM_BASE=$TEMPORARY_FOLDER/mxl WBS_DRY_RUN=1 WBS_NO_BROWSER=1 WBS_PANEL_PORTS=0 WBS_PROFILE=full WBS_CONFIG=$TEMPORARY_FOLDER/tap.json
  fail=0
  up() {
    WBS_LOG_FILE=$TEMPORARY_FOLDER/$1/tap.log "$BIN" --no-browser "${@:2}" > "$TEMPORARY_FOLDER/$1.out" 2>&1 &
    TAP_PROCESS_ID=$!
    for _ in $(seq 1 60); do curl -fsS -m 2 -o /dev/null http://127.0.0.1:8467/api/profile 2>/dev/null && return 0; sleep 0.5; done
    echo "✘ the Tap did not answer"; cat "$TEMPORARY_FOLDER/$1.out"; return 1
  }
  down() { kill -INT $TAP_PROCESS_ID 2>/dev/null || true; wait $TAP_PROCESS_ID 2>/dev/null || true; }
  want() { # want <code> <path> [text it must contain]
    local code body
    code=$(curl -s -m 10 -o "$TEMPORARY_FOLDER/body" -w "%{http_code}" "http://127.0.0.1:8467$2" || true)
    if [ "$code" != "$1" ]; then echo "✘ $2: $code (want $1)"; fail=1; return; fi
    if [ -n "${3:-}" ] && ! grep -q "$3" "$TEMPORARY_FOLDER/body"; then echo "✘ $2: no \"$3\""; fail=1; return; fi
    echo "✔ $2 $code"
  }
  if curl -s -m 3 -o /dev/null https://ward-beck.ca 2>/dev/null; then echo "✘ the namespace has a network"; exit 1; fi
  echo "-- with the site ($SITE), no network"
  up site --site "$SITE"
  asset=$(grep -o "assets/[^\"]*\.js" "$SITE/index.html" | head -1)
  want 200 / "type=\"module\""
  want 200 "/#routing" "type=\"module\""
  want 200 /fr-CA "type=\"module\""
  want 200 "/$asset"
  want 200 "/fr-CA/$asset"
  want 200 /tap "api/stream/"
  want 404 /assets/no-such-file.js
  want 200 /api/version "tap_version"
  down
  echo "-- --site off"
  up off --site off
  want 200 / "api/stream/"
  want 200 /tap "api/stream/"
  down
  exit $fail
'
echo "site offline: every check passed"
