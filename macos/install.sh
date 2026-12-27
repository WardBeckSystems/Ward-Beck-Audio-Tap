#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Ward-Beck Audio Tap for macOS: installs the Tap for this user and starts it at login.
#   bash install.sh             the Tap; with the XTM (Ward-Beck XTM console) too when this download has site/ beside it (the -site package)
#   bash install.sh --site      the Tap with the XTM ("Tap with benefits": http://localhost:8467/ is the XTM, offline)
#   bash install.sh --no-site   the Tap only (a site installed before is removed)
#   bash install.sh --snmp      with SNMP (Simple Network Management Protocol): MIB (Management Information Base)
#                               receivers, and an agent sending the IS-12 tree and tallies; macOS gives a user's
#                               process no port under 1024, so the agent answers on UDP (User Datagram Protocol) 1161
#   bash install.sh --no-snmp   without it (every line starts ticked)
#   bash install.sh --profile listen|local|full
#                               what the Tap may do on the network (docs/INSTALL-PROFILES.md §2). A new install asks
#                               with a menu (no default); without a terminal --profile is required (exit 2). An upgrade
#                               keeps the profile in tap.json unless --profile is given. Lab is Linux only (Docker).
#                               The macOS firewall is per application: local blocks the Tap (--blockapp), listen and
#                               full allow it (--unblockapp). It cannot say "UDP in only": listen = the app allowed,
#                               and the Tap's own profile gate keeps it from sending or announcing.
#   bash install.sh --modules NAME[,NAME]   the modules the Tap carries: modules or buckets of tap-modules.tsv
#                               (router, INPUTS, …); "all" is every module. What is not named is not started. A new
#                               install on a terminal asks; an upgrade keeps the choice in tap.json unless this is given.
#   bash install.sh --modules-file FILE      the same names from a file ("#" starts a comment)
#   bash install.sh --yes       no question: accepts the list of changes below (for scripts; with --profile on a new install)
#   bash install.sh --without NAME[,NAME]   leaves lines of the list out
#   bash install.sh --with NAME[,NAME]      puts lines in (snmp, or one that was left out before)
#                               names: gstreamer browsers firewall snmp site
# After the profile, the installer prints one list of everything it will change and asks one time (install-list.sh):
# Enter = as marked, numbers = change those lines. Nothing is installed or written before the answer. An update starts
# from the choices made before. With no terminal and no --yes, an update keeps those choices and a new install stops
# with exit 2. The Mac's own clock service is never touched.
# The site goes beside the binary ($DESTINATION/site), where the Tap looks; the plain download over a with-site install
# keeps it. uninstall.sh removes $DESTINATION whole, the site with it.
# The first time it captures audio, macOS asks for permission to record system audio:
# allow it (System Settings > Privacy & Security > Screen & System Audio Recording).

