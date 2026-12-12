#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Ward-Beck Audio Tap for macOS: installs the Tap for this user and starts it at login.
#   bash install.sh             the Tap; with the XTM too when this download has site/ beside it (the -site package)
#   bash install.sh --site      the Tap with the XTM ("Tap with benefits": http://localhost:8467/ is the XTM, offline)
#   bash install.sh --no-site   the Tap only (a site installed before is removed)
#   bash install.sh --snmp      with SNMP (MIB receivers, and an agent sending the IS-12 tree and tallies; macOS gives
#                               a user's process no port under 1024, so the agent answers on UDP 1161)
#   bash install.sh --no-snmp   without it (a new install asks; an upgrade keeps the choice)
# The site goes beside the binary ($DEST/site), where the Tap looks; the plain download over a with-site install
# keeps it. uninstall.sh removes $DEST whole, the site with it.
# The first time it captures audio, macOS asks for permission to record system audio:
# allow it (System Settings > Privacy & Security > Screen & System Audio Recording).

set -euo pipefail
SITE_MODE=auto
SNMP_MODE=auto
for a in "$@"; do
  case "$a" in
    --site) SITE_MODE=yes ;;
    --no-site) SITE_MODE=no ;;
    --snmp) SNMP_MODE=yes ;;
    --no-snmp) SNMP_MODE=no ;;
    *) echo "✘ unknown option: $a (--site, --no-site, --snmp, --no-snmp)"; exit 1 ;;
  esac
done
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEST="$HOME/Library/Application Support/Ward-Beck/Audio Tap"
LABEL="ca.ward-beck.audio-tap"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
LOG="$HOME/Library/Logs/Ward-Beck Audio Tap/tap.log"

echo "===================================================================="
echo " Installing Ward-Beck Audio Tap (macOS)"
echo "===================================================================="

launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
mkdir -p "$DEST" "$HOME/Library/LaunchAgents" "$(dirname "$LOG")"
install -m 755 "$HERE/ward-beck-audio-tab" "$DEST/ward-beck-audio-tab"
for f in README.md LICENSE uninstall.sh; do [ -f "$HERE/$f" ] && cp "$HERE/$f" "$DEST/"; done
# A download is quarantined by Gatekeeper; an unsigned build will not start until it is cleared.
xattr -dr com.apple.quarantine "$DEST/ward-beck-audio-tab" 2>/dev/null || true
echo "✔ Executable installed to: $DEST/ward-beck-audio-tab"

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
TAP_JSON="$HOME/Library/Application Support/Ward-Beck Audio Tap/tap.json"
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
  sudo "$FWT" --add "$DEST/ward-beck-audio-tab" >/dev/null && sudo "$FWT" --unblockapp "$DEST/ward-beck-audio-tab" >/dev/null \
    && echo "✔ Firewall lets the Tap listen" || echo "• Firewall not changed"
  sudo mkdir -p "/Library/Managed Preferences"
  for b in com.google.Chrome com.microsoft.Edge com.brave.Browser; do
    sudo defaults write "/Library/Managed Preferences/$b" LocalNetworkAccessAllowedForUrls -array "${SITES[@]}"
  done
  echo "✔ Chrome, Edge and Brave allow the Ward-Beck sites to reach the Tap (restart the browser)"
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
  <array><string>$DEST/ward-beck-audio-tab</string><string>--no-browser</string></array>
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
