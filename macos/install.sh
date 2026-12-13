#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Ward-Beck Audio Tap for macOS: installs the Tap for this user and starts it at login.
#   bash install.sh             the Tap; with the XTM too when this download has site/ beside it (the -site package)
#   bash install.sh --site      the Tap with the XTM ("Tap with benefits": http://localhost:8467/ is the XTM, offline)
#   bash install.sh --no-site   the Tap only (a site installed before is removed)
#   bash install.sh --snmp      with SNMP (MIB receivers, and an agent sending the IS-12 tree and tallies; macOS gives
#                               a user's process no port under 1024, so the agent answers on UDP 1161)
#   bash install.sh --no-snmp   without it (a new install asks; an upgrade keeps the choice)
#   bash install.sh --profile listen|local|full
#                               what the Tap may do on the network (docs/INSTALL-PROFILES.md §2). A new install asks
#                               with a menu (no default); without a terminal --profile is required (exit 2). An upgrade
#                               keeps the profile in tap.json unless --profile is given. Lab is Linux only (Docker).
#                               The macOS firewall is per application: local blocks the Tap (--blockapp), listen and
#                               full allow it (--unblockapp). It cannot say "UDP in only": listen = the app allowed,
#                               and the Tap's own profile gate keeps it from sending or announcing.
# The site goes beside the binary ($DEST/site), where the Tap looks; the plain download over a with-site install
# keeps it. uninstall.sh removes $DEST whole, the site with it.
# The first time it captures audio, macOS asks for permission to record system audio:
# allow it (System Settings > Privacy & Security > Screen & System Audio Recording).

set -euo pipefail
SITE_MODE=auto
SNMP_MODE=auto
PROFILE_FLAG=""
while [ $# -gt 0 ]; do
  case "$1" in
    --site) SITE_MODE=yes ;;
    --no-site) SITE_MODE=no ;;
    --snmp) SNMP_MODE=yes ;;
    --no-snmp) SNMP_MODE=no ;;
    --profile) PROFILE_FLAG="${2:-}"; [ -n "$PROFILE_FLAG" ] || { echo "✘ --profile needs listen, local or full"; exit 2; }; shift ;;
    --profile=*) PROFILE_FLAG="${1#--profile=}" ;;
    *) echo "✘ unknown option: $1 (--site, --no-site, --snmp, --no-snmp, --profile)"; exit 1 ;;
  esac
  shift
done
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEST="$HOME/Library/Application Support/Ward-Beck/Audio Tap"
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
    read -r -p "Profile [1-3]: " ans || { echo; echo "✘ No profile chosen"; exit 2; }
    case "$ans" in
      1|listen) PROFILE=listen ;;
      2|full) PROFILE=full ;;
      3|local) PROFILE=local ;;
      *) echo "  Type a number from 1 to 3 (there is no default)." ;;
    esac
  done
else
  echo "✘ New install and no terminal to ask: give --profile listen|local|full"; exit 2
fi

echo "===================================================================="
echo " Installing Ward-Beck Audio Tap (macOS)"
echo "===================================================================="

launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
mkdir -p "$DEST" "$HOME/Library/LaunchAgents" "$(dirname "$LOG")"
install -m 755 "$HERE/ward-beck-audio-tap" "$DEST/ward-beck-audio-tap"
for f in README.md LICENSE uninstall.sh; do [ -f "$HERE/$f" ] && cp "$HERE/$f" "$DEST/"; done
# A download is quarantined by Gatekeeper; an unsigned build will not start until it is cleared.
xattr -dr com.apple.quarantine "$DEST/ward-beck-audio-tap" 2>/dev/null || true
# The old name (ward-beck-audio-tab, until 2026-12-13): its binary and its firewall entry go (the LaunchAgent keeps
# its label and is written again below with the new path).
if [ -e "$DEST/ward-beck-audio-tab" ]; then
  /usr/libexec/ApplicationFirewall/socketfilterfw --remove "$DEST/ward-beck-audio-tab" >/dev/null 2>&1 || sudo -n /usr/libexec/ApplicationFirewall/socketfilterfw --remove "$DEST/ward-beck-audio-tab" >/dev/null 2>&1 || true
  rm -f "$DEST/ward-beck-audio-tab"
  echo "✔ The old ward-beck-audio-tab removed"
fi
echo "✔ Executable installed to: $DEST/ward-beck-audio-tap"

# The site (the XTM): copied as site.new, swapped in, the one before kept as site.prev
if [ "$SITE_MODE" = yes ] && [ ! -f "$HERE/site/index.html" ]; then
  echo "✘ --site: this download has no site/ (get ward-beck-audio-tap-macos-site.zip)"; exit 1
fi
if [ "$SITE_MODE" = no ]; then
  rm -rf "$DEST/site" "$DEST/site.new" "$DEST/site.prev"
elif [ -f "$HERE/site/index.html" ]; then
  rm -rf "$DEST/site.new" "$DEST/site.prev"
  ditto "$HERE/site" "$DEST/site.new"
  [ -d "$DEST/site" ] && mv "$DEST/site" "$DEST/site.prev"
  mv "$DEST/site.new" "$DEST/site"
  xattr -dr com.apple.quarantine "$DEST/site" 2>/dev/null || true
  echo "✔ The XTM installed to: $DEST/site"
