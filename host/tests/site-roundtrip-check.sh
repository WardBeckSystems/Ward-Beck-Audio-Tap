#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# One check of the "Tap with benefits" install round trip (Ward-Beck-Audio-Tap#5, .github/workflows/install-roundtrip.yml),
# the same on Linux, macOS and Windows (Git Bash):
#
#   host/tests/site-roundtrip-check.sh served <install folder>   the installed Tap answers; / is the XTM (Ward-Beck XTM
#                                                              console: text/html with the module script), /tap is the
#                                                              Tap's page, /api/status names a site, and
#                                                              <install folder>/site/index.html is there
#   host/tests/site-roundtrip-check.sh gone <install folder>     after uninstall: no site, site.new or site.prev is left
#
# <install folder> is where the installer puts the site: Linux ~/.local/share/ward-beck-audio-tap, macOS
# ~/Library/Application Support/Ward-Beck/Audio Tap, Windows %LOCALAPPDATA%/Ward-Beck/Audio Tap.
set -uo pipefail
MODE=${1:?served or gone}
INSTALL_FOLDER=${2:?the install dir}
TAP=http://127.0.0.1:8467
TEMPORARY_FOLDER=$(mktemp -d)
trap 'rm -rf "$TEMPORARY_FOLDER"' EXIT
fail=0
ok() { echo "✔ $*"; }
no() { echo "✘ $*"; fail=1; }

case "$MODE" in
  served)
    up=0
    for _ in $(seq 1 90); do curl -fsS -m 2 -o /dev/null "$TAP/api/status" 2>/dev/null && { up=1; break; }; sleep 1; done
    [ "$up" = 1 ] || { no "the installed Tap does not answer on $TAP"; exit 1; }
    ok "the installed Tap answers on $TAP"
    if [ -f "$INSTALL_FOLDER/site/index.html" ]; then ok "the site is installed: $INSTALL_FOLDER/site"; else no "no $INSTALL_FOLDER/site/index.html"; fi
    # Why /api/version: it names the site and costs nothing; the whole /api/status took over 10 s on the macOS runner
    # just after boot (install-roundtrip run 50389801816), and timed out with the site in it.
    curl -sS -m 10 "$TAP/api/version" -o "$TEMPORARY_FOLDER/version.json"
    if tr -d '\n' < "$TEMPORARY_FOLDER/version.json" | grep -q '"site": *{[^}]*"dir": *"[^"]'; then ok "/api/version names the site"
    else no "/api/version names no site: $(head -c 300 "$TEMPORARY_FOLDER/version.json")"; fi
    HEADERS=$(curl -sS -m 10 -D - -o "$TEMPORARY_FOLDER/index.html" "$TAP/" | tr -d '\r')
    if grep -qi '^content-type: text/html' <<<"$HEADERS" && grep -q 'type="module"' "$TEMPORARY_FOLDER/index.html"; then ok "/ is the XTM"
    else no "/ is not the XTM: $(head -c 300 "$TEMPORARY_FOLDER/index.html")"; fi
    code=$(curl -s -m 10 -o /dev/null -w '%{http_code}' "$TAP/tap")
    if [ "$code" = 200 ]; then ok "/tap is the Tap's page"; else no "/tap: $code (want 200)"; fi
    ;;
  gone)
    for site_folder in site site.new site.prev; do
      if [ -e "$INSTALL_FOLDER/$site_folder" ]; then no "uninstall left $INSTALL_FOLDER/$site_folder"; else ok "no $INSTALL_FOLDER/$site_folder"; fi
    done
    ;;
  *) echo "✘ unknown mode: $MODE (served, gone)"; exit 2 ;;
esac
exit $fail