set -euo pipefail
SITE_MODE=auto
PROFILE_FLAG=""
COMPANIONS=no
YES=no
MODULES_FLAG=""
MODULES_FILE=""
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# The one list of changes and its question (the same file as Linux)
# shellcheck source-path=SCRIPTDIR
# shellcheck source=install-list.sh
. "$HERE/install-list.sh"
NAMES="gstreamer browsers firewall snmp site"
# Why: --site is the same choice as --with site; the site code below reads its mode. choose <with|without> <names>
choose() {
  local name
  list_flag "$1" "$2" "$NAMES" || exit 2
  for name in ${2//,/ }; do
    if [ "$name" = site ]; then if [ "$1" = with ]; then SITE_MODE=yes; else SITE_MODE=no; fi; fi
  done
}
while [ $# -gt 0 ]; do
  case "$1" in
    --site|--snmp) choose with "${1#--}" ;;
    --no-site|--no-snmp) choose without "${1#--no-}" ;;
    --with|--without) choose "${1#--}" "${2:-}"; shift ;;
    --with=*) choose with "${1#*=}" ;;
    --without=*) choose without "${1#*=}" ;;
    -y|--yes) YES=yes ;;
    --companions) COMPANIONS=yes ;;
    --profile) PROFILE_FLAG="${2:-}"; [ -n "$PROFILE_FLAG" ] || { echo "✘ --profile needs listen, local or full"; exit 2; }; shift ;;
    --profile=*) PROFILE_FLAG="${1#--profile=}" ;;
    --modules) [ -n "${2:-}" ] || { echo "✘ --modules needs a name (a module, a bucket, or all)"; exit 2; }; MODULES_FLAG="$MODULES_FLAG $2"; shift ;;
    --modules=*) MODULES_FLAG="$MODULES_FLAG ${1#--modules=}" ;;
    --modules-file) MODULES_FILE="${2:-}"; [ -n "$MODULES_FILE" ] || { echo "✘ --modules-file needs a file"; exit 2; }; shift ;;
    --modules-file=*) MODULES_FILE="${1#--modules-file=}" ;;
    *) echo "✘ unknown option: $1 (--site, --no-site, --snmp, --no-snmp, --modules, --modules-file, --profile, --yes, --with, --without, --companions)"; exit 1 ;;
  esac
  shift
done
if [ "$SITE_MODE" = yes ] && [ ! -f "$HERE/site/index.html" ]; then
  echo "✘ --site: this download has no site/ (get ward-beck-audio-tap-macos-site.zip)"; exit 1
fi
DESTINATION="$HOME/Library/Application Support/Ward-Beck/Audio Tap"
LABEL="ca.ward-beck.audio-tap"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
LOG="$HOME/Library/Logs/Ward-Beck Audio Tap/tap.log"
TAP_JSON="$HOME/Library/Application Support/Ward-Beck Audio Tap/tap.json"

# The install profile, chosen before anything is installed: --profile, else the one in tap.json, else the menu
PROFILE_NOW=$(sed -n 's/.*"profile": *"\([a-z]*\)".*/\1/p' "$TAP_JSON" 2>/dev/null | head -1 || true)
if [ -n "$PROFILE_FLAG" ]; then
  case "$PROFILE_FLAG" in
    listen|local|full) PROFILE="$PROFILE_FLAG" ;;
    lab) echo "✘ --profile lab: Linux only (the lab runs the NMOS toolkit and the CBC stack in Docker)"; exit 2 ;;
    *) echo "✘ --profile $PROFILE_FLAG: not a profile (listen, local, full)"; exit 2 ;;
  esac
elif [ "$PROFILE_NOW" = listen ] || [ "$PROFILE_NOW" = local ] || [ "$PROFILE_NOW" = full ]; then
  PROFILE="$PROFILE_NOW"
elif [ -t 0 ]; then
  echo "Install profile (what this Tap may do on the network):"
  echo "  1  Listen only   receive and meter streams; sends and announces nothing"
  echo "  2  Full node     receive, transmit and announce (SAP, RAVENNA, NMOS, RTSP)"
  echo "  3  Local only    this computer only: no network at all"
  PROFILE=""
  while [ -z "$PROFILE" ]; do
    read -r -p "Profile [1-3]: " answer || { echo; echo "✘ No profile chosen"; exit 2; }
    case "$answer" in
      1|listen) PROFILE=listen ;;
      2|full) PROFILE=full ;;
      3|local) PROFILE=local ;;
      *) echo "  Type a number from 1 to 3 (there is no default)." ;;
    esac
  done
else
  echo "✘ New install and no terminal to ask: give --profile listen|local|full"; exit 2
fi

# The install choice (tap-modules.sh, shared with Linux: beside this script in a download, in linux/ in the repository).
# A wrong name stops here, before anything is installed.
SHARED="$HERE"
[ -f "$SHARED/tap-modules.sh" ] || SHARED="$HERE/../linux"
# shellcheck source-path=SCRIPTDIR
# shellcheck source=../linux/tap-modules.sh
. "$SHARED/tap-modules.sh"
if [ -n "$MODULES_FILE" ]; then
  FILE_NAMES=$(tap_modules_file "$MODULES_FILE") || exit 2
  MODULES_FLAG="$MODULES_FLAG $FILE_NAMES"
