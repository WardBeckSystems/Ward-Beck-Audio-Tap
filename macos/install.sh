#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (1@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Ward-Beck Audio Tap for macOS: installs the Tap for this user and starts it at login.
#   bash install.sh
# The first time it captures audio, macOS asks for permission to record system audio:
# allow it (System Settings > Privacy & Security > Screen & System Audio Recording).

set -euo pipefail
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
echo "Open https://ward-beck.ca (or xtm.wbsps.ca) to meter and route."
echo "Log file:    $LOG"
echo "Diagnostics: http://127.0.0.1:8467/api/diagnostics/bundle  (send this file with any report)"
echo "===================================================================="
