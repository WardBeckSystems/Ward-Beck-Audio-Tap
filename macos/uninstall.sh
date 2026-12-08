#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
# Removes the Ward-Beck Audio Tap for this user (logs are kept).
LABEL="ca.ward-beck.audio-tap"
launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
rm -f "$HOME/Library/LaunchAgents/$LABEL.plist"
/usr/libexec/ApplicationFirewall/socketfilterfw --remove "$HOME/Library/Application Support/Ward-Beck/Audio Tap/ward-beck-audio-tab" >/dev/null 2>&1 || sudo -n /usr/libexec/ApplicationFirewall/socketfilterfw --remove "$HOME/Library/Application Support/Ward-Beck/Audio Tap/ward-beck-audio-tab" >/dev/null 2>&1 || true
for b in com.google.Chrome com.microsoft.Edge com.brave.Browser; do
  sudo -n defaults delete "/Library/Managed Preferences/$b" LocalNetworkAccessAllowedForUrls 2>/dev/null || true
done
rm -rf "$HOME/Library/Application Support/Ward-Beck/Audio Tap"
echo "Ward-Beck Audio Tap removed. Logs kept in ~/Library/Logs/Ward-Beck Audio Tap"
