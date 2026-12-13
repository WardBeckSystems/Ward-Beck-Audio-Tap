#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Removes the Ward-Beck Audio Tap for this user (logs are kept), and its firewall entry (the same for every profile).
#   bash uninstall.sh           tap.json (the profile, TEST MODE, the SNMP choice) stays for a reinstall
#   bash uninstall.sh --purge   tap.json too
PURGE=0
[ "${1:-}" = --purge ] && PURGE=1
LABEL="ca.ward-beck.audio-tap"
launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
rm -f "$HOME/Library/LaunchAgents/$LABEL.plist"
for b in ward-beck-audio-tap ward-beck-audio-tab; do
  /usr/libexec/ApplicationFirewall/socketfilterfw --remove "$HOME/Library/Application Support/Ward-Beck/Audio Tap/$b" >/dev/null 2>&1 || sudo -n /usr/libexec/ApplicationFirewall/socketfilterfw --remove "$HOME/Library/Application Support/Ward-Beck/Audio Tap/$b" >/dev/null 2>&1 || true
done
for b in com.google.Chrome com.microsoft.Edge com.brave.Browser; do
  sudo -n defaults delete "/Library/Managed Preferences/$b" LocalNetworkAccessAllowedForUrls 2>/dev/null || true
done
# the whole folder: the binary and, for a with-the-XTM install, its site/ (and site.prev)
rm -rf "$HOME/Library/Application Support/Ward-Beck/Audio Tap"
echo "Ward-Beck Audio Tap removed. Logs kept in ~/Library/Logs/Ward-Beck Audio Tap"
TAP_JSON="$HOME/Library/Application Support/Ward-Beck Audio Tap/tap.json"
if [ "$PURGE" = 1 ]; then
  rm -f "$TAP_JSON"; rmdir "$(dirname "$TAP_JSON")" 2>/dev/null || true
  echo "tap.json removed (--purge)"
elif [ -f "$TAP_JSON" ]; then
  echo "Kept $TAP_JSON (the profile for a reinstall; --purge removes it)"
fi
