#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Uninstaller for Ward-Beck Audio Tap.
#   ward-beck-audio-tap-uninstall           removes the Tap and its firewall rules (every profile's); tap.json stays
#                                           (asks for your password one time; without it, names what stays and how to remove it)
#   ward-beck-audio-tap-uninstall --purge   the same, and tap.json too (profile, TEST MODE, SNMP (Simple Network
#                                           Management Protocol) choice)

set -euo pipefail

PURGE=0
for argument in "$@"; do
  case "$argument" in
    --purge) PURGE=1 ;;
    -h|--help) sed -n '3,6p' "$0"; exit 0 ;;
    *) echo "✘ unknown option: $argument (--purge)"; exit 1 ;;
  esac
done

BINARY_FOLDER="$HOME/.local/bin"
SERVICE_FOLDER="$HOME/.config/systemd/user"

echo "===================================================================="
echo " Uninstalling Ward-Beck Audio Tap"
echo "===================================================================="

# The system parts of the install (browser policy, Stream Deck rule, firewall rules) need the administrator (Tap #51).
# Why here: the password is asked one time, before anything is removed. With no terminal, or no password, the rest is
# removed all the same, and the end of this script names each part that stays and the command that removes it.
POLICIES=()
for browser_folder in /etc/opt/chrome /etc/chromium /etc/chromium-browser /etc/brave /etc/opt/edge; do
  [ ! -e "$browser_folder/policies/managed/ward-beck-audio-tap.json" ] || POLICIES+=("$browser_folder/policies/managed/ward-beck-audio-tap.json")
done
UDEV_RULE=/etc/udev/rules.d/70-ward-beck-streamdeck.rules
TMPFILES_RULE="${TAP_TMPFILES:-/etc/tmpfiles.d}/ward-beck-audio-tap-mxl.conf"
# every profile's ports (tap-ports.tsv, tap_firewall_all in tap-profile.sh: host/tests/install-profile.sh checks this list
# matches; written out here so that the uninstaller needs no other file)
FIREWALL_PORTS=" 319/udp 320/udp 5353/udp 9875/udp 9010/tcp 9011/tcp 9000/tcp 9012/tcp 9013/tcp 9014/tcp 9015/tcp 9016/tcp 9017/udp 9017/tcp 9018/tcp 10540-10543/tcp 161/udp 8010/tcp 8011/tcp 5000/tcp 9600-9602/tcp 9699/tcp 3000/tcp"
# One command for root for each firewall, also the one printed when it did not run: no single quotes inside, it is
# printed in them. The uncomplicated firewall (`ufw`) running or not: its rules are in files that only root reads.
UNCOMPLICATED_FIREWALL_COMMAND=""; FIREWALLD_COMMAND=""
if command -v ufw >/dev/null; then
  # shellcheck disable=SC2016  # root's shell expands these
  UNCOMPLICATED_FIREWALL_COMMAND='ufw show added | sed -n "s/^ufw \(.*\) comment .Ward-Beck Audio Tap.*/\1/p" | while read -r rule; do ufw --force delete $rule </dev/null; done; ! ufw show added | grep "Ward-Beck Audio Tap"'
fi
if command -v firewall-cmd >/dev/null && firewall-cmd --state >/dev/null 2>&1; then
  FIREWALLD_COMMAND="for port in$FIREWALL_PORTS; do firewall-cmd --permanent --remove-port=\$port; done; firewall-cmd --permanent --remove-rich-rule=\"rule family=ipv4 destination address=224.0.0.0/4 port port=5004-65535 protocol=udp accept\"; firewall-cmd --reload"