fi
MODULES_JSON=""
if [ -n "${MODULES_FLAG// /}" ]; then MODULES_JSON=$(tap_modules_json "$MODULES_FLAG") || exit 2; fi

echo "===================================================================="
echo " Installing Ward-Beck Audio Tap (macOS)"
echo "===================================================================="

# The list of changes, and the one question. Up to list_ask this script only looks; it installs and writes nothing.
UPDATE=no
case "$PROFILE_NOW" in listen|local|full) UPDATE=yes ;; esac
list_read "$TAP_JSON"
HAVE=""
list_always "the Tap: $DESTINATION, and its settings ($TAP_JSON)"
list_always "its LaunchAgent, started now and at every login ($PLIST)"
[ ! -e "$DESTINATION/ward-beck-audio-tab" ] || list_always "the old ward-beck-audio-tab program removed, with its firewall entry"
if [ -f "$HERE/site/index.html" ]; then
  list_add site yes "the XTM web app, offline copy ($DESTINATION/site)"
elif [ "$SITE_MODE" = no ] && [ -d "$DESTINATION/site" ]; then
  list_always "the XTM removed (--no-site: $DESTINATION/site)"
fi
GSTREAMER_FOUND=no
if command -v gst-launch-1.0 >/dev/null || [ -x /Library/Frameworks/GStreamer.framework/Versions/1.0/bin/gst-launch-1.0 ]; then
  GSTREAMER_FOUND=yes; HAVE="$HAVE GStreamer"
elif command -v brew >/dev/null; then
  list_add gstreamer yes "package for the GStreamer streams (brew install gstreamer)"
fi
if [ "$PROFILE" = local ]; then FIREWALL_TEXT="the macOS firewall blocks the Tap from the network (local only)"
else FIREWALL_TEXT="the macOS firewall lets the Tap take connections from the network ($PROFILE)"; fi
list_add firewall yes "$FIREWALL_TEXT (sudo socketfilterfw)"
list_add browsers yes "browser policy for Chrome, Edge and Brave: the Ward-Beck sites may reach the Tap on this Mac (sudo, /Library/Managed Preferences)"
# SNMP (SNMP.WBSps.ca) has its own key "snmp" in tap.json. On the list ticked, like every line (user, 2026-12-17).
SNMP_NOW=$(sed -n 's/.*"snmp": *\([a-z]*\).*/\1/p' "$TAP_JSON" 2>/dev/null | head -1 || true)
list_add snmp "$([ "$SNMP_NOW" = true ] && echo yes || echo no)" "SNMP in the Tap: MIB receivers, and an agent on UDP 1161 sending the IS-12 tree and the tallies"
[ -z "$HAVE" ] || echo "Already here, not touched:$HAVE"
list_ask "$YES" "$UPDATE" || exit 2
# A new install with a person at the terminal picks its modules; --yes and a script take every module
if [ -z "$MODULES_JSON" ] && [ "$UPDATE" = no ] && [ "$YES" = no ] && { [ -t 0 ] || [ "${WBS_INSTALL_TTY:-}" = 1 ]; }; then
  MODULES_JSON=$(tap_modules_ask)
fi
echo "--------------------------------------------------------------------"

launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
# bootout returns before the old Tap has stopped: wait until launchd has forgotten it (at most 30 seconds)
for _ in $(seq 60); do launchctl print "gui/$(id -u)/$LABEL" >/dev/null 2>&1 || break; sleep 0.5; done
mkdir -p "$DESTINATION" "$HOME/Library/LaunchAgents" "$(dirname "$LOG")"
install -m 755 "$HERE/ward-beck-audio-tap" "$DESTINATION/ward-beck-audio-tap"
for file_name in README.md LICENSE uninstall.sh; do [ -f "$HERE/$file_name" ] && cp "$HERE/$file_name" "$DESTINATION/"; done
# A download is quarantined by Gatekeeper; an unsigned build will not start until it is cleared.
xattr -dr com.apple.quarantine "$DESTINATION/ward-beck-audio-tap" 2>/dev/null || true
# The old name (ward-beck-audio-tab, until 2026-12-13): its binary and its firewall entry go (the LaunchAgent keeps
# its label and is written again below with the new path).
if [ -e "$DESTINATION/ward-beck-audio-tab" ]; then
  /usr/libexec/ApplicationFirewall/socketfilterfw --remove "$DESTINATION/ward-beck-audio-tab" >/dev/null 2>&1 || sudo -n /usr/libexec/ApplicationFirewall/socketfilterfw --remove "$DESTINATION/ward-beck-audio-tab" >/dev/null 2>&1 || true
  rm -f "$DESTINATION/ward-beck-audio-tab"
  echo "✔ The old ward-beck-audio-tab removed"
fi
echo "✔ Executable installed to: $DESTINATION/ward-beck-audio-tap"

# The site (the XTM): copied as site.new, swapped in, the one before kept as site.prev
if [ -f "$HERE/site/index.html" ] && ! list_on site; then SITE_MODE=no; fi
if [ "$SITE_MODE" = no ]; then
  echo "• The XTM left out: use https://xtm.wbsps.ca, or install again with --site"
  rm -rf "$DESTINATION/site" "$DESTINATION/site.new" "$DESTINATION/site.prev"
elif [ -f "$HERE/site/index.html" ]; then
  rm -rf "$DESTINATION/site.new" "$DESTINATION/site.prev"
  ditto "$HERE/site" "$DESTINATION/site.new"
  [ -d "$DESTINATION/site" ] && mv "$DESTINATION/site" "$DESTINATION/site.prev"
  mv "$DESTINATION/site.new" "$DESTINATION/site"
  xattr -dr com.apple.quarantine "$DESTINATION/site" 2>/dev/null || true
  echo "✔ The XTM installed to: $DESTINATION/site"
fi
SITE=""
[ -f "$DESTINATION/site/index.html" ] && SITE="$DESTINATION/site"

# SNMP, an install option (SNMP.WBSps.ca): "snmp" in tap.json
if list_on snmp; then SNMP_ON=true; else SNMP_ON=false; fi
mkdir -p "$(dirname "$TAP_JSON")"
if [ ! -s "$TAP_JSON" ]; then
  printf '{\n  "snmp": %s\n}\n' "$SNMP_ON" > "$TAP_JSON"
elif grep -q '"snmp"' "$TAP_JSON"; then
  perl -0pi -e "s/\"snmp\":\s*(true|false)/\"snmp\": $SNMP_ON/" "$TAP_JSON"
else
  perl -0pi -e "s/\{/{\n  \"snmp\": $SNMP_ON,/" "$TAP_JSON"
fi
# The profile in tap.json (TEST MODE starts off on a new install; an upgrade keeps what it was)
if grep -q '"profile"' "$TAP_JSON"; then
  perl -0pi -e "s/\"profile\":\s*\"[a-z]*\"/\"profile\": \"$PROFILE\"/" "$TAP_JSON"
else
  perl -0pi -e "s/\{/{\n  \"profile\": \"$PROFILE\",/" "$TAP_JSON"
fi
# The lines left out, so that an update leaves them out too
LEFT_OUT=$(list_left_out)
if grep -q '"left_out"' "$TAP_JSON"; then
  perl -0pi -e "s/\"left_out\":\s*\"[a-z ]*\"/\"left_out\": \"$LEFT_OUT\"/" "$TAP_JSON"
else
  perl -0pi -e "s/\{/{\n  \"left_out\": \"$LEFT_OUT\",/" "$TAP_JSON"
