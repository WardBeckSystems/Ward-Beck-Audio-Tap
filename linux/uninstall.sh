#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Uninstaller for Ward-Beck Audio Tap.
#   ward-beck-audio-tap-uninstall           removes the Tap and its firewall rules (every profile's); tap.json stays
#   ward-beck-audio-tap-uninstall --purge   the same, and tap.json too (profile, TEST MODE, SNMP choice)

set -euo pipefail

PURGE=0
for a in "$@"; do
  case "$a" in
    --purge) PURGE=1 ;;
    -h|--help) sed -n '3,5p' "$0"; exit 0 ;;
    *) echo "✘ unknown option: $a (--purge)"; exit 1 ;;
  esac
done

BIN_DIR="$HOME/.local/bin"
SERVICE_DIR="$HOME/.config/systemd/user"

echo "===================================================================="
echo " Uninstalling Ward-Beck Audio Tap"
echo "===================================================================="

# 1. Stop service and abandon virtual buses (the old name ward-beck-audio-tab too, until 2026-12-13)
for unit in ward-beck-audio-tap ward-beck-audio-tab; do
  if systemctl --user is-active --quiet "$unit.service" 2>/dev/null; then
    echo "Stopping systemd service $unit..."
    systemctl --user stop "$unit.service"
  fi
  systemctl --user disable "$unit.service" 2>/dev/null || true
done

# 2. Run teardown to restore hardware sink
for b in ward-beck-audio-tap ward-beck-audio-tab; do
  if [ -x "$BIN_DIR/$b" ]; then
    "$BIN_DIR/$b" --abandon 2>/dev/null || true
    break
  fi
done

# Browser policy + firewall rules from the install (sudo; skipped without it)
for d in /etc/opt/chrome /etc/chromium /etc/chromium-browser /etc/brave /etc/opt/edge; do
  sudo -n rm -f "$d/policies/managed/ward-beck-audio-tap.json" 2>/dev/null || true
done
# the Stream Deck udev rule
if [ -f /etc/udev/rules.d/70-ward-beck-streamdeck.rules ]; then
  if sudo -n rm -f /etc/udev/rules.d/70-ward-beck-streamdeck.rules 2>/dev/null; then
    sudo -n udevadm control --reload-rules 2>/dev/null || true
  fi
fi
if command -v ufw >/dev/null; then
  sudo -n ufw status numbered 2>/dev/null | grep "Ward-Beck Audio Tap" | grep -o '^\[ *[0-9]*' | tr -d '[ ' | sort -rn \
    | while read -r n; do sudo -n ufw --force delete "$n" >/dev/null 2>&1; done || true
fi
if command -v firewall-cmd >/dev/null && firewall-cmd --state >/dev/null 2>&1; then
  # every profile's ports (tap_fw_all in tap-profile.sh: host/tests/install-profile.sh checks this list matches)
  for p in 319/udp 320/udp 5353/udp 9875/udp 9010/tcp 9011/tcp 161/udp 8010/tcp 8011/tcp 5000/tcp 9600-9602/tcp 9699/tcp 3000/tcp 9012/tcp; do sudo -n firewall-cmd --permanent --remove-port="$p" >/dev/null 2>&1 || true; done
  sudo -n firewall-cmd --permanent --remove-rich-rule='rule family=ipv4 destination address=224.0.0.0/4 port port=5004-65535 protocol=udp accept' >/dev/null 2>&1 || true
  sudo -n firewall-cmd --reload >/dev/null 2>&1 || true
fi

# 3. Remove files (the XTM site and its drop-in too; the logs in ~/.local/state stay)
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/ward-beck-audio-tap"
rm -f "$BIN_DIR/ward-beck-audio-tap" "$BIN_DIR/ward-beck-audio-tap-uninstall" "$BIN_DIR/ward-beck-audio-tab" "$BIN_DIR/ward-beck-audio-tab-uninstall"
rm -f "$BIN_DIR/ward-beck-spectrolith"   # the spectrolith worker (an install option, Tap #36)
rm -rf "$BIN_DIR/ward-beck.processes"   # the named hard links of the processes, ward-beck-<name> (host/src/racks/supervisor.rs named_link)
rm -f "$BIN_DIR/ward-beck-audio-tap.new"   # a new binary that an install left before its rename (install.sh)
rm -rf "$BIN_DIR/ward-beck-audio-tap.racks"   # the same links before 2026-12-13
rm -f "$SERVICE_DIR/ward-beck-audio-tap.service" "$SERVICE_DIR/ward-beck-audio-tab.service"
# the XTM audio bridge, if the installer put it there
systemctl --user disable --now xtm-audio-bridge.service 2>/dev/null || true
rm -f "$SERVICE_DIR/xtm-audio-bridge.service"
rm -rf "${XDG_CONFIG_HOME:-$HOME/.config}/obs-studio/plugins/wbs-tap"   # the OBS Studio plugin
rm -rf "$DATA_DIR/site" "$DATA_DIR/site.new" "$DATA_DIR/site.prev" "$DATA_DIR/lab" "$SERVICE_DIR/ward-beck-audio-tap.service.d" "$SERVICE_DIR/ward-beck-audio-tab.service.d"
rmdir "$DATA_DIR" 2>/dev/null || true
TAP_JSON="${XDG_CONFIG_HOME:-$HOME/.config}/ward-beck-audio-tap/tap.json"
if [ "$PURGE" = 1 ]; then
  rm -f "$TAP_JSON"; rmdir "$(dirname "$TAP_JSON")" 2>/dev/null || true
  echo "✔ tap.json removed (--purge)"
elif [ -f "$TAP_JSON" ]; then
  echo "• Kept $TAP_JSON (the profile for a reinstall; --purge removes it)"
fi
systemctl --user daemon-reload 2>/dev/null || true
# Why it stays: other audio programs use the same group, and the user may have been in it before the Tap (Tap #59).
case " $(id -nG "$(id -un)" 2>/dev/null) " in
  *" pipewire "*) echo "• Kept: you are in the system group pipewire (real-time priority for audio; other audio programs use it too). To leave it: sudo gpasswd -d $(id -un) pipewire, then log out and in" ;;
esac

echo "✔ Ward-Beck Audio Tap uninstalled and hardware audio restored."
echo "===================================================================="