fi
ROOT=no
if [ ${#POLICIES[@]} -gt 0 ] || [ -e "$UDEV_RULE" ] || [ -e "$TMPFILES_RULE" ] || [ -n "$UNCOMPLICATED_FIREWALL_COMMAND$FIREWALLD_COMMAND" ]; then
  if sudo -n true 2>/dev/null; then ROOT=yes
  elif [ -t 0 ] && command -v sudo >/dev/null; then
    echo "Your password removes the system parts too: browser policy, Stream Deck rule, firewall rules (Ctrl+D leaves them)."
    if sudo -v; then ROOT=yes; fi
  fi
fi
# Why: runs one command as root; "no" without the administrator, so the part goes on the list of what stays.
as_root() { [ "$ROOT" = yes ] && sudo "$@" >/dev/null 2>&1; }
LEFT=""
# Why: one entry of that list. stays <what> <command>
stays() { LEFT="$LEFT  • $1"$'\n'"      $2"$'\n'; }

# 1. Stop service and abandon virtual buses (the old name ward-beck-audio-tab too, until 2026-12-13)
for unit in ward-beck-audio-tap ward-beck-audio-tab; do
  if systemctl --user is-active --quiet "$unit.service" 2>/dev/null; then
    echo "Stopping systemd service $unit..."
    systemctl --user stop "$unit.service"
  fi
  systemctl --user disable "$unit.service" 2>/dev/null || true
done

# 2. Run teardown to restore hardware sink
for binary_name in ward-beck-audio-tap ward-beck-audio-tab; do
  if [ -x "$BINARY_FOLDER/$binary_name" ]; then
    "$BINARY_FOLDER/$binary_name" --abandon 2>/dev/null || true
    break
  fi
done

# The browser policy, the Stream Deck rule and the firewall rules from the install
for policy_file in ${POLICIES[@]+"${POLICIES[@]}"}; do
  as_root rm -f "$policy_file" || stays "the browser policy $policy_file" "sudo rm $policy_file"
done
if [ -e "$UDEV_RULE" ]; then
  if as_root rm -f "$UDEV_RULE"; then as_root udevadm control --reload-rules || true
  else stays "the Stream Deck rule $UDEV_RULE" "sudo rm $UDEV_RULE && sudo udevadm control --reload-rules"; fi
fi
if [ -n "$UNCOMPLICATED_FIREWALL_COMMAND" ] && ! as_root sh -c "$UNCOMPLICATED_FIREWALL_COMMAND"; then
  stays "any ufw rules marked \"Ward-Beck Audio Tap\" (UDP 319, 320, 5353, 9875, 161, 9017 and multicast 5004-65535; TCP 9000, 9010-9018, 10540-10543 and the lab ports)" "sudo sh -c '$UNCOMPLICATED_FIREWALL_COMMAND'"
fi
if [ -n "$FIREWALLD_COMMAND" ] && ! as_root sh -c "$FIREWALLD_COMMAND"; then
  stays "the Tap's firewalld ports, those of them that are open:$FIREWALL_PORTS, and UDP multicast 5004-65535" "sudo sh -c '$FIREWALLD_COMMAND'"
fi

# The CONDITIONING containers of the install (XTM.WBSps.ca#200): stopped and removed before their compose file goes.
# Their settings volumes stay, like tap.json; --purge removes them.
DATA_FOLDER="${XDG_DATA_HOME:-$HOME/.local/share}/ward-beck-audio-tap"
CONDITIONING_FOLDER="$DATA_FOLDER/conditioning"
if [ -f "$CONDITIONING_FOLDER/compose.yml" ]; then
  DOWN=(docker compose --project-directory "$CONDITIONING_FOLDER" -f "$CONDITIONING_FOLDER/compose.yml" down)
  [ "$PURGE" = 0 ] || DOWN+=(--volumes)
  if "${DOWN[@]}" >/dev/null 2>&1 || as_root "${DOWN[@]}"; then
    rm -rf "$CONDITIONING_FOLDER"
  else
    stays "the CONDITIONING containers (their compose file stays in $CONDITIONING_FOLDER)" "sudo docker compose --project-directory $CONDITIONING_FOLDER down && rm -rf $CONDITIONING_FOLDER"
  fi
  case " $(id -nG "$(id -un)" 2>/dev/null) " in
    *" docker "*) echo "• Kept: you are in the group docker (the rights of root; other programs use it too). To leave it: sudo gpasswd -d $(id -un) docker, then log out and in" ;;
  esac
fi
if [ -e "$TMPFILES_RULE" ]; then
  as_root rm -f "$TMPFILES_RULE" || stays "the rule for the MXL domains folder $TMPFILES_RULE" "sudo rm $TMPFILES_RULE"
fi

# 3. Remove files (the XTM (Ward-Beck XTM console) site and its drop-in too; the logs in ~/.local/state stay)
rm -f "$BINARY_FOLDER/ward-beck-audio-tap" "$BINARY_FOLDER/ward-beck-audio-tap-uninstall" "$BINARY_FOLDER/ward-beck-audio-tab" "$BINARY_FOLDER/ward-beck-audio-tab-uninstall"
rm -f "$BINARY_FOLDER/ward-beck-aes70"; rm -rf "$HOME/.local/share/ward-beck/aes70"   # the AES70 controller
rm -f "$BINARY_FOLDER/ward-beck-spectrolith"   # the spectrolith worker (an install option, Tap #36)
rm -rf "$BINARY_FOLDER/ward-beck.processes"   # the named hard links of the processes, ward-beck-<name> (host/src/racks/supervisor.rs named_link)
rm -f "$BINARY_FOLDER/ward-beck-audio-tap.new"   # a new binary that an install left before its rename (install.sh)
rm -rf "$BINARY_FOLDER/ward-beck-audio-tap.racks"   # the same links before 2026-12-13
rm -f "$SERVICE_FOLDER/ward-beck-audio-tap.service" "$SERVICE_FOLDER/ward-beck-audio-tab.service"
# the XTM audio bridge, if the installer put it there
systemctl --user disable --now xtm-audio-bridge.service 2>/dev/null || true
rm -f "$SERVICE_FOLDER/xtm-audio-bridge.service"
rm -f "$HOME/.local/share/applications/ward-beck-tap.desktop" "$HOME/.local/share/icons/hicolor/scalable/apps/ward-beck-tap.svg"   # the text screen's launcher
rm -rf "${XDG_CONFIG_HOME:-$HOME/.config}/obs-studio/plugins/wbs-tap"   # the OBS (Open Broadcaster Software) Studio plugin
rm -rf "$DATA_FOLDER/site" "$DATA_FOLDER/site.new" "$DATA_FOLDER/site.prev" "$DATA_FOLDER/lab" "$SERVICE_FOLDER/ward-beck-audio-tap.service.d" "$SERVICE_FOLDER/ward-beck-audio-tab.service.d"
rmdir "$DATA_FOLDER" 2>/dev/null || true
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
if [ -n "$LEFT" ]; then
  echo "⚠ These parts need the administrator and are still here. Each command removes its part:"
  printf '%s' "$LEFT"
fi
echo "===================================================================="