fi
grep -q '"test_mode"' "$TAP_JSON" || perl -0pi -e 's/\{/{\n  "test_mode": false,/' "$TAP_JSON"
# The install choice: written only when one was made; an upgrade without one keeps what tap.json has. The whole file is
# one text for perl (-0): an array that the Tap wrote is on several lines.
if [ -n "$MODULES_JSON" ]; then
  if grep -q '"modules"' "$TAP_JSON"; then
    VALUE="$MODULES_JSON" perl -0pi -e 's/"modules":\s*\[[^\]]*\]/"modules": $ENV{VALUE}/' "$TAP_JSON"
  else
    VALUE="$MODULES_JSON" perl -0pi -e 's/\{/{\n  "modules": $ENV{VALUE},/' "$TAP_JSON"
  fi
fi
MODULES_NOW=$(tap_modules_read "$TAP_JSON")
if [ "$MODULES_NOW" = "[]" ]; then
  echo "✔ Modules: all"
else
  echo "✔ Modules: $MODULES_NOW (in $TAP_JSON; install again with --modules to change it)"
  tap_modules_needs "$MODULES_NOW"
  [ "$SNMP_ON" != true ] || tap_modules_warn "$MODULES_NOW" SNMP snmp
fi
echo "✔ Profile: $PROFILE (in $TAP_JSON; install again with --profile to change it and the firewall)"
[ "$SNMP_ON" = true ] && echo "✔ SNMP installed (UDP 1161; the Discovery bay's SNMP tab)" || echo "• SNMP not installed (install again with --snmp to add it)"

# `ipMXL-67-30-gst` (optional): GStreamer runs the twin transmitters and the GStreamer receivers.
if [ "$GSTREAMER_FOUND" = yes ]; then
  echo "✔ GStreamer found (ipMXL-67-30-gst)"
elif list_on gstreamer && brew install gstreamer; then
  echo "✔ GStreamer installed with Homebrew (ipMXL-67-30-gst)"
else
  echo "• GStreamer not installed: the ipMXL-67-30-gst twins and the gst receivers stay off; the rest of the Tap works (add it: brew install gstreamer, or the runtime .pkg from gstreamer.freedesktop.org)"
fi