fi
SITE=""
[ -f "$DEST/site/index.html" ] && SITE="$DEST/site"

# SNMP, an install option (SNMP.WBSps.ca): "snmp" in tap.json. A new install asks (no terminal: off); an upgrade
# keeps what tap.json says unless --snmp / --no-snmp is given.
SNMP_NOW=$(sed -n 's/.*"snmp": *\(true\|false\).*/\1/p' "$TAP_JSON" 2>/dev/null | head -1 || true)
if [ "$SNMP_MODE" = auto ]; then
  if [ -n "$SNMP_NOW" ]; then
    SNMP_MODE=$([ "$SNMP_NOW" = true ] && echo yes || echo no)
  elif [ -t 0 ]; then
    read -r -p "Install SNMP? MIB receivers, and an agent sending the IS-12 tree and the tallies [y/N] " ans
    case "$ans" in [yY]*) SNMP_MODE=yes ;; *) SNMP_MODE=no ;; esac
  else
    SNMP_MODE=no
  fi
fi
SNMP_ON=$([ "$SNMP_MODE" = yes ] && echo true || echo false)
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
grep -q '"test_mode"' "$TAP_JSON" || perl -0pi -e 's/\{/{\n  "test_mode": false,/' "$TAP_JSON"
echo "✔ Profile: $PROFILE (in $TAP_JSON; install again with --profile to change it and the firewall)"
[ "$SNMP_ON" = true ] && echo "✔ SNMP installed (UDP 1161; the Discovery bay's SNMP tab)" || echo "• SNMP not installed (install again with --snmp to add it)"

# ipMXL-67-30-gst (optional): GStreamer runs the twin transmitters and the gst receivers.
if command -v gst-launch-1.0 >/dev/null || [ -x /Library/Frameworks/GStreamer.framework/Versions/1.0/bin/gst-launch-1.0 ]; then
  echo "✔ GStreamer found (ipMXL-67-30-gst)"
elif command -v brew >/dev/null && brew install gstreamer; then
  echo "✔ GStreamer installed with Homebrew (ipMXL-67-30-gst)"
else
  echo "• GStreamer not installed: the ipMXL-67-30-gst twins wait for it (brew install gstreamer, or the runtime .pkg from gstreamer.freedesktop.org)"
fi

# Firewall + browsers (administrator password once, skipped without a terminal):
#  - the application firewall lets the Tap take SAP / PTP / AES67 / RTSP from the network;
#  - a Chrome / Edge / Brave policy lets the Ward-Beck sites reach the Tap on localhost
#    (Chrome's Local Network Access would otherwise block them until the user allows it).
SITES=(https://[*.]wbsps.ca https://[*.]ward-beck.ca https://[*.]ward-beck.com https://wardbecksystems.github.io https://[*.]apk.audio https://[*.]like.audio https://[*.]mccurdyradio.com https://[*.]mccurdyradio.ca https://[*.]mediaexchangelayer.com)
FWT=/usr/libexec/ApplicationFirewall/socketfilterfw
if { sudo -n true 2>/dev/null || { [ -t 0 ] && sudo -v; }; }; then
  # per application only: local blocks the Tap, listen and full allow it (macOS cannot open UDP alone)
  FWA=--unblockapp; [ "$PROFILE" = local ] && FWA=--blockapp
  if sudo "$FWT" --add "$DEST/ward-beck-audio-tap" >/dev/null && sudo "$FWT" "$FWA" "$DEST/ward-beck-audio-tap" >/dev/null; then
    if [ "$PROFILE" = local ]; then echo "✔ Firewall blocks the Tap from the network (local only)"; else echo "✔ Firewall lets the Tap listen ($PROFILE)"; fi
  else
    echo "• Firewall not changed"
  fi
  sudo mkdir -p "/Library/Managed Preferences"
  # defaults reads each value as a plist string: "[*.]" does not parse bare, so each site goes in double quotes
  QSITES=(); for s in "${SITES[@]}"; do QSITES+=("\"$s\""); done
  lna=1
  for b in com.google.Chrome com.microsoft.Edge com.brave.Browser; do
    sudo defaults write "/Library/Managed Preferences/$b" LocalNetworkAccessAllowedForUrls -array "${QSITES[@]}" || lna=0
  done
  if [ "$lna" = 1 ]; then echo "✔ Chrome, Edge and Brave allow the Ward-Beck sites to reach the Tap (restart the browser)"
  else echo "• Browser policy not written: Chrome asks once, choose Allow"; fi
else
  echo "• Firewall / browser policy not set (no password): macOS and Chrome each ask once, choose Allow"
fi

cat > "$PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$LABEL</string>
  <key>ProgramArguments</key>
  <array><string>$DEST/ward-beck-audio-tap</string><string>--no-browser</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>$LOG.stdout</string>
  <key>StandardErrorPath</key><string>$LOG.stderr</string>
</dict>
</plist>
EOF
launchctl bootstrap "gui/$(id -u)" "$PLIST"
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
echo "Log file:    $LOG"
echo "Diagnostics: http://127.0.0.1:8467/api/diagnostics/bundle  (send this file with any report)"
echo "===================================================================="
