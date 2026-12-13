#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Uninstaller for Ward-Beck Audio Tab.

set -euo pipefail

BIN_DIR="$HOME/.local/bin"
SERVICE_DIR="$HOME/.config/systemd/user"

echo "===================================================================="
echo " Uninstalling Ward-Beck Audio Tab"
echo "===================================================================="

# 1. Stop service and abandon virtual buses
if systemctl --user is-active --quiet ward-beck-audio-tab.service 2>/dev/null; then
    echo "Stopping systemd service..."
    systemctl --user stop ward-beck-audio-tab.service
fi
systemctl --user disable ward-beck-audio-tab.service 2>/dev/null || true

# 2. Run teardown to restore hardware sink
if [ -x "$BIN_DIR/ward-beck-audio-tab" ]; then
    "$BIN_DIR/ward-beck-audio-tab" --abandon 2>/dev/null || true
fi

# Browser policy + firewall rules from the install (sudo; skipped without it)
for d in /etc/opt/chrome /etc/chromium /etc/chromium-browser /etc/brave /etc/opt/edge; do
  sudo -n rm -f "$d/policies/managed/ward-beck-audio-tap.json" 2>/dev/null || true
done
# the Stream Deck udev rule
if [ -f /etc/udev/rules.d/70-ward-beck-streamdeck.rules ]; then
  sudo -n rm -f /etc/udev/rules.d/70-ward-beck-streamdeck.rules 2>/dev/null && sudo -n udevadm control --reload-rules 2>/dev/null || true
fi
if command -v ufw >/dev/null; then
  sudo -n ufw status numbered 2>/dev/null | grep "Ward-Beck Audio Tap" | grep -o '^\[ *[0-9]*' | tr -d '[ ' | sort -rn \
    | while read -r n; do sudo -n ufw --force delete "$n" >/dev/null 2>&1; done || true
fi
if command -v firewall-cmd >/dev/null && firewall-cmd --state >/dev/null 2>&1; then
  for p in 319/udp 320/udp 5353/udp 9875/udp 9010/tcp 9011/tcp 161/udp; do sudo -n firewall-cmd --permanent --remove-port="$p" >/dev/null 2>&1 || true; done
  sudo -n firewall-cmd --permanent --remove-rich-rule='rule family=ipv4 destination address=224.0.0.0/4 port port=5004-65535 protocol=udp accept' >/dev/null 2>&1 || true
  sudo -n firewall-cmd --reload >/dev/null 2>&1 || true
fi

# 3. Remove files (the XTM site and its drop-in too; the logs in ~/.local/state stay)
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/ward-beck-audio-tap"
rm -f "$BIN_DIR/ward-beck-audio-tab" "$BIN_DIR/ward-beck-audio-tab-uninstall"
rm -f "$SERVICE_DIR/ward-beck-audio-tab.service"
# the XTM audio bridge, if the installer put it there
systemctl --user disable --now xtm-audio-bridge.service 2>/dev/null || true
rm -f "$SERVICE_DIR/xtm-audio-bridge.service"
rm -rf "$DATA_DIR/site" "$DATA_DIR/site.new" "$DATA_DIR/site.prev" "$SERVICE_DIR/ward-beck-audio-tab.service.d"
rmdir "$DATA_DIR" 2>/dev/null || true
systemctl --user daemon-reload 2>/dev/null || true

echo "✔ Ward-Beck Audio Tab uninstalled and hardware audio restored."
echo "===================================================================="