# Firewall + browsers, each only when it is on (administrator password once, skipped without a terminal):
#  - the application firewall lets the Tap take SAP (Session Announcement Protocol) / PTP (Precision Time Protocol) /
#    AES67 / RTSP (Real Time Streaming Protocol) from the network;
#  - a Chrome / Edge / Brave policy lets the Ward-Beck sites reach the Tap on localhost
#    (Chrome's Local Network Access would otherwise block them until the user allows it).
SITES=(https://wbsps.ca https://www.wbsps.ca https://xtm.wbsps.ca https://ward-beck.ca https://www.ward-beck.ca https://ward-beck.com https://www.ward-beck.com https://mccurdyradio.com https://www.mccurdyradio.com https://mccurdyradio.ca https://www.mccurdyradio.ca https://mediaexchangelayer.com https://www.mediaexchangelayer.com https://leitchclocks.com https://www.leitchclocks.com https://leitchtechnology.com https://www.leitchtechnology.com https://leitchtechnology.ca https://www.leitchtechnology.ca)
FIREWALL_TOOL=/usr/libexec/ApplicationFirewall/socketfilterfw
list_on firewall || echo "• Firewall left as it is: macOS asks once if the Tap may take connections; choose Allow$([ "$PROFILE" != local ] || echo ' or Deny (local only needs none)')"
list_on browsers || echo "• Browser policy left out: a browser asks once if a Ward-Beck site may reach this Mac; choose Allow. A policy from an earlier install stays (uninstall.sh removes it)"
if ! list_on firewall && ! list_on browsers; then
  :   # nothing here needs the administrator
elif { sudo -n true 2>/dev/null || { [ -t 0 ] && sudo -v; }; }; then
  if list_on firewall; then
    # per application only: local blocks the Tap, listen and full allow it (macOS cannot open UDP alone)
    FIREWALL_ACTION=--unblockapp; [ "$PROFILE" = local ] && FIREWALL_ACTION=--blockapp
    if sudo "$FIREWALL_TOOL" --add "$DESTINATION/ward-beck-audio-tap" >/dev/null && sudo "$FIREWALL_TOOL" "$FIREWALL_ACTION" "$DESTINATION/ward-beck-audio-tap" >/dev/null; then
      if [ "$PROFILE" = local ]; then echo "✔ Firewall blocks the Tap from the network (local only)"; else echo "✔ Firewall lets the Tap listen ($PROFILE)"; fi
    else
      echo "• Firewall not changed"
    fi
  fi
  if list_on browsers; then
    sudo mkdir -p "/Library/Managed Preferences"
    # defaults reads each value as a plist string: "[*.]" does not parse bare, so each site goes in double quotes
    QUOTED_SITES=(); for site in "${SITES[@]}"; do QUOTED_SITES+=("\"$site\""); done
    policies_written=1
    for browser_domain in com.google.Chrome com.microsoft.Edge com.brave.Browser; do
      sudo defaults write "/Library/Managed Preferences/$browser_domain" LocalNetworkAccessAllowedForUrls -array "${QUOTED_SITES[@]}" || policies_written=0
    done
    if [ "$policies_written" = 1 ]; then echo "✔ Chrome, Edge and Brave allow the Ward-Beck sites to reach the Tap (restart the browser)"
    else echo "• Browser policy not written: Chrome asks once, choose Allow"; fi
  fi
else
  echo "• Not set (no password): macOS asks once about the firewall and Chrome about the sites; choose Allow"
fi

cat > "$PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$LABEL</string>
  <key>ProgramArguments</key>
  <array><string>$DESTINATION/ward-beck-audio-tap</string><string>--no-browser</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>$LOG.stdout</string>
  <key>StandardErrorPath</key><string>$LOG.stderr</string>
</dict>
</plist>
EOF
# "Bootstrap failed: 5" while launchd still lets go of the old one: try again, 5 times, 2 seconds apart
for try in 1 2 3 4 5; do
  launchctl bootstrap "gui/$(id -u)" "$PLIST" && break
  [ "$try" = 5 ] && { echo "✘ The Tap is installed, but launchd did not start it. Log out and in, or run: launchctl bootstrap gui/$(id -u) \"$PLIST\""; exit 5; }
  sleep 2
done
echo "✔ Starts at login (LaunchAgent $LABEL) and is running now"

sleep 3
if curl -fsS -m 5 http://127.0.0.1:8467/api/diagnostics >/dev/null; then
  echo "✔ The Tap answers on http://127.0.0.1:8467"
else
  echo "⚠ The Tap did not answer yet. Log: $LOG"
fi
echo ""
if [ -n "$SITE" ]; then
  echo "Installed: the Tap with the XTM. Open http://localhost:8467/ (works offline; the Tap's page: http://localhost:8467/tap)"
  open "http://localhost:8467/" 2>/dev/null || true
else
  echo "Installed: the Tap only. Open https://ward-beck.ca (or xtm.wbsps.ca) to meter and route."
fi
# The Companion plugins (apps/x-companions), optional: captured from Bitfocus, with their credits
if [ "$COMPANIONS" = yes ]; then
  if [ -f "$HERE/capture-companions.sh" ]; then CAPTURE="$HERE/capture-companions.sh"; else CAPTURE="$HERE/../apps/x-companions/capture-companions.sh"; fi
  bash "$CAPTURE" || echo "⚠ Not every Companion plugin was captured (run install again with --companions)"
fi
echo "Log file:    $LOG"
echo "Diagnostics: http://127.0.0.1:8467/api/diagnostics/bundle  (send this file with any report)"
echo "===================================================================="
